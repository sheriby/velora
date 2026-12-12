use crate::config::DiskVersion;
use super::*;
use crate::components::UndoCaptureKind;
use crate::editor::pdf_preview::PdfPreview;
use super::input_handler::replacement_ranges;

struct WorkspaceReplaceSource {
    markdown: std::sync::Arc<String>,
    file_version: DiskVersion,
    file_shape: Option<crate::editor::buffer::FileShape>,
    draft_id: Option<uuid::Uuid>,
}

impl Editor {
    pub(crate) fn search_options(&self) -> SearchOptions {
        SearchOptions {
            match_case: self.workspace.search_match_case,
            whole_word: self.workspace.search_whole_word,
            use_regex: self.workspace.search_use_regex,
            fuzzy: self.workspace.search_fuzzy,
        }
    }

    /// 把面板的四个开关一次写定：字段只住在本模块，写入也留在本模块，
    /// 外部（vim 的 `/`）不伸手改工作区状态，口径与命中表才是同一份。
    pub(crate) fn apply_search_options(&mut self, options: SearchOptions) {
        self.workspace.search_match_case = options.match_case;
        self.workspace.search_whole_word = options.whole_word;
        self.workspace.search_use_regex = options.use_regex;
        self.workspace.search_fuzzy = options.fuzzy;
    }

    pub(crate) fn schedule_workspace_search(&mut self, cx: &mut Context<Self>) {
        self.schedule_search(false, cx);
    }

