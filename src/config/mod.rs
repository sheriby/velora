//! Shared user-configuration helpers for app preferences and imported packs.
//! 配置写入 velora 独立目录。

use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
#[cfg(not(test))]
use directories::ProjectDirs;
use serde_json::{Map, Value};

pub(crate) mod preferences;
mod recovery;
mod session;
pub(crate) mod file_history;

pub(crate) use preferences::{
    DeletePolicy, EditorSettings, ExportThemePreference, ExternalChangePolicy, FolderIconStyle, ImagePasteBehavior,
    SidebarOpenPreference, SidebarPanelPreference, StartupOpenPreference, TreeSortPreference,
    WindowFrame, WindowOpenPosition,
    apply_configured_language, apply_configured_theme, export_theme_preference,
    first_existing_recent_markdown_file,
    import_language_config_and_select, import_theme_config_and_select,
    load_or_create_app_preferences, open_preferences_window, read_app_preferences,
    update_app_preferences,
    saved_window_frame, store_window_frame,
};
pub(crate) use recovery::{
    DiskVersion, RecoverySnapshot, read_recovery_snapshots, remove_recovery_snapshot, save_recovery_snapshot,
};
/// 测试专用（权限用例往临时目录写快照）：只有 unix 的权限用例用，非测试构建与
/// Windows 测试构建都没人用，门住别出警告。
#[cfg(all(test, unix))]
pub(crate) use recovery::save_recovery_snapshot_with_dir;
#[cfg(test)]
pub(crate) use session::save_session;
pub(crate) use session::{EditorGroupLayout, SessionState, SessionWriteOrder, read_session};

/// 保留旧版 JSON 字符串。只有无法用 Unicode 表示的路径才交给 serde 的
/// OsString 编码，带平台标记，避免把其他系统的原生字节误认成本机文件名。
mod path_serde {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::ffi::{OsStr, OsString};
    use std::path::{Path, PathBuf};

    #[derive(Serialize, Deserialize)]
    #[serde(untagged, expecting = "路径字符串或当前系统的原生路径")]
    enum StoredPath<Text = String, Native = OsString> {
        Text(Text),
        Native(Native),
    }

    fn encode(path: &Path) -> StoredPath<&str, &OsStr> {
        match path.to_str() {
            Some(text) => StoredPath::Text(text),
            None => StoredPath::Native(path.as_os_str()),
        }
    }

    fn decode(path: StoredPath) -> PathBuf {
        match path {
            StoredPath::Text(text) => text.into(),
            StoredPath::Native(name) => name.into(),
        }
    }

    pub(super) fn serialize<S: Serializer>(
        path: &Option<PathBuf>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        path.as_deref().map(encode).serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<PathBuf>, D::Error> {
        Ok(Option::<StoredPath>::deserialize(deserializer)?.map(decode))
    }

    pub(super) mod list {
        use super::*;

        pub(crate) fn serialize<S: Serializer>(
            paths: &[PathBuf],
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            serializer.collect_seq(paths.iter().map(|path| encode(path)))
        }

        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Vec<PathBuf>, D::Error> {
            let paths = Vec::<StoredPath>::deserialize(deserializer)?;
            Ok(paths.into_iter().map(decode).collect())
        }
    }
}

#[cfg(test)]
pub(crate) fn non_unicode_file_name() -> std::ffi::OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt as _;
        std::ffi::OsString::from_vec(b"notes-\xff.md".to_vec())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt as _;
        std::ffi::OsString::from_wide(&[0xd800, b'.' as u16, b'm' as u16, b'd' as u16])
    }
}

