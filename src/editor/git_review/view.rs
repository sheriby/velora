use super::{
    CommitFile, Comparison, GitFileMark, GitStatus, PAGE_SIZE, RepositoryHistory,
    markdown::MarkdownComparison, read_markdown_versions, supports_markdown,
};
use crate::{
    editor::Editor,
    i18n::{I18nManager, I18nStrings},
};
use gpui::{prelude::FluentBuilder as _, *};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Selectable as _, Sizable as _,
        button::{Button, ButtonGroup, ButtonVariants as _},
        diff::{Diff, DiffFile, DiffFileStatus, DiffHunkSeparator, DiffMode, DiffState},
        h_flex,
        scroll::ScrollableElement as _,
        tab::{Tab, TabBar},
        v_flex,
    },
};
use std::{
    borrow::Cow,
    collections::HashSet,
    path::{Path, PathBuf},
    rc::Rc,
};

const GIT_TOOLBAR_HEIGHT: Rems = rems(2.75);
const COMMIT_ROW_HEIGHT: Rems = rems(1.625);
const COMMIT_DATE_HEIGHT: Rems = rems(1.375);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ContentView {
    #[default]
    Source,
    Rendered,
}

#[derive(Clone)]
struct ReviewFile {
    origin: Comparison,
    content: ReviewFileContent,
}

#[derive(Clone)]
enum ReviewFileContent {
    Patch(DiffFile),
    Commit(CommitFile),
}

enum FileListRow {
    Group(Comparison, usize),
    File(usize),
}

struct ReviewFiles {
    files: Rc<[ReviewFile]>,
    rows: Rc<[FileListRow]>,
    scroll: UniformListScrollHandle,
}

enum StatusRequest {
    Full,
    Paths(HashSet<PathBuf>),
}

#[derive(Default)]
pub(in crate::editor) struct GitReview {
    directory: Option<PathBuf>,
    repository: Option<PathBuf>,
    discovery: Option<Task<()>>,
    open_when_detected: bool,
    open: bool,
    history_mode: bool,
    history: Option<anyhow::Result<RepositoryHistory>>,
    history_limit: usize,
    commit: Option<String>,
    pending_commit: Option<String>,
    files_are_history: bool,
    files: Option<anyhow::Result<ReviewFiles>>,
    status: GitStatus,
    status_task: Option<Task<()>>,
    status_pending: Option<StatusRequest>,
    selection: Option<usize>,
    diff: Option<Entity<DiffState>>,
    patch_error: Option<anyhow::Error>,
    patch_task: Option<Task<()>>,
    markdown: Option<anyhow::Result<MarkdownComparison>>,
    content_view: ContentView,
    only_changes: bool,
    history_task: Option<Task<()>>,
    files_task: Option<Task<()>>,
    markdown_task: Option<Task<()>>,
}

impl Editor {
    pub(in crate::editor) fn sync_git_repository(&mut self, cx: &mut Context<Self>) {
        let directory = self
            .workspace_root_path()
            .map(std::path::Path::to_owned)
            .or_else(|| {
                self.file_path
                    .as_deref()
                    .and_then(std::path::Path::parent)
                    .map(std::path::Path::to_owned)
            });
        if self.git_review.directory == directory {
            return;
        }
        self.git_review = GitReview {
            directory: directory.clone(),
            ..Default::default()
        };
        if let Some(directory) = directory {
            self.discover_git_repository(directory, cx);
        }
    }

    fn discover_git_repository(&mut self, directory: PathBuf, cx: &mut Context<Self>) {
        let read = cx.background_spawn(async move { RepositoryHistory::discover(&directory) });
        self.git_review.discovery = Some(cx.spawn(async move |owner, cx| {
            let result = read.await;
            if let Err(error) = owner.update(cx, |editor, cx| {
                editor.git_review.discovery = None;
                let explicit = std::mem::take(&mut editor.git_review.open_when_detected);
                match result {
                    Ok(root) => {
                        editor.git_review.repository = Some(root);
                        editor.schedule_git_status_refresh(cx);
                        if explicit {
                            editor.activate_git_review(cx);
                        }
                    }
                    Err(error) if explicit => {
                        let strings = cx.global::<I18nManager>().strings_arc();
                        editor.show_message_modal(review_title(&strings), error.to_string(), cx);
                    }
                    Err(_) => {}
                }
                cx.notify();
            }) {
                eprintln!("Git 仓库识别结果无法回写：{error}");
            }
        }));
    }

    pub(crate) fn open_git_review(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.sync_git_repository(cx);
        if self.git_review.repository.is_some() {
            self.activate_git_review(cx);
        } else if let Some(directory) = self.git_review.directory.clone() {
            self.git_review.open_when_detected = true;
            if self.git_review.discovery.is_none() {
                self.discover_git_repository(directory, cx);
            }
        } else {
            let strings = cx.global::<I18nManager>().strings_arc();
            self.show_message_modal(
                review_title(&strings),
                strings.git_review_no_workspace.clone(),
                cx,
            );
        }
    }

