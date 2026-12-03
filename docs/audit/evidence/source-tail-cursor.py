#!/usr/bin/env python3
"""源码续建后缀拷贝的限定规模 A/B，直接复用基线切行函数。"""

from pathlib import Path
import re
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[3]
PROGRAM = r"""
use std::hint::black_box;
use std::ops::Range;
use std::time::Instant;

#[derive(Debug, Default, PartialEq, Eq)]
struct Outcome {
    spans: Vec<Range<usize>>,
    rounds: usize,
    copied_bytes: usize,
    existing_root_visits: usize,
}

fn consume(
    input: &str,
    input_base: usize,
    start: usize,
    spans: &mut Vec<Range<usize>>,
) -> usize {
    let mut offset = start;
    for _ in 0..CODE_CHUNKS_PER_STEP {
        match scan_chunk_end(input.as_bytes(), offset, SOURCE_DOCUMENT_CHUNK_LINES) {
            Some(end) => {
                let text_end = if end == input.len() { end } else { end - 1 };
                spans.push(input_base + offset..input_base + text_end);
                offset = end;
            }
            None => {
                if offset < input.len() {
                    spans.push(input_base + offset..input_base + input.len());
                }
                return input.len();
            }
        }
    }
    offset
}

/// 复刻 PendingSourceTail 的拥有方式，保留前台批次的同一切块函数。
fn split_tail(mut tail: String) -> Outcome {
    let mut outcome = Outcome::default();
    let mut tail_base = 0;
    while !tail.is_empty() {
        let next = consume(&tail, tail_base, 0, &mut outcome.spans);
        outcome.rounds += 1;
        outcome.existing_root_visits += 1 + outcome.spans.len();
        if next == tail.len() {
            break;
        }
        outcome.copied_bytes += tail.len() - next;
        tail = tail.split_off(next);
        tail_base += next;
    }
    outcome
}

/// 共享未物化文本原有存储，每个前台批次只更新游标。
fn advance_cursor(tail: String) -> Outcome {
    let mut outcome = Outcome::default();
    let mut next = 0;
    while next < tail.len() {
        next = consume(&tail, 0, next, &mut outcome.spans);
        outcome.rounds += 1;
        outcome.existing_root_visits += 1 + outcome.spans.len();
    }
    outcome
}

fn verify(tail: &str, baseline: &Outcome, cursor: &Outcome) {
    assert_eq!(baseline.spans, cursor.spans, "块范围必须保持一致");
    assert_eq!(baseline.rounds, cursor.rounds, "前台分批必须保持一致");
    assert_eq!(baseline.existing_root_visits, cursor.existing_root_visits);
    let mut offset = 0;
    for (index, span) in cursor.spans.iter().enumerate() {
        assert_eq!(span.start, offset);
        assert!(tail.get(span.clone()).is_some(), "块端点不在字符边界");
        offset = span.end;
        if index + 1 < cursor.spans.len() {
            assert_eq!(tail.as_bytes()[offset], b'\n');
            offset += 1;
        }
    }
    assert_eq!(offset, tail.len(), "所有块拼接必须原样覆盖全文");
}

fn measure(tail: &str, implementation: fn(String) -> Outcome) -> (Outcome, u128) {
    let owned_tail = tail.to_owned();
    let start = Instant::now();
    let outcome = black_box(implementation(black_box(owned_tail)));
    (outcome, start.elapsed().as_nanos())
}

fn main() {
    let mut cases = vec![String::new(), "终".to_string(), "\n".repeat(512)];
    for newline in [false, true] {
        for lines in [511, 512, 513, 2047, 2048, 2049] {
            let mut input = "汉字🙂\n".repeat(lines);
            if !newline {
                input.pop();
            }
            cases.push(input);
        }
    }
    for tail in cases {
        verify(&tail, &split_tail(tail.clone()), &advance_cursor(tail.clone()));
    }

    const MIB: usize = 1024 * 1024;
    let line = format!("{}状态正常 🙂 {}\n", "a".repeat(23), "0".repeat(22));
    assert_eq!(line.len(), 64);
    println!("mib,rounds,roots,prefix_visits,copied_bytes,trial,baseline_ns,cursor_ns");
    for mib in [1, 10, 50, 100] {
        let tail = line.repeat(mib * MIB / line.len());
        let repetitions = if mib == 100 { 3 } else if mib == 50 { 5 } else { 7 };
        for trial in 0..repetitions {
            let ((baseline, baseline_ns), (cursor, cursor_ns)) = if trial % 2 == 0 {
                (measure(&tail, split_tail), measure(&tail, advance_cursor))
            } else {
                let cursor = measure(&tail, advance_cursor);
                (measure(&tail, split_tail), cursor)
            };
            verify(&tail, &baseline, &cursor);
            println!("{mib},{},{},{},{},{trial},{baseline_ns},{cursor_ns}",
                     baseline.rounds, baseline.spans.len(),
                     baseline.existing_root_visits, baseline.copied_bytes);
        }
    }
}
"""


def extract_span(text: str, start: str) -> str:
    return text[text.index(start):].split("\n}", 1)[0] + "\n}"


def constant(source: str, name: str) -> str:
    match = re.search(rf"const {name}: usize = \d+;", source)
    if match is None:
        raise ValueError(f"找不到实际分批常量 {name}")
    return match.group()


def main() -> None:
    import_file = (ROOT / "src/editor/file_drop.rs").read_text(encoding="utf-8")
    editor_file = (ROOT / "src/editor/mod.rs").read_text(encoding="utf-8")
    scanner = extract_span(import_file, "pub(super) fn scan_chunk_end").removeprefix("pub(super) ")
    import_constants = [
        constant(import_file, "SOURCE_DOCUMENT_CHUNK_LINES"),
        constant(editor_file, "CODE_CHUNKS_PER_STEP"),
    ]
    scratch = ROOT / "target/scratch"
    scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=scratch, prefix="velora-source-tail-") as temporary:
        source_path = Path(temporary) / "probe.rs"
        binary_path = Path(temporary) / "probe"
        source_path.write_text("\n".join(import_constants + [scanner, PROGRAM]), encoding="utf-8")
        subprocess.run(
            ["rustc", "--edition=2024", "-C", "opt-level=3", "-C", "lto=fat",
             "-C", "codegen-units=1", "-C", "panic=abort", str(source_path), "-o", str(binary_path)],
            check=True, timeout=30,
        )
        subprocess.run([str(binary_path)], check=True, timeout=45)


if __name__ == "__main__":
    main()