/// 配置目录里落盘的文件一律收成 0600（Unix）：同目录还有 recovery/*.json（未保存
/// 正文全文）、session.json（工作区绝对路径）与 .history/*.md（每个版本全文），
/// 默认 umask 的 0644 会让同机其他本地用户读到。Windows 的用户目录本身带按用户
/// 的 ACL，不动。
#[cfg(unix)]
fn restrict_config_file_to_owner(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

/// 配置文件原子写：同目录临时文件 + rename。
///
/// `session.json` / `config.toml` 被半写（进程中断、并发写）后会解析失败，
/// 而读取端把解析失败当成「没有配置」静默回退默认值——等于丢掉用户设置。
/// 临时文件与目标同目录，rename 在同一文件系统内是原子的。
pub(crate) fn write_config_file_atomic(path: &Path, contents: &str) -> std::io::Result<()> {
    write_config_bytes_atomic(path, contents.as_bytes())
}

/// 保存类临时文件的命名判据（单点）：`.原名.velora-<uuid>.tmp`。生成（写入方）
/// 与识别（启动清扫、监听过滤）都必须走同一组常量——口径抄出第二份必然漂移，
/// 报修会以「清扫误删 / 过滤漏放」的面貌出现。
const SAVE_TEMP_MARKER: &str = ".velora-";
const SAVE_TEMP_SUFFIX: &str = ".tmp";

pub(crate) fn save_temp_file_name(original_file_name: &str) -> String {
    format!(
        ".{original_file_name}{SAVE_TEMP_MARKER}{}{SAVE_TEMP_SUFFIX}",
        uuid::Uuid::new_v4()
    )
}

pub(crate) fn is_save_temp_file_name(file_name: &str) -> bool {
    let Some(stripped) = file_name
        .strip_prefix('.')
        .and_then(|rest| rest.strip_suffix(SAVE_TEMP_SUFFIX))
    else {
        return false;
    };
    match stripped.rsplit_once(SAVE_TEMP_MARKER) {
        Some((original, stamp)) => !original.is_empty() && !stamp.is_empty(),
        None => false,
    }
}

pub(crate) fn write_config_bytes_atomic(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = path.with_file_name(save_temp_file_name(&file_name));
    let mut file = std::fs::File::create(&temp)?;
    // 建出就收紧：临时文件里同样是配置全文，不留给 umask 一个可读窗口。
    #[cfg(unix)]
    restrict_config_file_to_owner(&temp)?;
    file.write_all(contents)?;
    // rename 前落稳内容，避免断电后留下已替换名称的空配置。
    sync_file_for_durability(&file)?;
    drop(file);
    match std::fs::rename(&temp, path) {
        Ok(()) => {
            sync_parent_directory_after_rename(path);
            Ok(())
        }
        Err(error) => {
            if let Err(cleanup_error) = std::fs::remove_file(&temp) {
                eprintln!("无法清理配置临时文件 '{}'：{cleanup_error}", temp.display());
            }
            Err(error)
        }
    }
}

/// 将已写入临时文件的数据刷到磁盘（判据单点）。
///
/// 测试构建跳过真实 `sync_all`：macOS APFS 上每次刷盘都会阻塞存储栈，导致大量配置与
/// 保存测试退化为串行 I/O 慢用例；生产构建仍严格刷盘。
pub(crate) fn sync_file_for_durability(file: &std::fs::File) -> std::io::Result<()> {
    #[cfg(not(test))]
    {
        file.sync_all()
    }
    #[cfg(test)]
    {
        let _ = file;
        Ok(())
    }
}

/// rename 成功后对父目录做一次 sync（评审 P171，判据单点）。
///
/// rename 的原子性只保证「旧或新二选一」，不保证「新」一定落盘：目录项变更
/// 没有刷下去的话，断电重启后文件可能回到旧内容，而调用方已经清了脏标记、
/// 删了恢复快照——用户「保存成功过」的那一版就无副本地消失了。
///
/// 失败只记日志不上抛：内容与目录项都已提交成功，报错反而把成功的写入说成坏的。
///
/// macOS 的 fsync 不等价 F_FULLFSYNC（语义更弱），std 不暴露 fcntl，这里是
/// 尽力而为；Windows 刷目录句柄要 FILE_FLAG_BACKUP_SEMANTICS 打开，std
/// 没有通道，保持现状（NTFS 的元数据经日志提交）。测试构建与 `sync_file_for_durability`
/// 同口径跳过真实刷盘。
pub(crate) fn sync_parent_directory_after_rename(path: &Path) {
    #[cfg(all(unix, not(test)))]
    {
        let Some(parent) = path.parent() else { return };
        if let Err(error) =
            std::fs::File::open(parent).and_then(|directory| directory.sync_all())
        {
            eprintln!("同步父目录失败 '{}': {error}", parent.display());
        }
    }
    #[cfg(not(all(unix, not(test))))]
    let _ = path;
}

/// 进程启动时刻：清扫残留临时文件的截止线基准。
fn process_started_at() -> std::time::SystemTime {
    static STARTED_AT: std::sync::OnceLock<std::time::SystemTime> = std::sync::OnceLock::new();
    *STARTED_AT.get_or_init(std::time::SystemTime::now)
}

/// 清扫的安全余量：一个在途写入（本进程的，或并行另一个实例的）从建出临时
/// 文件到 rename 完成只有毫秒到秒级。截止线再往回拉 60 秒，保证「还可能是
/// 谁的在途写入」的文件一个都不删——代价是崩溃后 60 秒内重启的残留要等下一
/// 次开根再清，比误删在途写入便宜得多。
const SWEEP_GRACE: std::time::Duration = std::time::Duration::from_secs(60);

/// 清扫残留的保存临时文件：进程被强杀、断电时 Drop 兜不住，
/// 含全文的 `.velora-*.tmp` 会永远留在用户目录里，被同步盘上传、被监听当成
/// 变更事件。只删「名字匹配判据 && mtime 早于启动时刻减去安全余量」的文件。
pub(crate) fn sweep_stale_save_temporaries(dir: &Path) -> usize {
    let started = process_started_at();
    let before = started
        .checked_sub(SWEEP_GRACE)
        .unwrap_or(std::time::UNIX_EPOCH);
    sweep_stale_save_temporaries_before(dir, before)
}

pub(crate) fn sweep_stale_save_temporaries_before(
    dir: &Path,
    before: std::time::SystemTime,
) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        // 用 symlink_metadata 判目录：不跟进符号链接，避免链接环与链接目标的
        // 内容被当成待清对象。
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.is_dir() {
            removed += sweep_stale_save_temporaries_before(&path, before);
            continue;
        }
        let matches_pattern = is_save_temp_file_name(&entry.file_name().to_string_lossy());
        if !matches_pattern {
            continue;
        }
        let stale = metadata
            .modified()
            .ok()
            .is_some_and(|modified| modified < before);
        if stale && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

pub(crate) const RECENT_FILES_LIMIT: usize = 20;

/// Local date as YYYY-MM-DD, computed from the system clock via the civil
/// calendar algorithm (no chrono dependency).
pub(crate) fn today_local_date() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    // Local offset unknown without a TZ database; use UTC date.
    let days = seconds.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}
pub(crate) const RECENT_FOLDERS_LIMIT: usize = 10;

/// velora 的跨平台配置目录。
#[derive(Debug, Clone)]
pub(crate) struct VeloraConfigDirs {
    root: PathBuf,
}

/// 每个测试线程的配置目录序号：线程 id 会被复用，序号不会。
#[cfg(test)]
static TEST_CONFIG_ROOT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    /// 测试构建的配置目录（线程级，首次解析时确定）。
    ///
    /// 线程级而不是进程级：测试并行跑在同一进程里，共用一份 session.json /
    /// config.toml 时，一个用例写下的状态（最近文件夹、侧栏记忆、窗口 frame）会被
    /// 另一个用例读走，断言就跟着调度顺序时红时绿。测试跑在各线程上，一线程一目录
    /// 就没有这层串扰；需要独占目录的用例仍可用 `override_test_config_root`。
    static TEST_CONFIG_ROOT: std::cell::OnceCell<PathBuf> = const { std::cell::OnceCell::new() };
}

#[cfg(test)]
thread_local! {
    /// 单个用例的配置目录覆盖：窗口 frame 这类「读写同一份 config.toml」的用例
    /// 需要独占目录，否则并行的其他用例（关闭窗口时也会落盘 frame）会互相污染。
    static TEST_CONFIG_ROOT_OVERRIDE: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// 让当前线程上的配置读写落在 `root` 目录，返回的守卫在 drop 时恢复。
#[cfg(test)]
pub(crate) fn override_test_config_root(root: impl Into<PathBuf>) -> TestConfigRootGuard {
    let root = root.into();
    let previous = TEST_CONFIG_ROOT_OVERRIDE.with(|slot| slot.replace(Some(root)));
    TestConfigRootGuard { previous }
}

#[cfg(test)]
pub(crate) struct TestConfigRootGuard {
    previous: Option<PathBuf>,
}

#[cfg(test)]
impl Drop for TestConfigRootGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        TEST_CONFIG_ROOT_OVERRIDE.with(|slot| {
            *slot.borrow_mut() = previous;
        });
    }
}

