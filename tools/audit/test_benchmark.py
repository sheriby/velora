"""在仓库根目录运行 python3 -B tools/audit/test_benchmark.py。

限 POSIX 环境。文档用例会让 Cargo 按锁文件构建或复用 velora 的测试程序，
再运行两次 10 KiB 样本。其余用例只检查报告协议。
"""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import benchmark


@unittest.skipUnless(os.name == "posix", "资源采样需要 POSIX wait4")
class BenchmarkTests(unittest.TestCase):
    def test_document_includes_all_samples_and_test_build_profile(self):
        # 读最近一次 cargo check 的指纹会找不到 rlib，按文本拼装的模块也会漏掉新依赖。
        with tempfile.TemporaryDirectory() as directory:
            report = Path(directory) / "report.json"
            result = subprocess.run([
                sys.executable, "-B", str(Path(benchmark.__file__)), "--mode", "document",
                "--sizes", "10KiB", "--shapes", "mixed", "--repeats", "2", "--output", str(report),
            ], capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            data = json.loads(report.read_text())
            self.assertTrue(data["cargo_profile"]["test"])
            self.assertIn("opt_level", data["cargo_profile"])
            [case] = data["results"]
            self.assertEqual(len(case["samples"]["read_decode"]), 2)
            self.assertGreater(min(case["samples"]["hits"]), 0)

    def test_editor_rejects_incomplete_metrics(self):
        # 日志中的字节数不能代替构造、绘制、编辑和序列化的计时。
        output = "running 1 test\nbytes=10240\ntest result: ok. 1 passed;"
        with tempfile.TemporaryDirectory() as directory:
            report = Path(directory) / "report.json"
            argv = ["benchmark.py", "--mode", "editor", "--editor-test-binary", "velora",
                    "--sizes", "10KiB", "--repeats", "1", "--output", str(report)]
            with patch.object(sys, "argv", argv), patch.object(
                benchmark, "run_limited", return_value={"status": "ok", "output": output},
            ):
                self.assertNotEqual(benchmark.main(), 0)
            self.assertEqual(json.loads(report.read_text())["results"][0]["status"], "missing_samples")

    def test_empty_selection_is_never_a_success(self):
        # 即使日志恰好包含完整字段，也必须实际运行一个测试。
        for mode in ("editor", "document", "fuzzy", "mermaid"):
            with self.subTest(mode=mode):
                separator = "=" if mode == "editor" else "\t"
                samples = "".join(
                    f"{key}{separator}1\n" * count
                    for key, count in benchmark.expected_samples(mode, "sample", 1).items()
                )
                result = {"status": "ok", "case": "sample",
                          "output": samples + "test result: ok. 0 passed;"}
                self.assertEqual(benchmark.record(result, mode, 1)["status"], "missing_samples")


if __name__ == "__main__":
    unittest.main()
