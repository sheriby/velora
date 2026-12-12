//! 从系统 Git 读取提交和补丁。编辑缓冲区与磁盘写入由编辑器原有入口负责。

use anyhow::{Context as _, Result, bail};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    io::{self, Read as _, Write as _},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

mod markdown;
#[cfg(test)]
mod tests;
mod view;

pub(super) use view::GitReview;

const PAGE_SIZE: usize = 100;
const MAX_OUTPUT: u64 = 16 * 1024 * 1024;
const MAX_ERROR: u64 = 8 * 1024;

#[derive(Clone, Debug)]
struct Commit {
    id: String,
    date: String,
    subject: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Comparison {
    Unstaged,
    Staged,
    Commit(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GitFileMark {
    Modified,
    Added,
    Untracked,
    Renamed,
    Copied,
    Deleted,
    Conflict,
}

impl GitFileMark {
    fn directory_priority(self) -> u8 {
        match self {
            Self::Conflict => 6,
            Self::Modified => 5,
            Self::Deleted => 4,
            Self::Renamed => 3,
            Self::Added => 2,
            Self::Copied => 1,
            Self::Untracked => 0,
        }
    }

    pub(super) fn glyph(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Untracked => "U",
            Self::Renamed => "R",
            Self::Copied => "C",
            Self::Deleted => "D",
            Self::Conflict => "!",
        }
    }

    pub(super) fn color(self, colors: &crate::theme::GitDecorationColors) -> gpui::Hsla {
        match self {
            Self::Modified => colors.modified,
            Self::Added | Self::Copied => colors.added,
            Self::Untracked | Self::Renamed => colors.untracked,
            Self::Deleted | Self::Conflict => colors.deleted,
        }
    }
}

#[derive(Default, PartialEq, Eq)]
struct GitStatus {
    files: HashMap<PathBuf, GitFileMark>,
    directories: HashMap<PathBuf, GitFileMark>,
}

fn read_git_status(root: &Path) -> Result<GitStatus> {
    let output = run_git(
        root,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    let mut records = output.split(|byte| *byte == 0).peekable();
    let mut status = GitStatus::default();
    while let Some(record) = records.next() {
        if record.is_empty() && records.peek().is_none() {
            break;
        }
        let [index, worktree, b' ', path @ ..] = record else {
            bail!("Git 返回了无法读取的文件状态");
        };
        let pair = [*index, *worktree];
        let renamed = pair.iter().any(|status| matches!(status, b'R' | b'C'));
        if renamed {
            // -z 的重命名记录先给目标文件，下一条字段是原路径。
            records
                .next()
                .filter(|path| !path.is_empty())
                .context("Git 重命名记录缺少原路径")?;
        }
        let mark = match &pair {
            b"??" => GitFileMark::Untracked,
            b"DD" | b"AU" | b"UD" | b"UA" | b"DU" | b"AA" | b"UU" => GitFileMark::Conflict,
            _ if pair.contains(&b'D') => GitFileMark::Deleted,
            _ if pair.contains(&b'R') => GitFileMark::Renamed,
            _ if pair.contains(&b'C') => GitFileMark::Copied,
            _ if pair.contains(&b'A') => GitFileMark::Added,
            _ => GitFileMark::Modified,
        };
        let path = root.join(path_from_git_bytes(path)?);
        for directory in path
            .ancestors()
            .skip(1)
            .take_while(|path| path.starts_with(root))
        {
            let aggregate = status
                .directories
                .entry(directory.to_owned())
                .or_insert(mark);
            if mark.directory_priority() > aggregate.directory_priority() {
                *aggregate = mark;
            }
        }
        status.files.insert(path, mark);
    }
    Ok(status)
}

fn changed_paths_need_git_status(root: &Path, paths: &HashSet<PathBuf>) -> Result<bool> {
    if paths.is_empty() {
        return Ok(false);
    }
    let mut input = Vec::new();
    for path in paths {
        let Ok(relative) = path.strip_prefix(root) else {
            return Ok(true);
        };
        // 规则文件和 Git 元数据的变动可能影响其他路径的状态。
        if relative.as_os_str().is_empty()
            || relative.starts_with(".git")
            || relative.file_name() == Some(OsStr::new(".gitignore"))
        {
            return Ok(true);
        }
        // 用根目录相对的字面路径，避免文件名开头的冒号被当成 pathspec。
        input.extend_from_slice(b".");
        for component in relative.components() {
            let Component::Normal(part) = component else {
                return Ok(true);
            };
            input.push(b'/');
            input.extend_from_slice(part.as_encoded_bytes());
        }
        input.push(0);
    }
    match run_git_with_input(root, ["check-ignore", "-z", "--stdin"], Some(&input)) {
        Ok(ignored) => Ok(ignored != input),
        Err(error)
            if error
                .downcast_ref::<GitFailure>()
                .is_some_and(|failure| failure.code == Some(1) && failure.detail.is_empty()) =>
        {
            Ok(true)
        }
        Err(error) => Err(error),
    }
}

#[derive(Clone)]
struct ChangedFile {
    path: PathBuf,
    source_path: Option<PathBuf>,
    mark: GitFileMark,
    type_change: bool,
}

struct RepositoryHistory {
    commits: Vec<Commit>,
}

impl RepositoryHistory {
    fn discover(directory: &Path) -> Result<PathBuf> {
        repository_root(&run_git(directory, &["rev-parse", "--show-toplevel"])?)
    }

    fn load(root: &Path, limit: usize) -> Result<Self> {
        // 没有 HEAD 的新仓库仍然可以查看索引中的首次提交内容。
        let head = match run_git(root, &["rev-parse", "--verify", "--quiet", "HEAD"]) {
            Ok(head) => head,
            Err(error)
                if error.downcast_ref::<GitFailure>().is_some_and(|failure| {
                    failure.code == Some(1) && failure.detail.is_empty()
                }) =>
            {
                return Ok(Self {
                    commits: Vec::new(),
                });
            }
            Err(error) => return Err(error),
        };
        let head = head
            .strip_suffix(b"\n")
            .filter(|id| valid_oid(id))
            .context("Git 返回了无效的 HEAD")?;
        {
            let limit = format!("--max-count={limit}");
            let output = run_git(
                root,
                &[
                    "log",
                    &limit,
                    "--date=short",
                    "-z",
                    "--format=%H%x00%ad%x00%s",
                    str::from_utf8(head)?,
                    "--",
                ],
            )?;
            let mut records = output
                .strip_suffix(b"\0")
                .context("Git 提交记录缺少终止符")?
                .split(|byte| *byte == 0);
            let mut commits = Vec::new();
            while let Some(id) = records.next() {
                let date = records.next().context("Git 提交记录缺少日期")?;
                let subject = records.next().context("Git 提交记录缺少标题")?;
                if !valid_oid(id) {
                    bail!("Git 提交记录包含无效的对象 ID");
                }
                commits.push(Commit {
                    id: str::from_utf8(id)?.to_owned(),
                    date: String::from_utf8_lossy(date).into_owned(),
                    subject: String::from_utf8_lossy(subject).into_owned(),
                });
            }
            Ok(Self { commits })
        }
    }

    fn changed_files(root: &Path, comparison: &Comparison) -> Result<Vec<ChangedFile>> {
        let mut args = comparison.diff_args()?;
        args.extend(["--no-relative", "--name-status", "-z", "--"]);
        let output = run_git(root, &args)?;
        let mut files = Vec::new();
        if output.is_empty() {
            return Ok(files);
        }
        let mut fields = output
            .strip_suffix(b"\0")
            .context("Git 文件列表缺少终止符")?
            .split(|byte| *byte == 0);
        while let Some(status) = fields.next() {
            let mark = match status.first() {
                Some(b'A') => GitFileMark::Added,
                Some(b'D') => GitFileMark::Deleted,
                Some(b'R') => GitFileMark::Renamed,
                Some(b'C') => GitFileMark::Copied,
                Some(b'U') => GitFileMark::Conflict,
                Some(b'M' | b'T' | b'X' | b'B') => GitFileMark::Modified,
                _ => bail!("Git 返回了无法读取的文件状态"),
            };
            let mut next_path = || {
                let path = fields
                    .next()
                    .filter(|path| !path.is_empty())
                    .context("Git 文件状态缺少路径")?;
                path_from_git_bytes(path)
            };
            let path = next_path()?;
            let (path, source_path) = if matches!(mark, GitFileMark::Renamed | GitFileMark::Copied)
            {
                (next_path()?, Some(path))
            } else {
                (path, None)
            };
            // Git 输出一条类型变更记录，补丁仍由同路径的删除与新增组成。
            if status == b"T" {
                files.push(ChangedFile {
                    path: path.clone(),
                    source_path: None,
                    mark: GitFileMark::Deleted,
                    type_change: true,
                });
                files.push(ChangedFile {
                    path,
                    source_path: None,
                    mark: GitFileMark::Added,
                    type_change: true,
                });
                continue;
            }
            // 未合并文件在工作树列表里可能紧邻一条同路径 M 记录，实际只有一份冲突补丁。
            if mark == GitFileMark::Modified
                && files
                    .last()
                    .is_some_and(|file| file.mark == GitFileMark::Conflict && file.path == path)
            {
                continue;
            }
            files.push(ChangedFile {
                path,
                source_path,
                mark,
                type_change: false,
            });
        }
        Ok(files)
    }

    fn file_patch(
        root: &Path,
        comparison: &Comparison,
        file: &ChangedFile,
    ) -> Result<gpui_kit::component::diff::DiffFile> {
        // 路径限定同时包含重命名的两端，保留 Git 识别出的改名及其补丁。
        let paths = std::iter::once(file.path.as_path()).chain(file.source_path.as_deref());
        let patch = Self::patch_for_paths(root, comparison, paths)?;
        let path = file.path.to_string_lossy();
        gpui_kit::component::diff::DiffFile::parse(&patch)?
            .into_iter()
            .find(|patch| {
                use gpui_kit::component::diff::DiffFileStatus;
                patch.path().as_ref() == path.as_ref()
                    && (!file.type_change
                        || matches!(
                            (file.mark, patch.status()),
                            (GitFileMark::Deleted, DiffFileStatus::Deleted)
                                | (GitFileMark::Added, DiffFileStatus::Added)
                        ))
            })
            .with_context(|| format!("Git 没有返回「{path}」的补丁"))
    }

    #[cfg(test)]
    fn patch(root: &Path, comparison: &Comparison) -> Result<String> {
        Self::patch_for_paths(root, comparison, std::iter::empty())
    }

    fn patch_for_paths<'a>(
        root: &Path,
        comparison: &'a Comparison,
        paths: impl IntoIterator<Item = &'a Path>,
    ) -> Result<String> {
        let mut args = comparison.diff_args()?;
        args.extend([
            "--patch",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-relative",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--",
        ]);
        let args = std::iter::once("--literal-pathspecs")
            .chain(args)
            .map(OsStr::new)
            .chain(paths.into_iter().map(Path::as_os_str));
        let patch = run_git(root, args)?;
        String::from_utf8(patch).context("Git 补丁包含无法以 UTF-8 显示的内容")
    }
}

impl Comparison {
    fn diff_args(&self) -> Result<Vec<&str>> {
        match self {
            Self::Unstaged => Ok(vec!["diff"]),
            Self::Staged => Ok(vec!["diff", "--cached"]),
            Self::Commit(id) if valid_oid(id.as_bytes()) => Ok(vec![
                "show",
                "--format=",
                "--diff-merges=first-parent",
                "--root",
                id,
            ]),
            Self::Commit(_) => bail!("无效的 Git 对象 ID"),
        }
    }
}

fn valid_oid(id: &[u8]) -> bool {
    matches!(id.len(), 40 | 64) && id.iter().all(u8::is_ascii_hexdigit)
}

fn repository_root(output: &[u8]) -> Result<PathBuf> {
    let path = output.strip_suffix(b"\n").context("Git 没有返回仓库路径")?;
    if path.is_empty() {
        bail!("Git 没有返回仓库路径");
    }
    path_from_git_bytes(path)
}

fn path_from_git_bytes(path: &[u8]) -> Result<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        Ok(PathBuf::from(std::ffi::OsStr::from_bytes(path)))
    }
    #[cfg(not(unix))]
    {
        Ok(PathBuf::from(str::from_utf8(path)?))
    }
}

