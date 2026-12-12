#!/usr/bin/env python3
"""用隔离测试进程测量 Velora 核心路径和已有 GPUI 无窗口探针。

核心探针使用 Cargo 的测试构建，实际优化级别见报告 cargo_profile。
即使指定 release，也含测试计数器，不能与旧独立探针或发行包直接比较。
editor 使用指定的外部测试程序，无法核实构建配置，报告中对应字段为空。
"""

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

CORE_PROBE = "editor::tests::perf_bench::core_probe::run"
EDITOR_PROBE = "editor::tests::loading_chunks::manual_markdown_load_probe"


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


def compile_probe(target, profile):
    # cargo check 与链接构建可以共享目标目录，只认本次构建报告的测试可执行文件。
    args = ["cargo", "test", "--locked", "--no-run", "--bin", "velora",
            "--message-format=json-render-diagnostics", "--target-dir", str(target)]
    if profile == "release":
        args.append("--release")
    for line in command(*args).splitlines():
        message = json.loads(line)
        if (message["reason"] == "compiler-artifact"
                and message["target"]["name"] == "velora"
                and message["profile"]["test"] and message["executable"]):
            return Path(message["executable"]), message["profile"]
    raise ValueError("Cargo 未返回 velora 的测试可执行文件")


def run_limited(binary, probe, variables, directory, timeout, max_rss):
    with tempfile.TemporaryDirectory(dir=directory) as tmp, tempfile.TemporaryFile() as stdout:
        env = {**os.environ, "HOME": tmp, "CFFIXED_USER_HOME": tmp, "XDG_CACHE_HOME": tmp,
               "TMPDIR": tmp, "CARGO_TERM_COLOR": "never"}
        env.update(variables)
        args = [binary, probe, "--exact", "--ignored", "--nocapture", "--test-threads=1"]
        process = subprocess.Popen(args, env=env, stdout=stdout, stderr=stdout)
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


def expected_samples(mode, case, repeats):
    if mode == "editor":
        return dict.fromkeys(("bytes", "rows", "editor_constructor_ms", "construct_ms", "first_draw_ms",
                              "steady_p95_ms", "edit_update_ms", "edit_draw_ms", "serialized_bytes",
                              "serialize_ms"), 1)
    if mode == "document":
        return dict.fromkeys(("read_decode", "normalize", "buffer_build", "buffer_edit_head",
                              "buffer_edit_tail", "export_parser_events", "search_find_all",
                              "replace_literal_core", "buffer_snapshot", "events", "hits"), repeats)
    if mode == "fuzzy":
        return {"fuzzy_no_match": repeats}
    counts = {"light_svg_cold": 1, "dark_svg_cold": 1}
    if case != "invalid":
        counts.update(light_svg_hot=repeats, dark_svg_hot=repeats, svg_bytes=2,
                      width_millipx=2, height_millipx=2)
    return counts


def record(result, mode, repeats):
    output = result.pop("output")
    values = collections.defaultdict(list)
    for line in output.splitlines():
        if mode != "editor":
            match = re.fullmatch(r"([a-z0-9_]+)\t(\d+)", line)
            if match:
                values[match[1]].append(int(match[2]))
        else:
            for key, value in re.findall(r"(\w+)=(\d+(?:\.\d+)?)(?=\s|$)", line):
                values[key].append(float(value))
    result["samples"] = dict(values)
    result["summary"] = {key: summarize(samples) for key, samples in values.items()}
    if mode == "editor":
        result["test_output"] = output
    expected = expected_samples(mode, result["case"], repeats)
    # libtest 过滤后即使没有选中任何测试也会成功退出。
    passed = re.search(r"^test result: ok\. 1 passed;", output, re.MULTILINE)
    complete = all(len(values.get(key, ())) == count for key, count in expected.items())
    if result["status"] == "ok" and not (passed and complete):
        result["status"] = "missing_samples"
    if result["status"] != "ok":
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
    with tempfile.TemporaryDirectory(prefix="velora-audit-") as directory:
        directory = Path(directory)
        if shutil.disk_usage(directory).free < 512 * MIB:
            parser.error("临时目录少于 512 MiB 可用空间")
        if args.mode == "editor":
            binary = args.editor_test_binary.resolve()
            cargo_profile = None  # 外部传入的二进制没有本次 Cargo 构建元数据。
            probe = EDITOR_PROBE
        else:
            binary, cargo_profile = compile_probe(args.target_dir.resolve(), args.profile)
            probe = CORE_PROBE
        report = {
            "commit": command("git", "rev-parse", "HEAD"),
            "rustc": command("rustc", "-V"),
            "platform": platform.platform(),
            "profile": args.profile if cargo_profile else None,
            "cargo_profile": cargo_profile,
            "test_binary": binary.name,
            "mode": args.mode,
            "limits": {"timeout_s": args.timeout, "max_rss_mib": args.max_rss_mib},
            "results": [],
        }

        def append(label, fixture, repeats, **tags):
            if args.mode == "editor":
                variables = {"VELORA_PERF_FILE": str(fixture), "VELORA_STEADY_COUNT": "4"}
            else:
                params = [args.mode, str(fixture)]
                if args.mode == "mermaid":
                    params.append("err" if label == "invalid" else "ok")
                params.append(str(repeats))
                variables = {"VELORA_AUDIT_ARGS": json.dumps(params)}
            result = run_limited(binary, probe, variables, directory, args.timeout, args.max_rss_mib * MIB)
            result.update(case=label, **tags)
            report["results"].append(record(result, args.mode, repeats))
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
                            append(f"{shape}-{label}", fixture, 1, bytes=size, repetition=index + 1)
                    else:
                        append(f"{shape}-{label}", fixture, repeats, bytes=size)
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
                append(case.stem, case, args.repeats)
        else:
            for chars in (512, 1024, 2048, 4096):
                append(str(chars), chars, args.repeats, chars=chars)
        return int(any(result["status"] != "ok" for result in report["results"]))


if __name__ == "__main__":
    raise SystemExit(main())
