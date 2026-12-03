"""验证只有生产依赖已缓存时仍能生成归属清单。"""

import importlib.util
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location("provenance", Path(__file__).with_name("package-provenance.py"))
provenance = importlib.util.module_from_spec(spec)
spec.loader.exec_module(provenance)


class PackagingTest(unittest.TestCase):
    def test_uncached_development_dependency(self):
        target = next(line.removeprefix("host: ") for line in
                      subprocess.check_output(["rustc", "-vV"], text=True).splitlines() if line.startswith("host: "))
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            for name in ("app", "helper"):
                directory = root / name
                (directory / "src").mkdir(parents=True)
                (directory / "src/lib.rs").touch()
                (directory / "Cargo.toml").write_text(
                    f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n', encoding="utf-8")
            helper = root / "helper"
            for args in (["init", "-q"], ["add", "."],
                         ["-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                          "-c", "commit.gpgsign=false", "commit", "-qm", "fixture"]):
                subprocess.run(["git", *args], cwd=helper, check=True)
            app = root / "app"
            with (app / "Cargo.toml").open("a", encoding="utf-8") as manifest:
                manifest.write(f'[dev-dependencies]\nhelper = {{ git = "{helper.as_uri()}" }}\n')
            subprocess.run(["cargo", "generate-lockfile"], cwd=app, check=True,
                           env={**os.environ, "CARGO_HOME": str(root / "author-cache")})
            with patch.object(provenance, "ROOT", app), patch.dict(os.environ, CARGO_HOME=str(root / "release-cache")):
                self.assertEqual([package["name"] for package in provenance.dependencies(target)], ["app"])


if __name__ == "__main__":
    unittest.main()