impl VeloraConfigDirs {
    /// Resolves the platform-specific app config directory.
    ///
    /// GPUI does not currently expose an app config path, so user-imported
    /// language and theme packs are stored under the OS location returned by
    /// `directories::ProjectDirs`.
    pub(crate) fn from_system() -> anyhow::Result<Self> {
        // 测试构建一律走进程级临时目录：单元测试触发的偏好/会话/恢复快照
        // 写入绝不能落到真实用户配置目录（曾导致启动时恢复出几十个窗口）。
        #[cfg(test)]
        {
            if let Some(root) = TEST_CONFIG_ROOT_OVERRIDE.with(|slot| slot.borrow().clone()) {
                return Ok(Self { root });
            }
            let root = TEST_CONFIG_ROOT.with(|cell| {
                cell.get_or_init(|| {
                    std::env::temp_dir().join(format!(
                        "velora-test-config-{}-{}",
                        std::process::id(),
                        TEST_CONFIG_ROOT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                    ))
                })
                .clone()
            });
            return Ok(Self { root });
        }
        #[cfg(not(test))]
        {
            let dirs = ProjectDirs::from("app", "velora", "velora")
                .context("failed to resolve the velora config directory")?;
            Ok(Self {
                root: dirs.config_dir().to_path_buf(),
            })
        }
    }

    /// Creates a directory set from a caller-provided root for tests.
    #[cfg(test)]
    pub(crate) fn from_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub(crate) fn languages_dir(&self) -> PathBuf {
        self.root.join("languages")
    }

    pub(crate) fn themes_dir(&self) -> PathBuf {
        self.root.join("themes")
    }

    pub(crate) fn history_file(&self) -> PathBuf {
        self.root.join(".history")
    }

    pub(crate) fn recent_folders_file(&self) -> PathBuf {
        self.root.join("recent-folders.txt")
    }

    pub(crate) fn app_config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    /// 配置根目录：启动清扫残留临时文件用（session.json 的临时文件落在这里）。
    pub(crate) fn config_dir(&self) -> &Path {
        &self.root
    }

    pub(crate) fn recovery_dir(&self) -> PathBuf {
        self.root.join("recovery")
    }

    pub(crate) fn history_root(&self) -> PathBuf {
        self.root.join("history")
    }
}

#[cfg(test)]
pub(crate) fn record_file_history(file: &Path, content: &str) -> std::io::Result<()> {
    record_file_history_bytes(file, content.as_bytes())
}

#[cfg(test)]
pub(crate) fn record_file_history_bytes(file: &Path, content: &[u8]) -> std::io::Result<()> {
    file_history::record_snapshot_at(file, content, file_history::HistorySource::Manual, file_history::HistoryPolicy::default(), std::time::SystemTime::now())
}

#[cfg(test)]
pub(crate) fn list_file_history(file: &Path) -> Vec<PathBuf> {
    match file_history::list_versions(file, file_history::HistoryPolicy::default(), std::time::SystemTime::now()) {
        Ok(versions) => versions.into_iter().map(|version| version.path).collect(),
        Err(error) => { eprintln!("读取文件历史失败：{error}"); Vec::new() }
    }
}

/// 「导入主题/语言配置」对话框的起始目录：velora 自己的配置子目录。目录不存在就
/// 先建出来，否则壳层会退回它自己的默认位置（那就白搭了）。
/// 见 `PathPromptOptions::directory`。
pub(crate) fn config_dialog_start_dir(
    pick: impl FnOnce(&VeloraConfigDirs) -> PathBuf,
) -> Option<PathBuf> {
    let dir = pick(&VeloraConfigDirs::from_system().ok()?);
    let _ = std::fs::create_dir_all(&dir);
    Some(dir)
}

pub(crate) fn read_recent_files() -> anyhow::Result<Vec<PathBuf>> {
    read_recent_files_with_dirs(&VeloraConfigDirs::from_system()?)
}
pub(crate) fn record_recent_file(path: &Path) -> anyhow::Result<Vec<PathBuf>> {
    record_recent_file_with_dirs(path, &VeloraConfigDirs::from_system()?)
}

pub(crate) fn read_recent_folders() -> anyhow::Result<Vec<PathBuf>> {
    read_recent_folders_with_dirs(&VeloraConfigDirs::from_system()?)
}

pub(crate) fn record_recent_folder(path: &Path) -> anyhow::Result<Vec<PathBuf>> {
    record_recent_folder_with_dirs(path, &VeloraConfigDirs::from_system()?)
}

pub(crate) fn remove_recent_folder(path: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let dirs = VeloraConfigDirs::from_system()?;
    let mut paths = read_recent_folders_with_dirs(&dirs)?;
    let path = crate::file_url::strip_verbatim_prefix(path);
    paths.retain(|existing| !same_recent_path(existing, &path));
    write_recent_folders_with_dirs(&paths, &dirs)?;
    Ok(paths)
}

fn read_recent_folders_with_dirs(dirs: &VeloraConfigDirs) -> anyhow::Result<Vec<PathBuf>> {
    Ok(normalize_recent_folders(read_recent_paths(&dirs.recent_folders_file())?))
}

fn record_recent_folder_with_dirs(
    path: &Path,
    dirs: &VeloraConfigDirs,
) -> anyhow::Result<Vec<PathBuf>> {
    if path.to_string_lossy().trim().is_empty() || !path.is_dir() {
        bail!("recent folder path must be an existing directory");
    }

    let mut paths = read_recent_folders_with_dirs(dirs)?;
    // 存进去的是给用户看的写法：Windows 的 canonicalize 会带上 `\\?\` 前缀，
    // 不剥掉这里就得多一条同目录的重复记录（口径见 `file_url::strip_verbatim_prefix`）。
    let path = crate::file_url::strip_verbatim_prefix(path);
    paths.retain(|existing| !same_recent_path(existing, &path));
    paths.insert(0, path);
    paths.truncate(RECENT_FOLDERS_LIMIT);
    write_recent_folders_with_dirs(&paths, dirs)?;
    Ok(paths)
}

