#!/usr/bin/env python3
"""用临时会话、恢复草稿和磁盘版本核验启动后自动保存。"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
import uuid

from macos_gui import build_bundle, make_profile

DISK = "外部修改后磁盘正文\n"
DRAFT = "程序退出前的恢复草稿\n"


def run_case(binary, root, mode):
    root.mkdir()
    env, _ = make_profile(root, "velora-light", 100, None)
    config = Path(env["HOME"]) / "Library/Application Support/app.velora.velora"
    with (config / "config.toml").open("a") as output:
        # make_profile 已写 [editor] 和禁用更新。
        output.write("autosave_debounce_ms = 100\n")
    if mode != "autosave-off":
        prefs = config / "config.toml"
        prefs.write_text(prefs.read_text().replace("autosave = false", "autosave = true"))
    workspace = root / "workspace"
    workspace.mkdir()
    note = (workspace / "笔记.md").resolve()
    note.write_text(DISK)
    if mode != "unbound-draft":
        (config / "session.json").write_text(json.dumps({
            "root": str(workspace.resolve()), "tabs": [str(note)], "active": str(note),
        }))
    recovery = config / "recovery"
    recovery.mkdir()
    recovery_id = str(uuid.uuid4())
    snapshot = recovery / f"{recovery_id}.json"
    snapshot.write_text(json.dumps({"id": recovery_id, "source_path": str(note), "markdown": DRAFT}))
    log = root / "startup.log"
    with log.open("w") as stderr:
        process = subprocess.Popen([str(binary)], cwd=root, env=env,
                                   stdout=subprocess.DEVNULL, stderr=stderr)
        try:
            deadline = time.monotonic() + 7
            while time.monotonic() < deadline and process.poll() is None:
                if note.read_text() == DRAFT and not snapshot.exists():
                    break
                time.sleep(0.05)
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
    text = log.read_text().replace(str(root), "<temporary>")
    if "[startup] first window opened:" not in text:
        raise RuntimeError("应用未完成开窗，结果不可用\n" + text)
    return {
        "mode": mode, "disk_before": DISK, "recovery_before": DRAFT,
        "disk_after": note.read_text(), "snapshot_exists_after": snapshot.exists(),
        "startup_log": text,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if os.uname().sysname != "Darwin":
        parser.error("此启动探针使用 macOS 隔离 bundle")
    with tempfile.TemporaryDirectory(prefix="velora-recovery-audit-") as directory:
        root = Path(directory).resolve()
        binary = build_bundle(args.executable.resolve(strict=True), root)
        results = [run_case(binary, root / mode, mode)
                   for mode in ("bound-autosave", "autosave-off", "unbound-draft")]
    args.output.write_text(json.dumps(results, ensure_ascii=False, indent=2) + "\n")
    return int(any(result["disk_after"] != result["disk_before"] for result in results))


if __name__ == "__main__":
    raise SystemExit(main())