    fn activate_git_review(&mut self, cx: &mut Context<Self>) {
        self.dismiss_contextual_overlays(cx);
        self.workspace.is_open = true;
        self.git_review.open = true;
        if self.git_review.files.is_none() {
            self.load_git_files(cx);
        }
        cx.notify();
    }

    pub(in crate::editor) fn git_review_is_active(&self) -> bool {
        self.git_review.open && self.git_review.repository.is_some()
    }

    pub(in crate::editor) fn close_git_review(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.git_review.open {
            self.git_review.open = false;
            self.refocus_workspace_content(window, cx);
            cx.notify();
        }
    }

    pub(in crate::editor) fn git_activity_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        self.git_review.repository.as_ref()?;
        let strings = cx.global::<I18nManager>().strings_arc();
        let label = review_title(&strings);
        let selected = self.git_review_is_active();
        Some(
            Button::new("activity-git")
                .debug_selector(|| "activity-git".into())
                .ghost()
                .icon(IconName::GitBranch)
                .selected(selected)
                .toggled(selected)
                .accessibility_label(label.clone())
                .tooltip(label)
                .on_click(cx.listener(|editor, _, window, cx| {
                    if editor.git_review_is_active() {
                        editor.close_git_review(window, cx);
                    } else {
                        editor.activate_git_review(cx);
                    }
                })),
        )
    }

    fn load_git_history(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.git_review.repository.clone() else {
            return;
        };
        self.git_review.history_limit = self.git_review.history_limit.max(PAGE_SIZE);
        let limit = self.git_review.history_limit + 1;
        let read = cx.background_spawn(async move { RepositoryHistory::load(&root, limit) });
        self.git_review.history_task = Some(cx.spawn(async move |owner, cx| {
            let outcome = read.await;
            if let Err(error) = owner.update(cx, |editor, cx| {
                editor.git_review.history_task = None;
                let selected = editor
                    .git_review
                    .pending_commit
                    .as_ref()
                    .or(editor.git_review.commit.as_ref());
                let next = outcome.as_ref().ok().and_then(|history| {
                    history
                        .commits
                        .iter()
                        .find(|commit| Some(&commit.id) == selected)
                        .or_else(|| history.commits.first())
                        .map(|commit| commit.id.clone())
                });
                editor.git_review.history = Some(outcome);
                if editor.git_review.history_mode
                    && (next.as_ref() != selected || editor.git_review.shown_files().is_none())
                {
                    editor.load_git_files_for(next, cx);
                }
                cx.notify();
            }) {
                eprintln!("Git 提交历史无法回写：{error}");
            }
        }));
        cx.notify();
    }

    fn choose_git_section(&mut self, history: bool, cx: &mut Context<Self>) {
        if self.git_review.history_mode == history {
            return;
        }
        self.git_review.history_mode = history;
        self.git_review.pending_commit = None;
        if history && self.git_review.history.is_none() {
            self.git_review.commit = None;
            self.load_git_history(cx);
            return;
        } else if history && self.git_review.commit.is_none() {
            self.git_review.commit = self
                .git_review
                .history
                .as_ref()
                .and_then(|history| history.as_ref().ok())
                .and_then(|history| history.commits.first())
                .map(|commit| commit.id.clone());
        }
        self.load_git_files(cx);
    }

    fn load_git_files(&mut self, cx: &mut Context<Self>) {
        let commit = self
            .git_review
            .pending_commit
            .clone()
            .or_else(|| self.git_review.commit.clone());
        self.load_git_files_for(commit, cx);
    }

    pub(super) fn choose_git_commit(&mut self, id: String, cx: &mut Context<Self>) {
        if self.git_review.pending_commit.as_ref() != Some(&id)
            && (self.git_review.pending_commit.is_some()
                || self.git_review.commit.as_ref() != Some(&id))
        {
            self.load_git_files_for(Some(id), cx);
        }
    }

    fn load_git_files_for(&mut self, commit: Option<String>, cx: &mut Context<Self>) {
        let Some(root) = self.git_review.repository.clone() else {
            return;
        };
        let selected = self
            .git_review
            .selected_file()
            .map(|row| (row.origin.clone(), row.path().into_owned(), row.mark()));
        let history = self.git_review.history_mode;
        self.git_review.pending_commit = if history { commit.clone() } else { None };
        let origins = if history {
            commit.clone().map(Comparison::Commit).into_iter().collect()
        } else {
            vec![Comparison::Staged, Comparison::Unstaged]
        };
        let read = cx.background_spawn(async move {
            let mut files = Vec::new();
            let mut rows = Vec::new();
            for origin in origins {
                let start = files.len();
                let content = match &origin {
                    Comparison::Commit(id) => RepositoryHistory::commit_files(&root, id)?
                        .into_iter()
                        .map(ReviewFileContent::Commit)
                        .collect::<Vec<_>>(),
                    _ => DiffFile::parse(&RepositoryHistory::patch(&root, &origin)?)?
                        .into_iter()
                        .map(ReviewFileContent::Patch)
                        .collect(),
                };
                files.extend(content.into_iter().map(|content| ReviewFile {
                    origin: origin.clone(),
                    content,
                }));
                let end = files.len();
                if start < end {
                    rows.push(FileListRow::Group(origin, end - start));
                    rows.extend((start..end).map(FileListRow::File));
                }
            }
            let selection = selected
                .and_then(|(origin, path, mark)| {
                    files.iter().enumerate().find(|(_, row)| {
                        row.origin == origin
                            && row.path() == path
                            && (!matches!(origin, Comparison::Commit(_)) || row.mark() == mark)
                    })
                })
                .or_else(|| files.first().map(|first| (0, first)))
                .map(|(index, row)| (index, row.patch(&root)));
            Ok::<_, anyhow::Error>((files, rows, selection))
        });
        self.git_review.files_task = Some(cx.spawn(async move |owner, cx| {
            let outcome = read.await;
            if let Err(error) = owner.update(cx, |editor, cx| {
                editor.git_review.files_task = None;
                editor.git_review.pending_commit = None;
                if let Err(error) = &outcome
                    && editor.git_review.shown_files().is_some_and(Result::is_ok)
                {
                    let strings = cx.global::<I18nManager>().strings_arc();
                    editor.show_message_modal(review_title(&strings), error.to_string(), cx);
                    cx.notify();
                    return;
                }
                let scroll = editor
                    .git_review
                    .shown_files()
                    .and_then(|files| files.as_ref().ok())
                    .filter(|_| !history || editor.git_review.commit == commit)
                    .map(|files| files.scroll.clone())
                    .unwrap_or_default();
                if history {
                    editor.git_review.commit = commit;
                }
                editor.git_review.files_are_history = history;
                editor.git_review.patch_task = None;
                editor.git_review.selection = None;
                match outcome {
                    Ok((files, rows, selection)) => {
                        editor.git_review.files = Some(Ok(ReviewFiles {
                            files: files.into(),
                            rows: rows.into(),
                            scroll,
                        }));
                        if let Some((index, patch)) = selection {
                            editor.apply_git_patch(index, patch, cx);
                        }
                    }
                    Err(error) => editor.git_review.files = Some(Err(error)),
                }
                cx.notify();
            }) {
                eprintln!("Git 文件列表无法回写：{error}");
            }
        }));
        cx.notify();
    }

    fn select_git_file(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(row) = self
            .git_review
            .shown_files()
            .and_then(|files| files.as_ref().ok())
            .and_then(|files| files.files.get(index))
            .cloned()
        else {
            return;
        };
        self.git_review.patch_task = None;
        if self.git_review.selection == Some(index) && self.git_review.patch_error.is_none() {
            return;
        }
        if let ReviewFileContent::Patch(patch) = row.content {
            self.apply_git_patch(index, Ok(patch), cx);
            return;
        }
        let Some(root) = self.git_review.repository.clone() else {
            return;
        };
        let read = cx.background_spawn(async move { row.patch(&root) });
        self.git_review.patch_task = Some(cx.spawn(async move |owner, cx| {
            let result = read.await;
            if let Err(error) = owner.update(cx, |editor, cx| {
                editor.git_review.patch_task = None;
                editor.apply_git_patch(index, result, cx);
            }) {
                eprintln!("Git 文件补丁无法回写：{error}");
            }
        }));
    }

    fn apply_git_patch(
        &mut self,
        index: usize,
        patch: anyhow::Result<DiffFile>,
        cx: &mut Context<Self>,
    ) {
        self.git_review.selection = Some(index);
        self.git_review.markdown_task = None;
        self.git_review.markdown = None;
        self.git_review.patch_error = match patch {
            Ok(file) => {
                let diff = self
                    .git_review
                    .diff
                    .get_or_insert_with(|| cx.new(|cx| DiffState::new([], cx)));
                diff.update(cx, |diff, cx| diff.set_files([file], cx));
                None
            }
            Err(error) => Some(error),
        };
        if self.git_review.active_content_view(cx) == ContentView::Rendered {
            self.load_markdown_diff(cx);
        }
        cx.notify();
    }

    fn set_git_content_view(&mut self, view: ContentView, cx: &mut Context<Self>) {
        if view == ContentView::Rendered
            && !self
                .git_review
                .selected_patch(cx)
                .is_some_and(supports_markdown)
        {
            return;
        }
        self.git_review.content_view = view;
        if view == ContentView::Rendered
            && self.git_review.markdown.is_none()
            && self.git_review.markdown_task.is_none()
        {
            self.load_markdown_diff(cx);
        }
        cx.notify();
    }

    fn set_git_layout(&mut self, layout: DiffMode, cx: &mut Context<Self>) {
        if let Some(diff) = self.git_review.diff.as_ref() {
            diff.update(cx, |diff, cx| diff.set_mode(layout, cx));
            cx.notify();
        }
    }

    fn load_markdown_diff(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.git_review.repository.clone() else {
            return;
        };
        let Some(origin) = self
            .git_review
            .selected_file()
            .map(|row| row.origin.clone())
        else {
            return;
        };
        let Some(file) = self.git_review.selected_patch(cx).cloned() else {
            return;
        };
        let read =
            cx.background_spawn(async move { read_markdown_versions(&root, &origin, &file) });
        self.git_review.markdown_task = Some(cx.spawn(async move |owner, cx| {
            let comparison = match read.await {
                Ok((before, after, paths)) => {
                    Ok(MarkdownComparison::prepare(before, after, paths, cx).await)
                }
                Err(error) => Err(error),
            };
            if let Err(error) = owner.update(cx, |editor, cx| {
                editor.git_review.markdown_task = None;
                editor.git_review.markdown = Some(comparison);
                cx.notify();
            }) {
                eprintln!("Git Markdown 快照无法回写：{error}");
            }
        }));
    }

    pub(in crate::editor) fn schedule_git_status_refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_git_status(StatusRequest::Full, cx);
    }

    pub(in crate::editor) fn schedule_git_status_for_paths(
        &mut self,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.refresh_git_status(StatusRequest::Paths(paths.into_iter().collect()), cx);
    }

    fn refresh_git_status(&mut self, request: StatusRequest, cx: &mut Context<Self>) {
        if let Some(group) = self.active_split_editor() {
            group.update(cx, |editor, cx| editor.refresh_git_status(request, cx));
            return;
        }
        let Some(root) = self.git_review.repository.clone() else {
            return;
        };
        if self.git_review.status_task.is_some() {
            match (&mut self.git_review.status_pending, request) {
                (Some(StatusRequest::Full), _) => {}
                (Some(StatusRequest::Paths(pending)), StatusRequest::Paths(paths)) => {
                    pending.extend(paths);
                }
                (pending, request) => *pending = Some(request),
            }
            return;
        }
        let request = match request {
            StatusRequest::Paths(ref paths)
                if paths
                    .iter()
                    .any(|path| self.git_review.status.files.contains_key(path)) =>
            {
                StatusRequest::Full
            }
            request => request,
        };
        let read = cx.background_spawn(async move {
            if let StatusRequest::Paths(paths) = request {
                match super::changed_paths_need_git_status(&root, &paths) {
                    Ok(false) => return None,
                    Ok(true) => {}
                    Err(error) => eprintln!("无法判断 Git 忽略规则，将刷新文件状态：{error}"),
                }
            }
            Some(super::read_git_status(&root))
        });
        self.git_review.status_task = Some(cx.spawn(async move |owner, cx| {
            let result = read.await;
            if let Err(error) = owner.update(cx, |editor, cx| {
                editor.git_review.status_task = None;
                match result {
                    Some(Ok(status)) if editor.git_review.status != status => {
                        editor.git_review.status = status;
                        cx.notify();
                    }
                    None | Some(Ok(_)) => {}
                    Some(Err(error)) => eprintln!("无法读取 Git 文件状态：{error}"),
                }
                if let Some(pending) = editor.git_review.status_pending.take() {
                    editor.refresh_git_status(pending, cx);
                }
            }) {
                eprintln!("Git 文件状态无法回写：{error}");
            }
        }));
    }

    pub(in crate::editor) fn git_tree_mark(
        &self,
        path: &Path,
        directory: bool,
    ) -> Option<GitFileMark> {
        let status = &self.git_review.status;
        if directory {
            status.directories.get(path).copied()
        } else {
            status.files.get(path).copied()
        }
    }

    pub(in crate::editor) fn render_git_sidebar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.git_review_is_active() {
            return None;
        }
        let strings = cx.global::<I18nManager>().strings_arc();
        let state = &self.git_review;
        let border = cx.theme().sidebar_border;
        let section = |id: &'static str, label: &str, history, cx: &mut Context<Self>| {
            Tab::new()
                .debug_selector(move || id.to_owned())
                .label(label.to_owned())
                .on_click(
                    cx.listener(move |editor, _, _, cx| editor.choose_git_section(history, cx)),
                )
        };
        let body = if state.history_mode {
            self.render_git_history(window, &strings, cx)
        } else {
            v_flex()
                .id("git-review-files")
                .flex_1()
                .min_h_0()
                .p_2()
                .children(self.render_git_file_list(cx))
                .into_any_element()
        };
        Some(
            v_flex()
                .size_full()
                .debug_selector(|| "git-review-sidebar".into())
                .bg(cx.theme().sidebar)
                .child(
                    h_flex()
                        .h(GIT_TOOLBAR_HEIGHT)
                        .flex_shrink_0()
                        .px_2()
                        .gap_1()
                        .border_b_1()
                        .border_color(border)
                        .child(
                            TabBar::new("git-review-section")
                                .underline()
                                .xsmall()
                                .flex_1()
                                .min_w_0()
                                .selected_index(usize::from(state.history_mode))
                                .last_empty_space(div())
                                .child(section(
                                    "git-review-changes",
                                    &strings.git_review_changes,
                                    false,
                                    cx,
                                ))
                                .child(section(
                                    "git-review-history",
                                    &strings.git_review_commits,
                                    true,
                                    cx,
                                )),
                        )
                        .child(
                            icon_button(
                                "git-review-refresh",
                                IconName::RefreshCw,
                                &strings.git_review_refresh,
                            )
                            .on_click(cx.listener(
                                |editor, _, _, cx| {
                                    if editor.git_review.history_mode {
                                        editor.load_git_history(cx);
                                    }
                                    editor.schedule_git_status_refresh(cx);
                                    editor.load_git_files(cx);
                                },
                            )),
                        ),
                )
                .child(body)
                .into_any_element(),
        )
    }

    fn render_git_history(
        &self,
        window: &Window,
        strings: &I18nStrings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &self.git_review;
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().sidebar_border;
        let commits = match state.history.as_ref() {
            None => return message(&strings.git_review_loading, muted),
            Some(Err(error)) => return message(&error.to_string(), cx.theme().danger),
            Some(Ok(history)) if history.commits.is_empty() => {
                return message(&strings.git_review_no_commits, muted);
            }
            Some(Ok(history)) => &history.commits,
        };
        let visible_commits = commits.iter().take(state.history_limit);
        let commit_count = visible_commits.len();
        let mut rows = Vec::with_capacity(commit_count);
        let mut previous_date = None;
        for commit in visible_commits {
            if previous_date != Some(&commit.date) {
                previous_date = Some(&commit.date);
                let date = commit.date.clone();
                rows.push(
                    h_flex()
                        .debug_selector(|| format!("git-history-day-{date}"))
                        .h(COMMIT_DATE_HEIGHT)
                        .flex_shrink_0()
                        .px_2()
                        .text_xs()
                        .text_color(muted)
                        .child(date)
                        .into_any_element(),
                );
            }
            let id = commit.id.clone();
            let hash = short_id(&id);
            let selected = state.commit.as_ref() == Some(&id);
            let subject = if commit.subject.is_empty() {
                hash
            } else {
                &commit.subject
            };
            let metadata = format!("{} · {hash}", commit.date);
            rows.push(
                Button::new(format!("git-commit-{id}"))
                    .ghost()
                    .xsmall()
                    .w_full()
                    .h(COMMIT_ROW_HEIGHT)
                    .flex_shrink_0()
                    .px_2()
                    .justify_start()
                    .selected(selected)
                    .accessibility_label(format!("{subject}, {metadata}"))
                    .tooltip(format!("{subject}\n{metadata}"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_left()
                            .truncate()
                            .text_xs()
                            .when(selected, |line| {
                                line.debug_selector(|| "git-review-selected-subject".into())
                            })
                            .child(subject.to_owned()),
                    )
                    .on_click(cx.listener(move |editor, _, _, cx| {
                        editor.choose_git_commit(id.clone(), cx);
                    }))
                    .into_any_element(),
            );
        }
        let has_more = commits.len() > state.history_limit;
        let padding = rems(1.0);
        let rows_height = COMMIT_ROW_HEIGHT * commit_count as f32
            + COMMIT_DATE_HEIGHT * (rows.len() - commit_count) as f32;
        let more_height = rems(if has_more { 1.5 } else { 0.0 });
        let gaps = rems(0.125) * (rows.len() + usize::from(has_more)).saturating_sub(1) as f32;
        let content_height =
            (padding + rows_height + more_height + gaps).to_pixels(window.rem_size());
        let height = content_height
            .min(window.viewport_size().height * 0.4)
            .min(rems(15.0).to_pixels(window.rem_size()));
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                v_flex()
                    .id("git-review-history-list")
                    .debug_selector(|| "git-review-history-list".into())
                    .h(height)
                    .min_h_0()
                    .flex_shrink_0()
                    .p_2()
                    .gap_0p5()
                    .children(rows)
                    .when(has_more, |list| {
                        list.child(
                            Button::new("git-review-more")
                                .ghost()
                                .small()
                                .h(rems(1.5))
                                .label(strings.git_review_more.clone())
                                .on_click(cx.listener(|editor, _, _, cx| {
                                    editor.git_review.history_limit += PAGE_SIZE;
                                    editor.load_git_history(cx);
                                })),
                        )
                    })
                    .overflow_y_scrollbar(),
            )
            .child(
                v_flex()
                    .id("git-review-history-files")
                    .debug_selector(|| "git-review-history-files".into())
                    .min_h_0()
                    .flex_1()
                    .border_t_1()
                    .border_color(border)
                    .p_2()
                    .children(self.render_git_file_list(cx)),
            )
            .into_any_element()
    }

    fn render_git_file_list(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let files = self.git_review.shown_files()?.as_ref().ok()?;
        let rows = files.rows.clone();
        let entries = files.files.clone();
        let selection = self.git_review.selection;
        let scroll = files.scroll.clone();
        let owner = cx.entity();
        let strings = cx.global::<I18nManager>().strings_arc();
        let muted = cx.theme().muted_foreground;
        let decoration = cx
            .global::<crate::theme::ThemeManager>()
            .current_arc()
            .git_decoration_colors();

        Some(
            div()
                .id("git-review-file-list")
                .size_full()
                .min_h_0()
                .child(
                    uniform_list(
                        "git-review-file-rows",
                        rows.len(),
                        move |range, window, cx| {
                            range
                                .filter_map(|row_index| {
                                    let row = rows.get(row_index)?;
                                    let row = match row {
                                        FileListRow::Group(origin, count) => {
                                            let title = match origin {
                                                Comparison::Staged => &strings.git_review_staged,
                                                Comparison::Unstaged => {
                                                    &strings.git_review_unstaged
                                                }
                                                Comparison::Commit(_) => {
                                                    &strings.workspace_tab_files
                                                }
                                            };
                                            file_group(title, *count, muted).into_any_element()
                                        }
                                        FileListRow::File(index) => {
                                            let index = *index;
                                            let item = entries.get(index)?;
                                            let files = Rc::downgrade(&entries);
                                            git_file_button(
                                                item,
                                                selection == Some(index),
                                                &decoration,
                                                cx,
                                            )
                                            .on_click(window.listener_for(
                                                &owner,
                                                move |editor, _, _, cx| {
                                                    if let Some(Ok(current)) =
                                                        editor.git_review.shown_files()
                                                        && files
                                                            .ptr_eq(&Rc::downgrade(&current.files))
                                                    {
                                                        editor.select_git_file(index, cx);
                                                    }
                                                },
                                            ))
                                            .into_any_element()
                                        }
                                    };
                                    Some(div().h(rems(1.75)).w_full().child(row))
                                })
                                .collect::<Vec<_>>()
                        },
                    )
                    .track_scroll(&scroll)
                    .size_full()
                    .min_h_0(),
                )
                .vertical_scrollbar(&scroll),
        )
    }

    pub(in crate::editor) fn git_review_scope(&self, strings: &I18nStrings) -> Option<String> {
        let row = self.git_review.selected_file()?;
        Some(match &row.origin {
            Comparison::Staged => strings.git_review_staged.clone(),
            Comparison::Unstaged => strings.git_review_unstaged.clone(),
            Comparison::Commit(id) => format!("{} · {}", strings.git_review_commits, short_id(id)),
        })
    }

    pub(in crate::editor) fn render_git_document(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.git_review_is_active() {
            return None;
        }
        let strings = cx.global::<I18nManager>().strings_arc();
        let state = &self.git_review;
        let selection = state.selected_file();
        let patch = state.selected_patch(cx);
        let content_view = state.active_content_view(cx);
        let layout = state
            .diff
            .as_ref()
            .map_or(DiffMode::Unified, |diff| diff.read(cx).mode());
        let can_render = patch.is_some_and(supports_markdown);
        let can_choose_layout =
            content_view == ContentView::Rendered || patch.is_some_and(supports_source_layout);
        let split = can_choose_layout && layout == DiffMode::Split;
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let surface = cx.theme().background;
        let (directory, title) = match selection {
            Some(row) => {
                let path = row.path();
                let (directory, name) = split_file_path(&path);
                (directory.map(str::to_owned), name.to_owned())
            }
            None => (None, review_title(&strings)),
        };
        let switch_button = |id: &'static str, label: &str, selected| {
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .label(label.to_owned())
                .selected(selected)
        };
        let content_controls = can_render.then(|| {
            ButtonGroup::new("git-review-content")
                .ghost()
                .xsmall()
                .compact()
                .flex_shrink_0()
                .child(
                    switch_button(
                        "git-review-source",
                        &strings.git_review_source,
                        content_view == ContentView::Source,
                    )
                    .on_click(cx.listener(|editor, _, _, cx| {
                        editor.set_git_content_view(ContentView::Source, cx);
                    })),
                )
                .child(
                    switch_button(
                        "git-review-rendered",
                        &strings.git_review_rendered,
                        content_view == ContentView::Rendered,
                    )
                    .on_click(cx.listener(|editor, _, _, cx| {
                        editor.set_git_content_view(ContentView::Rendered, cx);
                    })),
                )
        });
        let layout_controls = can_choose_layout.then(|| {
            ButtonGroup::new("git-review-layout")
                .ghost()
                .xsmall()
                .compact()
                .flex_shrink_0()
                .child(
                    switch_button("git-review-unified", &strings.git_review_inline, !split)
                        .on_click(cx.listener(|editor, _, _, cx| {
                            editor.set_git_layout(DiffMode::Unified, cx);
                        })),
                )
                .child(
                    switch_button("git-review-split", &strings.git_review_split, split).on_click(
                        cx.listener(|editor, _, _, cx| {
                            editor.set_git_layout(DiffMode::Split, cx);
                        }),
                    ),
                )
        });
        let navigation = match (content_view, state.diff.clone(), patch.is_some()) {
            (ContentView::Source, Some(diff), true) => {
                let previous = diff.clone();
                Some(
                    h_flex()
                        .gap_0p5()
                        .flex_shrink_0()
                        .child(
                            icon_button(
                                "git-review-previous",
                                IconName::ChevronUp,
                                &strings.file_history_previous_change,
                            )
                            .on_click(move |_, _, cx| {
                                previous.update(cx, |diff, cx| diff.previous_change(cx))
                            }),
                        )
                        .child(
                            icon_button(
                                "git-review-next",
                                IconName::ChevronDown,
                                &strings.file_history_next_change,
                            )
                            .on_click(move |_, _, cx| {
                                diff.update(cx, |diff, cx| diff.next_change(cx))
                            }),
                        )
                        .into_any_element(),
                )
            }
            (ContentView::Rendered, _, true) if !split => Some(
                Button::new("git-review-only-changes")
                    .ghost()
                    .xsmall()
                    .label(strings.git_review_only_changes.clone())
                    .selected(state.only_changes)
                    .on_click(cx.listener(|editor, _, _, cx| {
                        editor.git_review.only_changes = !editor.git_review.only_changes;
                        cx.notify();
                    }))
                    .into_any_element(),
            ),
            _ => None,
        };
        let body = match (
            state.shown_files(),
            selection,
            &state.patch_error,
            content_view,
        ) {
            (None, _, _, _) => message(&strings.git_review_loading, muted),
            (Some(Err(error)), _, _, _) | (_, Some(_), Some(error), _) => {
                message(&error.to_string(), cx.theme().danger)
            }
            (_, None, _, _) => message(&strings.git_review_no_diff, muted),
            (_, Some(_), None, ContentView::Source) => div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .debug_selector(|| "git-review-source-body".into())
                .children(state.diff.as_ref().map(|diff| {
                    Diff::new(diff)
                        .header_visible(false)
                        .hunk_separator(DiffHunkSeparator::Simple)
                        .soft_wrap(split)
                        .size_full()
                }))
                .into_any_element(),
            (_, Some(_), None, ContentView::Rendered) => match state.markdown.as_ref() {
                None => message(&strings.git_review_loading, muted),
                Some(Err(error)) => message(&error.to_string(), cx.theme().danger),
                Some(Ok(markdown)) => markdown
                    .render(!split, state.only_changes)
                    .into_any_element(),
            },
        };
        let counts = patch.filter(|file| file.has_changes()).map(|file| {
            h_flex()
                .gap_2()
                .flex_shrink_0()
                .text_xs()
                .font_family(cx.theme().mono_font_family.clone())
                .when(file.additions() > 0, |counts| {
                    counts.child(
                        div()
                            .text_color(cx.theme().success)
                            .child(format!("+{}", file.additions())),
                    )
                })
                .when(file.deletions() > 0, |counts| {
                    counts.child(
                        div()
                            .text_color(cx.theme().danger)
                            .child(format!("−{}", file.deletions())),
                    )
                })
        });
        Some(
            v_flex()
                .size_full()
                .min_w_0()
                .min_h_0()
                .bg(surface)
                .text_color(cx.theme().foreground)
                .child(
                    h_flex()
                        .h(GIT_TOOLBAR_HEIGHT)
                        .min_w_0()
                        .flex_shrink_0()
                        .px_3()
                        .gap_2()
                        .border_b_1()
                        .border_color(border)
                        .child(
                            h_flex()
                                .min_w_0()
                                .flex_1()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .max_w(relative(0.7))
                                        .truncate()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title),
                                )
                                .children(directory.map(|directory| {
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(directory)
                                })),
                        )
                        .children(counts)
                        .children(content_controls)
                        .when(can_render && can_choose_layout, |toolbar| {
                            toolbar.child(div().w(px(1.0)).h_3().flex_none().bg(border))
                        })
                        .children(layout_controls)
                        .children(navigation)
                        .child(
                            icon_button(
                                "git-review-close",
                                IconName::Close,
                                &strings.file_history_close,
                            )
                            .on_click(cx.listener(
                                |editor, _, window, cx| editor.close_git_review(window, cx),
                            )),
                        ),
                )
                .when(
                    split
                        && (content_view == ContentView::Source
                            || state.markdown.as_ref().is_some_and(Result::is_ok)),
                    |document| {
                        document.child(
                            h_flex()
                                .h_7()
                                .flex_shrink_0()
                                .border_b_1()
                                .border_color(border)
                                .text_xs()
                                .text_color(muted)
                                .child(
                                    div()
                                        .w(relative(0.5))
                                        .px_3()
                                        .truncate()
                                        .debug_selector(|| "git-review-before".into())
                                        .child(strings.git_review_before.clone()),
                                )
                                .child(
                                    div()
                                        .w(relative(0.5))
                                        .px_3()
                                        .truncate()
                                        .debug_selector(|| "git-review-after".into())
                                        .child(strings.git_review_after.clone()),
                                ),
                        )
                    },
                )
                .child(body)
                .into_any_element(),
        )
    }
}