fn write_recent_folders_with_dirs(
    paths: &[PathBuf],
    dirs: &VeloraConfigDirs,
) -> anyhow::Result<()> {
    write_recent_paths(&dirs.recent_folders_file(), paths)
}

fn normalize_recent_folders(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut normalized: Vec<PathBuf> = Vec::new();
    for path in paths {
        if path.as_os_str().is_empty() {
            continue;
        }
        // 历史文件里可能留着带 `\\?\` 前缀的老记录（Windows 上 canonicalize 写的）：
        // 读的时候顺手收成正常写法，用户不必删历史来治这一列。
        let path = crate::file_url::strip_verbatim_prefix(&path);
        if !path.is_dir()
            || normalized
                .iter()
                .any(|existing| same_recent_path(existing, &path))
        {
            continue;
        }
        normalized.push(path);
        if normalized.len() == RECENT_FOLDERS_LIMIT {
            break;
        }
    }
    normalized
}

pub(crate) fn remove_recent_file(path: &Path) -> anyhow::Result<Vec<PathBuf>> {
    remove_recent_file_with_dirs(path, &VeloraConfigDirs::from_system()?)
}

pub(crate) fn read_recent_files_with_dirs(
    dirs: &VeloraConfigDirs,
) -> anyhow::Result<Vec<PathBuf>> {
    Ok(normalize_recent_files(read_recent_paths(&dirs.history_file())?))
}

pub(crate) fn record_recent_file_with_dirs(
    path: &Path,
    dirs: &VeloraConfigDirs,
) -> anyhow::Result<Vec<PathBuf>> {
    if path.to_string_lossy().trim().is_empty() {
        bail!("recent file path cannot be empty");
    }
    if !is_recordable_recent_file_path(path) {
        return read_recent_files_with_dirs(dirs);
    }

    let mut paths = read_recent_files_with_dirs(dirs)?;
    // 与最近文件夹同口径：存的是给用户看的写法（Windows 的 `\\?\` 前缀先剥掉，
    // 否则同一条路径会被存成两条）。
    let path = crate::file_url::strip_verbatim_prefix(path);
    paths.retain(|existing| !same_recent_path(existing, &path));
    paths.insert(0, path);
    paths.truncate(RECENT_FILES_LIMIT);
    write_recent_files_with_dirs(&paths, dirs)?;
    Ok(paths)
}

pub(crate) fn remove_recent_file_with_dirs(
    path: &Path,
    dirs: &VeloraConfigDirs,
) -> anyhow::Result<Vec<PathBuf>> {
    let mut paths = read_recent_files_with_dirs(dirs)?;
    let path = crate::file_url::strip_verbatim_prefix(path);
    paths.retain(|existing| !same_recent_path(existing, &path));
    write_recent_files_with_dirs(&paths, dirs)?;
    Ok(paths)
}

fn write_recent_files_with_dirs(
    paths: &[PathBuf],
    dirs: &VeloraConfigDirs,
) -> anyhow::Result<()> {
    let history_file = dirs.history_file();
    let normalized = normalize_recent_files(paths.iter().cloned());
    if normalized.is_empty() {
        match std::fs::remove_file(&history_file) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("failed to remove '{}'", history_file.display()));
            }
        }
        return Ok(());
    }

    write_recent_paths(&history_file, &normalized)
}

// NUL 不可能出现在旧版路径中，普通路径仍使用原来的逐行格式。
const RECENT_PATHS_HEADER: &str = "\0velora-paths-v1\n";

#[derive(serde::Serialize, serde::Deserialize)]
struct RecentPaths(#[serde(with = "path_serde::list")] Vec<PathBuf>);

fn read_recent_paths(file: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("读取最近记录失败：{}", file.display())),
    };
    if let Some(json) = text.strip_prefix(RECENT_PATHS_HEADER) {
        return Ok(serde_json::from_str::<RecentPaths>(json)?.0);
    }
    Ok(text.lines().map(str::trim).map(PathBuf::from).collect())
}

fn write_recent_paths(file: &Path, paths: &[PathBuf]) -> anyhow::Result<()> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut content = String::new();
    for path in paths {
        if let Some(name) = path.to_str()
            && !name.contains(['\r', '\n']) && name.trim() == name
        {
            content.push_str(name);
            content.push('\n');
        } else {
            content = RECENT_PATHS_HEADER.to_owned();
            content.push_str(&serde_json::to_string(&RecentPaths(paths.to_vec()))?);
            break;
        }
    }
    write_config_file_atomic(file, &content)
        .with_context(|| format!("写入最近记录失败：{}", file.display()))
}

fn normalize_recent_files(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut normalized: Vec<PathBuf> = Vec::new();
    for path in paths {
        if path.as_os_str().is_empty() {
            continue;
        }
        // 同最近文件夹：老历史里的 `\\?\` 记录读出来就要是正常写法。
        let path = crate::file_url::strip_verbatim_prefix(&path);
        if !is_recordable_recent_file_path(&path) {
            continue;
        }
        if normalized
            .iter()
            .any(|existing| same_recent_path(existing, &path))
        {
            continue;
        }
        normalized.push(path);
        if normalized.len() == RECENT_FILES_LIMIT {
            break;
        }
    }
    normalized
}

fn is_recordable_recent_file_path(path: &Path) -> bool {
    let text = path.to_string_lossy();
    if text.trim().is_empty() {
        return false;
    }

    !(is_inside_system_temp_dir(path) && has_legacy_temp_fixture_name(path))
}

fn is_inside_system_temp_dir(path: &Path) -> bool {
    let temp_dir = std::env::temp_dir();
    if cfg!(windows) {
        let path_text = normalize_windows_path_text(path);
        let mut temp_text = normalize_windows_path_text(&temp_dir);
        if !temp_text.ends_with('\\') {
            temp_text.push('\\');
        }
        return path_text.starts_with(&temp_text);
    }

    path.starts_with(temp_dir)
}

fn normalize_windows_path_text(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn has_legacy_temp_fixture_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(|name| {
            let name = name.to_ascii_lowercase();
            name.starts_with("velora-drop-")
        })
        .unwrap_or(false)
}

