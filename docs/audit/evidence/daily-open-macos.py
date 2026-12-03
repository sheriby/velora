#!/usr/bin/env python3
"""使用生产 Release 二进制，测量从文件路径启动到首窗标记。"""

import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import selectors
import statistics
import subprocess
import sys
import tempfile
import time


sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "scripts" / "audit"))
from macos_gui import STARTUP_PHASE, build_bundle, make_profile


SIZES = (10 * 1024, 100 * 1024, 1024**2, 10 * 1024**2)
SECTION = (
    "## 项目记录 / Working notes\n\n"
    "今天核对了中文说明、按钮和文档状态。Regular notes with an English sentence and 中文混排。\n\n"
    "计划在下一次编辑时补充示例。Some longer lines have **emphasis** and `inline code`.\n\n"
    "- 检查打开、浏览与编辑\n"
    "- Keep a plain-text copy of the notes\n\n"
    "> 可以在原文件里继续记录。\n\n"
).encode()
FIRST_WINDOW = "first window opened"
TASK_INFO = ctypes.c_uint64 * 12


def fixture(size):
    prefix = b"# Daily open benchmark\n\n"
    remaining = size - len(prefix)
    full_sections, suffix_bytes = divmod(remaining, len(SECTION))
    suffix = SECTION[:suffix_bytes].decode("utf-8", errors="ignore").encode()
    return prefix + SECTION * full_sections + suffix.ljust(suffix_bytes)


def resident_bytes(pid):
    # proc_info.h 的 proc_taskinfo 有六个 uint64_t、十二个 int32_t。第二项是 RSS。
    task = TASK_INFO()
    count = PROC_PID_INFO(pid, 4, 0, ctypes.byref(task), ctypes.sizeof(task))
    return int(task[1]) if count == ctypes.sizeof(task) else None


def wait_for_first_window(process, started, timeout, rss_limit):
    deadline = started + timeout
    stderr = bytearray()
    peak_sampled_rss = 0
    with selectors.DefaultSelector() as selector:
        selector.register(process.stderr, selectors.EVENT_READ)
        while time.perf_counter() < deadline:
            if rss_limit:
                resident = resident_bytes(process.pid)
                if resident is not None:
                    peak_sampled_rss = max(peak_sampled_rss, resident)
                    if resident > rss_limit:
                        raise RuntimeError("进程 RSS 超过启动探针上限")
            wait = max(0, deadline - time.perf_counter())
            if not selector.select(min(wait, 0.05) if rss_limit else wait):
                continue
            chunk = os.read(process.stderr.fileno(), 8192)
            if not chunk:
                break
            stderr.extend(chunk)
            if len(stderr) > 65536:
                raise RuntimeError("首窗前日志超过 64 KiB")
            log = stderr.rpartition(b"\n")[0].decode(errors="replace")
            if "failed to read '" in log:
                raise RuntimeError("文件启动入口加载失败")
            matches = dict(STARTUP_PHASE.findall(log))
            if FIRST_WINDOW in matches:
                if rss_limit and not peak_sampled_rss:
                    raise RuntimeError("未取得子进程 RSS")
                return {
                    "phase_ms": {key: float(value) for key, value in matches.items()},
                    "observer_elapsed_ms": (time.perf_counter() - started) * 1000,
                    "peak_sampled_rss_bytes": peak_sampled_rss or None,
                }
    raise RuntimeError(f"首窗标记未在 {timeout:g} 秒内出现，进程状态 {process.poll()}")


def measure(binary, directory, source, timeout, route, rss_limit, variant):
    directory.mkdir()
    env, _ = make_profile(directory, "velora-light", 100, None)
    if variant == "candidate":
        if source is None or source.suffix == ".txt":
            env["VELORA_AUDIT_TXT_SKIP_REGISTRY"] = "1"
        if source is None or source.suffix == ".md":
            env["VELORA_AUDIT_MD_FIRST_ROOTS"] = "128"
    arguments = [binary]
    if source is not None and route == "workspace-session":
        config = Path(env["HOME"]) / "Library/Application Support/app.velora.velora"
        (config / "session.json").write_text(json.dumps({
            "root": str(source.parent),
            "tabs": [str(source)],
            "active": str(source),
        }), encoding="utf-8")
    elif source is not None:
        arguments.append(source)
    started = time.perf_counter()
    with subprocess.Popen(
        arguments,
        cwd=directory,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    ) as process:
        try:
            return wait_for_first_window(process, started, timeout, rss_limit)
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=2)


def summarize(samples):
    groups = {}
    for sample in samples:
        key = (sample["format"], sample["bytes"], sample["variant"])
        phases = sample["phase_ms"]
        groups.setdefault(key, []).append((
            phases[FIRST_WINDOW],
            phases[FIRST_WINDOW] - phases["editor installed"],
            sample["observer_elapsed_ms"],
        ))
    return [{
        "format": extension,
        "bytes": size,
        "variant": variant,
        "n": len(rows),
        "startup_mean_ms": round(statistics.mean(row[0] for row in rows), 1),
        "startup_p50_ms": round(statistics.median(row[0] for row in rows), 1),
        "startup_min_ms": min(row[0] for row in rows),
        "startup_max_ms": max(row[0] for row in rows),
        "installed_to_window_p50_ms": round(statistics.median(row[1] for row in rows), 1),
        "observer_p50_ms": round(statistics.median(row[2] for row in rows), 1),
    } for (extension, size, variant), rows in sorted(groups.items())]


