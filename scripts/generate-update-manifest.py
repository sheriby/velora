#!/usr/bin/env python3
"""用待上传的安装包生成静态更新清单。"""

import argparse
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import re


DOWNLOAD_ROOT = "https://github.com/sheriby/velora/releases/download"
INSTALLERS = {
    "macos-arm64": "macos-arm64.pkg",
    "macos-x64": "macos-x64.pkg",
    "windows-x64": "windows-x64-setup.exe",
}
LINUX_PLATFORM = "linux-x64-experimental"
MAX_PACKAGE_BYTES = 512 * 1024 * 1024


def version_from_tag(tag):
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?", tag):
        raise SystemExit(f"版本标签无效：{tag}")
    return tag[1:]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    parser.add_argument("dist", type=Path)
    parser.add_argument("--notes-file", type=Path)
    args = parser.parse_args()
    version = version_from_tag(args.tag)
    platforms = {}
    installers = {**INSTALLERS, LINUX_PLATFORM: f"{LINUX_PLATFORM}.tar.gz"}
    for platform, suffix in installers.items():
        name = f"velora-{version}-{suffix}"
        path = args.dist / name
        if platform == LINUX_PLATFORM and not path.is_file():
            continue
        size = path.stat().st_size
        if platform == LINUX_PLATFORM and not size:
            continue
        if platform != LINUX_PLATFORM and not 0 < size <= MAX_PACKAGE_BYTES:
            raise SystemExit(f"安装包大小无效：{path}")
        with path.open("rb") as package:
            sha256 = hashlib.file_digest(package, "sha256").hexdigest()
        platforms[platform] = {
            "url": f"{DOWNLOAD_ROOT}/{args.tag}/{name}",
            "size": size,
            "sha256": sha256,
        }
    notes = args.notes_file.read_text(encoding="utf-8") if args.notes_file else ""
    manifest = {
        "version": version,
        "pub_date": datetime.now(timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z"),
        "notes": notes,
        "platforms": platforms,
    }
    (args.dist / "latest.json").write_text(
        json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )


if __name__ == "__main__":
    main()
