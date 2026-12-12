use super::{Comparison, RepositoryHistory, changed_paths_need_git_status, read_markdown_versions};
use gpui_kit::component::diff::DiffFile;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct RepositoryFixture(PathBuf);

impl RepositoryFixture {
    fn new() -> Option<Self> {
        if Command::new("git")
            .arg("--version")
            .output()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            eprintln!("当前环境没有 Git，跳过真实仓库用例");
            return None;
        }

        let root = std::env::temp_dir().join(format!("velora-git-review-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let fixture = Self(root);
        fixture.git(&["init", "-b", "main"]);
        fixture.git(&["config", "user.name", "Velora Test"]);
        fixture.git(&["config", "user.email", "velora@example.invalid"]);
        fixture.git(&["config", "commit.gpgsign", "false"]);
        fixture.git(&["config", "core.hooksPath", ".git/test-hooks"]);
        fixture.git(&["config", "core.autocrlf", "false"]);
        Some(fixture)
    }

    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn write(&self, path: &str, content: &str) {
        let target = self.0.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, content).unwrap();
    }

    fn root(&self) -> &Path {
        &self.0
    }
}

impl Drop for RepositoryFixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn git_review_reads_commit_index_and_disk_without_changing_them() {
    let Some(repository) = RepositoryFixture::new() else {
        return;
    };
    let path = "docs/审阅 a.md";
    repository.write(path, "# 初稿\n");
    repository.git(&["add", "--", path]);
    repository.git(&["commit", "-m", "第一笔提交"]);
    repository.write(path, "# 已暂存\n");
    repository.git(&["add", "--", path]);
    repository.write(path, "# 未暂存\n");
    let before = repository.git(&["status", "--porcelain=v2"]);

    let root = RepositoryHistory::discover(&repository.root().join("docs")).unwrap();
    let history = RepositoryHistory::load(&root, 100).unwrap();
    assert_eq!(history.commits.len(), 1);
    let commit = &history.commits[0];
    assert_eq!(commit.subject, "第一笔提交");
    assert!(!commit.date.is_empty());
    let commit_selection = Comparison::Commit(commit.id.clone());
    let committed = RepositoryHistory::patch(&root, &commit_selection).unwrap();
    let staged = RepositoryHistory::patch(&root, &Comparison::Staged).unwrap();
    let unstaged = RepositoryHistory::patch(&root, &Comparison::Unstaged).unwrap();
    assert!(committed.contains("+# 初稿"));
    assert!(staged.contains("-# 初稿") && staged.contains("+# 已暂存"));
    assert!(unstaged.contains("-# 已暂存") && unstaged.contains("+# 未暂存"));
    for (selection, patch, before, after) in [
        (commit_selection, committed, "", "# 初稿\n"),
        (Comparison::Staged, staged, "# 初稿\n", "# 已暂存\n"),
        (Comparison::Unstaged, unstaged, "# 已暂存\n", "# 未暂存\n"),
    ] {
        let files = DiffFile::parse(&patch).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path().as_ref(), path);
        assert_eq!(files[0].additions(), 1);
        let (left, right, _) = read_markdown_versions(&root, &selection, &files[0]).unwrap();
        assert_eq!((left.as_str(), right.as_str()), (before, after));
    }
    assert_eq!(repository.git(&["status", "--porcelain=v2"]), before);
    assert_eq!(
        fs::read_to_string(repository.root().join(path)).unwrap(),
        "# 未暂存\n"
    );
}

#[test]
fn git_review_loads_a_rename_patch_with_literal_paths() {
    let Some(repository) = RepositoryFixture::new() else {
        return;
    };
    repository.git(&["config", "diff.renames", "true"]);
    let before = "old [draft].md";
    let after = "new [draft].md";
    repository.write(before, "# 旧标题\n\n正文保留。\n");
    repository.git(&["add", "."]);
    repository.git(&["commit", "-m", "初稿"]);
    repository.git(&["mv", "--", before, after]);
    repository.git(&["commit", "-m", "重命名文档"]);
    let id = repository.git(&["rev-parse", "HEAD"]).trim().to_owned();
    let comparison = Comparison::Commit(id);
    let files = RepositoryHistory::changed_files(repository.root(), &comparison).unwrap();
    let [file] = &files[..] else {
        panic!("预期一条重命名记录");
    };
    let patch = RepositoryHistory::file_patch(repository.root(), &comparison, file).unwrap();
    assert_eq!(
        patch.status(),
        gpui_kit::component::diff::DiffFileStatus::Renamed
    );
    assert_eq!(
        patch.original_path().map(|path| path.as_ref()),
        Some(before)
    );
    assert_eq!(patch.path().as_ref(), after);
}

