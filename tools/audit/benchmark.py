#!/usr/bin/env python3
"""用隔离进程测量 Velora 核心路径和已有 GPUI 无窗口探针。"""

import argparse
import collections
import json
import math
import os
from pathlib import Path
import platform
import re
import signal
import shutil
import statistics
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
MIB = 1024 * 1024
SIZES = {label: int(label[:-3]) * unit for label, unit in [
    ("10KiB", 1024), ("100KiB", 1024), ("1MiB", MIB), ("10MiB", MIB),
    ("50MiB", MIB), ("100MiB", MIB),
]}
UNITS = {
    "plain": "普通段落 velora。另一个用于编辑对照的句子。\n\n",
    "headings": "# velora 标题\n\n正文 English、中文。\n\n## 子标题\n\n末段。\n\n",
    "lists": "- velora\n  - 二层\n    1. 三层\n       - [ ] 四层\n  - 同级\n\n",
    "line": "velora 中文 👩🏽‍💻 é ",
    "tables": (
        "| 名称 | 值 |\n| --- | --- |\n" + "| velora | `a\\|b` **值** |\n" * 120 + "\n"
    ),
    "code": "```rust\nfn velora() { println!(\"代码块\"); }\n```\n\n",
    "images": "![图 velora](missing-audit-image.png)\n\n",
    "mermaid": "```mermaid\nflowchart LR\n  A[velora] --> B[同步]\n```\n\n",
    "unicode": "velora é É 👩🏽‍💻 🇨🇳 العربية かな 汉字 \u200fאבג\n\n",
    "incomplete": "> velora [未闭合链接\n> `行内 **粗体\n\n~~~rust\n未闭合围栏\n",
}
UNITS["mixed"] = "".join(UNITS[name] for name in (
    "headings", "plain", "lists", "code", "unicode",
)) + ("正文为可预测的固定样本，用来单独测量文档规模变化。English paragraph.\n" * 20) + "\n"

EXTERNS = {
    "anyhow", "directories", "encoding_rs", "grep_matcher", "grep_regex", "grep_searcher",
    "merman", "pulldown_cmark", "serde_json", "uuid",
}


def command(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True).strip()


