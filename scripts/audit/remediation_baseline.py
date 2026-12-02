#!/usr/bin/env python3
"""在临时的审计基线源码中重跑 TXT 开页和首中末段的编辑矩阵。"""

import argparse
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[2]
BASELINE = "c4d541a6ab890036f8b9ede221b20c9876965cad"
BENCH = Path("src/editor/tests/perf_bench")


def baseline_source(directory):
    gpui_tree = subprocess.check_output(
        ["git", "rev-parse", f"{BASELINE}:vendor/gpui"], cwd=ROOT, text=True
    ).strip()
    gpui = ROOT / "vendor/gpui"
    current = subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=gpui, text=True
    ).strip()
    if current != gpui_tree:
        raise ValueError(f"基线需要 GPUI {gpui_tree}，当前为 {current}")

    with subprocess.Popen(
        ["git", "archive", BASELINE], stdout=subprocess.PIPE, cwd=ROOT
    ) as process:
        with tarfile.open(fileobj=process.stdout, mode="r|") as archive:
            archive.extractall(directory, filter="data")
        if process.wait():
            raise RuntimeError("导出基线源码失败")
    link = directory / "vendor/gpui"
    if link.is_dir():
        link.rmdir()
    link.symlink_to(gpui, target_is_directory=True)

    source = (ROOT / BENCH / "daily.rs").read_text()
    cases = ["use super::*;"]
    for name in ("audit_daily_txt_typing_session", "daily_edit_positions"):
        signature = source.index(f"fn {name}(")
        start = source.rindex("#[gpui::test]", 0, signature)
        end = source.index("\n}", signature) + 2
        cases.append(source[start:end])
    (directory / BENCH).mkdir(exist_ok=True)
    (directory / BENCH / "daily.rs").write_text("\n\n".join(cases) + "\n")
    with (directory / BENCH.with_suffix(".rs")).open("a") as module:
        module.write('\n#[cfg(target_os = "macos")]\nmod daily;\n')


def run_matrix(directory, target, output):
    executable = None
    command = [
        "cargo", "test", "--release", "--locked", "--bin", "velora",
        "--target-dir", str(target), "--no-run", "--message-format=json-render-diagnostics",
    ]
    with subprocess.Popen(command, cwd=directory, stdout=subprocess.PIPE, text=True) as process:
        for line in process.stdout:
            artifact = json.loads(line)
            if artifact.get("executable") and artifact.get("profile", {}).get("test"):
                executable = artifact["executable"]
        if process.wait() or executable is None:
            raise RuntimeError("基线测试构建未生成可执行文件")
    with output.open("w") as raw:
        subprocess.run(
            [executable, "perf_bench::daily::", "--ignored", "--nocapture", "--test-threads=1"],
            cwd=directory, stdout=raw, stderr=subprocess.STDOUT, check=True,
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--target-dir", type=Path, default=ROOT / "target")
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("测量使用 Apple CoreText，需要 macOS")
    with tempfile.TemporaryDirectory(prefix="velora-baseline-") as temp:
        directory = Path(temp)
        baseline_source(directory)
        run_matrix(directory, args.target_dir.resolve(), args.output.resolve())


if __name__ == "__main__":
    main()