#[cfg(unix)]
#[test]
fn git_review_lists_both_sides_of_a_file_type_change() {
    use gpui_kit::component::diff::DiffFileStatus;
    let Some(repository) = RepositoryFixture::new() else {
        return;
    };
    repository.git(&["config", "core.symlinks", "true"]);
    repository.write("notes.md", "正文\n");
    repository.git(&["add", "."]);
    repository.git(&["commit", "-m", "初稿"]);
    let path = repository.root().join("notes.md");
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink("other.md", path).unwrap();
    repository.git(&["add", "."]);
    repository.git(&["commit", "-m", "改为链接"]);
    let id = repository.git(&["rev-parse", "HEAD"]).trim().to_owned();
    let comparison = Comparison::Commit(id);
    let files = RepositoryHistory::changed_files(repository.root(), &comparison).unwrap();
    let statuses = files
        .iter()
        .map(|file| {
            RepositoryHistory::file_patch(repository.root(), &comparison, file)
                .unwrap()
                .status()
        })
        .collect::<Vec<_>>();
    assert_eq!(statuses, [DiffFileStatus::Deleted, DiffFileStatus::Added]);
}

#[test]
fn git_review_skips_status_when_a_watch_batch_only_touches_ignored_paths() {
    let Some(repository) = RepositoryFixture::new() else {
        return;
    };
    repository.write(".gitignore", "ignored/\n.gitignore\n");
    repository.write("ignored/tracked.txt", "跟踪的文件\n");
    repository.write("ignored/generated.txt", "构建产物\n");
    repository.write("nested/.gitignore", "output/\n");
    repository.write("nested/output/generated.txt", "构建产物\n");
    repository.write("clean-output/artifact.tmp", "未跟踪\n");
    repository.write(".git/info/exclude", "clean-output/\n");
    repository.git(&["add", "-f", "--", "ignored/tracked.txt"]);
    let needs_status = |paths: &[&str]| {
        let paths = paths
            .iter()
            .map(|path| repository.root().join(path))
            .collect();
        changed_paths_need_git_status(repository.root(), &paths).unwrap()
    };
    assert!(
        !needs_status(&[
            "ignored/generated.txt",
            "ignored/removed.txt",
            "nested/output/generated.txt",
            "clean-output",
        ]),
        "只收到 Git 忽略的路径事件时不应刷新状态"
    );
    assert!(needs_status(&[
        "ignored/generated.txt",
        "ignored/tracked.txt"
    ]));
    assert!(needs_status(&["ignored"]));
    assert!(needs_status(&["nested/.gitignore"]));
    assert!(needs_status(&[".git/info/exclude"]));
    assert!(needs_status(&["new-untracked.txt"]));
}