def write_fixture(path, shape, size):
    unit = UNITS[shape].encode()
    count, padding = divmod(size - 1, len(unit))
    with path.open("wb") as output:
        units_per_write = max(1, MIB // len(unit))
        while count:
            used = min(count, units_per_write)
            output.write(unit * used)
            count -= used
        output.write(b" " * padding + b"\n")
    assert path.stat().st_size == size


def extract(path, signature):
    source = (ROOT / path).read_text()
    start = source.index(signature)
    end = source.index("\n}", start) + 2
    return source[start:end]


def rust_path(relative):
    return json.dumps(str(ROOT / relative), ensure_ascii=False)


def compile_probe(target, profile, directory):
    fingerprints = list((target / ".fingerprint").glob("velora-*/bin-velora.json"))
    if not fingerprints:
        raise ValueError(f"缺少 {target} 的应用产物。先按对应 profile 执行 cargo build --locked。")
    manifest = max(fingerprints, key=lambda path: path.stat().st_mtime_ns)
    fingerprints = target / ".fingerprint"
    externs = []
    seen = set()
    for _, name, _, hashed in json.loads(manifest.read_text())["deps"]:
        if name not in EXTERNS:
            continue
        sig = hashed.to_bytes(8, "little").hex()
        for marker in fingerprints.glob(f"*/lib-{name}"):
            if marker.read_text().strip() != sig:
                continue
            suffix = marker.parent.name.rsplit("-", 1)[-1]
            lib = target / "deps" / f"lib{name}-{suffix}.rlib"
            if lib.is_file():
                externs.extend(("--extern", f"{name}={lib}"))
                seen.add(name)
                break
    if seen != EXTERNS:
        raise ValueError(f"{manifest} 的库产物缺失：{', '.join(sorted(EXTERNS - seen))}")

    backend = "src/editor/workspace/search_backend.rs"
    options = extract(backend, "pub(crate) struct SearchOptions")
    fuzzy = extract(backend, "pub(crate) fn fuzzy_subsequence_ranges")
    markdown_options = extract("src/export/html.rs", "fn markdown_options()")
    buffer_copy = directory / "buffer.rs"
    buffer_copy.write_text((ROOT / "src/editor/buffer.rs").read_text().replace(
        "mod file_shape;", f"#[path = {rust_path('src/editor/buffer/file_shape.rs')}] mod file_shape;", 1,
    ))
    modules = directory / "modules.rs"
    modules.write_text(f"""
        #[path = {json.dumps(str(buffer_copy), ensure_ascii=False)}] mod buffer;
        #[path = {rust_path('src/editor/encoding.rs')}] mod encoding;
        #[path = {rust_path('src/components/mermaid/mod.rs')}] mod mermaid;
        mod config {{
            pub(crate) mod file_history {{
                pub(crate) fn read_snapshot_bytes(_: &std::path::Path) -> std::io::Result<Vec<u8>> {{
                    unreachable!("独立基准不访问历史快照")
                }}
            }}
        }}
        mod components {{
            pub(crate) mod block {{
                pub(crate) struct BlockKind;
                impl BlockKind {{
                    pub(crate) fn strip_code_fence_indent(_: &str) -> Option<&str> {{
                        unreachable!("独立 SVG 基准从图表 body 开始")
                    }}
                    pub(crate) fn closes_code_fence(_: &str, _: char, _: usize) -> bool {{
                        unreachable!("独立 SVG 基准从图表 body 开始")
                    }}
                }}
            }}
        }}
        mod search {{
            use std::ops::Range;
            #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
            {options}
            {fuzzy}
            #[path = {rust_path('src/editor/workspace/search_engine.rs')}] pub(crate) mod search_engine;
        }}
        {markdown_options}
        """)
    binary = directory / profile
    subprocess.run([
        "rustc", "--edition=2024", "--crate-name=velora_audit_core",
        "-C", f"opt-level={'0' if profile == 'debug' else '3'}",
        "-C", f"panic={'unwind' if profile == 'debug' else 'abort'}",
        *(["-C", "lto=fat", "-C", "codegen-units=1"] if profile == "release" else []),
        "-L", f"dependency={target / 'deps'}", *externs,
        str(ROOT / "tools/audit/core_probe.rs"), "-o", str(binary),
    ], cwd=ROOT, env={**os.environ, "VELORA_AUDIT_MODULES": str(modules)}, check=True)
    return binary


def run_limited(args, directory, timeout, max_rss):
    with tempfile.TemporaryDirectory(dir=directory) as tmp, tempfile.TemporaryFile() as stdout:
        env = {**os.environ, "HOME": tmp, "CFFIXED_USER_HOME": tmp, "XDG_CACHE_HOME": tmp,
               "TMPDIR": tmp, "CARGO_TERM_COLOR": "never"}
        if isinstance(args, tuple):
            args, overrides = args
            env.update(overrides)
        process = subprocess.Popen([str(arg) for arg in args], env=env, stdout=stdout, stderr=stdout)
        start = time.monotonic()
        reason = None
        next_memory_check = 0

        def terminate():
            try:
                os.kill(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass

        try:
            while True:
                wait_pid, status, usage = os.wait4(process.pid, os.WNOHANG)
                if wait_pid:
                    process.returncode = os.waitstatus_to_exitcode(status)
                    break
                elapsed = time.monotonic() - start
                if elapsed >= timeout and reason is None:
                    reason = "timeout"
                    terminate()
                if elapsed >= next_memory_check and reason is None:
                    next_memory_check = elapsed + 0.1
                    rss_text = subprocess.run(["ps", "-o", "rss=", "-p", str(process.pid)],
                                              text=True, capture_output=True).stdout.strip()
                    if rss_text and int(rss_text) * 1024 > max_rss:
                        reason = "rss_limit"
                        terminate()
                time.sleep(0.02)
        finally:
            if process.returncode is None:
                terminate()
                process.wait()
        stdout.seek(0)
        output = stdout.read().decode("utf-8", "replace")
    peak_rss = usage.ru_maxrss if platform.system() == "Darwin" else usage.ru_maxrss * 1024
    return {
        "status": reason or ("ok" if process.returncode == 0 else "failed"),
        "exit_code": process.returncode,
        "peak_rss_bytes": peak_rss,
        "cpu_user_s": usage.ru_utime,
        "cpu_system_s": usage.ru_stime,
        "wall_s": time.monotonic() - start,
        "output": output,
    }


def summarize(values):
    ordered = sorted(values)
    return {
        "mean": statistics.fmean(values),
        **{f"p{p}": ordered[math.ceil(len(ordered) * p / 100) - 1] for p in (50, 95, 99)},
        "n": len(values),
    }


def record(result, core=True):
    output = result.pop("output")
    values = collections.defaultdict(list)
    for line in output.splitlines():
        if core:
            match = re.fullmatch(r"([a-z0-9_]+)\t(\d+)", line)
            if match:
                values[match[1]].append(int(match[2]))
        else:
            for key, value in re.findall(r"(\w+)=([\d.]+)", line):
                values[key].append(float(value))
    result["samples"] = dict(values)
    result["summary"] = {key: summarize(samples) for key, samples in values.items()}
    if not core:
        result["test_output"] = output
    if result["status"] != "ok" or not values:
        result["status"] = "missing_samples" if result["status"] == "ok" else result["status"]
        result["diagnostic"] = output[-2400:]
    return result


def save_report(output, report):
    output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=["debug", "release"], default="debug")
    parser.add_argument("--target-dir", type=Path, default=ROOT / "target")
    parser.add_argument("--sizes", nargs="+", choices=SIZES, default=list(SIZES))
    parser.add_argument("--shapes", nargs="+", choices=UNITS, default=["mixed"])
    parser.add_argument("--repeats", type=int, default=11)
    parser.add_argument("--large-repeats", type=int, default=5, help="超过 10 MiB 的重复次数")
    parser.add_argument("--timeout", type=int, default=30, help="每个子进程秒数上限")
    parser.add_argument("--max-rss-mib", type=int, default=1536)
    parser.add_argument("--mode", choices=["document", "mermaid", "editor", "fuzzy"], default="document")
    parser.add_argument("--editor-test-binary", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if os.name != "posix":
        parser.error("资源采样需要 POSIX wait4。本探针在 macOS 验证。")
    if not (1 <= args.repeats <= 200 and 1 <= args.large_repeats <= 30):
        parser.error("重复次数超出范围")
    if not (1 <= args.timeout <= 300 and 128 <= args.max_rss_mib <= 3072):
        parser.error("资源限制超出范围")
    if args.mode == "editor" and not args.editor_test_binary:
        parser.error("请传入包含 manual_markdown_load_probe 的测试二进制")
    target = args.target_dir.resolve() / args.profile
    with tempfile.TemporaryDirectory(prefix="velora-audit-") as directory:
        directory = Path(directory)
        if shutil.disk_usage(directory).free < 512 * MIB:
            parser.error("临时目录少于 512 MiB 可用空间")
        binary = (args.editor_test_binary.resolve() if args.mode == "editor"
                  else compile_probe(target, args.profile, directory))
        report = {
            "commit": command("git", "rev-parse", "HEAD"),
            "rustc": command("rustc", "-V"),
            "platform": platform.platform(),
            "profile": args.profile,
            "mode": args.mode,
            "limits": {"timeout_s": args.timeout, "max_rss_mib": args.max_rss_mib},
            "results": [],
        }

        def append(label, child_args, **tags):
            result = run_limited(child_args, directory, args.timeout, args.max_rss_mib * MIB)
            result.update(case=label, **tags)
            report["results"].append(record(result, core=args.mode != "editor"))
            save_report(args.output, report)
            print(f"{label} {result['status']}", flush=True)

        if args.mode in ("document", "editor"):
            fixture = directory / "sample.md"
            for shape in args.shapes:
                for label in args.sizes:
                    size = SIZES[label]
                    write_fixture(fixture, shape, size)
                    repeats = args.repeats if size <= 10 * MIB else args.large_repeats
                    if args.mode == "editor":
                        for index in range(repeats):
                            append(f"{shape}-{label}", ([binary, "manual_markdown_load_probe",
                                    "--ignored", "--nocapture", "--test-threads=1"],
                                    {"VELORA_PERF_FILE": str(fixture), "VELORA_STEADY_COUNT": "4"}),
                                   bytes=size, repetition=index + 1)
                    else:
                        append(f"{shape}-{label}", [binary, "document", fixture, repeats], bytes=size)
                    fixture.unlink()
        elif args.mode == "mermaid":
            cases = sorted((ROOT / "fixtures/audit/mermaid").glob("*.mmd"))
            for nodes in (32, 128, 512):
                graph = directory / f"graph-{nodes}.mmd"
                edges = [f"  N{i}[\"节点 {i}\"] --> N{(i+1) % nodes}" for i in range(nodes)]
                edges += [f"  N{i} --> N{(i+4) % nodes}" for i in range(0, nodes, 5)]
                graph.write_text("flowchart LR\n" + "\n".join(edges) + "\n")
                cases.append(graph)
            for case in cases:
                append(case.stem, [binary, "mermaid", case,
                       "err" if case.stem == "invalid" else "ok", args.repeats])
        else:
            for chars in (512, 1024, 2048, 4096):
                append(str(chars), [binary, "fuzzy", chars, args.repeats], chars=chars)
        return int(any(result["status"] != "ok" for result in report["results"]))


if __name__ == "__main__":
    raise SystemExit(main())
