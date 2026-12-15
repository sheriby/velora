"""检查免安装包、拖拽安装镜像和公开发布的附件。"""

import hashlib
import json
import os
from pathlib import Path
import plistlib
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import textwrap
import unittest
from zipfile import ZipFile


ROOT = Path(__file__).resolve().parent.parent
ASSET_SUFFIXES = (
    "macos-arm64.pkg", "macos-arm64.dmg", "macos-x64.pkg", "macos-x64.dmg",
    "windows-x64-setup.exe", "windows-x64-portable.zip",
)


def run_release_step(root, tag):
    workflow = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
    step = workflow.split("      - name: Create GitHub Release\n", 1)[1].split("\n  update_notes:", 1)[0]
    publish = textwrap.dedent(step.split("        run: |\n", 1)[1])
    script = root / "publish.sh"
    script.write_text(
        "gh() { printf '%s\\n' \"$@\"; }\n"
        'python3() { "$VELORA_TEST_PYTHON" "$@"; }\n' + publish,
        encoding="utf-8", newline="\n",
    )
    return subprocess.run(
        [os.environ.get("VELORA_TEST_BASH", "bash"), "-e", "-o", "pipefail", script.name],
        cwd=root, capture_output=True, encoding="utf-8", errors="replace",
        env={
            **os.environ,
            "RELEASE_TAG": tag,
            "RUNNER_TEMP": ".",
            "VELORA_TEST_PYTHON": Path(sys.executable).as_posix(),
        },
    )


