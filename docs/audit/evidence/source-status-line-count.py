#!/usr/bin/env python3
"""比较状态栏源码扫描和实际 TextBuffer 行索引，验证续建接缝的逻辑行数。"""

from pathlib import Path
import re
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[3]
DEPENDENCIES = ROOT / "target/release/deps"
PROGRAM = r"""
use buffer::TextBuffer;
use std::hint::black_box;
use std::time::Instant;

fn projected_line_count(blocks: &[String]) -> usize {
    let mut pieces = 0;
    for block in blocks {
        pieces += block.split('\n').count();
    }
    pieces.max(1)
}

fn confirm_completed_count(input: &str) {
    let blocks = split_source_document_chunks(input);
    let buffer = TextBuffer::from_text(input);
    assert_eq!(blocks.join("\n"), input);
    assert_eq!(projected_line_count(&blocks), buffer.line_count());
    assert_eq!(buffer.line_count(), input.split('\n').count());
}

fn main() {
    const INDEX_REPETITIONS: u128 = 16_384;
    for sample in ["", "行", "行\n", "行\n\n\n"] {
        confirm_completed_count(sample);
    }
    for line_count in [511, 512, 513, 1030] {
        let source = "甲🙂\n".repeat(line_count);
        confirm_completed_count(&source);
        confirm_completed_count(source.trim_end_matches('\n'));
    }
    for trailing_newline in [false, true] {
        let first_block = "导入🙂\n".repeat(SOURCE_DOCUMENT_CHUNK_LINES);
        let tail = if trailing_newline { "剩余\n汉字\n" } else { "剩余\n汉字" };
        let input = format!("{first_block}{tail}");
        let baseline_partial = first_block.trim_end_matches('\n').split('\n').count()
            + tail.split('\n').count().saturating_sub(1);
        let mut buffer = TextBuffer::from_text(&input);
        assert_eq!(baseline_partial + 1, buffer.line_count());
        eprintln!("尾部末换行={trailing_newline}，已知块算法={baseline_partial}，缓冲区={}",
                  buffer.line_count());
        assert_eq!(projected_line_count(&split_source_document_chunks(&input)), buffer.line_count());
        let original_lines = buffer.line_count();
        let _edit = buffer.edit(0..0, "字");
        assert_eq!(original_lines, buffer.line_count());
        let _edit = buffer.edit(0..0, "\n");
        assert_eq!(original_lines + 1, buffer.line_count());
    }

    let line = format!("{}状态正常 🙂 {}\n", "a".repeat(23), "0".repeat(22));
    assert_eq!(line.len(), 64);
    println!("mib,blocks,lines,trial,scan_ns,index_ns,index_repetitions");
    for mib in [1, 10, 50, 100] {
        let input = line.repeat(mib * 1024 * 1024 / line.len());
        let blocks = split_source_document_chunks(&input);
        let buffer = TextBuffer::from_text(&input);
        let lines = buffer.line_count();
        assert_eq!(projected_line_count(&blocks), lines);
        for trial in 0..11 {
            let started = Instant::now();
            let scanned = black_box(projected_line_count(black_box(&blocks)));
            let scan_ns = started.elapsed().as_nanos();
            let started = Instant::now();
            let mut indexed_sum = 0usize;
            for _ in 0..INDEX_REPETITIONS {
                indexed_sum += black_box(black_box(&buffer).line_count());
            }
            let index_ns = started.elapsed().as_nanos();
            assert_eq!(scanned, lines);
            assert_eq!(indexed_sum as u128, lines as u128 * INDEX_REPETITIONS);
            println!("{mib},{},{lines},{trial},{scan_ns},{index_ns},{INDEX_REPETITIONS}", blocks.len());
        }
    }
}
"""


def main() -> None:
    libraries = sorted(DEPENDENCIES.glob("libencoding_rs-*.rlib"))
    if not libraries:
        raise SystemExit("需要已有的 Release 依赖产物 encoding_rs，请先完成仓库 Release 构建")
    buffer_path = ROOT / "src/editor/buffer.rs"
    buffer_source = buffer_path.read_text(encoding="utf-8")
    file_shape_path = ROOT / "src/editor/buffer/file_shape.rs"
    import_source = (ROOT / "src/editor/file_drop.rs").read_text(encoding="utf-8")
    (line_limit,) = re.findall(r"const SOURCE_DOCUMENT_CHUNK_LINES: usize = \d+;", import_source)
    splitter = import_source[import_source.index("pub(super) fn split_source_document_chunks"):]
    splitter = splitter.split("\n}", 1)[0].removeprefix("pub(super) ") + "\n}"
    scratch = ROOT / "target/scratch"
    scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=scratch, prefix="velora-code-line-count-") as temporary:
        directory = Path(temporary)
        (directory / "buffer.rs").write_text(
            buffer_source.replace("mod file_shape;", f'#[path = "{file_shape_path}"] mod file_shape;', 1),
            encoding="utf-8",
        )
        source_path = directory / "probe.rs"
        binary_path = directory / "probe"
        source_path.write_text("\n".join(["mod buffer;", line_limit, splitter, PROGRAM]), encoding="utf-8")
        subprocess.run(
            ["rustc", "--edition=2024", "-C", "opt-level=3",
             "-C", "codegen-units=1", "-C", "panic=abort", "-Awarnings",
             "-L", f"dependency={DEPENDENCIES}", "--extern", f"encoding_rs={libraries[0]}",
             str(source_path), "-o", str(binary_path)],
            check=True, timeout=30,
        )
        subprocess.run([str(binary_path)], check=True, timeout=35)


if __name__ == "__main__":
    main()