    pub(super) fn schedule_search(&mut self, typing_query: bool, cx: &mut Context<Self>) {
        self.workspace.retire_search();
        let generation = self.workspace.search_generation;
        let same_query = self
            .workspace
            .document_matches
            .as_ref()
            .is_some_and(|table| {
                table.identity == self.buffer.identity()
                    && table.query == self.workspace.search_query
                    && table.options == self.search_options()
            });
        let previous_range = same_query
            .then(|| self.workspace.document_active_range.clone())
            .flatten();
        if !same_query {
            self.workspace.search_active_index = None;
            self.workspace.document_active_range = None;
            self.workspace.document_active_index = None;
        }
        let matcher = SearchMatcher::new(&self.workspace.search_query, self.search_options());
        // 模式编译失败：把引擎交回的原始诊断显示在搜索框下方，并**停止搜索**。
        // 旧行为是静默退化成字面量继续搜——用户以为在跑正则，实际搜的是另一回事。
        self.workspace.search_error = matcher.error_message().map(str::to_string);
        if self.workspace.search_error.is_some() {
            self.workspace.document_active_range = None;
            self.workspace.document_active_index = None;
            self.workspace.search_results.clear();
            self.workspace.search_pending = false;
            self.sync_document_search_highlights(cx);
            cx.notify();
            return;
        }
        let scope = self.workspace.search_scope;
        if matcher.is_empty() {
            self.workspace.document_active_range = None;
            self.workspace.document_active_index = None;
            self.workspace.search_results.clear();
            self.workspace.search_pending = false;
            self.sync_document_search_highlights(cx);
            cx.notify();
            return;
        }
        // 按需建立名单，等待期间保留旧结果；走盘完成后再接着搜索。
        if scope == WorkspaceSearchScope::Workspace && !self.ensure_workspace_files_walk(cx) {
            self.workspace.search_pending = true;
            cx.notify();
            return;
        }
        let files = if scope == WorkspaceSearchScope::Workspace {
            self.workspace.files_on_disk.clone()
        } else {
            Vec::new()
        };
        if scope == WorkspaceSearchScope::Workspace && files.is_empty() {
            self.workspace.search_results.clear();
            self.workspace.search_pending = false;
            self.sync_document_search_highlights(cx);
            cx.notify();
            return;
        }
        if scope == WorkspaceSearchScope::Document {
            if typing_query {
                self.defer_document_match_scan(cx);
                return;
            }
            let hits = self.document_matches(cx);
            self.select_document_match_after_scan(hits.as_deref().map(Vec::as_slice), previous_range);
            self.sync_document_search_highlights(cx);
        }
        // 去抖窗口里保留上一次的结果，新结果落地后再整体替换：清空会让侧栏
        // 先闪成空白再恢复，watcher 刷新文件树等任何重新调度都会触发。
        self.workspace.search_pending = true;
        let editor = cx.entity().downgrade();
        let search_owner = std::sync::Arc::downgrade(&self.workspace.search_owner);
        let background = cx.background_executor().clone();
        cx.spawn(async move |_this: WeakEntity<Self>, cx: &mut AsyncApp| {
            background.timer(Duration::from_millis(120)).await;
            let current = editor
                .update(cx, |editor, _| {
                    editor.workspace.search_generation == generation
                })
                .unwrap_or(false);
            if !current {
                return;
            }
            let results = match scope {
                WorkspaceSearchScope::Workspace => {
                    let Some(root) = editor
                        .read_with(cx, |editor, _| editor.workspace.root.clone())
                        .ok()
                        .flatten()
                    else {
                        return;
                    };
                    search_workspace_files_while_current(&root, &files, &matcher, 200, &background, search_owner).await
                }
                WorkspaceSearchScope::Document => {
                    // 文档范围的扫描不再绕后台线程：实测引擎扫 10 MiB 只要 2 毫秒，
                    // 而换来的是一件更要紧的事——结果列表、高亮、跳转、全部替换
                    // 从此读同一张命中表，四处不可能算出两样结果。
                    editor
                        .update(cx, |editor, cx| {
                            let Some(hits) = editor.document_matches(cx) else {
                                return Vec::new();
                            };
                            let source = editor.current_document_source(cx);
                            let (path, label) = editor.document_search_label(cx);
                            editor.project_document_hits(&hits, &source, &path, &label, 200)
                        })
                        .unwrap_or_default()
                }
            };
            let _ = editor.update(cx, |editor, cx| {
                if editor.workspace.search_generation == generation {
                    editor.complete_workspace_search(results, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn complete_workspace_search(
        &mut self,
        results: Vec<WorkspaceSearchHit>,
        cx: &mut Context<Self>,
    ) {
        let selected = self
            .workspace
            .search_active_index
            .and_then(|index| self.workspace.search_results.get(index))
            .map(WorkspaceSearchHitKey::new);
        self.workspace.search_results = results;
        let selected = selected.and_then(|selected| {
            self.workspace
                .search_results
                .iter()
                .position(|hit| selected.matches(hit))
        });
        self.workspace.search_active_index = selected.or_else(|| {
            if self.workspace.search_scope == WorkspaceSearchScope::Document {
                self.workspace
                    .search_results
                    .iter()
                    .position(|hit| hit.source_range == self.workspace.document_active_range)
            } else {
                None
            }
        });
        self.workspace.search_pending = false;
        self.sync_document_search_highlights(cx);
        cx.notify();
    }

    pub(crate) fn goto_cursor_location(
        &mut self,
        location: CursorLocation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open_in_current = self.file_path.as_deref() == location.path.as_deref();
        if !open_in_current
            && let Some(path) = location.path.clone()
            && path.is_file()
        {
            self.open_workspace_file(path, window, cx);
        }
        self.cancel_pending_scroll_restore();
        self.cancel_pending_view_mode_scroll();
        self.apply_selection_snapshot_in_current_mode(
            &UndoSelectionSnapshot {
                range: location.range,
                reversed: false,
            },
            cx,
        );
        self.pending_scroll_active_block_into_view = true;
        self.pending_scroll_placement = crate::editor::ScrollPlacement::Center;
        self.pending_scroll_recheck_after_layout = true;
        cx.notify();
    }

    pub(crate) fn jump_to_document_search_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.set_csv_table_visible(false, cx);
        self.cancel_pending_scroll_restore();
        self.cancel_pending_view_mode_scroll();
        self.outline_clicked_document_identity = None;
        // 刚打开的大文件只同步建了首块（512 行），其余还在后台续建。落点在
        // 未物化的部分时，选区找不到归属的投影块，会被钳进首块末尾——第一次
        // 点击命中就会停在 512 行，再点才对。跳转前先把续建落地；
        // 已物化的文档这里是空操作。
        self.flush_pending_materialization(cx);
        self.push_cursor_location(cx);
        // 命中在折叠标题的章节里时先展开：块被折叠过滤不挂载，既画不出高亮
        // 也滚不过去。
        if self.unfold_sections_covering_source_range(&range, cx) {
            self.fold_state_version = self.fold_state_version.wrapping_add(1);
        }
        self.apply_selection_snapshot_in_current_mode(
            &UndoSelectionSnapshot {
                range,
                reversed: false,
            },
            cx,
        );
        self.workspace.search_navigation_selection = Some(self.capture_source_selection_snapshot(cx).range);
        // 跳转目标的滚动锚点不能是表格单元格：cell 不注册进文档块树，且随
        // 表格重建而亡——锚它则滚动系统永远查不到坐标，表格里的搜索命中点不动。
        // apply 落在 cell 上时这里校正为宿主表格块；
        // 视图切换等恢复路径不受影响（它们需要 cell 锚点继续编辑）。
        if let Some(anchor) = self.active_entity_id
            && self.document.block_entity_by_id(anchor).is_none()
            && let Some(binding) = self.table_cell_binding(anchor)
        {
            let host = binding.table_block.entity_id();
            if self.active_entity_id == Some(anchor) {
                self.active_entity_id = Some(host);
            }
            if self.pending_focus == Some(anchor) {
                self.pending_focus = Some(host);
            }
        }
        // 搜索跳转不能把焦点从查询框抢进正文：那样继续敲字会直接改写文档。
        // 本帧块仍拿到焦点，apply_pending_scroll_into_view 靠
        // 它算滚动目标；同帧稍后 apply_pending_workspace_search_focus 把焦点
        // 交还查询框。滚动目标另走 active_entity_id（见 ensure_focused_
        // caret_visible），不依赖焦点。
        if self.workspace.is_open && self.workspace.active_tab == WorkspaceTab::Search {
            self.workspace.search_focus_pending = true;
        }
        self.pending_scroll_active_block_into_view = true;
        self.pending_scroll_placement = crate::editor::ScrollPlacement::Center;
        self.pending_scroll_recheck_after_layout = true;
        // 活动命中变了（跳转/循环）：重算文档内高亮，让用户看得出当前
        // 停在哪一个命中上。
        self.sync_document_search_highlights(cx);
        cx.notify();
    }

    pub(crate) fn open_document_find(&mut self, cx: &mut Context<Self>) {
        self.set_csv_table_visible(false, cx);
        // Document search scans blocks, so a partially imported huge document
        // must finish importing first (roadmap G8).
        self.flush_pending_materialization(cx);
        self.workspace.is_open = true;
        self.workspace.active_tab = WorkspaceTab::Search;
        self.workspace.search_scope = WorkspaceSearchScope::Document;
        self.workspace.search_select_all_pending = true;
        self.workspace.search_focus_pending = true;
        self.schedule_workspace_search(cx);
        cx.notify();
    }

    /// Opens the workspace file named `target` (with `.md` appended when
    /// missing); creates it at the workspace root when no match exists
    /// (roadmap C3).
    pub(crate) fn open_wikilink(
        &mut self,
        target: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ensure_workspace_files_walk(cx) {
            self.workspace.pending_wikilink_open = Some((target, window.window_handle()));
            return;
        }
        if let Some(path) = self.resolve_wikilink(&target) {
            // 链接目标按预览标签打开（与搜索结果同口径）：连着点几个链接不堆标签栏。
            self.open_workspace_file_in_mode(path, WorkspaceOpenMode::Preview, window, cx);
            return;
        }
        if self.is_read_only() {
            return;
        }
        // 双链目标来自文档内容（外部 vault 也可能进来）：不做路径校验，
        // `[[../../x]]` 就能穿越工作区根在盘上任意位置建文件、或打开根外
        // 任意文本文件。与 tree_edit 的建文件判据同一把尺。
        if !super::tree_edit::valid_workspace_name(&target) {
            self.workspace.file_error =
                Some(format!("双链目标不能用作文件名：{target}"));
            cx.notify();
            return;
        }
        // 新文件建在工作区根下；没有根（单文件打开）时以当前文件所在目录
        // 为基准——绝不能落到进程当前目录（随启动方式漂移）。
        let Some(directory) = self.workspace.root.clone().or_else(|| {
            self.file_path
                .as_ref()
                .and_then(|path| path.parent())
                .map(std::path::Path::to_path_buf)
        }) else {
            self.workspace.file_error =
                Some(format!("双链目标没有可创建的位置：{target}"));
            cx.notify();
            return;
        };
        let path = directory.join(format!("{target}.md"));
        if !path.exists() {
            if let Err(error) = fs::write(&path, format!("# {target}\n")) {
                self.workspace.file_error = Some(error.to_string());
                cx.notify();
                return;
            }
            self.refresh_workspace_paths(std::slice::from_ref(&path), cx);
        }
        self.open_workspace_file_in_mode(path, WorkspaceOpenMode::Preview, window, cx);
    }

    pub(crate) fn on_find_in_document(
        &mut self,
        _: &crate::components::FindInDocument,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.with_pdf_view(window, cx, PdfPreview::open_search) {
            self.open_document_find(cx);
        }
    }

    pub(crate) fn on_find_next_match(
        &mut self,
        _: &crate::components::FindNextMatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.with_pdf_view(window, cx, |view, _, cx| view.next_match(cx)) {
            self.advance_search_match(false, window, cx);
        }
    }

    pub(crate) fn on_find_previous_match(
        &mut self,
        _: &crate::components::FindPreviousMatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.with_pdf_view(window, cx, |view, _, cx| view.prev_match(cx)) {
            self.advance_search_match(true, window, cx);
        }
    }

    fn select_document_match_after_scan(&mut self, hits: Option<&[SearchHit]>, previous_range: Option<Range<usize>>) {
        let selected = hits.and_then(|hits| {
                let index = previous_range
                    .as_ref()
                    .and_then(|range| {
                        hits.iter()
                            .position(|hit| &hit.range == range)
                            .or_else(|| hits.iter().position(|hit| hit.range.start >= range.start))
                    })
                    .unwrap_or(0);
                hits.get(index).map(|hit| (index, hit.range.clone()))
            });
            self.workspace.document_active_range =
                selected.as_ref().map(|(_, range)| range.clone());
            self.workspace.document_active_index = selected.map(|(index, _)| index);
            if previous_range.is_none() {
                // 默认高亮不算导航；首次回车仍应跳到这处并展开它所在的章节。
                self.workspace.document_match_jump_pending =
                    self.workspace.document_active_range.is_some();
            }
    }

    pub(crate) fn refresh_document_find_after_edit(&mut self, cx: &mut Context<Self>) {
        if !self.workspace.is_open || self.workspace.active_tab != WorkspaceTab::Search
            || self.workspace.search_scope != WorkspaceSearchScope::Document
            || is_blank_search_query(&self.workspace.search_query)
        { return; }
        self.workspace.retire_search();
        self.defer_document_match_scan(cx);
    }

    fn defer_document_match_scan(&mut self, cx: &mut Context<Self>) {
        let owner = std::sync::Arc::downgrade(&self.workspace.search_owner);
        self.workspace.search_pending = true;
        let editor = cx.entity().downgrade();
        let background = cx.background_executor().clone();
        cx.spawn(async move |_, cx| {
            background.timer(Duration::from_millis(120)).await;
            if owner.strong_count() == 0 { return; }
            let Ok(Some((source, query, options, identity, revision))) = editor.read_with(cx, |editor, _| {
                (editor.workspace.is_open && editor.workspace.active_tab == WorkspaceTab::Search
                    && editor.workspace.search_scope == WorkspaceSearchScope::Document).then(|| (
                    editor.buffer.text(), editor.workspace.search_query.clone(), editor.search_options(),
                    editor.buffer.identity(), editor.buffer.revision(),
                ))
            }) else { return };
            let result = background.spawn(async move {
                let matcher = SearchMatcher::new(&query, options);
                let hits = matcher.find_all_in_text(&source);
                (source, query, hits)
            }).await;
            if owner.strong_count() == 0 { return; }
            if let Err(error) = editor.update(cx, |editor, cx| {
                let (source, query, hits) = result;
                if editor.buffer.identity() != identity || editor.buffer.revision() != revision
                    || editor.workspace.search_query != query || editor.search_options() != options
                    || !editor.workspace.is_open || editor.workspace.active_tab != WorkspaceTab::Search
                    || editor.workspace.search_scope != WorkspaceSearchScope::Document { return; }
                let hits = std::sync::Arc::new(hits);
                editor.document_match_scans.set(editor.document_match_scans.get() + 1);
                editor.workspace.document_matches = Some(DocumentMatchTable { identity, revision, query, options, hits: hits.clone() });
                let previous = editor.workspace.document_active_range.clone();
                editor.select_document_match_after_scan(Some(&hits), previous);
                let (path, label) = editor.document_search_label(cx);
                let rows = editor.project_document_hits(&hits, &source, &path, &label, 200);
                editor.complete_workspace_search(rows, cx);
            }) { eprintln!("搜索结果所属的编辑器已关闭：{error}"); }
        }).detach();
    }

    pub(crate) fn apply_pending_workspace_search_focus(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.search_focus_pending {
            let input = self.sync_workspace_search_input(SearchInputKind::Query, window, cx);
            if self.workspace.search_select_all_pending {
                input.update(cx, |input, cx| input.select_all(window, cx));
                self.workspace.search_select_all_pending = false;
            }
            let focus = input.read(cx).focus_handle(cx);
            self.pending_focus = None;
            window.focus(&focus, cx);
            self.workspace.search_focus_pending = false;
        }
    }

    /// Enter/「下一个/上一个」按钮的统一入口：工作区范围在结果列表里
    /// 循环（此前是空操作），文档范围在当前文档内循环。
    pub(crate) fn advance_search_match(
        &mut self,
        reverse: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.search_scope == WorkspaceSearchScope::Workspace {
            self.cycle_workspace_search_hit(reverse, window, cx);
        } else {
            self.find_next_document_match(reverse, cx);
        }
    }

    /// 工作区范围：按 search_active_index 在结果列表里循环点击。
    fn cycle_workspace_search_hit(
        &mut self,
        reverse: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.workspace.search_results.len();
        if count == 0 {
            return;
        }
        let next = match self.workspace.search_active_index {
            Some(index) => {
                let step = if reverse { -1isize } else { 1isize };
                (index as isize + step).rem_euclid(count as isize) as usize
            }
            None => {
                if reverse {
                    count - 1
                } else {
                    0
                }
            }
        };
        self.open_search_hit(next, window, cx);
    }

    pub(crate) fn find_next_document_match(&mut self, reverse: bool, cx: &mut Context<Self>) {
        // 命中表按缓冲区版本缓存，内容一改就重算，所以这里的区间永远是按当前
        // 文本算的——拿搜索结果落地那一刻的快照算，用户中间打过的字会让它落到
        // 别的位置上（这是被替换掉的旧实现里真实存在过的错法）。
        let count = self
            .document_matches(cx)
            .as_ref()
            .map(|hits| hits.len())
            .unwrap_or(0);
        if count == 0 {
            self.workspace.document_active_index = None;
            self.workspace.document_active_range = None;
            self.sync_document_search_highlights(cx);
            return;
        }
        // 导航是取索引：O(1)，且与文档大小无关。旧实现每次按键都要重扫整篇文档
        // 并把所有区间收集进一个 Vec 再线性找下一个（10 MiB 中文查询实测 61 毫秒
        // 一次按键，无后续命中要回绕时等于扫两遍）。
        let next = if self.workspace.document_match_jump_pending {
            self.workspace.document_active_index
        } else {
            self.advance_document_match_index(reverse)
        };
        self.workspace.document_match_jump_pending = false;
        let Some(index) = next else {
            return;
        };
        let Some(range) = self.document_match_at(index) else {
            return;
        };
        // 侧栏那 200 行的选中态按区间找；命中超出上限时它就是 None，
        // 这不是错——document_find_navigates_beyond_sidebar_result_limit 钉的正是
        // 「列表之外也要能继续跳」。
        self.workspace.search_active_index = self
            .workspace
            .search_results
            .iter()
            .position(|hit| hit.source_range.as_ref() == Some(&range));
        if let Some(index) = self.workspace.search_active_index {
            self.reveal_workspace_search_hit(index);
        }
        self.workspace.document_active_range = Some(range.clone());
        self.jump_to_document_search_range(range, cx);
    }

    pub(crate) fn replace_current_search_match(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.is_read_only() {
            return false;
        }

        if self.workspace.search_scope != WorkspaceSearchScope::Document {
            return false;
        }
        if self.workspace.document_active_range.is_none() {
            self.find_next_document_match(false, cx);
        }
        self.workspace.document_match_jump_pending = false;
        if !self.replace_active_document_match(window, cx) {
            return false;
        }
        self.schedule_workspace_search(cx);
        true
    }

    /// Replaces the currently active document match (selected via a jump).
    pub(crate) fn replace_active_document_match(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.is_read_only() {
            return false;
        }

        let Some(range) = self.workspace.document_active_range.clone() else {
            return false;
        };
        let Some(hits) = self.document_matches(cx) else { return false };
        if !hits.iter().any(|hit| hit.range == range) {
            return false;
        }
        self.apply_document_replacements(&[range], &self.workspace.replace_query.clone(), cx);
        true
    }

    pub(crate) fn replace_all_document_matches(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        if self.is_read_only() {
            return 0;
        }
        let Some(hits) = self.document_matches(cx) else { return 0 };
        let ranges = replacement_ranges(&hits).collect::<Vec<_>>();
        self.apply_document_replacements(&ranges, &self.workspace.replace_query.clone(), cx);
        self.workspace.document_active_range = None;
        ranges.len()
    }

    pub(super) fn apply_document_replacements(
        &mut self,
        ranges: &[Range<usize>],
        replacement: &str,
        cx: &mut Context<Self>,
    ) {
        if ranges.is_empty() {
            return;
        }
        self.prepare_undo_capture(UndoCaptureKind::NonCoalescible, cx);
        // 把相邻命中之间的小段原文带入同一次编辑。稀疏命中分开记账，撤销不保留整篇原文。
        let groups = ranges.chunk_by(|left, right| right.start.saturating_sub(left.end) <= 4096);
        let mut changes = Vec::new();
        for group in groups.rev() {
            let (Some(first), Some(last)) = (group.first(), group.last()) else { continue };
            let mut updated = String::new();
            let mut cursor = first.start;
            for hit in group {
                updated.push_str(&self.buffer.slice(cursor..hit.start));
                updated.push_str(replacement);
                cursor = hit.end;
            }
            let range = first.start..last.end;
            let applied = self.buffer.edit(range.clone(), &updated);
            changes.push(crate::editor::buffer::BufferChange {
                old_range: range,
                new_len: updated.len(),
                revision: self.buffer.revision(),
                origin: self.buffer.shared_writer_id(),
                newline_delta: updated.bytes().filter(|byte| *byte == b'\n').count() as i64
                    - applied.removed.bytes().filter(|byte| *byte == b'\n').count() as i64,
            });
            self.record_buffer_edit(applied);
        }
        if !self.reproject_buffer_changes_regionally(&changes, false, cx) {
            self.rebuild_document_from_buffer(cx);
        }
        self.mark_dirty_written_back(cx);
        self.finalize_pending_undo_capture(cx);
    }

    fn workspace_replace_source(&self, path: &Path, cx: &App) -> Option<WorkspaceReplaceSource> {
        // 分屏的后台标签只同步版本和脏位，正文可能停在上一次切走时。即使本组没开
        // 这个文件，计数和写入也必须取共享正文，并用那一份正文的磁盘版本检查冲突。
        if let Some((buffer, dirty, version, recovery_id)) = self.shared_document_for_open(path, cx) {
            return Some(WorkspaceReplaceSource {
                markdown: buffer.text_snapshot(),
                file_version: version.unwrap_or_default(),
                file_shape: buffer.file_shape(),
                draft_id: dirty.then_some(recovery_id),
            });
        }
        let tab = self.workspace.open_documents.iter().find(|tab| tab.path == path && tab.dirty)?;
        Some(WorkspaceReplaceSource {
            markdown: tab.markdown.clone(),
            file_version: tab.file_version,
            file_shape: tab.file_shape.clone(),
            draft_id: Some(tab.recovery_id),
        })
    }

    pub(crate) fn request_replace_all_matches(&mut self, cx: &mut Context<Self>) {
        if self.is_read_only() {
            return;
        }

        let query = self.workspace.search_query.clone();
        let replacement = self.workspace.replace_query.clone();
        let options = self.search_options();
        let matcher = SearchMatcher::new(&query, options);
        if matcher.is_empty() || matcher.error_message().is_some() {
            return;
        }
        let scope = self.workspace.search_scope;
        let root = self.workspace.root.clone();
        let file_path = self.file_path.clone();
        let match_count = match scope {
            WorkspaceSearchScope::Document => {
                self.document_matches(cx).map_or(0, |hits| replacement_ranges(&hits).count())
            }
            WorkspaceSearchScope::Workspace => {
                let mut total = 0;
                for path in self.workspace_text_files() {
                    if self.file_path.as_ref() == Some(&path) {
                        total += self.document_matches(cx).map_or(0, |hits| replacement_ranges(&hits).count());
                        continue;
                    }
                    if let Some(source) = self.workspace_replace_source(&path, cx) {
                        total += count_matches_in_source(&source.markdown, &matcher);
                    } else if let Some(source) = cached_file_source(&path) {
                        total += count_matches_in_source(&source, &matcher);
                    } else {
                        eprintln!("统计替换匹配失败（{}）：无法读取", path.display());
                    }
                }
                total
            }
        };
        let strings = cx.global::<I18nManager>().strings();
        let detail = strings
            .search_replace_all_confirm
            .replace("{n}", &match_count.to_string())
            .replace("{replacement}", &replacement)
            .replace("{query}", &query);
        self.show_modal(
            ModalSpec {
                title: strings.search_replace_all.clone().into(),
                detail: Some(detail.into()),
                buttons: vec![
                    strings.preferences_cancel.clone().into(),
                    strings.search_replace_confirm_action.clone().into(),
                ],
                default_index: 0,
                cancel_index: 0,
            },
            move |choice, editor, window, cx| {
                if choice != 1 {
                    return;
                }
                // 确认只授权弹窗中展示的操作，切换文档或搜索条件后不能沿用旧授权。
                if editor.workspace.search_scope != scope
                    || editor.workspace.search_query != query
                    || editor.workspace.replace_query != replacement
                    || editor.search_options() != options
                    || editor.workspace.root != root
                    || editor.file_path != file_path
                {
                    return;
                }
                match scope {
                    WorkspaceSearchScope::Document => {
                        editor.replace_all_document_matches(window, cx);
                    }
                    WorkspaceSearchScope::Workspace => {
                        editor.replace_all_workspace_matches(window, cx);
                    }
                }
                editor.schedule_workspace_search(cx);
                cx.notify();
            },
            cx,
        );
    }

    /// 当前文档保留待保存状态。其余已打开的文件写入成功后再同步各组，避免失败时改掉草稿。
    pub(crate) fn replace_all_workspace_matches(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        if self.is_read_only() {
            return 0;
        }

        let matcher = SearchMatcher::new(&self.workspace.search_query, self.search_options());
        let replacement = self.workspace.replace_query.clone();
        let active_path = self.file_path.clone();

        let files = self.workspace_text_files();
        let mut total = 0usize;
        let mut changed_paths = Vec::new();
        // 没有打开标签的文件整批交给后台：读盘、整文替换、原子写盘都不该压在
        // 确认弹窗的回调里（大 vault 上会冻结数秒）。结果回主线程再记历史/刷新。
        let mut failures = Vec::new();
        let mut background_jobs: Vec<std::path::PathBuf> = Vec::new();
        for path in files {
            if Some(&path) == active_path.as_ref() {
                // The active document goes through the live editor path so the
                // change is undoable and stays in sync with the block model.
                total += self.replace_all_document_matches(window, cx);
                continue;
            }
            let source = match self.workspace_replace_source(&path, cx) {
                Some(source) => source,
                None if !self.workspace.open_documents.iter().any(|tab| tab.path == path) => {
                    background_jobs.push(path);
                    continue;
                }
                None => match crate::editor::encoding::load_document(&path) {
                    Ok(document) => WorkspaceReplaceSource {
                        markdown: document.text.into(),
                        file_version: DiskVersion::of(&document.raw),
                        file_shape: None,
                        draft_id: None,
                    },
                    Err(error) => {
                        let detail = format!("无法读取「{}」：{error}", path.display());
                        failures.push(WorkspaceReplaceOutcome::Failed { detail });
                        continue;
                    }
                },
            };
            let updated = replace_in_source(&source.markdown, &matcher, &replacement);
            if updated == *source.markdown {
                continue;
            }
            let mut file_shape = source.file_shape;
            if let Some(shape) = file_shape.as_mut().filter(|shape| shape.has_mixed_line_endings()) {
                shape.align_line_endings(&source.markdown, &crate::editor::encoding::normalize_document_text(&updated));
            }
            match crate::editor::persistence::write_versioned_tab(&path, &updated, source.file_version, file_shape.as_ref()) {
                Err(error) if crate::editor::persistence::is_external_change(&error) => {
                    failures.push(WorkspaceReplaceOutcome::Conflict { path, detail: error.to_string() });
                }
                Ok(bytes) => {
                    self.record_saved_history(&path, &bytes, crate::config::file_history::HistorySource::Manual, cx);
                    changed_paths.push(path.clone());
                    let hits = matcher.find_all_in_text(&source.markdown);
                    let ranges = replacement_ranges(&hits).collect::<Vec<_>>();
                    total += ranges.len();
                    self.publish_workspace_replacement(&path, updated, file_shape, DiskVersion::of(&bytes), &ranges, cx);
                    if let Some(id) = source.draft_id
                        && let Err(error) = crate::config::remove_recovery_snapshot(id)
                    {
                        eprintln!("无法移除已替换文件的恢复快照：{error}");
                    }
                }
                Err(error) => {
                    let detail = format!("无法写入「{}」：{error}", path.display());
                    failures.push(WorkspaceReplaceOutcome::Failed { detail });
                }
            }
        }
        // 已打开文件的错误立即可见。后台返回时只合并仍在显示的本批提示。
        let first_modal = if failures.is_empty() {
            None
        } else {
            self.apply_workspace_replace_outcomes(failures.clone(), cx);
            self.current_modal_id()
        };
        if !background_jobs.is_empty() {
            let weak_editor = cx.entity().downgrade();
            cx.spawn(
                async move |_this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let worker = cx.background_executor().spawn(async move {
                        background_jobs
                            .into_iter()
                            .map(|path| {
                                Self::replace_workspace_file_on_disk(&path, &matcher, &replacement)
                            })
                            .collect::<Vec<_>>()
                    });
                    let outcomes = worker.await;
                    if let Err(error) = weak_editor.update(cx, |editor, cx| {
                        if first_modal.is_some() && first_modal == editor.current_modal_id()
                            && outcomes.iter().any(|outcome| matches!(outcome,
                                WorkspaceReplaceOutcome::Failed { .. } | WorkspaceReplaceOutcome::Conflict { .. }))
                        {
                            failures.extend(outcomes);
                            editor.apply_workspace_replace_outcomes(failures, cx);
                        } else {
                            editor.apply_workspace_replace_outcomes(outcomes, cx);
                        }
                    }) {
                        eprintln!("工作区替换的后台结果无人接收：{error}");
                    }
                },
            )
            .detach();
        }
        if total > 0 {
            self.refresh_workspace_paths(&changed_paths, cx);
            self.refresh_workspace_file_consumers(cx);
        }
        total
    }

    /// 后台替换一个磁盘文件：读盘、替换、按刚读到的版本原子写盘。
    /// 只做 IO 与纯计算，不碰任何实体；结果回 UI 线程统一入账。
    fn replace_workspace_file_on_disk(
        path: &std::path::Path,
        matcher: &SearchMatcher,
        replacement: &str,
    ) -> WorkspaceReplaceOutcome {
        let (source, expected_version) = match crate::editor::encoding::load_document(path) {
            Ok(document) => (document.text, DiskVersion::of(&document.raw)),
            Err(error) => {
                return WorkspaceReplaceOutcome::Failed {
                    detail: format!("无法读取「{}」：{error}", path.display()),
                };
            }
        };
        let updated = replace_in_source(&source, matcher, replacement);
        if updated == source {
            return WorkspaceReplaceOutcome::Skipped;
        }
        match crate::editor::persistence::write_versioned_tab(path, &updated, expected_version, None) {
            Err(error) if crate::editor::persistence::is_external_change(&error) => WorkspaceReplaceOutcome::Conflict {
                path: path.to_path_buf(),
                detail: error.to_string(),
            },
            Ok(bytes) => WorkspaceReplaceOutcome::Written {
                path: path.to_path_buf(),
                bytes,
                replaced: count_matches_in_source(&source, matcher),
            },
            Err(error) => WorkspaceReplaceOutcome::Failed {
                detail: format!("无法写入「{}」：{error}", path.display()),
            },
        }
    }

    /// 后台替换的结果回主线程统一入账：写成功的记历史并刷新树/消费者，
    /// 冲突与失败仍走既有的上报通道。
    fn apply_workspace_replace_outcomes(
        &mut self,
        outcomes: Vec<WorkspaceReplaceOutcome>,
        cx: &mut Context<Self>,
    ) {
        let mut changed_paths = Vec::new();
        let mut total = 0usize;
        let mut conflict = None;
        let mut details = Vec::new();
        for outcome in outcomes {
            match outcome {
                WorkspaceReplaceOutcome::Skipped => {}
                WorkspaceReplaceOutcome::Written {
                    path,
                    bytes,
                    replaced,
                } => {
                    self.record_saved_history(
                        &path,
                        &bytes,
                        crate::config::file_history::HistorySource::Manual,
                        cx,
                    );
                    changed_paths.push(path);
                    total += replaced;
                }
                WorkspaceReplaceOutcome::Conflict { path, detail } => {
                    if conflict.is_none() {
                        conflict = Some((path, detail));
                    } else {
                        details.push(format!("「{}」：{detail}", path.display()));
                    }
                }
                WorkspaceReplaceOutcome::Failed { detail } => details.push(detail),
            }
        }
        let detail = details.join("\n");
        if let Some((path, error)) = conflict {
            self.report_conflict_with_other_failures(path, error, &detail, cx);
        } else if !detail.is_empty() {
            self.report_workspace_file_error(detail.clone(), cx);
            self.show_message_modal("替换失败", detail, cx);
        }
        if total > 0 {
            self.refresh_workspace_paths(&changed_paths, cx);
            self.refresh_workspace_file_consumers(cx);
            self.schedule_workspace_search(cx);
            cx.notify();
        }
    }
}

/// `Skipped` 表示没有命中、不需要写盘。
#[derive(Clone)]
enum WorkspaceReplaceOutcome {
    Skipped,
    Written {
        path: std::path::PathBuf,
        bytes: Vec<u8>,
        replaced: usize,
    },
    Conflict {
        path: std::path::PathBuf,
        detail: String,
    },
    Failed {
        detail: String,
    },
}


#[cfg(test)]
mod staged_replace_tests {
    use super::{Editor, SearchMatcher, SearchOptions, WorkspaceReplaceOutcome};

    #[gpui::test]
    fn priority_replace_keeps_conflict_actions(cx: &mut gpui::TestAppContext) {
        crate::editor::tests::common::init_editor_test_app(cx);
        let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "正文".into(), None));
        editor.update(cx, |editor, cx| {
            editor.apply_workspace_replace_outcomes(vec![
                WorkspaceReplaceOutcome::Conflict { path: "冲突.md".into(), detail: "外部修改".into() },
                WorkspaceReplaceOutcome::Failed { detail: "失败.md 无法写入".into() },
            ], cx);
            let modal = editor.modal_spec().unwrap();
            assert_eq!(modal.buttons.len(), 3);
            let detail = modal.detail.as_ref().unwrap();
            assert!(detail.contains("冲突.md") && detail.contains("失败.md"));
        });
    }

    #[test]
    fn audit_disk_replace_detects_external_write_after_staging() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&root).unwrap();
        let _config = crate::config::override_test_config_root(root.join("config"));
        let path = root.join("文章.md");
        std::fs::write(&path, "我的正文").unwrap();
        crate::editor::persistence::EXTERNAL_WRITE_AFTER_STAGE.set(Some(path.clone()));
        let matcher = SearchMatcher::new("正文", SearchOptions::default());
        let outcome = Editor::replace_workspace_file_on_disk(&path, &matcher, "新稿");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "外部新版");
        assert!(matches!(outcome, WorkspaceReplaceOutcome::Conflict { .. }));
        std::fs::remove_dir_all(root).unwrap();
    }
}