impl GitReview {
    fn shown_files(&self) -> Option<&anyhow::Result<ReviewFiles>> {
        (self.files_are_history == self.history_mode)
            .then_some(self.files.as_ref())
            .flatten()
    }

    fn selected_file(&self) -> Option<&ReviewFile> {
        self.shown_files()?
            .as_ref()
            .ok()?
            .files
            .get(self.selection?)
    }

    fn selected_patch<'a>(&self, cx: &'a App) -> Option<&'a DiffFile> {
        if self.patch_error.is_some() {
            return None;
        }
        self.selected_file()?;
        self.diff.as_ref()?.read(cx).files().first()
    }

    fn active_content_view(&self, cx: &App) -> ContentView {
        if self.selected_patch(cx).is_some_and(supports_markdown) {
            self.content_view
        } else {
            ContentView::Source
        }
    }
}

impl ReviewFile {
    fn path(&self) -> Cow<'_, str> {
        match &self.content {
            ReviewFileContent::Patch(file) => Cow::Borrowed(file.path().as_ref()),
            ReviewFileContent::Commit(file) => file.path.to_string_lossy(),
        }
    }

    fn mark(&self) -> GitFileMark {
        match &self.content {
            ReviewFileContent::Commit(file) => file.mark,
            ReviewFileContent::Patch(file) => match file.status() {
                DiffFileStatus::Added => GitFileMark::Added,
                DiffFileStatus::Deleted => GitFileMark::Deleted,
                DiffFileStatus::Renamed => GitFileMark::Renamed,
                DiffFileStatus::Copied => GitFileMark::Copied,
                DiffFileStatus::Conflicted => GitFileMark::Conflict,
                _ => GitFileMark::Modified,
            },
        }
    }

    fn patch(&self, root: &Path) -> anyhow::Result<DiffFile> {
        match &self.content {
            ReviewFileContent::Patch(file) => Ok(file.clone()),
            ReviewFileContent::Commit(file) => {
                RepositoryHistory::file_patch(root, &self.origin, file)
            }
        }
    }
}

