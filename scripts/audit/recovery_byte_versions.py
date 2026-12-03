#!/usr/bin/env python3
"""在独立 macOS 配置中验证重启时的磁盘字节与恢复草稿。"""

import argparse
import hashlib
import json
import plistlib
import shutil
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import uuid

def isolated_application(executable, root):
    contents = root / "Velora Recovery Test.app" / "Contents"
    binary = contents / "MacOS" / "velora"
    binary.parent.mkdir(parents=True)
    shutil.copy2(executable, binary)
    with (contents / "Info.plist").open("wb") as output:
        plistlib.dump({"CFBundleExecutable": binary.name, "CFBundlePackageType": "APPL",
                       "CFBundleName": "Velora Recovery Test",
                       "CFBundleIdentifier": f"app.velora.audit.{uuid.uuid4().hex}",
                       "NSQuitAlwaysKeepsWindows": False}, output)
    return binary


def run_case(binary, root, name, original, external, legacy=False):
    home = root / "home"
    config = home / "Library/Application Support/app.velora.velora"
    config.mkdir(parents=True)
    temporary = root / "tmp"
    temporary.mkdir()
    env = {"HOME": str(home), "CFFIXED_USER_HOME": str(home), "TMPDIR": str(temporary),
           "PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "LANG": "en_US.UTF-8",
           "VELORA_STARTUP_TIMING": "1"}
    (config / "config.toml").write_text(
        '[updates]\ncheck_on_startup = false\n[startup]\nopen = "new-file"\n'
        '[editor]\nautosave = true\nautosave_debounce_ms = 100\n')
    workspace = root / "workspace"
    workspace.mkdir()
    note = (workspace / "note.md").resolve()
    note.write_bytes(external)
    (config / "session.json").write_text(json.dumps({
        "root": str(workspace), "tabs": [str(note)], "active": str(note),
    }))
    recovery = config / "recovery"
    recovery.mkdir()
    identifier = str(uuid.uuid4())
    draft = "重启前的草稿\n"
    snapshot = recovery / f"{identifier}.json"
    prefix = {"base_version": 1} if legacy else {"base_bytes_sha256": list(hashlib.sha256(original).digest())}
    snapshot.write_text(json.dumps(dict(prefix, id=identifier, source_path=str(note), markdown=draft)))
    startup = root / "startup.log"
    with startup.open("w") as log:
        process = subprocess.Popen([binary], cwd=root, env=env, stdout=subprocess.DEVNULL, stderr=log)
        try:
            start = time.monotonic()
            while time.monotonic() - start < 6:
                if process.poll() is not None:
                    raise RuntimeError(f"{name} 原生进程过早退出")
                time.sleep(0.1)
        finally:
            process.terminate()
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
    assert "[startup] first window opened:" in startup.read_text(), name
    remaining = [json.loads(path.read_text()) for path in recovery.glob("*.json")]
    conflict = legacy or original != external
    actual = note.read_bytes()
    retained = any(entry["markdown"] == draft for entry in remaining)
    assert actual == (external if conflict else draft.encode()), name
    assert retained == conflict, name
    return dict(case=name, opened_hex=original.hex(), external_hex=external.hex(),
                final_hex=actual.hex(), draft_retained=retained)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("需要 macOS")
    source = "磁盘正文\n".encode()
    cases = [("相同基线", source, False), ("只改BOM", bytes.fromhex("efbbbf") + source, False),
             ("只改换行", source.replace(b"\n", b"\r\n"), False), ("旧数字基线", source, True)]
    executable = args.executable.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="velora-fs11-") as tmp:
        root = Path(tmp).resolve()
        binary = isolated_application(executable, root)
        records = [run_case(binary, root / name, name, source, disk, old) for name, disk, old in cases]
    output = dict(binary_sha256=hashlib.sha256(executable.read_bytes()).hexdigest(), cases=records)
    args.output.write_text(json.dumps(output, ensure_ascii=False, indent=2) + "\n")


if __name__ == "__main__":
    main()