#[gpui::test]
fn git_review_switches_content_and_layout_independently(cx: &mut gpui::TestAppContext) {
    use crate::editor::{
        Editor,
        tests::common::{init_editor_test_app, redraw},
    };
    use gpui::{Modifiers, VisualTestContext, px, size};
    use gpui_kit::component::ActiveTheme as _;

    let Some(repository) = RepositoryFixture::new() else {
        return;
    };
    repository.write("README.md", "# 标题\n\n旧内容\n");
    repository.write("Z.lock", "version = 1\n");
    repository.git(&["add", "--", "README.md", "Z.lock"]);
    repository.git(&["commit", "-m", "初稿"]);
    repository.write("README.md", "# 标题\n\n新内容\n");
    repository.write("Z.lock", "version = 2\n");
    init_editor_test_app(cx);
    let window = cx.open_window(size(px(1040.0), px(700.0)), |_, cx| {
        Editor::from_markdown(cx, String::new(), None)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    redraw(&mut view);
    assert!(view.debug_bounds("activity-git").is_none());
    window
        .update(cx, |editor, window, cx| {
            editor.set_workspace_root(repository.root().to_path_buf(), cx);
            window.activate_window();
        })
        .unwrap();
    cx.run_until_parked();
    redraw(&mut view);
    let git = view
        .debug_bounds("activity-git")
        .expect("识别仓库后应显示 Git 导航");
    view.simulate_click(git.center(), Modifiers::none());
    view.run_until_parked();
    redraw(&mut view);
    assert_eq!(cx.windows().len(), 1, "Git 审阅应留在当前工作区");
    assert!(view.debug_bounds("git-review-sidebar").is_some());
    assert!(view.debug_bounds("git-review-source-body").is_some());
    assert!(view.debug_bounds("git-review-before").is_none());
    let click = |view: &mut VisualTestContext, selector| {
        let bounds = view.debug_bounds(selector).expect(selector);
        view.simulate_click(bounds.center(), Modifiers::none());
        view.run_until_parked();
        redraw(view);
    };

    click(&mut view, "git-review-split");
    let source = view
        .debug_bounds("git-review-source-body")
        .expect("并排源码");
    view.update(|window, cx| {
        let quads = window.painted_quads();
        let source = source.scale(window.scale_factor());
        let changed_row = |color: gpui::Hsla| {
            quads
                .iter()
                .find(|quad| {
                    quad.bounds.intersects(&source)
                        && quad.background.as_solid() == Some(color.opacity(0.12))
                })
                .expect("源码变更底色")
                .bounds
        };
        let before = changed_row(cx.theme().danger);
        let after = changed_row(cx.theme().success);
        assert_eq!(before.top(), after.top(), "删行与增行应在同一行并排");
        assert!(before.right() <= after.left(), "旧版源码应在新版左侧");
    });
    assert!(view.debug_bounds("git-review-before").is_some());
    assert!(view.debug_bounds("git-review-after").is_some());

    click(&mut view, "git-review-rendered");
    assert!(view.debug_bounds("git-review-rendered-body").is_some());
    assert!(view.debug_bounds("git-review-before").is_some());

    click(&mut view, "git-file-Unstaged-Z.lock");
    assert!(view.debug_bounds("git-review-source-body").is_some());
    assert!(view.debug_bounds("git-review-rendered").is_none());
    assert!(view.debug_bounds("git-review-before").is_some());

    click(&mut view, "git-review-unified");
    assert!(view.debug_bounds("git-review-source-body").is_some());
    assert!(view.debug_bounds("git-review-before").is_none());
    click(&mut view, "git-file-Unstaged-README.md");
    assert!(view.debug_bounds("git-review-inline-body").is_some());
    assert!(view.debug_bounds("git-review-before").is_none());
    click(&mut view, "git-review-source");
    assert!(view.debug_bounds("git-review-source-body").is_some());
    assert!(view.debug_bounds("git-review-before").is_none());
}

#[test]
fn git_review_lists_no_commits_before_the_first_commit() {
    let Some(repository) = RepositoryFixture::new() else {
        return;
    };
    repository.write("README.md", "# 新文档\n");
    repository.git(&["add", "--", "README.md"]);
    let history = RepositoryHistory::load(repository.root(), 100).unwrap();
    assert!(history.commits.is_empty());
    assert!(
        RepositoryHistory::patch(repository.root(), &Comparison::Staged)
            .unwrap()
            .contains("+# 新文档")
    );
}

#[gpui::test]
fn git_review_opens_a_commit_without_parsing_other_files_patches(cx: &mut gpui::TestAppContext) {
    use crate::editor::{
        Editor,
        tests::common::{init_editor_test_app, redraw},
    };
    use gpui::{Modifiers, VisualTestContext, px, size};

    let Some(repository) = RepositoryFixture::new() else {
        return;
    };
    repository.write("README.md", "# 初稿\n");
    repository.write("z.txt", "before\n");
    repository.git(&["add", "."]);
    repository.git(&["commit", "-m", "初稿"]);
    repository.write("README.md", "# 修订\n");
    fs::write(repository.root().join("z.txt"), b"after \xff\n").unwrap();
    repository.git(&["add", "."]);
    repository.git(&["commit", "-m", "修订文档与旧编码文本"]);
    let commit = repository.git(&["rev-parse", "HEAD"]).trim().to_owned();

    init_editor_test_app(cx);
    let window = cx.open_window(size(px(1040.0), px(700.0)), |_, cx| {
        Editor::from_markdown(cx, String::new(), None)
    });
    window
        .update(cx, |editor, window, cx| {
            editor.set_workspace_root(repository.root().to_path_buf(), cx);
            window.activate_window();
        })
        .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    redraw(&mut view);
    for selector in ["activity-git", "git-review-history"] {
        let button = view.debug_bounds(selector).expect(selector);
        view.simulate_click(button.center(), Modifiers::none());
        view.run_until_parked();
        redraw(&mut view);
    }
    assert!(
        view.debug_bounds("git-review-source-body").is_some(),
        "未选中文件的补丁无法解码时，仍应显示当前文件的差异"
    );
    let selector = Box::leak(format!("git-file-Commit({commit:?})-z.txt").into_boxed_str());
    assert!(
        view.debug_bounds(selector).is_some(),
        "提交的其他文件仍应出现在列表中"
    );
}

#[gpui::test]
fn git_review_builds_file_rows_only_near_the_viewport(cx: &mut gpui::TestAppContext) {
    use crate::editor::{
        Editor,
        tests::common::{init_editor_test_app, redraw},
    };
    use gpui::{
        Modifiers, PlatformInput, ScrollDelta, ScrollWheelEvent, VisualTestContext, point, px, size,
    };

    let Some(repository) = RepositoryFixture::new() else {
        return;
    };
    for index in 0..400 {
        repository.write(&format!("entry-{index:03}.txt"), "before\n");
    }
    repository.git(&["add", "."]);
    repository.git(&["commit", "-m", "初稿"]);
    for index in 0..400 {
        repository.write(&format!("entry-{index:03}.txt"), "after\n");
    }
    init_editor_test_app(cx);
    let window = cx.open_window(size(px(1040.0), px(700.0)), |_, cx| {
        Editor::from_markdown(cx, String::new(), None)
    });
    window
        .update(cx, |editor, window, cx| {
            editor.set_workspace_root(repository.root().to_path_buf(), cx);
            window.activate_window();
        })
        .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    redraw(&mut view);
    let activity = view.debug_bounds("activity-git").expect("Git 入口");
    view.simulate_click(activity.center(), Modifiers::none());
    view.run_until_parked();
    redraw(&mut view);

    assert!(
        view.debug_bounds("git-file-Unstaged-entry-000.txt")
            .is_some()
    );
    assert!(
        view.debug_bounds("git-file-Unstaged-entry-399.txt")
            .is_none(),
        "视口之外的文件不应构建行"
    );
    let sidebar = view.debug_bounds("git-review-sidebar").expect("Git 侧栏");
    view.update(|window, cx| {
        window.dispatch_event(
            PlatformInput::ScrollWheel(ScrollWheelEvent {
                position: sidebar.center(),
                delta: ScrollDelta::Pixels(point(px(0.0), px(-20_000.0))),
                ..Default::default()
            }),
            cx,
        );
    });
    view.run_until_parked();
    redraw(&mut view);
    assert!(
        view.debug_bounds("git-file-Unstaged-entry-399.txt")
            .is_some()
    );
    assert!(
        view.debug_bounds("git-file-Unstaged-entry-000.txt")
            .is_none()
    );
}

#[gpui::test]
fn git_working_changes_keep_other_files_visible_when_one_patch_is_not_utf8(
    cx: &mut gpui::TestAppContext,
) {
    use crate::editor::{
        Editor,
        tests::common::{init_editor_test_app, redraw},
    };
    use gpui::{Modifiers, VisualTestContext, px, size};

    let Some(repository) = RepositoryFixture::new() else {
        return;
    };
    repository.write("a.md", "# 第一版\n");
    repository.write("z.txt", "before\n");
    repository.git(&["add", "."]);
    repository.git(&["commit", "-m", "初始内容"]);
    repository.write("a.md", "# 暂存版\n");
    fs::write(repository.root().join("z.txt"), b"other \xff\n").unwrap();
    repository.git(&["add", "."]);
    repository.write("a.md", "# 工作区版本\n");

    init_editor_test_app(cx);
    let window = cx.open_window(size(px(1040.0), px(700.0)), |_, cx| {
        Editor::from_markdown(cx, String::new(), None)
    });
    window
        .update(cx, |editor, window, cx| {
            editor.set_workspace_root(repository.root().to_path_buf(), cx);
            window.activate_window();
        })
        .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    redraw(&mut view);
    let button = view.debug_bounds("activity-git").unwrap();
    view.simulate_click(button.center(), Modifiers::none());
    redraw(&mut view);
    for selector in [
        "git-file-Staged-a.md",
        "git-file-Staged-z.txt",
        "git-file-Unstaged-a.md",
        "git-review-source-body",
    ] {
        assert!(view.debug_bounds(selector).is_some(), "缺少 {selector}");
    }
    for (selector, readable) in [("git-file-Staged-z.txt", false), ("git-file-Unstaged-a.md", true)] {
        let row = view.debug_bounds(selector).expect("变更文件行");
        view.simulate_click(row.center(), Modifiers::none());
        redraw(&mut view);
        assert_eq!(view.debug_bounds("git-review-source-body").is_some(), readable);
        assert!(view.debug_bounds("git-file-Staged-a.md").is_some());
    }
}

#[gpui::test]
fn git_review_marks_collapsed_folders_with_changed_descendants(cx: &mut gpui::TestAppContext) {
    use crate::editor::{
        Editor,
        tests::common::{init_editor_test_app, redraw},
        workspace::{file_node_id, stable_node_hash},
    };
    use gpui::{VisualTestContext, px, size, test::TestWindowExt as _};

    let Some(repository) = RepositoryFixture::new() else {
        return;
    };
    repository.write("docs/deep/notes.md", "# 旧正文\n");
    repository.write("unchanged/notes.md", "# 未修改\n");
    repository.git(&["add", "."]);
    repository.git(&["commit", "-m", "初稿"]);
    repository.write("docs/deep/notes.md", "# 新正文\n");
    repository.write("docs/deep/draft.md", "# 草稿\n");
    repository.write("new/deep/draft.md", "# 草稿\n");
    let root = RepositoryHistory::discover(repository.root()).unwrap();
    // Git 在 Windows 上返回的斜杠写法可能与文件树不同，直接哈希会找不到同一目录。
    let folder_id = |directory: &str| {
        file_node_id(&crate::file_url::canonical_path(root.join(directory)))
    };
    let folder_hash = |directory| stable_node_hash(&folder_id(directory));

    init_editor_test_app(cx);
    let window = cx.open_window(size(px(1040.0), px(700.0)), |_, cx| {
        Editor::from_markdown(cx, String::new(), None)
    });
    window
        .update(cx, |editor, window, cx| {
            editor.set_workspace_root(root.clone(), cx);
            window.activate_window();
        })
        .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    redraw(&mut view);
    let dot =
        Box::leak(format!("workspace-git-directory-{}-M", folder_hash("docs")).into_boxed_str());
    assert!(
        view.debug_bounds(dot).is_none(),
        "目录行右侧不应绘制 Git 圆点"
    );
    view.update(|window, _| {
        assert_eq!(
            window.find(("workspace-node", folder_hash("docs"))).label(),
            Some("docs, M")
        );
        assert_eq!(
            window.find(("workspace-node", folder_hash("new"))).label(),
            Some("new, U")
        );
        assert_eq!(
            window
                .find(("workspace-node", folder_hash("unchanged")))
                .label(),
            Some("unchanged")
        );
    });

    window
        .update(cx, |editor, _, cx| {
            editor.toggle_workspace_node(&folder_id("docs"), cx);
        })
        .unwrap();
    cx.run_until_parked();
    redraw(&mut view);
    view.update(|window, _| {
        assert_eq!(
            window
                .find(("workspace-node", folder_hash("docs/deep")))
                .label(),
            Some("deep, M")
        );
    });
}

#[gpui::test]
fn git_review_source_layout_keeps_controls_and_history_readable(cx: &mut gpui::TestAppContext) {
    use crate::editor::{
        Editor,
        tests::common::{init_editor_test_app, redraw},
    };
    use gpui::{Modifiers, VisualTestContext, px, size};
    use gpui_kit::component::ActiveTheme as _;

    let Some(repository) = RepositoryFixture::new() else {
        return;
    };
    repository.write("Cargo.lock", "[dependencies]\nversion = \"1\"\n");
    repository.write("docs/releases/notes.md", "# Notes\n");
    repository.git(&["add", "."]);
    repository.git(&[
        "commit",
        "--date=2026-12-04T09:00:00+08:00",
        "-m",
        "Initial documentation and dependencies",
    ]);
    repository.write("Cargo.lock", "[dependencies]\nversion = \"2\"\n");
    repository.write("docs/releases/notes.md", "# Updated notes\n");
    repository.git(&["add", "."]);
    repository.git(&[
        "commit",
        "--date=2026-12-04T10:00:00+08:00",
        "-m",
        "Update dependency versions and explain the changes",
    ]);
    repository.write("Cargo.lock", "[dependencies]\nversion = \"3\"\n");
    repository.write("untracked.md", "# Draft\n");

    init_editor_test_app(cx);
    let window = cx.open_window(size(px(1040.0), px(700.0)), |_, cx| {
        Editor::from_markdown(cx, String::new(), None)
    });
    window
        .update(cx, |editor, window, cx| {
            editor.set_workspace_root(repository.root().to_path_buf(), cx);
            window.activate_window();
        })
        .unwrap();
    cx.run_until_parked();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    redraw(&mut view);
    assert!(
        view.debug_bounds("workspace-git-status-M").is_some(),
        "文件树应标记已修改的文件"
    );
    assert!(
        view.debug_bounds("workspace-git-status-U").is_some(),
        "文件树应标记未跟踪的文件"
    );
    let click = |view: &mut VisualTestContext, selector| {
        redraw(view);
        let target = view.debug_bounds(selector).expect(selector);
        view.simulate_click(target.center(), Modifiers::none());
        view.run_until_parked();
        redraw(view);
    };
    click(&mut view, "activity-git");
    let source = view
        .debug_bounds("git-review-source-body")
        .expect("源码区域");
    let sidebar = view.debug_bounds("git-review-sidebar").expect("Git 侧栏");
    assert!(
        source.left() - sidebar.right() <= px(2.0),
        "源码应从编辑区边界开始"
    );
    view.update(|window, cx| {
        let source = source.scale(window.scale_factor());
        let quads = window.painted_quads();
        for (label, tint) in [("新增", cx.theme().success), ("删除", cx.theme().danger)] {
            let tints = quads.iter().filter_map(|quad| {
                let color = quad.background.as_solid()?;
                (source.intersects(&quad.bounds) && color == tint.opacity(color.a / tint.a))
                    .then_some((quad.bounds, color.a))
            });
            let (row, row_alpha) = tints
                .clone()
                .find(|(bounds, _)| bounds.size.width >= source.size.width * 0.9)
                .unwrap_or_else(|| panic!("{label}的源码行应铺满底色"));
            assert!(
                tints
                    .filter(|(bounds, _)| bounds.size.width < row.size.width)
                    .any(|(bounds, alpha)| bounds.intersects(&row) && alpha > row_alpha),
                "{label}的行内改动应叠加更深的局部底色"
            );
        }
    });
    assert!(
        view.debug_bounds("git-review-rendered").is_none(),
        "Cargo.lock 只显示可用的源码视图"
    );
    let close = view.debug_bounds("git-review-close").unwrap();
    let next = view.debug_bounds("git-review-next").unwrap();
    assert_eq!(
        close.center().y,
        next.center().y,
        "审阅命令应在同一条工具栏"
    );

    click(&mut view, "git-review-history");
    let history = view
        .debug_bounds("git-review-history-list")
        .expect("提交列表");
    let files = view
        .debug_bounds("git-review-history-files")
        .expect("独立的文件列表");
    let subject = view
        .debug_bounds("git-review-selected-subject")
        .expect("提交标题");
    let date = view
        .debug_bounds("git-history-day-2026-12-04")
        .expect("按天分组的日期");
    assert!(
        history.bottom() <= files.top(),
        "长文件列表不能挤进提交列表"
    );
    let short_history_limit = view.update(|window, _| window.rem_size() * 6.0);
    assert!(
        history.size.height <= short_history_limit,
        "只有两笔提交时列表应按内容收紧"
    );
    assert!(
        date.bottom() <= subject.top(),
        "同一天的日期应显示在提交列表上方"
    );
    assert!(
        view.debug_bounds("git-review-selected-metadata").is_none(),
        "提交行不重复日期和哈希"
    );
    let directory = view
        .debug_bounds("git-review-file-directory")
        .expect("所属目录");
    let name = view
        .debug_bounds("git-review-file-name-docs/releases/notes.md")
        .expect("文件名");
    assert!(directory.left() >= name.right(), "目录应跟在文件名右侧");
    assert!(
        (directory.center().y - name.center().y).abs() <= px(2.0),
        "目录和文件名应在同一行"
    );
    let older = repository.git(&["rev-parse", "HEAD^1"]).trim().to_owned();
    window
        .update(cx, |editor, _, cx| {
            let strings = cx.global::<crate::i18n::I18nManager>().strings_arc();
            let current = editor
                .git_review_scope(&strings)
                .expect("当前提交的文件仍在审阅中");
            editor.choose_git_commit(older.clone(), cx);
            assert_eq!(
                editor.git_review_scope(&strings),
                Some(current),
                "读取期间保留当前文件和提交"
            );
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |editor, _, cx| {
            assert!(
                editor
                    .git_review_scope(cx.global::<crate::i18n::I18nManager>().strings())
                    .is_some_and(|scope| scope.ends_with(&older[..8]))
            );
        })
        .unwrap();
}
