#!/usr/bin/env python3
"""在独立配置和 bundle 中打开固定测试文档并采集窗口。"""

import argparse
import json
from pathlib import Path
import plistlib
import re
import subprocess
import sys
import tempfile
import time
import uuid


BODY_MARKER = "Velora audit body 76DC"
STARTUP_PHASE = re.compile(r"^\[startup\] (.+): (\d+\.\d+)ms$", re.MULTILINE)
MAX_SAMPLE_BYTES = 8 * 1024 * 1024


def build_bundle(executable, root):
    bundle = root / "Velora Audit.app" / "Contents"
    binary = bundle / "MacOS" / "velora-audit"
    binary.parent.mkdir(parents=True)
    subprocess.run(["/bin/cp", "-c", str(executable), str(binary)], check=True)
    with (bundle / "Info.plist").open("wb") as plist:
        plistlib.dump(
            {
                "CFBundleExecutable": binary.name,
                "CFBundleIdentifier": f"app.velora.audit.{uuid.uuid4().hex}",
                "CFBundleName": "Velora Audit",
                "CFBundlePackageType": "APPL",
                "NSQuitAlwaysKeepsWindows": False,
                "NSAutoFillHeuristicControllerEnabled": False,
            },
            plist,
        )
    return binary


def make_profile(root, theme, zoom, sample):
    home = root / "home"
    prefs = home / "Library" / "Application Support" / "app.velora.velora"
    prefs.mkdir(parents=True)
    temp = root / "tmp"
    temp.mkdir()
    (prefs / "config.toml").write_text(
        '[language]\ndefault_language_id = "en-US"\n'
        f'[theme]\ndefault_theme_id = "{theme}"\n'
        "[updates]\ncheck_on_startup = false\n"
        '[startup]\nopen = "new-file"\n'
        f"[window]\nzoom_percent = {zoom}\n"
        "default_window_width = 900\ndefault_window_height = 660\n"
        "remember_bounds = false\n"
        "[editor]\nautosave = false\n",
        encoding="utf-8",
    )
    document = root / "Audit sample.md"
    document.write_text(
        "# Working notes\n\n"
        f"{BODY_MARKER} — 中文、かな、e\u0301 与 👩🏽‍💻\n\n"
        "## Editing checklist\n\n"
        "- [x] Review **bold**, *emphasis* and `inline code`.\n"
        "- [ ] Scroll, switch between tabs and check keyboard focus.\n\n"
        "| Stage | Owner |\n| --- | --- |\n| Draft | Editor |\n"
        "| Review | Reader |\n\n"
        "> A quote adds one more level to the document.\n\n"
        "```rust\nfn main() {\n    println!(\"Markdown\");\n}\n```\n",
        encoding="utf-8",
    )
    if sample is not None:
        document.write_bytes(sample.read_bytes())
    env = {
        "HOME": str(home),
        "CFFIXED_USER_HOME": str(home),
        "TMPDIR": str(temp),
        "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
        "LANG": "en_US.UTF-8",
        "VELORA_STARTUP_TIMING": "1",
    }
    return env, document


def measure(binary, inspector, root, args, index):
    run = root / str(index)
    run.mkdir()
    env, document = make_profile(run, args.theme, args.zoom, args.sample)
    arguments = [str(binary)]
    if not args.welcome:
        arguments.append(str(document))
    started = time.perf_counter()
    with (run / "stdout").open("wb") as stdout, (run / "stderr").open("wb") as stderr:
        process = subprocess.Popen(arguments, cwd=run, env=env, stdout=stdout, stderr=stderr)
        observed = {}
        try:
            deadline = started + args.wait
            while time.perf_counter() < deadline and process.poll() is None:
                if "first window opened" in (run / "stderr").read_text(errors="replace"):
                    break
                time.sleep(0.02)
            if inspector is not None and process.poll() is None:
                try:
                    observed = json.loads(subprocess.check_output(
                        [str(inspector), str(process.pid)], timeout=6
                    ))
                except subprocess.TimeoutExpired:
                    observed["window_query_timeout"] = True
                if observed.get("window_id") is not None:
                    observed["window_list_observed_ms"] = round(
                        (time.perf_counter() - started) * 1000, 1
                    )
                    if observed["screen_recording_allowed"]:
                        time.sleep(0.4)
                        screenshot = args.output / f"macos-{args.theme}-{args.zoom}-{index}.png"
                        if screenshot.exists():
                            raise FileExistsError(screenshot)
                        capture = subprocess.run(
                            ["/usr/sbin/screencapture", "-x", "-o",
                             "-l", str(observed["window_id"]), str(screenshot)],
                            capture_output=True,
                            text=True,
                            timeout=5,
                        )
                        if capture.returncode:
                            observed["capture_error"] = capture.stderr
                    if observed["accessibility_allowed"]:
                        try:
                            snapshot = json.loads(subprocess.check_output(
                                [str(inspector), str(process.pid), BODY_MARKER], timeout=5
                            ))
                            observed.update({
                                key: value for key, value in snapshot.items() if key.startswith("ax_")
                            })
                        except subprocess.TimeoutExpired:
                            observed["ax_timeout"] = True
            observed["exit_before_stop"] = process.poll()
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=2)
    raw = (run / "stderr").read_text(errors="replace")
    observed["startup_ms"] = {name: float(ms) for name, ms in STARTUP_PHASE.findall(raw)}
    observed["index"] = index
    observed["stderr"] = raw
    return observed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--theme", choices=["velora-light", "velora-dark"], default="velora-light")
    parser.add_argument("--zoom", type=int, metavar="60–200", default=100)
    parser.add_argument("--repeat", type=int, metavar="1–20", default=1)
    parser.add_argument("--wait", type=int, metavar="2–15", default=8)
    parser.add_argument("--sample", type=Path)
    parser.add_argument("--welcome", action="store_true")
    parser.add_argument("--timing-only", action="store_true")
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("需要 macOS")
    if not 60 <= args.zoom <= 200 or not 1 <= args.repeat <= 20 or not 2 <= args.wait <= 15:
        parser.error("超出缩放、重复次数或等待时间的范围")
    if args.sample is not None and args.sample.stat().st_size > MAX_SAMPLE_BYTES:
        parser.error("真实窗口探针的单文档上限为 8 MiB")
    args.output = args.output.resolve()
    args.output.mkdir(parents=True, exist_ok=True)
    name = "timing" if args.timing_only else "window"
    summary = args.output / f"macos-{name}-{args.theme}-{args.zoom}.json"
    with summary.open("x", encoding="utf-8") as output:
        with tempfile.TemporaryDirectory(prefix="velora-audit-gui-") as temp:
            root = Path(temp)
            binary = build_bundle(args.executable.resolve(strict=True), root)
            inspector = None
            if not args.timing_only:
                inspector = root / "macos-window"
                subprocess.run(
                    ["/usr/bin/swiftc", str(Path(__file__).with_name("macos_window.swift")),
                     "-o", str(inspector)],
                    check=True,
                    timeout=120,
                )
            for index in range(1, args.repeat + 1):
                run = measure(binary, inspector, root, args, index)
                print(json.dumps(run, ensure_ascii=False), file=output, flush=True)
                print(json.dumps(run, ensure_ascii=False), flush=True)
                if "first window opened" not in run["startup_ms"]:
                    raise RuntimeError("未取得首窗阶段的计时")


if __name__ == "__main__":
    main()
