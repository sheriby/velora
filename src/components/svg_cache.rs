//! 生成的 SVG 共用内存淘汰规则和磁盘空间维护。窗口和导出读取已经取得的正文。

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy)]
pub(super) struct Budget {
    pub files: usize,
    pub bytes: u64,
}

pub(super) const LATEX: Budget = Budget {
    files: 512,
    bytes: 64 << 20,
};
pub(super) const MERMAID_LAYER: Budget = Budget {
    files: 256,
    bytes: 32 << 20,
};
const TEMP_GRACE: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Maintenance {
    running: bool,
    directories: HashMap<PathBuf, Budget>,
}

static MAINTENANCE: LazyLock<Mutex<Maintenance>> = LazyLock::new(Mutex::default);

pub(super) fn remember_render<Key: Clone + Eq + std::hash::Hash, Render>(
    renders: &mut HashMap<Key, Render>,
    order: &mut VecDeque<Key>,
    key: Key,
    render: Render,
    limit: usize,
) {
    // 磁盘文件可能先于内存项被清理。重建同键时，旧位置不能挤掉新结果。
    if renders.insert(key.clone(), render).is_some() {
        order.retain(|previous| previous != &key);
    }
    order.push_back(key);
    if renders.len() > limit
        && let Some(oldest) = order.pop_front()
    {
        renders.remove(&oldest);
    }
}

pub(super) fn root() -> PathBuf {
    #[cfg(test)]
    {
        static TEST_CACHE: LazyLock<PathBuf> = LazyLock::new(|| {
            std::env::temp_dir().join(format!("velora-test-svg-{}", uuid::Uuid::new_v4()))
        });
        TEST_CACHE.clone()
    }
    #[cfg(not(test))]
    {
        directories::ProjectDirs::from("app", "velora", "velora")
            .map(|dirs| dirs.cache_dir().to_owned())
            .unwrap_or_else(|| std::env::temp_dir().join("velora"))
    }
}

pub(super) fn write(path: &Path, svg: &str, budget: Budget) -> anyhow::Result<()> {
    use anyhow::Context as _;
    let directory = path.parent().context("SVG 缓存缺少父目录")?;
    // 系统清理器可以在应用运行时移除整个缓存目录。
    fs::create_dir_all(directory)
        .with_context(|| format!("无法创建 SVG 缓存目录 '{}'", directory.display()))?;
    let name = path
        .file_name()
        .context("SVG 缓存缺少文件名")?
        .to_string_lossy();
    let temporary = directory.join(format!(
        "{name}.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    if let Err(error) = fs::write(&temporary, svg).and_then(|()| fs::rename(&temporary, path)) {
        if let Err(cleanup) = fs::remove_file(&temporary)
            && cleanup.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("无法清理 SVG 暂存文件 '{}': {cleanup}", temporary.display());
        }
        return Err(error).with_context(|| format!("写入 SVG 缓存 '{}' 失败", path.display()));
    }
    schedule(directory, budget);
    Ok(())
}

pub(super) fn schedule(directory: &Path, budget: Budget) {
    let mut state = MAINTENANCE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    state.directories.insert(directory.to_owned(), budget);
    if state.running {
        return;
    }
    state.running = true;
    if let Err(error) = std::thread::Builder::new()
        .name("velora-svg-cache".into())
        .spawn(maintain)
    {
        state.running = false;
        eprintln!("无法启动 SVG 缓存清理：{error}");
    }
}

fn maintain() {
    loop {
        // 一次排版可能连续产生几百份公式，合并同目录的写入再读取元数据。
        std::thread::sleep(Duration::from_millis(40));
        let pending = {
            let mut state = MAINTENANCE
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            std::mem::take(&mut state.directories)
        };
        for (directory, budget) in pending {
            prune(&directory, budget);
        }
        let mut state = MAINTENANCE
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if state.directories.is_empty() {
            state.running = false;
            return;
        }
    }
}

pub(super) fn prune(directory: &Path, budget: Budget) -> usize {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                eprintln!("无法读取 SVG 缓存 '{}': {error}", directory.display());
            }
            return 0;
        }
    };
    let mut files = Vec::new();
    let mut bytes = 0u64;
    let mut removed = 0;
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        match path.extension().and_then(|extension| extension.to_str()) {
            Some("svg") => {
                bytes = bytes.saturating_add(metadata.len());
                files.push((modified, path, metadata.len()));
            }
            Some("tmp")
                if now
                    .duration_since(modified)
                    .is_ok_and(|age| age > TEMP_GRACE) =>
            {
                removed += usize::from(remove_file(&path));
            }
            _ => {}
        }
    }
    let mut count = files.len();
    if count > budget.files || bytes > budget.bytes {
        files.sort_unstable();
        for (_, path, length) in files {
            if count <= budget.files && bytes <= budget.bytes {
                break;
            }
            if remove_file(&path) {
                count -= 1;
                bytes = bytes.saturating_sub(length);
                removed += 1;
            }
        }
    }
    removed
}

fn remove_file(path: &Path) -> bool {
    match fs::remove_file(path) {
        Ok(()) => true,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                eprintln!("无法清理 SVG 缓存 '{}': {error}", path.display());
            }
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_a_full_cache_entry_preserves_other_renders() {
        let mut renders = HashMap::new();
        let mut order = VecDeque::new();
        for (key, value) in [("甲", 1), ("乙", 2), ("丙", 3), ("乙", 4)] {
            remember_render(&mut renders, &mut order, key, value, 3);
        }
        assert_eq!(renders.len(), 3, "替换已有的渲染结果不能挤掉其他图");
        for key in ["丁", "戊"] {
            remember_render(&mut renders, &mut order, key, 5, 3);
        }
        assert_eq!(renders.get("乙"), Some(&4), "更新后的图应当晚于甲和丙淘汰");
        assert_eq!(order.len(), 3);
    }

    #[test]
    fn byte_budget_evicts_the_oldest_svg_and_preserves_fresh_temporary_files() {
        let root = std::env::temp_dir().join(format!("velora-svg-bytes-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let old = root.join("old.svg");
        let new = root.join("new.svg");
        let temporary = root.join("new.svg.1.tmp");
        let unrelated = root.join("note.txt");
        for path in [&old, &new, &temporary, &unrelated] {
            fs::write(path, b"12345678").unwrap();
        }
        fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1000))
            .unwrap();
        assert_eq!(
            prune(
                &root,
                Budget {
                    files: 10,
                    bytes: 8
                }
            ),
            1
        );
        assert!(!old.exists());
        for path in [new, temporary, unrelated] {
            assert_eq!(fs::read(path).unwrap(), b"12345678");
        }
        fs::remove_dir_all(root).unwrap();
    }
}