#[derive(Debug)]
struct GitFailure {
    code: Option<i32>,
    detail: String,
}

impl std::fmt::Display for GitFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.code, self.detail.is_empty()) {
            (_, false) => formatter.write_str(&self.detail),
            (Some(code), true) => write!(formatter, "Git 退出码 {code}"),
            (None, true) => formatter.write_str("Git 意外退出"),
        }
    }
}

impl std::error::Error for GitFailure {}

fn run_git(directory: &Path, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Result<Vec<u8>> {
    run_git_with_input(directory, args, None)
}

fn run_git_with_input(
    directory: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    input: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let mut command = Command::new("git");
    command
        .current_dir(directory)
        .args([
            "--no-pager",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
        ])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn().context("无法启动 Git")?;
    let stdout = child.stdout.take().context("无法读取 Git 输出")?;
    let mut stderr = child.stderr.take().context("无法读取 Git 错误输出")?;
    let stdin = match input {
        Some(input) => Some((child.stdin.take().context("无法写入 Git 输入")?, input)),
        None => None,
    };
    std::thread::scope(|scope| {
        let writer = stdin.map(|(mut stdin, input)| scope.spawn(move || stdin.write_all(input)));
        let diagnostics = scope.spawn(move || -> io::Result<Vec<u8>> {
            let mut bytes = Vec::new();
            (&mut stderr).take(MAX_ERROR).read_to_end(&mut bytes)?;
            io::copy(&mut stderr, &mut io::sink())?;
            Ok(bytes)
        });
        let mut output = Vec::new();
        let read = stdout.take(MAX_OUTPUT + 1).read_to_end(&mut output);
        let exceeds_limit = output.len() as u64 > MAX_OUTPUT;
        if (read.is_err() || exceeds_limit)
            && let Err(error) = child.kill()
        {
            eprintln!("停止读取 Git 输出：{error}");
        }
        let status = child.wait()?;
        let diagnostics = diagnostics
            .join()
            .map_err(|_| anyhow::anyhow!("读取 Git 错误输出失败"))??;
        read?;
        if exceeds_limit {
            bail!("Git 输出超过 16 MiB，无法显示这次比较");
        }
        if !status.success() {
            return Err(GitFailure {
                code: status.code(),
                detail: String::from_utf8_lossy(&diagnostics).trim().to_owned(),
            }
            .into());
        }
        if let Some(writer) = writer {
            writer
                .join()
                .map_err(|_| anyhow::anyhow!("写入 Git 输入失败"))?
                .context("无法写入 Git 输入")?;
        }
        Ok(output)
    })
}

fn supports_markdown(file: &gpui_kit::component::diff::DiffFile) -> bool {
    !file.is_binary() && crate::file_url::is_markdown_document(Path::new(file.path().as_ref()))
}

fn read_markdown_versions(
    root: &Path,
    comparison: &Comparison,
    file: &gpui_kit::component::diff::DiffFile,
) -> Result<(String, String, (PathBuf, PathBuf))> {
    const MAX_MARKDOWN_BYTES: u64 = 512 * 1024;
    let name = Path::new(file.path().as_ref());
    if !supports_markdown(file) {
        bail!("渲染和行内视图适用于 Markdown 文档");
    }
    let before_path = file.original_path().map(|path| Path::new(path.as_ref()));
    let after_path = file.modified_path().map(|path| Path::new(path.as_ref()));
    let checked_path = |path: &Path| -> Result<()> {
        if path
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
        {
            Ok(())
        } else {
            bail!("Git 返回了不在工作区内的文件路径");
        }
    };
    let left = before_path.unwrap_or(name);
    let right = after_path.unwrap_or(name);
    checked_path(left)?;
    checked_path(right)?;
    let object = |revision: &str, path: &Path| -> Result<Vec<u8>> {
        let path = path.to_str().context("Git 路径无法显示")?;
        run_git(root, &["cat-file", "blob", &format!("{revision}:{path}")])
    };
    let (before, after) = match comparison {
        Comparison::Staged => (
            before_path
                .map(|path| object("HEAD", path))
                .transpose()?
                .unwrap_or_default(),
            after_path
                .map(|path| object("", path))
                .transpose()?
                .unwrap_or_default(),
        ),
        Comparison::Unstaged => (
            before_path
                .map(|path| object("", path))
                .transpose()?
                .unwrap_or_default(),
            if let Some(path) = after_path {
                let path = root.join(path).canonicalize()?;
                if !path.starts_with(root.canonicalize()?) || !path.is_file() {
                    bail!("无法预览工作区之外的文件");
                }
                let mut bytes = Vec::new();
                std::fs::File::open(path)?
                    .take(MAX_MARKDOWN_BYTES + 1)
                    .read_to_end(&mut bytes)?;
                bytes
            } else {
                Vec::new()
            },
        ),
        Comparison::Commit(id) => (
            before_path
                .map(|path| object(&format!("{id}^1"), path))
                .transpose()?
                .unwrap_or_default(),
            after_path
                .map(|path| object(id, path))
                .transpose()?
                .unwrap_or_default(),
        ),
    };
    let decode = |bytes: Vec<u8>| -> Result<String> {
        if bytes.len() as u64 > MAX_MARKDOWN_BYTES {
            bail!("文件超过 512 KiB，请使用源码视图查看差异");
        }
        super::encoding::decode_document_bytes_lossless(bytes).context("无法无损解码 Markdown 快照")
    };
    Ok((
        decode(before)?,
        decode(after)?,
        (root.join(left), root.join(right)),
    ))
}