fn same_recent_path(left: &Path, right: &Path) -> bool {
    if cfg!(windows) {
        left.as_os_str().eq_ignore_ascii_case(right.as_os_str())
    } else {
        left == right
    }
}

pub(crate) fn is_supported_config_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| {
            extension.eq_ignore_ascii_case("json") || extension.eq_ignore_ascii_case("jsonc")
        })
        .unwrap_or(false)
}

pub(crate) fn read_json_or_jsonc(path: &Path) -> anyhow::Result<Value> {
    if !is_supported_config_file(path) {
        bail!("configuration files must use the .json or .jsonc extension");
    }

    let text = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read '{}'", path.display()))?;
    let parsed = if path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.eq_ignore_ascii_case("jsonc"))
        .unwrap_or(false)
    {
        parse_jsonc_value(&text)?
    } else {
        serde_json::from_str(&text)?
    };
    Ok(parsed)
}

pub(crate) fn required_pack_string(object: &Map<String, Value>, key: &str) -> anyhow::Result<String> {
    let value = object.get(key).with_context(|| format!("配置缺少必填字段「{key}」"))?;
    value.as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
        .with_context(|| format!("配置字段「{key}」必须是非空字符串"))
}

/// 从不同进程导入时，文件名碰撞校验与替换必须处于同一个临界区。
pub(crate) fn store_imported_pack(
    directory: &Path,
    filename: &str,
    normalized: &Value,
    identity_fields: &[&str],
) -> anyhow::Result<()> {
    std::fs::create_dir_all(directory)?;
    let lock = std::fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(".import.lock"))?;
    lock.lock()?;
    let path = directory.join(filename);
    if path.try_exists()? {
        let installed = read_json_or_jsonc(&path)?;
        for field in identity_fields {
            let previous = installed.get(*field).and_then(Value::as_str).map(str::trim);
            let incoming = normalized.get(*field).and_then(Value::as_str);
            if previous != incoming {
                bail!("「{}」已用于另一份配置，请修改所导入配置的「{}」后重试。", path.display(), field);
            }
        }
    }
    write_config_file_atomic(&path, &serde_json::to_string_pretty(normalized)?)?;
    Ok(())
}

pub(crate) fn parse_jsonc_value(text: &str) -> anyhow::Result<Value> {
    let stripped = strip_jsonc_comments(text)?;
    Ok(serde_json::from_str(&stripped)?)
}

pub(crate) fn strip_jsonc_comments(input: &str) -> anyhow::Result<String> {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;

    while let Some(ch) = chars.next() {
        if in_string {
            output.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }

        if ch == '"' {
            in_string = true;
            output.push(ch);
            continue;
        }

        if ch == '/' {
            match chars.peek().copied() {
                Some('/') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if matches!(next, '\r' | '\n') {
                            output.push(next);
                            break;
                        }
                    }
                    continue;
                }
                Some('*') => {
                    chars.next();
                    // 注释分隔两侧的 JSON 词法单元，移除后不能把两个数字拼在一起。
                    output.push(' ');
                    let mut closed = false;
                    let mut previous = '\0';
                    for next in chars.by_ref() {
                        if matches!(next, '\r' | '\n') {
                            output.push(next);
                        }
                        if previous == '*' && next == '/' {
                            closed = true;
                            break;
                        }
                        previous = next;
                    }
                    if !closed {
                        bail!("unterminated block comment in JSONC file");
                    }
                    continue;
                }
                _ => {}
            }
        }

        output.push(ch);
    }

    Ok(output)
}

pub(crate) fn sanitize_config_file_stem(value: &str) -> String {
    let mut output = String::new();
    let mut last_was_separator = false;
    for ch in value.trim().chars() {
        if ch.is_whitespace() {
            if !last_was_separator && !output.is_empty() {
                output.push('_');
                last_was_separator = true;
            }
        } else if ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            output.push(ch);
            last_was_separator = false;
        }
    }

    let output = output.trim_matches(['_', '.']).to_string();
    if output.is_empty() {
        "custom".into()
    } else {
        output
    }
}

pub(crate) fn prune_empty_json_values(value: &mut Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.trim().is_empty(),
        Value::Array(items) => {
            items.retain_mut(|item| !prune_empty_json_values(item));
            items.is_empty()
        }
        Value::Object(object) => {
            object.retain(|_, item| !prune_empty_json_values(item));
            object.is_empty()
        }
        Value::Bool(_) | Value::Number(_) => false,
    }
}

pub(crate) fn merge_non_empty_json_values(base: &mut Value, patch: &Value) {
    if is_empty_json_value(patch) {
        return;
    }

    match (base, patch) {
        (Value::Object(base_object), Value::Object(patch_object)) => {
            for (key, patch_value) in patch_object {
                if is_empty_json_value(patch_value) {
                    continue;
                }
                match base_object.get_mut(key) {
                    Some(base_value) => merge_non_empty_json_values(base_value, patch_value),
                    None => {
                        base_object.insert(key.clone(), patch_value.clone());
                    }
                }
            }
        }
        (base_value, patch_value) => {
            *base_value = patch_value.clone();
        }
    }
}

pub(crate) fn object_without_empty_values(mut object: Map<String, Value>) -> Map<String, Value> {
    object.retain(|_, value| !prune_empty_json_values(value));
    object
}

