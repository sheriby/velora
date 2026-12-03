#!/usr/bin/env python3
"""隔离验证生产搜索缓存的驱逐队列是否与有效条目一起保持有界。"""

from pathlib import Path
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]
SOURCE_PATH = ROOT / "src/editor/workspace/search_backend.rs"
CACHE_START = "pub(crate) struct SearchContentCacheEntry {"
CACHE_END = "pub(crate) fn search_content_cache("
PROBE = """
fn main() {
    const VERSIONS: u64 = 10_000;
    let mut cache = SearchContentCache::new(128 * 1024 * 1024);
    let path = Path::new("temporary.md");
    let data = std::sync::Arc::<str>::from("0123456789abcdef0123456789abcdef");
    for version in 0..VERSIONS {
        let mtime = std::time::UNIX_EPOCH + std::time::Duration::from_secs(version);
        cache.insert(path, mtime, data.len() as u64, data.clone());
    }
    let queue = cache.order.len();
    println!(
        "versions={VERSIONS} entries={} body_bytes={} eviction_queue={queue}",
        cache.entries.len(), cache.total_bytes
    );
    assert_eq!(cache.entries.len(), 1);
    assert_eq!(cache.total_bytes, data.len());
    assert!(queue < 256, "单个有效条目的驱逐队列积压了 {queue} 个位置");
}
"""


def main() -> int:
    source = SOURCE_PATH.read_text(encoding="utf-8")
    start = source.index(CACHE_START)
    end = source.index(CACHE_END, start)
    imports = "use std::collections::HashMap;\nuse std::path::{Path, PathBuf};\n"
    with tempfile.TemporaryDirectory(prefix="velora-search-cache-audit-") as temporary:
        source_path = Path(temporary) / "cache_probe.rs"
        binary_path = Path(temporary) / "cache_probe"
        source_path.write_text(imports + source[start:end] + PROBE, encoding="utf-8")
        subprocess.run(
            ["rustc", "--edition=2024", "-Awarnings", str(source_path), "-o", str(binary_path)],
            timeout=30,
            check=True,
        )
        return subprocess.run([str(binary_path)], timeout=10, check=False).returncode


if __name__ == "__main__":
    raise SystemExit(main())
