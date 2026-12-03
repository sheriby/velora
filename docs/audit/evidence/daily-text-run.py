#!/usr/bin/env python3
"""串行运行日常文字探针并保留原始输出。运行方法见 16-validation-report.md。"""

import argparse
import hashlib
import json
from pathlib import Path
import platform
import re
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'tools/audit'))
from benchmark import MIB, run_limited, write_fixture


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    parser.add_argument('output', type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--txt-typing-only', action='store_true', help='运行真实字体的纯文本连续输入')
    mode.add_argument('--footnote-only', action='store_true', help='运行段首脚注重用的输入测量与正控')
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    if platform.system() != 'Darwin':
        parser.error('此组字体测量需要 macOS')
    tests = [
        ('focus-check', 'daily_render_focus_follows_window_and_current_document_membership'),
        ('typing', 'audit_daily_workspace_typing_session'),
        ('render', 'daily_render_focus_lookup_benchmark'),
        ('edit', 'audit_daily_edit_closed_search_root_lookup'),
    ]
    if args.txt_typing_only:
        tests = [('txt-typing', 'audit_daily_txt_typing_session')]
    if args.footnote_only:
        tests = [
            ('footnote-controls', 'audit_daily_footnote_registry_controls'),
            ('footnote-input', 'audit_daily_footnote_registry_ab'),
        ]
    names = subprocess.check_output([binary, '--list'], text=True)
    limited_mode = args.txt_typing_only or args.footnote_only
    required = [name for _, name in tests] + ([] if limited_mode else ['manual_code_load_probe'])
    if any(f'::{name}: test' not in names for name in required):
        parser.error('测试二进制缺少探针，请按报告接入并编译')
    args.output.mkdir(parents=True, exist_ok=True)
    if any(args.output.iterdir()):
        parser.error('需要空的结果目录，避免覆盖已有测量')
    report = {
        'git_revision': subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip(),
        'binary_sha256': hashlib.sha256(binary.read_bytes()).hexdigest(),
        'platform': platform.platform(),
        'process_timeout_seconds': 240,
        'rss_limit_mib': 2048,
        'runs': {},
    }
    def capture(label, test, extra, overrides):
        command = [binary, test, *extra, '--test-threads=1', '--nocapture']
        result = run_limited((command, overrides), tmp, 240, 2048 * MIB)
        output = result.pop('output')
        (args.output / f'{label}.log').write_text(output)
        report['runs'][label] = result
        (args.output / 'run.json').write_text(json.dumps(report, ensure_ascii=False, indent=2) + '\n')
        if result['status'] != 'ok' or not re.search(r'test result: ok\. 1 passed;', output):
            raise SystemExit(f'{label} 未完整执行，结果见 {args.output}')
        print(f"{label} 通过，{result['wall_s']:.2f} 秒", flush=True)
        return output

    with tempfile.TemporaryDirectory(prefix='velora-daily-') as temporary:
        tmp = Path(temporary)
        for label, test in tests:
            capture(label, test, [] if label in {'focus-check', 'footnote-controls'} else ['--ignored'], {})
        if limited_mode:
            return
        for size_kib in (10, 100, 1024):
            fixture = tmp / f'{size_kib}.txt'
            write_fixture(fixture, 'plain', size_kib*1024)
            for trial in range(1, 6):
                output = capture(f'txt-{size_kib}-{trial}', 'manual_code_load_probe', ['--ignored'],
                                 {'VELORA_PERF_FILE': str(fixture), 'VELORA_STEADY_COUNT': '6'})
                added = re.search(r'serialized_bytes=(\d+)', output)
                if not added or int(added[1]) != fixture.stat().st_size + 1:
                    raise SystemExit('TXT 点编辑后的字节数不符')


if __name__ == '__main__':
    main()