class PackageReleaseTest(unittest.TestCase):
    def test_macos_icon_source_covers_largest_retina_size(self):
        source = (ROOT / "assets/icon/velora.png").read_bytes()
        self.assertEqual(struct.unpack_from(">II", source, 16), (1024, 1024))

    def test_windows_icon_contains_launcher_sizes(self):
        # 只有 256 像素时，启动器需要自行缩小，细线容易出现锯齿。
        icon = (ROOT / "assets/icon/velora.ico").read_bytes()
        reserved, kind, count = struct.unpack_from("<HHH", icon)
        self.assertEqual((reserved, kind), (0, 1))
        sizes = set()
        for index in range(count):
            width, height, length, offset = struct.unpack_from("<BB6xII", icon, 6 + index * 16)
            self.assertEqual(width, height)
            self.assertGreater(length, 0)
            self.assertLessEqual(offset + length, len(icon))
            if width in (16, 32):
                # 两个平台的小图共用逐像素对齐的横线。
                source = ROOT / f"assets/icon/velora-{width}.png"
                self.assertTrue(source.is_file(), source)
                self.assertEqual(icon[offset:offset + length], source.read_bytes())
            sizes.add(width or 256)
        self.assertTrue({16, 24, 32, 40, 48, 64, 128, 256} <= sizes, sizes)

    def test_windows_packaging_uses_static_crt_and_checks_runtime_imports(self):
        script = (ROOT / "scripts/package-windows.ps1").read_text(encoding="utf-8")
        self.assertIn("target-feature=+crt-static", script)
        self.assertIn("/DEPENDENTS $binaryPath", script)
        self.assertIn("vcruntime|msvcp|concrt", script)

    def test_windows_zip_contains_the_executable_and_notices_at_its_root(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            executable = root / "velora.exe"
            executable.write_bytes(b"fixture executable")
            (root / "BUILD-INPUTS.json").write_bytes(b"{}\n")
            (root / "THIRD-PARTY.txt").write_bytes(b"notices\n")
            output = root / "velora-1.2.3-windows-x64-portable.zip"
            result = subprocess.run(
                [sys.executable, ROOT / "scripts/package-provenance.py", "windows-zip", output, executable, root],
                capture_output=True, text=True,
            )
            self.assertTrue(output.is_file(), result.stderr)
            self.assertEqual(result.returncode, 0, result.stderr)
            with ZipFile(output) as archive:
                expected = {
                    "velora.exe": executable, "BUILD-INPUTS.json": root / "BUILD-INPUTS.json",
                    "THIRD-PARTY.txt": root / "THIRD-PARTY.txt", "LICENSE-APACHE": ROOT / "LICENSE-APACHE",
                }
                self.assertCountEqual(archive.namelist(), expected.keys())
                for name, path in expected.items():
                    self.assertEqual(archive.read(name), path.read_bytes())

    @unittest.skipUnless(sys.platform == "darwin", "磁盘镜像需要 macOS 的 hdiutil")
    def test_macos_dmg_contains_the_bundled_app_and_applications_link(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ("scripts", "assets/icon", "resources/macos/pkg", "target/release", "tools"):
                (root / name).mkdir(parents=True)
            for name in ("scripts/package-macos.sh", "assets/icon/velora.png", "assets/icon/velora-16.png",
                         "assets/icon/velora-32.png", "resources/macos/Info.plist",
                         "resources/macos/pkg/Distribution.xml"):
                shutil.copy(ROOT / name, root / name)
            (root / "Cargo.toml").write_text('version = "1.2.3"\n', encoding="utf-8")
            shutil.copy(sys.executable, root / "target/release/velora")
            # 用已有可执行文件填充打包夹具，真正执行 pkgbuild、productbuild 和 hdiutil。
            fake_cargo = root / "tools/cargo"
            fake_cargo.write_text('#!/bin/sh\ntest "$1" = build\n', encoding="utf-8")
            fake_cargo.chmod(0o755)
            (root / "scripts/package-provenance.py").write_text(
                'from pathlib import Path\nimport sys\n'
                'if sys.argv[1] != "prepare":\n    sys.exit(0)\n'
                'root = Path(sys.argv[2])\n'
                '(root / "BUILD-INPUTS.json").write_text("{}")\n'
                '(root / "THIRD-PARTY.txt").write_text("notices")\n', encoding="utf-8",
            )
            output = root / "dist"
            result = subprocess.run(
                ["bash", root / "scripts/package-macos.sh"], cwd=root, capture_output=True, text=True,
                env={**os.environ, "PATH": f'{root / "tools"}{os.pathsep}{os.environ["PATH"]}',
                     "VELORA_PACKAGE_OUTPUT_DIR": str(output), "CARGO_TARGET_DIR": str(root / "target")},
            )
            image = output / "velora-1.2.3.dmg"
            self.assertTrue(image.is_file(), result.stdout + result.stderr)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue((output / "velora-1.2.3.pkg").is_file())
            mount = root / "mounted"
            subprocess.run(["hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", mount, image],
                           check=True, capture_output=True)
            try:
                self.assertEqual((mount / "Applications").readlink(), Path("/Applications"))
                contents = mount / "velora.app/Contents"
                self.assertTrue(os.access(contents / "MacOS/velora", os.X_OK))
                self.assertTrue((contents / "Resources/THIRD-PARTY.txt").is_file())
                metadata = plistlib.loads((contents / "Info.plist").read_bytes())
                self.assertEqual(metadata["CFBundleShortVersionString"], "1.2.3")
            finally:
                subprocess.run(["hdiutil", "detach", mount], check=True, capture_output=True)

    @unittest.skipUnless(sys.platform == "linux" and os.uname().machine == "x86_64", "Linux x64 打包夹具")
    def test_linux_archive_preserves_executable_and_notices(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ("scripts", "target/release", "tools"):
                (root / name).mkdir(parents=True)
            packaging_script = ROOT / "scripts/package-linux.sh"
            self.assertTrue(packaging_script.is_file(), "Linux 出包入口缺失")
            shutil.copy(packaging_script, root / "scripts")
            shutil.copy(ROOT / "LICENSE-APACHE", root)
            (root / "Cargo.toml").write_text('version = "1.2.3"\n', encoding="utf-8")
            binary = root / "target/release/velora"
            shutil.copy(sys.executable, binary)
            fake_cargo = root / "tools/cargo"
            fake_cargo.write_text('#!/bin/sh\ntest "$1" = build\n', encoding="utf-8")
            fake_cargo.chmod(0o755)
            (root / "scripts/package-provenance.py").write_text(
                'from pathlib import Path\nimport sys\n'
                'root = Path(sys.argv[2])\n'
                '(root / "BUILD-INPUTS.json").write_text("{}")\n'
                '(root / "THIRD-PARTY.txt").write_text("notices")\n', encoding="utf-8",
            )
            result = subprocess.run(
                ["bash", "scripts/package-linux.sh"], cwd=root, capture_output=True, text=True,
                env={**os.environ, "PATH": f'{root / "tools"}{os.pathsep}{os.environ["PATH"]}',
                     "VELORA_PACKAGE_OUTPUT_DIR": str(root / "dist"),
                     "CARGO_TARGET_DIR": str(root / "target")},
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            package_name = "velora-1.2.3-linux-x64-experimental"
            with tarfile.open(root / "dist" / f"{package_name}.tar.gz") as archive:
                files = {member.name: member for member in archive.getmembers() if member.isfile()}
                self.assertCountEqual(files, [
                    f"{package_name}/{name}" for name in
                    ("velora", "BUILD-INPUTS.json", "THIRD-PARTY.txt", "LICENSE-APACHE")
                ])
                self.assertTrue(files[f"{package_name}/velora"].mode & 0o111)

    def test_release_uploads_packages_and_verified_manifest(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            dist = root / "dist"
            dist.mkdir()
            (root / "scripts").mkdir()
            shutil.copy(ROOT / "scripts/generate-update-manifest.py", root / "scripts")
            packages = [f"velora-1.2.3-{suffix}" for suffix in ASSET_SUFFIXES]
            for name in packages:
                (dist / name).write_bytes(name.encode())
            (dist / "old.exe.provenance.json").write_bytes(b"{}\n")
            stale_checksum = dist / "old.exe.sha256"
            stale_checksum.write_text("old checksum\n", encoding="utf-8")
            result = run_release_step(root, "v1.2.3")
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            uploaded = [line for line in result.stdout.splitlines() if line.startswith("dist/")]
            self.assertCountEqual(uploaded, [f"dist/{name}" for name in packages] + ["dist/latest.json"])
            manifest = json.loads((dist / "latest.json").read_text(encoding="utf-8"))
            self.assertEqual(manifest["version"], "1.2.3")
            self.assertRegex(manifest["pub_date"], r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")
            self.assertEqual(manifest["notes"], "")
            self.assertEqual(set(manifest["platforms"]), {"macos-arm64", "macos-x64", "windows-x64"})
            for platform, entry in manifest["platforms"].items():
                suffix = f"{platform}-setup.exe" if platform == "windows-x64" else f"{platform}.pkg"
                name = f"velora-1.2.3-{suffix}"
                data = (dist / name).read_bytes()
                self.assertEqual(entry, {
                    "url": f"https://github.com/sheriby/velora/releases/download/v1.2.3/{name}",
                    "size": len(data), "sha256": hashlib.sha256(data).hexdigest(),
                })
            self.assertCountEqual(dist.glob("*.sha256"), [stale_checksum])

    def test_prerelease_manifest_has_release_notes_and_optional_linux_package(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            tag = "v1.2.4-rc.1"
            dist = root / "dist"
            dist.mkdir()
            (root / "scripts").mkdir()
            for script in ("generate-update-manifest.py", "release-notes-body.py"):
                shutil.copy(ROOT / "scripts" / script, root / "scripts")
            notes = root / "docs" / "releases" / f"{tag}.md"
            notes.parent.mkdir(parents=True)
            notes.write_text("# 标题\n\n修复更新。\n", encoding="utf-8")
            linux_suffix = "linux-x64-experimental.tar.gz"
            for suffix in (*ASSET_SUFFIXES, linux_suffix):
                (dist / f"velora-{tag[1:]}-{suffix}").write_bytes(suffix.encode())
            result = run_release_step(root, tag)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("--prerelease", result.stdout.splitlines())
            self.assertIn("--latest=false", result.stdout.splitlines())
            self.assertIn(f"dist/velora-{tag[1:]}-{linux_suffix}", result.stdout.splitlines())
            manifest = json.loads((dist / "latest.json").read_text(encoding="utf-8"))
            self.assertEqual(manifest["version"], tag[1:])
            self.assertEqual(manifest["notes"], "修复更新。\n")
            linux = manifest["platforms"]["linux-x64-experimental"]
            self.assertEqual(linux["sha256"], hashlib.sha256(linux_suffix.encode()).hexdigest())
            self.assertIn(f"/download/{tag}/", linux["url"])


if __name__ == "__main__":
    unittest.main()