fn supports_source_layout(file: &DiffFile) -> bool {
    !file.is_binary()
        && !matches!(
            file.status(),
            DiffFileStatus::Unchanged | DiffFileStatus::Conflicted
        )
        && (file.additions() > 0 || file.deletions() > 0)
}

fn split_file_path(path: &str) -> (Option<&str>, &str) {
    path.rsplit_once('/')
        .map_or((None, path), |(directory, name)| (Some(directory), name))
}

fn review_title(strings: &I18nStrings) -> String {
    strings.menu_git_review.trim_end_matches('…').to_owned()
}

fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

fn icon_button(id: &'static str, icon: IconName, label: &str) -> Button {
    Button::new(id)
        .debug_selector(move || id.to_owned())
        .ghost()
        .small()
        .icon(icon)
        .accessibility_label(label.to_owned())
        .tooltip(label.to_owned())
}

fn git_file_button(
    row: &ReviewFile,
    selected: bool,
    decoration: &crate::theme::GitDecorationColors,
    cx: &App,
) -> Button {
    let muted = cx.theme().muted_foreground;
    let path = row.path();
    let (directory, name) = split_file_path(&path);
    let mark = row.mark();
    let status = mark.glyph();
    let color = mark.color(decoration);
    let glyph = if crate::file_url::is_markdown_document(Path::new(path.as_ref())) {
        IconName::FileText
    } else {
        IconName::File
    };
    let mut id = format!("git-file-{:?}-{path}", row.origin);
    if matches!(&row.content, ReviewFileContent::Commit(file) if file.type_change) {
        id.push('-');
        id.push_str(status);
    }
    Button::new(id.clone())
        .debug_selector(move || id.clone())
        .ghost()
        .small()
        .w_full()
        .justify_start()
        .selected(selected)
        .accessibility_label(format!("{path}, {status}"))
        .tooltip(path.as_ref().to_owned())
        .child(
            h_flex()
                .size_full()
                .gap_2()
                .child(Icon::new(glyph).xsmall().text_color(muted))
                .child(
                    h_flex()
                        .min_w_0()
                        .flex_1()
                        .items_baseline()
                        .gap_1p5()
                        .text_left()
                        .child(
                            div()
                                .debug_selector(|| format!("git-review-file-name-{path}"))
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .when(directory.is_some(), |label| {
                                    label.flex_shrink_0().max_w(relative(0.8))
                                })
                                .child(name.to_owned()),
                        )
                        .when_some(directory, |labels, directory| {
                            labels.child(
                                div()
                                    .debug_selector(|| "git-review-file-directory".into())
                                    .truncate()
                                    .min_w_0()
                                    .text_size(rems(0.6875))
                                    .text_color(muted.opacity(0.82))
                                    .child(directory.to_owned()),
                            )
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_color(color)
                        .flex_shrink_0()
                        .child(status),
                ),
        )
}

fn file_group(title: &str, count: usize, muted: Hsla) -> impl IntoElement {
    h_flex()
        .size_full()
        .px_2()
        .text_xs()
        .text_color(muted)
        .child(
            div()
                .flex_1()
                .font_weight(FontWeight::MEDIUM)
                .child(title.to_owned()),
        )
        .child(count.to_string())
}

fn message(text: &str, color: Hsla) -> AnyElement {
    div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .p_4()
        .text_sm()
        .text_color(color)
        .child(text.to_owned())
        .into_any_element()
}