def paired_differences(samples):
    groups = {}
    for sample in samples:
        key = (sample["format"], sample["bytes"])
        groups.setdefault(key, {}).setdefault(sample["round"], {})[sample["variant"]] = sample["phase_ms"]
    comparisons = []
    for (extension, size), rounds in sorted(groups.items()):
        startup = []
        installed = []
        for variants in rounds.values():
            if len(variants) != 2:
                continue
            baseline = variants["baseline"]
            candidate = variants["candidate"]
            baseline_elapsed = baseline[FIRST_WINDOW]
            candidate_elapsed = candidate[FIRST_WINDOW]
            startup.append(baseline_elapsed - candidate_elapsed)
            installed.append((baseline_elapsed - baseline["editor installed"])
                             - (candidate_elapsed - candidate["editor installed"]))
        if startup:
            comparisons.append({
                "format": extension,
                "bytes": size,
                "n_pairs": len(startup),
                "startup_paired_reduction_p50_ms": round(statistics.median(startup), 1),
                "installed_to_window_paired_reduction_p50_ms": round(statistics.median(installed), 1),
            })
    return comparisons


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--repeat", type=int, default=5)
    parser.add_argument("--timeout", type=float, default=8)
    parser.add_argument("--route", choices=("file", "workspace-session"), default="file")
    parser.add_argument("--rss-limit-mib", type=int, choices=range(128, 1537), metavar="128–1536")
    parser.add_argument("--ab", action="store_true", help="轮换运行带 daily-open-native.patch 的同一实验二进制")
    args = parser.parse_args()
    if sys.platform != "darwin" or not 1 <= args.repeat <= 10 or not 2 <= args.timeout <= 15:
        parser.error("需 macOS，重复次数 1 至 10，每次超时 2 至 15 秒")
    if args.ab and args.route != "file":
        parser.error("原生实验补丁只改变直接路径打开的首批块数")
    executable = args.executable.resolve(strict=True)
    executable_bytes = executable.read_bytes()
    if args.ab and any(name not in executable_bytes for name in (
        b"VELORA_AUDIT_TXT_SKIP_REGISTRY", b"VELORA_AUDIT_MD_FIRST_ROOTS"
    )):
        parser.error("A/B 二进制没有两个实验开关，请在隔离副本应用补丁并重新编译")
    global PROC_PID_INFO
    rss_limit = (args.rss_limit_mib or 0) * 1024**2
    if rss_limit:
        PROC_PID_INFO = ctypes.CDLL("/usr/lib/libproc.dylib").proc_pidinfo
        PROC_PID_INFO.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_uint64, ctypes.c_void_p, ctypes.c_int]
        PROC_PID_INFO.restype = ctypes.c_int
        if resident_bytes(os.getpid()) is None:
            parser.error("无法取进程 RSS，不能执行内存上限")
    git_revision = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    records = {
        "git_revision": git_revision,
        "executable_sha256": hashlib.sha256(executable_bytes).hexdigest(),
        "platform": f"macOS {platform.mac_ver()[0]} {platform.machine()}",
        "route": args.route,
        "ab": args.ab,
        "random_seed": 31,
        "boundary": "Native process main() to first window opened startup log. No GPU presentation or all-document parse completion timestamp.",
        "repeat": args.repeat,
        "timeout_seconds": args.timeout,
        "rss_limit_mib": args.rss_limit_mib,
        "samples": [],
        "failures": [],
    }
    with args.output.open("x", encoding="utf-8") as output:
        with tempfile.TemporaryDirectory(prefix="velora-audit-daily-open-") as temp:
            root = Path(temp)
            binary = build_bundle(executable, root)
            sources = [None]
            fixtures = root / "fixtures"
            fixtures.mkdir()
            sizes = SIZES[:-1] if args.route == "workspace-session" else SIZES
            for size in sizes:
                data = fixture(size)
                for extension in ("md", "txt"):
                    source = fixtures / f"{size}.{extension}"
                    source.write_bytes(data)
                    sources.append(source)
            order = random.Random(31)
            for round_number in range(1, args.repeat + 1):
                order.shuffle(sources)
                for index, source in enumerate(sources):
                    variants = ["baseline", "candidate"] if args.ab else ["baseline"]
                    order.shuffle(variants)
                    for variant in variants:
                        base = {
                            "round": round_number,
                            "index": index,
                            "format": source.suffix[1:] if source else "empty",
                            "bytes": source.stat().st_size if source else 0,
                            "variant": variant,
                        }
                        try:
                            run = root / f"run-{round_number}-{index}-{variant}"
                            result = measure(binary, run, source, args.timeout, args.route, rss_limit, variant)
                            records["samples"].append(base | result)
                        except RuntimeError as error:
                            records["failures"].append(base | {"error": str(error)})
            records["summary"] = summarize(records["samples"])
            if args.ab:
                records["paired_differences"] = paired_differences(records["samples"])
        json.dump(records, output, indent=2, ensure_ascii=False)
        output.write("\n")
    for row in records["summary"]:
        print(row)
    return int(bool(records["failures"]))


if __name__ == "__main__":
    raise SystemExit(main())