fn is_empty_json_value(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.trim().is_empty(),
        Value::Array(items) => items.iter().all(is_empty_json_value),
        Value::Object(object) => object.values().all(is_empty_json_value),
        Value::Bool(_) | Value::Number(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        RECENT_FILES_LIMIT, VeloraConfigDirs, is_save_temp_file_name, parse_jsonc_value,
        prune_empty_json_values, read_recent_files_with_dirs, record_recent_file_with_dirs,
        remove_recent_file_with_dirs, sanitize_config_file_stem, strip_jsonc_comments,
        sweep_stale_save_temporaries_before,
    };
    use super::preferences::{
        load_or_create_app_preferences_with_dirs_and_locales, update_app_preferences_with_dirs,
    };
    use serde_json::json;
    use std::path::{Path, PathBuf};

    #[test]
    fn jsonc_comments_are_stripped_without_touching_strings() {
        let text = r#"
        {
            // line comment
            "url": "https://example.com/a//b",
            "text": "/* not a comment */",
            /* block comment */
            "value": 1
        }
        "#;

        let parsed = parse_jsonc_value(text).expect("jsonc should parse");
        assert_eq!(parsed["url"], "https://example.com/a//b");
        assert_eq!(parsed["text"], "/* not a comment */");
        assert_eq!(parsed["value"], 1);
        assert!(strip_jsonc_comments(text).is_ok());
    }

    #[test]
    fn concurrent_imports_with_a_shared_filename_keep_the_successful_pack() {
        let directory = tempfile::tempdir().unwrap();
        let start = std::sync::Barrier::new(2);
        let install = |id: &'static str| {
            let config = json!({ "id": id });
            start.wait();
            super::store_imported_pack(directory.path(), "sample.json", &config, &["id"])
                .map(|()| id)
        };
        let outcomes = std::thread::scope(|scope| {
            let first = scope.spawn(|| install("sample"));
            let second = scope.spawn(|| install("_sample"));
            [first.join().unwrap(), second.join().unwrap()]
        });
        let installed: Vec<_> = outcomes.into_iter().filter_map(Result::ok).collect();
        assert_eq!(installed.len(), 1);
        let value = super::read_json_or_jsonc(&directory.path().join("sample.json")).unwrap();
        assert_eq!(value["id"].as_str(), installed.first().copied());
    }

    #[test]
    fn jsonc_comments_cannot_join_separate_tokens() {
        for invalid in [r#"{"size": 1/* 注 */5}"#, r#"{"on": tr/**/ue}"#] {
            assert!(parse_jsonc_value(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn jsonc_line_comments_end_at_a_carriage_return() {
        let parsed = parse_jsonc_value("{// 说明\r\"name\": \"纸张\"\r}");
        assert_eq!(parsed.ok(), Some(json!({"name": "纸张"})));
    }

    #[test]
    fn empty_values_are_pruned_recursively() {
        let mut value = json!({
            "name": "",
            "colors": {
                "text_default": null,
                "selection": "#fff"
            },
            "items": ["", null]
        });

        assert!(!prune_empty_json_values(&mut value));
        assert_eq!(value, json!({ "colors": { "selection": "#fff" } }));
    }

    #[test]
    fn config_file_stems_are_sanitized() {
        assert_eq!(
            sanitize_config_file_stem("My Theme / Blue"),
            "My_Theme_Blue"
        );
        assert_eq!(sanitize_config_file_stem("  ...  "), "custom");
    }

    #[test]
    fn priority_recent_files_round_trip_native_names() {
        let root = tempfile::tempdir().unwrap();
        let dirs = VeloraConfigDirs::from_root(root.path());
        let paths = vec![root.path().join("甲\n乙.md "), root.path().join(super::non_unicode_file_name())];
        super::write_recent_files_with_dirs(&paths, &dirs).unwrap();
        assert_eq!(read_recent_files_with_dirs(&dirs).unwrap(), paths);
    }

    #[cfg(unix)]
    #[test]
    fn priority_recent_folder_round_trips_newlines() {
        let root = tempfile::tempdir().unwrap();
        let dirs = VeloraConfigDirs::from_root(root.path());
        let folder = root.path().join("甲\n乙 ");
        std::fs::create_dir(&folder).unwrap();
        super::record_recent_folder_with_dirs(&folder, &dirs).unwrap();
        assert_eq!(super::read_recent_folders_with_dirs(&dirs).unwrap(), vec![folder]);
    }

    #[test]
    fn missing_recent_history_file_returns_empty_list() {
        let root = std::env::temp_dir().join(format!("velora-config-{}", uuid::Uuid::new_v4()));
        let dirs = VeloraConfigDirs::from_root(&root);

        assert!(read_recent_files_with_dirs(&dirs).unwrap().is_empty());
        assert!(!dirs.history_file().exists());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn empty_recent_history_write_does_not_create_file() {
        let root = std::env::temp_dir().join(format!("velora-config-{}", uuid::Uuid::new_v4()));
        let dirs = VeloraConfigDirs::from_root(&root);

        super::write_recent_files_with_dirs(&[], &dirs).unwrap();

        assert!(!dirs.history_file().exists());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn blank_recent_file_path_is_rejected() {
        let root = std::env::temp_dir().join(format!("velora-config-{}", uuid::Uuid::new_v4()));
        let dirs = VeloraConfigDirs::from_root(&root);

        assert!(record_recent_file_with_dirs(Path::new("   "), &dirs).is_err());
        assert!(!dirs.history_file().exists());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn recent_history_filters_empty_lines_and_deduplicates() {
        let root = std::env::temp_dir().join(format!("velora-config-{}", uuid::Uuid::new_v4()));
        let dirs = VeloraConfigDirs::from_root(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            dirs.history_file(),
            "  \nC:\\one.md\n\nC:\\two.md\nC:\\one.md\n",
        )
        .unwrap();

        let paths = read_recent_files_with_dirs(&dirs).unwrap();
        assert_eq!(
            paths,
            vec![PathBuf::from("C:\\one.md"), PathBuf::from("C:\\two.md")]
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// Windows 上 `canonicalize` 写进历史的是 `\\?\C:\…`：老记录读出来必须是正常写法，
    /// 而且与正常写法的同一条路径要合成一条——否则「打开最近」里同一行会出现两次。
    #[test]
    fn recent_history_cleans_windows_verbatim_paths() {
        let root = std::env::temp_dir().join(format!("velora-config-{}", uuid::Uuid::new_v4()));
        let dirs = VeloraConfigDirs::from_root(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            dirs.history_file(),
            "\\\\?\\C:\\one.md\nC:\\one.md\n\\\\?\\UNC\\server\\share\\two.md\n",
        )
        .unwrap();

        let expected = vec![
            PathBuf::from("C:\\one.md"),
            PathBuf::from("\\\\server\\share\\two.md"),
        ];
        assert_eq!(read_recent_files_with_dirs(&dirs).unwrap(), expected);

        // 再记一次正常写法：不许因为它和已有的 verbatim 那条写法不同就多出一条。
        assert_eq!(
            record_recent_file_with_dirs(Path::new("C:\\one.md"), &dirs).unwrap(),
            expected
        );

        let _ = std::fs::remove_dir_all(root);
    }

    /// 最近文件夹（「打开最近」列的就是它）在 Windows 上曾被 canonicalize 写成
    /// `\\?\C:\…`。这里用真实的临时目录验证落盘与读回都不带前缀。
    #[cfg(windows)]
    #[test]
    fn recent_folder_history_drops_the_verbatim_prefix() {
        let root = std::env::temp_dir().join(format!("velora-config-{}", uuid::Uuid::new_v4()));
        let dirs = VeloraConfigDirs::from_root(&root);
        let folder = std::env::temp_dir().join(format!("velora-folder-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();

        let canonical = std::fs::canonicalize(&folder).expect("canonicalize");
        assert!(
            canonical.to_string_lossy().starts_with(r"\\?\"),
            "前置：Windows 的 canonicalize 本来就会带前缀：{}",
            canonical.display()
        );

        let recorded = super::record_recent_folder_with_dirs(&canonical, &dirs).unwrap();
        assert_eq!(recorded.len(), 1);
        let stored = recorded[0].to_string_lossy().to_string();
        let without_prefix = crate::file_url::strip_verbatim_prefix(&canonical)
            .to_string_lossy()
            .into_owned();
        assert!(
            !stored.starts_with(r"\\?\"),
            "落盘的文件夹不该带 verbatim 前缀：{stored}"
        );
        assert!(
            stored.eq_ignore_ascii_case(&without_prefix),
            "剥前缀之外不许改动路径：{stored}"
        );
        assert_eq!(super::read_recent_folders_with_dirs(&dirs).unwrap(), recorded);

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn recent_history_filters_legacy_temp_fixture_paths() {
        let root = std::env::temp_dir().join(format!("velora-config-{}", uuid::Uuid::new_v4()));
        let dirs = VeloraConfigDirs::from_root(&root);
        let fixture_path = std::env::temp_dir().join(format!(
            "velora-drop-save-replace-{}-123.md",
            std::process::id()
        ));
        let real_path = PathBuf::from("C:\\notes\\real.md");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            dirs.history_file(),
            format!("{}\n{}\n", fixture_path.display(), real_path.display()),
        )
        .unwrap();

        let paths = read_recent_files_with_dirs(&dirs).unwrap();
        assert_eq!(paths, vec![real_path]);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn recording_legacy_temp_fixture_path_is_noop() {
        let root = std::env::temp_dir().join(format!("velora-config-{}", uuid::Uuid::new_v4()));
        let dirs = VeloraConfigDirs::from_root(&root);
        let fixture_path = std::env::temp_dir().join(format!(
            "velora-drop-dirty-discard-{}-123.md",
            std::process::id()
        ));

        assert!(
            record_recent_file_with_dirs(&fixture_path, &dirs)
                .unwrap()
                .is_empty()
        );
        assert!(!dirs.history_file().exists());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ordinary_temp_markdown_file_can_still_be_recorded() {
        let root = std::env::temp_dir().join(format!("velora-config-{}", uuid::Uuid::new_v4()));
        let dirs = VeloraConfigDirs::from_root(&root);
        let path = std::env::temp_dir().join(format!("manual-note-{}.md", std::process::id()));

        let paths = record_recent_file_with_dirs(&path, &dirs).unwrap();

        assert_eq!(paths, vec![path]);
        assert!(dirs.history_file().exists());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn recording_recent_file_moves_it_to_front_and_truncates() {
        let root = std::env::temp_dir().join(format!("velora-config-{}", uuid::Uuid::new_v4()));
        let dirs = VeloraConfigDirs::from_root(&root);

        for index in 0..(RECENT_FILES_LIMIT + 2) {
            record_recent_file_with_dirs(&PathBuf::from(format!("file-{index}.md")), &dirs)
                .unwrap();
        }
        record_recent_file_with_dirs(&PathBuf::from("file-3.md"), &dirs).unwrap();

        let paths = read_recent_files_with_dirs(&dirs).unwrap();
        assert_eq!(paths.len(), RECENT_FILES_LIMIT);
        assert_eq!(paths[0], PathBuf::from("file-3.md"));
        assert_eq!(
            paths
                .iter()
                .filter(|path| path.as_path() == Path::new("file-3.md"))
                .count(),
            1
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn removing_recent_file_persists_history_without_it() {
        let root = std::env::temp_dir().join(format!("velora-config-{}", uuid::Uuid::new_v4()));
        let dirs = VeloraConfigDirs::from_root(&root);
        record_recent_file_with_dirs(&PathBuf::from("one.md"), &dirs).unwrap();
        record_recent_file_with_dirs(&PathBuf::from("two.md"), &dirs).unwrap();

        let paths = remove_recent_file_with_dirs(&PathBuf::from("one.md"), &dirs).unwrap();

        assert_eq!(paths, vec![PathBuf::from("two.md")]);
        assert_eq!(
            read_recent_files_with_dirs(&dirs).unwrap(),
            vec![PathBuf::from("two.md")]
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn removing_last_recent_file_deletes_history_file() {
        let root = std::env::temp_dir().join(format!("velora-config-{}", uuid::Uuid::new_v4()));
        let dirs = VeloraConfigDirs::from_root(&root);
        let path = PathBuf::from("only.md");
        record_recent_file_with_dirs(&path, &dirs).unwrap();
        assert!(dirs.history_file().exists());

        let paths = remove_recent_file_with_dirs(&path, &dirs).unwrap();

        assert!(paths.is_empty());
        assert!(!dirs.history_file().exists());
        assert!(read_recent_files_with_dirs(&dirs).unwrap().is_empty());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn concurrent_config_rmw_does_not_lose_updates() {
        // 后台线程的窗口 frame 防抖写与主线程的偏好 setter 是两条无共享锁的
        // 整文件读-改-写：后落盘者带着读盘旧快照，会把前者的修改回滚掉。
        // 收编到同一把进程级锁后，两个字段的最终值都必须活着。
        let root =
            std::env::temp_dir().join(format!("velora-config-lock-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("create config stress root");
        let dirs = VeloraConfigDirs::from_root(&root);
        let dirs_background = VeloraConfigDirs::from_root(&root);

        let background = std::thread::spawn(move || {
            for iteration in 0..40u64 {
                update_app_preferences_with_dirs(&dirs_background, |preferences| {
                    preferences.autosave_debounce_ms = 800 + iteration;
                })
                .expect("background rmw");
            }
        });
        for iteration in 0..40i64 {
            update_app_preferences_with_dirs(&dirs, |preferences| {
                preferences.zoom_percent = 100 + iteration;
            })
            .expect("main rmw");
        }
        background.join().expect("background thread");

        let final_preferences = load_or_create_app_preferences_with_dirs_and_locales(
            &dirs,
            std::iter::empty::<String>(),
        )
        .expect("load final");
        assert_eq!(final_preferences.zoom_percent, 139, "主线程的最后一笔不得被回滚");
        assert_eq!(
            final_preferences.autosave_debounce_ms, 839,
            "后台线程的最后一笔不得被回滚"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// 生成与识别必须同口径：写出去的每一个临时名都要被认出来，用户文件
    /// （含以点开头的隐藏文件）一个都不许误认（判据单点）。
    #[test]
    fn save_temp_file_names_round_trip_through_the_matcher() {
        for original in ["note.md", "session.json", "有 空格 与 中文.md", ".hidden"] {
            let temp = super::save_temp_file_name(original);
            assert!(
                is_save_temp_file_name(&temp),
                "自己生成的临时名必须被认出来：{temp}"
            );
        }
        for not_ours in [
            "note.md",
            ".note.md",
            ".note.md.tmp",
            ".note.md.velora-.tmp",
            "note.md.velora-abc.tmp",
            ".note.md.velora-abc.txt",
            ".note.md.velora-abc.tmp.bak",
            "velora-abc.tmp",
        ] {
            assert!(
                !is_save_temp_file_name(not_ours),
                "用户侧文件不许被当成保存临时文件：{not_ours}"
            );
        }
    }

    /// 清扫只删「名字匹配 && mtime 早于截止线」的残留：在途写入（mtime 新）
    /// 与用户文件都不能动，子目录里的残留也要清到（工作区是嵌套目录）。
    #[test]
    fn sweep_deletes_only_stale_save_temp_files() {
        let root =
            std::env::temp_dir().join(format!("velora-sweep-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let stale = root.join(".note.md.velora-11111111-1111-4111-8111-111111111111.tmp");
        std::fs::write(&stale, b"half written").unwrap();
        let fresh = root.join(".note.md.velora-22222222-2222-4222-8222-222222222222.tmp");
        std::fs::write(&fresh, b"in flight").unwrap();
        let user_file = root.join("note.md");
        std::fs::write(&user_file, b"user content").unwrap();
        let nested = root.join("sub");
        std::fs::create_dir_all(&nested).unwrap();
        let nested_stale =
            nested.join(".other.md.velora-33333333-3333-4333-8333-333333333333.tmp");
        std::fs::write(&nested_stale, b"half written").unwrap();

        let cutoff = std::time::SystemTime::now();
        let mark = |path: &Path, time: std::time::SystemTime| {
            std::fs::OpenOptions::new()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        };
        // 两边的 mtime 都显式拨：不依赖文件系统时间戳粒度（粗粒度的盘会把
        // 「创建于截止线之后」截断成之前，测试就随盘抖动）。
        let hour = std::time::Duration::from_secs(3600);
        mark(&stale, cutoff - hour);
        mark(&fresh, cutoff + hour);
        mark(&nested_stale, cutoff - hour);

        let removed = sweep_stale_save_temporaries_before(&root, cutoff);
        assert_eq!(removed, 2, "两个过期的残留要清掉");
        assert!(!stale.exists(), "过期的残留临时文件该被清掉");
        assert!(!nested_stale.exists(), "子目录里的残留也要清到");
        assert!(fresh.exists(), "在途写入（mtime 新）不许动");
        assert!(user_file.exists(), "用户文件不许动");

        // 公开入口的截止线是「启动时刻 − 60 秒安全余量」：测试进程启动后的
        // 一切写入（哪怕名字像残留）都不能动，只有早于余量的才清。
        let old_stale = root.join(".note.md.velora-44444444-4444-4444-8444-444444444444.tmp");
        std::fs::write(&old_stale, b"crashed run").unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&old_stale)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(7200))
            .unwrap();
        let recent = root.join(".note.md.velora-55555555-5555-5555-8555-555555555555.tmp");
        std::fs::write(&recent, b"just written").unwrap();
        let removed = super::sweep_stale_save_temporaries(&root);
        assert_eq!(removed, 1, "只清早于安全余量的那份");
        assert!(!old_stale.exists());
        assert!(recent.exists(), "本进程写入的临时文件不许动");

        let _ = std::fs::remove_dir_all(root);
    }

}

    /// 配置目录里落盘的文件一律 0600（Unix）：同目录还有 recovery/*.json（未保存
    /// 正文全文）、session.json（工作区绝对路径）与 .history/*.md（每个版本全文），
    /// 默认 umask 的 0644 会让同机其他本地用户读到（评审报告安全建议 6）。
    #[test]
    #[cfg(unix)]
    fn config_dir_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        fn mode_of(path: &Path) -> u32 {
            std::fs::metadata(path)
                .expect("stat written file")
                .permissions()
                .mode()
                & 0o777
        }

        let root = std::env::temp_dir().join(format!("velora-config-mode-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();

        // 1) 原子写（config.toml / session.json 走这条）。
        let config_path = root.join("config.toml");
        crate::config::write_config_file_atomic(&config_path, "key = 1\n").unwrap();
        assert_eq!(mode_of(&config_path), 0o600, "原子写的落盘文件应 0600");

        // 2) 恢复快照（未保存正文全文）。
        let snapshot = crate::config::RecoverySnapshot {
            base_version: None,
            id: uuid::Uuid::new_v4(),
            source_path: None,
            markdown: "未保存的正文".to_string(),
        };
        crate::config::save_recovery_snapshot_with_dir(&snapshot, &root).unwrap();
        let snapshot_path = root.join(format!("{}.json", snapshot.id));
        assert_eq!(mode_of(&snapshot_path), 0o600, "恢复快照应 0600");

        let _ = std::fs::remove_dir_all(root);
    }
