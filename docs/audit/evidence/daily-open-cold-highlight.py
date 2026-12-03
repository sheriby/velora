#!/usr/bin/env python3
"""链接生产构建的 Tree-sitter 库，在新进程中对比纯文本高亮冷路径。"""

import argparse
import json
from pathlib import Path
import platform
import statistics
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[3]
GUARD = """    if key == CodeLanguageKey::PlainText {
        return Some(CodeHighlightResult { language: key, spans: Vec::new() });
    }
"""
RUNNER = """
#![allow(dead_code, unused_imports)]
mod code_highlight;
mod components {
    LIMIT
}
use std::{hint::black_box, time::Instant};

fn main() {
    let language = std::env::args().nth(1).expect("语言参数");
    let source = if language == "txt" {
        "一段普通 mixed Unicode 文本。\\n".repeat(100)
    } else {
        r#"fn main() { let count = 42; println!("{count}"); }"#.to_string()
    };
    for _ in 0..2 {
        let start = Instant::now();
        let result = black_box(code_highlight::highlight_code_block(
            Some(black_box(language.as_str())), black_box(&source),
        )).expect("注册语言应返回高亮结果");
        let elapsed = start.elapsed().as_nanos();
        if language == "txt" {
            assert_eq!(result.language, code_highlight::CodeLanguageKey::PlainText);
            assert!(result.spans.is_empty());
        } else {
            assert_eq!(result.language, code_highlight::CodeLanguageKey::Rust);
            assert!(!result.spans.is_empty());
        }
        println!("{elapsed}\\t{:?}\\t{:?}", result.language, result.spans);
    }
}
"""


def flags(release):
    fingerprints = release / ".fingerprint"
    manifest = max(fingerprints.glob("velora-*/bin-velora.json"), key=lambda entry: entry.stat().st_mtime_ns)
    data = json.loads(manifest.read_text())
    arguments = ["-L", f"dependency={release / 'deps'}"]
    for feature in json.loads(data["features"]):
        if feature.startswith("code-highlight-"):
            arguments.extend(("--cfg", f'feature="{feature}"'))
    for _, name, _, signature in data["deps"]:
        if name == "tree_sitter" or name.startswith("tree_sitter_"):
            marker = next(entry for entry in fingerprints.glob(f"*/lib-{name}")
                          if entry.read_text().strip() == signature.to_bytes(8, "little").hex())
            suffix = marker.parent.name.rsplit("-", 1)[-1]
            library = release / "deps" / f"lib{name}-{suffix}.rlib"
            arguments.extend(("--extern", f"{name}={library}"))
    return arguments


def compile_two(release, directory):
    source = (ROOT / "src/components/markdown/code_highlight.rs").read_text()
    source = source.replace("use gpui::Hsla;\n", "").replace("use crate::theme::ThemeColors;\n", "")
    # 颜色映射在高亮之后，移除它以免链接窗口栈。高亮的实现、查询和依赖保持原样。
    source = source[:source.index("pub(crate) fn code_highlight_color")]
    line = next(line for line in (ROOT / "src/components/mod.rs").read_text().splitlines()
                if line.startswith("pub(crate) const LONG_BLOCK_SOURCE_LIMIT:"))
    arguments = flags(release)
    binaries = {}
    for name in ("current", "skip-plain-registry"):
        destination = directory / name
        destination.mkdir()
        module = source
        if name == "skip-plain-registry":
            anchor = "    let key = resolve_code_language_key(language)?;\n"
            if module.count(anchor) != 1:
                raise RuntimeError("代码结构改变，需要更新探针锚点")
            module = module.replace(anchor, anchor + GUARD)
        (destination / "code_highlight.rs").write_text(module)
        runner = destination / "main.rs"
        runner.write_text(RUNNER.replace("LIMIT", line))
        binary = destination / "probe"
        subprocess.run([
            "rustc", "--edition=2024", "-C", "opt-level=3", "-C", "panic=abort", *arguments,
            str(runner), "-o", str(binary),
        ], check=True, timeout=60)
        binaries[name] = binary
    return binaries


def run(binary, language):
    output = subprocess.check_output([binary, language], text=True, timeout=10)
    first, repeat = (line.split("\t", 1) for line in output.splitlines())
    if first[1] != repeat[1]:
        raise RuntimeError("冷、热高亮结果不一致")
    return int(first[0]), int(repeat[0]), first[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release", type=Path, default=ROOT / "target/release")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--repeat", type=int, choices=range(1, 22), metavar="1–21", default=11)
    args = parser.parse_args()
    records = {"platform": platform.platform(), "rustc": subprocess.check_output(["rustc", "--version"], text=True).strip(),
               "timing": "highlight_code_block cold call and second same-process call; nanoseconds",
               "worktree": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(), "cases": {}}
    with tempfile.TemporaryDirectory(prefix="velora-audit-highlight-") as temp:
        binaries = compile_two(args.release.resolve(strict=True), Path(temp))
        for language in ("txt", "rust"):
            samples = {variant: [] for variant in binaries}
            for index in range(args.repeat):
                order = list(binaries) if index % 2 == 0 else list(reversed(binaries))
                for variant in order:
                    samples[variant].append(run(binaries[variant], language))
            signatures = {value[2] for rows in samples.values() for value in rows}
            if len(signatures) != 1:
                raise RuntimeError(f"{language} 高亮结果在对比构建中不一致")
            records["cases"][language] = {variant: {
                "cold_samples_ns": [row[0] for row in rows],
                "warm_samples_ns": [row[1] for row in rows],
                "cold_p50_ns": statistics.median(row[0] for row in rows),
                "warm_p50_ns": statistics.median(row[1] for row in rows),
            } for variant, rows in samples.items()}
    with args.output.open("x", encoding="utf-8") as output:
        json.dump(records, output, indent=2, ensure_ascii=False)
        output.write("\n")
    print(json.dumps(records["cases"], indent=2))


if __name__ == "__main__":
    main()
