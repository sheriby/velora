//! vim 命令行：`:` 命令与 `/` 搜索浮层，及 n/N/*/#/:nohl/:s 的执行。
//!
//! 浮层复用命令面板的输入组件（gpui-kit `InputState`），Enter/Esc 由外层
//! 容器（overlays 渲染处）捕获。搜索走应用自己的文档命中表（`workspace`
//! 的搜索状态 + `find_next_document_match`），高亮与跳转因此与 ⌘F 同源。
//! `:s` 按 Rust regex 语法解释模式（vim 的 `\(` 反向分组建议直接写 `(`
//! 分组），范围替换一次算完后经 `write_back_cross_block_source_edit` 落笔。

use gpui::*;

use gpui_kit::component::{ActiveTheme as _, input::Input};

use crate::editor::Editor;
use crate::editor::workspace::{SearchOptions, TabCloseMode, WorkspaceSearchScope, is_blank_search_query};

use super::motion::{prev_grapheme_start, VimPosition};
use super::{VimMode, VimSearchState, VisualKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CmdlineKind {
    /// `:` 普通命令。
    Command,
    /// 可视模式进入的 `:`（预填 `'<,'>`）。
    VisualCommand,
    /// `/` 正向、`?` 反向搜索。
    Search { reverse: bool },
}

/// 命令行浮层状态。
#[derive(Clone)]
pub(crate) struct VimCommandLine {
    pub kind: CmdlineKind,
    pub input: Entity<gpui_kit::component::input::InputState>,
}

impl Editor {
    /// 打开命令行（`:` / `/`）。
    pub(super) fn vim_open_cmdline_inner(
        &mut self,
        kind: CmdlineKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            let mut state = gpui_kit::component::input::InputState::new(window, cx);
            let prefill = match kind {
                CmdlineKind::Command => ":",
                CmdlineKind::VisualCommand => ":'<,'>",
                CmdlineKind::Search { reverse } => if reverse { "?" } else { "/" },
            };
            state.set_value(prefill.to_string(), window, cx);
            state
        });
        let focus = input.read(cx).focus_handle(cx);
        self.vim.cmdline = Some(VimCommandLine { kind, input });
        self.vim.history_index = None;
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn vim_close_cmdline_inner(&mut self, cx: &mut Context<Self>) {
        if self.vim.cmdline.take().is_some() {
            self.restore_focus_after_overlay(cx);
            cx.notify();
        }
    }

    /// 命令行只在输入框持焦时停留并接管按键：点了正文或别的窗口就要
    /// 收起。旧写法只由 Enter/Esc 清除，失焦后浮层还挂在底部并继续吃键。
    pub(crate) fn vim_close_cmdline_if_blurred(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.vim.cmdline.clone() else {
            return;
        };
        if !window.is_window_active() {
            // 整扇窗口不是当前应用（切去别的程序）不算离开命令行，回来还得能用。
            return;
        }
        let focused = state
            .input
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx);
        if !focused {
            self.vim_close_cmdline_inner(cx);
        }
    }

    /// Enter：提交命令行。
    /// 记下这一句：`:` 与 `/` 各存一份历史（Vim 也分开），空串与重复的末条不记。
    fn vim_record_cmdline_history(
        &mut self,
        kind: CmdlineKind,
        entry: &str,
    ) {
        let history = match kind {
            CmdlineKind::Search { .. } => &mut self.vim.search_history,
            CmdlineKind::Command | CmdlineKind::VisualCommand => &mut self.vim.command_history,
        };
        if !is_blank_search_query(entry) && history.last().map(String::as_str) != Some(entry) {
            history.push(entry.to_string());
            if history.len() > 100 {
                history.remove(0);
            }
        }
        self.vim.history_index = None;
    }

    /// ↑/↓ 在命令行里回溯历史：整行换成提示符 + 历史条目，光标位置交给输入框。
    fn vim_recall_cmdline_history(
        &mut self,
        state: &VimCommandLine,
        going_back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let history: Vec<String> = match state.kind {
            CmdlineKind::Search { .. } => self.vim.search_history.clone(),
            CmdlineKind::Command | CmdlineKind::VisualCommand => {
                self.vim.command_history.clone()
            }
        };
        if history.is_empty() {
            return false;
        }
        let last = history.len() - 1;
        let position = match self.vim.history_index {
            Some(index) if going_back => index.saturating_sub(1),
            Some(index) => (index + 1).min(last),
            None => last,
        };
        self.vim.history_index = Some(position);
        let prefix = match state.kind {
            CmdlineKind::Command => ":",
            CmdlineKind::VisualCommand => ":'<,'>",
            CmdlineKind::Search { reverse } => {
                if reverse {
                    "?"
                } else {
                    "/"
                }
            }
        };
        let value = format!("{prefix}{}", history[position]);
        state.input.update(cx, |input, cx| {
            input.set_value(value, window, cx);
        });
        true
    }

    pub(super) fn vim_commit_cmdline_inner(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.vim.cmdline.clone() else { return };
        let raw = state.input.read(cx).value();
        let entry = match state.kind {
            CmdlineKind::Search { .. } => raw.trim_start_matches(['/', '?']),
            CmdlineKind::Command => raw.trim_start_matches(':').trim(),
            CmdlineKind::VisualCommand => raw.trim_start_matches(":'<,'>").trim(),
        };
        self.vim_record_cmdline_history(state.kind, entry);
        self.vim_close_cmdline_inner(cx);
        match state.kind {
            CmdlineKind::Search { reverse } => {
                self.vim_execute_search(entry, reverse, false, cx);
            }
            CmdlineKind::Command | CmdlineKind::VisualCommand => {
                // 可视 `:` 的范围按 vim 的 `<`/`>` 行界扩展；命令执行前
                // 先收选区，避免执行器把选区当成普通移动的起点。
                let visual_range = if matches!(state.kind, CmdlineKind::VisualCommand) {
                    let range = self.capture_source_selection_snapshot(cx).range;
                    let lines = if range.is_empty() {
                        None
                    } else {
                        // V 行选区含行尾换行，独占终点可能已在下一块开头。标题等块的
                        // 可见偏移 0 在隐藏标记之后，必须先退到原文块首，再取末个选中字节。
                        let end = if matches!(self.vim.mode, VimMode::Visual(VisualKind::Line)) {
                            self.cross_block_selection
                                .filter(|selection| selection.focus.offset == 0)
                                .and_then(|selection| self.block_source_range(selection.focus.entity_id, cx))
                                .map_or(range.end, |span| span.start)
                                .saturating_sub(1)
                        } else {
                            range.end
                        };
                        Some((
                            self.vim_line_at_offset(range.start),
                            self.vim_line_at_offset(end),
                        ))
                    };
                    if matches!(self.vim.mode, super::VimMode::Visual(_)) {
                        super::visual::vim_exit_visual(self, cx);
                    }
                    lines
                } else {
                    None
                };
                self.vim_execute_command(&raw, visual_range, window, cx);
            }
        }
    }

    fn vim_execute_search(
        &mut self,
        query: &str,
        reverse: bool,
        whole_word: bool,
        cx: &mut Context<Self>,
    ) {
        if is_blank_search_query(query) {
            return;
        }
        self.vim.last_search = Some(VimSearchState {
            query: query.to_string(),
            reverse,
            whole_word,
        });
        self.vim.hlsearch = true;
        self.vim_apply_search_query(query, whole_word, cx);
        self.vim_push_jump_before_leaving(cx);
        self.find_next_document_match(reverse, cx);
    }

    fn vim_search_options(whole_word: bool) -> SearchOptions {
        // vim 的 `/` 是字面量查找：不跟面板的正则/模糊开关走，否则同一句查询
        // 的结果随无关面板状态漂移。大小写按 vim 的 ignorecase 默认（区分）。
        // 面板开关由这里一并写下，面板显示的口径与命中表永远是同一份。
        SearchOptions {
            match_case: true,
            whole_word,
            use_regex: false,
            fuzzy: false,
        }
    }

    pub(super) fn vim_apply_search_query(
        &mut self,
        query: &str,
        whole_word: bool,
        cx: &mut Context<Self>,
    ) {
        self.apply_search_options(Self::vim_search_options(whole_word));
        // 查询与范围每次都按 vim 的意图写定：只在「与面板不同」时才写的话，
        // 面板刚把工作区范围留着、查询串又恰好相同，这次 `/` 会搜成全库。
        self.workspace.search_query = query.to_string();
        self.workspace.search_scope = WorkspaceSearchScope::Document;
        self.schedule_workspace_search(cx);
    }

    /// 查询、选项与缓冲区代次都对得上现有命中表时不再重新调度整篇搜索：
    /// 连续按 n / gn 每键重新搜索一遍是纯重复。
    fn vim_ensure_search_applied(&mut self, query: &str, whole_word: bool, cx: &mut Context<Self>) {
        let options = Self::vim_search_options(whole_word);
        // 防抖期间面板可能已写入新查询，旧表仍匹配上次的 Vim 查询。
        if self.workspace.search_scope == WorkspaceSearchScope::Document
            && self.workspace.search_query == query
            && self.search_options() == options
            && self.workspace.document_match_table_matches(self.buffer.identity(), query, options)
        {
            return;
        }
        self.vim_apply_search_query(query, whole_word, cx);
    }

    pub(super) fn vim_search_next_inner(&mut self, opposite: bool, cx: &mut Context<Self>) {
        let Some(search) = self.vim.last_search.clone() else {
            return;
        };
        self.vim_ensure_search_applied(&search.query, search.whole_word, cx);
        let reverse = search.reverse != opposite;
        self.vim_push_jump_before_leaving(cx);
        self.find_next_document_match(reverse, cx);
    }

    pub(super) fn vim_search_word_inner(
        &mut self,
        reverse: bool,
        whole_word: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entities = self.vim_navigation_entities(cx);
        let Some(cursor) = self.vim_current_position(&entities, cx) else { return };
        let text = entities
            .get(cursor.block_index)
            .map(|entity| entity.read(cx).display_text().to_string())
            .unwrap_or_default();
        // 光标所在词（vim 词类）：向两侧扩展。
        let class = |offset: usize| -> u8 {
            let ch = text[offset..].chars().next().unwrap_or(' ');
            if ch.is_whitespace() {
                0
            } else if ch.is_alphanumeric() || ch == '_' {
                1
            } else {
                2
            }
        };
        if cursor.offset >= text.len() {
            return;
        }
        let current_class = class(cursor.offset);
        if current_class == 0 {
            return;
        }
        let mut start = cursor.offset;
        while start > 0 && text[..start].chars().next_back().is_some_and(|ch| {
            let c = if ch.is_whitespace() { 0 } else if ch.is_alphanumeric() || ch == '_' { 1 } else { 2 };
            c == current_class
        }) {
            start -= text[..start].chars().next_back().map_or(1, |ch| ch.len_utf8());
        }
        let mut end = cursor.offset;
        while end < text.len() {
            let ch = text[end..].chars().next().unwrap_or(' ');
            let c = if ch.is_whitespace() { 0 } else if ch.is_alphanumeric() || ch == '_' { 1 } else { 2 };
            if c != current_class {
                break;
            }
            end += ch.len_utf8();
        }
        let word = text[start..end].to_string();
        if word.is_empty() {
            return;
        }
        // 应用查找直接收原词：整词与否交给 SearchOptions，标点不再手工转义。
        self.vim_execute_search(&word, reverse, whole_word, cx);
        // `/` 的首次命中就是第一处；`*`/`#` 要从光标所在词之后算起。命中表导航
        // 以活动区间为准（首次为空 → 第一处），再前进一格即跳过当前词。
        self.find_next_document_match(reverse, cx);
        let _ = window;
    }

    /// gn/gN 的命中区间：当前命中优先，否则按方向找下一处。命中表按当前
    /// 缓冲区版本重算，编辑后不会沿用旧的活动区间。
    pub(super) fn vim_search_match_range_inner(
        &mut self,
        reverse: bool,
        cx: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        let search = self.vim.last_search.clone()?;
        self.vim_ensure_search_applied(&search.query, search.whole_word, cx);
        let hits = self.document_matches(cx)?;
        if hits.is_empty() {
            return None;
        }
        let cursor = self.capture_source_selection_snapshot(cx).range.start;
        let current = hits
            .iter()
            .enumerate()
            .find(|(_, hit)| hit.range.start <= cursor && cursor < hit.range.end);
        let (index, range) = if let Some((index, hit)) = current {
            (index, hit.range.clone())
        } else {
            let index = if reverse {
                hits.iter()
                    .rposition(|hit| hit.range.end <= cursor)
                    .unwrap_or(hits.len() - 1)
            } else {
                hits.iter()
                    .position(|hit| hit.range.start >= cursor)
                    .unwrap_or(0)
            };
            (index, hits[index].range.clone())
        };
        self.workspace.document_active_index = Some(index);
        self.workspace.document_active_range = Some(range.clone());
        self.jump_to_document_search_range(range.clone(), cx);
        Some(range)
    }

    /// 搜索命中的 vim 区间。应用查找落点会把终点少算一字素，这里按块的
    /// 源码映射把命中字节区间换算成显示偏移，不读落点选区。
    pub(super) fn vim_search_match_vim_range_inner(
        &mut self,
        reverse: bool,
        cx: &mut Context<Self>,
    ) -> Option<super::operate::VimRange> {
        let buffer_range = self.vim_search_match_range_inner(reverse, cx)?;
        let entities = self.vim_navigation_entities(cx);
        let active_id = self.active_entity_id?;
        let index = entities
            .iter()
            .position(|entity| entity.entity_id() == active_id)?;
        let mapping = self.source_mapping_for_entity(active_id, cx)?;
        if buffer_range.start < mapping.full_source_range.start
            || buffer_range.end > mapping.full_source_range.end
        {
            return None;
        }
        let base = mapping.full_source_range.start;
        let start = mapping
            .source_to_content
            .get(buffer_range.start - base)
            .copied()?;
        let end = mapping
            .source_to_content
            .get(buffer_range.end - base)
            .copied()?;
        if start >= end {
            return None;
        }
        Some(super::operate::VimRange {
            start: VimPosition { block_index: index, offset: start },
            end: VimPosition { block_index: index, offset: end },
            linewise: false,
        })
    }

    /// gn/gN：把当前/下一处搜索命中变成字符可视选区。
    pub(super) fn vim_select_search_match_inner(
        &mut self,
        reverse: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(range) = self.vim_search_match_vim_range_inner(reverse, cx) else {
            return;
        };
        let entities = self.vim_navigation_entities(cx);
        let Some(block) = entities.get(range.start.block_index) else {
            return;
        };
        let text = block.read(cx).display_text().to_string();
        let focus = prev_grapheme_start(&text, range.end.offset).unwrap_or(range.start.offset);
        self.vim.visual_anchor = Some(range.start);
        self.vim_enter_mode(VimMode::Visual(VisualKind::Char), cx);
        self.vim_set_cursor(
            &entities,
            VimPosition { block_index: range.start.block_index, offset: focus },
            cx,
        );
        self.vim_refresh_visual_selection(cx);
    }

    pub(super) fn vim_clear_search_highlight_inner(&mut self, cx: &mut Context<Self>) {
        self.vim.hlsearch = false;
        self.workspace.document_active_range = None;
        self.workspace.document_active_index = None;
        self.sync_document_search_highlights(cx);
        cx.notify();
    }

    // ---- `:` 命令 ----

    fn vim_line_at_offset(&self, offset: usize) -> usize {
        // 文件末尾的换行不单独占一行，末字也可能是多字节字符。
        let last_byte = self.buffer.byte_len().saturating_sub(1);
        self.buffer.line_of(self.buffer.floor_char_boundary(offset.min(last_byte)))
    }

    fn vim_execute_command(
        &mut self,
        raw: &str,
        visual_range: Option<(usize, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = raw.trim();
        let line = raw.strip_prefix(':').unwrap_or(raw).trim_start();
        let command = if let Some(rest) = line.strip_prefix("'<,'>").or_else(|| line.strip_prefix("'<, '>")) {
            // 手输或从历史取出的标记可能没有对应的选区，不能退成无范围的保存或退出。
            if visual_range.is_none() {
                self.show_message_modal("vim", format!("E16：选区范围无效，未执行 :{line}。"), cx);
                return;
            }
            rest.trim_start()
        } else {
            line
        };
        if command.is_empty() {
            return;
        }
        // `:N` 跳到第 N 行（1 基），光标落在行首。
        if let Ok(line_number) = command.parse::<usize>() {
            let line_index = line_number
                .saturating_sub(1)
                .min(self.buffer.line_count().saturating_sub(1));
            let start = self.buffer.line_start(line_index);
            self.apply_selection_snapshot_in_current_mode(
                &crate::editor::UndoSelectionSnapshot { range: start..start, reversed: false },
                cx,
            );
            return;
        }
        // 拆范围与命令体；手写范围优先，`'<,'>` 回落到可视选区所在行。
        let selection = self.capture_source_selection_snapshot(cx);
        let current_line = self.vim_line_at_offset(selection.range.start);
        let (range, body) = Self::vim_split_cmdline_range(command, current_line);
        let range = range.or(visual_range);
        let body = body.trim();
        match body {
            "w" | "write" | "wq" | "x" => {
                if let Some((first, last)) = range {
                    let last_line = self.vim_line_at_offset(self.buffer.byte_len());
                    let Some((first, last)) = resolve_ex_range((first, last), last_line) else {
                        self.show_message_modal("vim", format!("E16：范围无效，未执行 :{line}。"), cx);
                        return;
                    };
                    if first != 0 || last != last_line {
                        self.show_message_modal(
                            "vim",
                            format!("E140：:{line} 只指定了部分行，未写入文件。可用 :w 保存全文。"),
                            cx,
                        );
                        return;
                    }
                }
                if matches!(body, "wq" | "x") {
                    self.vim_close_current_tab(TabCloseMode::Save, window, cx);
                } else {
                    self.request_save_document(cx);
                }
            }
            "q" | "quit" | "q!" | "quit!" => {
                // quit 的地址指向窗口。只有当前窗口能直接交给当前标签的关闭流程。
                let address = line.strip_suffix(body).unwrap_or_default().trim();
                let single_window = self.split_parent.is_none() && self.split_workspace.is_none();
                let current_window = address == "." || (single_window && matches!(address, "1" | "$"));
                if range.is_some() && !current_window {
                    self.show_message_modal("vim", format!("E16：无法确定目标窗口，未执行 :{line}。"), cx);
                    return;
                }
                let mode = if body.ends_with('!') { TabCloseMode::Discard } else { TabCloseMode::Confirm };
                self.vim_close_current_tab(mode, window, cx);
            }
            "nohl" | "noh" | "nohlsearch" => self.vim_clear_search_highlight_inner(cx),
            // 冒号行也接受命令注册表里的 id，与命令面板共享同一份命令。
            body if range.is_none() && crate::commands::command_by_id(body).is_some() => {
                self.vim_execute_app_command(body, window, cx);
            }
            _ if let Some(substitution) = body.strip_prefix('s')
                && substitution.starts_with(|character: char| !character.is_alphanumeric() && !character.is_whitespace()) =>
            {
                self.vim_execute_substitute(range.unwrap_or((current_line, current_line)), substitution, cx);
            }
            _ if body.contains(char::is_whitespace) => {
                self.show_message_modal("vim", format!("E488：暂不支持这些参数，未执行 :{line}。"), cx);
            }
            _ => {
                // 与 vim 一致的可见回显：未支持的命令不能无声丢弃。
                self.show_message_modal(
                    "vim",
                    format!("E492: Not an editor command: {line}"),
                    cx,
                );
            }
        }
    }

    /// 范围前缀（% / N / N,M / . / $）→ (None|Some((start_line, end_line)), 命令体)。
    fn vim_split_cmdline_range(line: &str, current_line: usize) -> (Option<(usize, usize)>, &str) {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix('%') {
            return (Some((0, usize::MAX)), rest);
        }
        fn parse_address(input: &str, current_line: usize) -> Option<(usize, &str)> {
            let (address, rest) = input.split_at(input.find(|ch: char| !ch.is_ascii_digit()).unwrap_or(input.len()));
            if !address.is_empty() {
                return Some((address.parse::<usize>().ok()?.saturating_sub(1), rest));
            }
            if let Some(rest) = input.strip_prefix('.') {
                return Some((current_line, rest));
            }
            input.strip_prefix('$').map(|rest| (usize::MAX, rest))
        }
        let Some((first, rest)) = parse_address(trimmed, current_line) else {
            return (None, trimmed);
        };
        if let Some(rest) = rest.trim_start().strip_prefix(',') {
            let Some((last, rest)) = parse_address(rest.trim_start(), current_line) else {
                return (None, trimmed);
            };
            (Some((first, last)), rest.trim_start())
        } else {
            (Some((first, first)), rest.trim_start())
        }
    }

    fn vim_close_current_tab(
        &mut self,
        mode: TabCloseMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self.active_tab_path().cloned() {
            self.close_workspace_tabs_with(&[path], mode, window, cx);
            return;
        }
        // 独立草稿尚无标签，保存路径由异步另存流程决定。
        match mode {
            TabCloseMode::Save => self.request_save_document(cx),
            TabCloseMode::Confirm => self.request_close_current_window(window, cx),
            TabCloseMode::Discard => {
                self.document_dirty = false;
                self.request_close_current_window(window, cx);
            }
        }
    }

    /// `:s/{pat}/{rep}/{flags}`：范围内正则替换，一次成型后走缓冲区写回。
    fn vim_execute_substitute(
        &mut self,
        range: (usize, usize),
        body: &str,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only() {
            return;
        }
        let Some(delimiter) = body.chars().next() else { return };
        let parts: Vec<&str> = split_escaped(&body[delimiter.len_utf8()..], delimiter);
        if parts.len() > 3 {
            self.show_message_modal("vim", format!("E488：替换命令含有多余参数：{body}"), cx);
            return;
        }
        let last_line = self.vim_line_at_offset(self.buffer.byte_len());
        let Some((first, last)) = resolve_ex_range(range, last_line) else {
            self.show_message_modal("vim", "E16：范围无效，未执行替换。", cx);
            return;
        };
        let pattern = parts.first().copied().unwrap_or("");
        let replacement = parts.get(1).copied().unwrap_or("");
        let flags = parts.get(2).copied().unwrap_or("");
        // 只实现了 g/i；其余标志与 `~` 复用上次替换串若静默忽略，用户会以为
        // 确认/大小写语义生效却得到一次性改写，这里显式拒绝并不落笔。
        if flags.contains('c') {
            self.show_message_modal(
                "vim",
                "暂不支持逐处确认（c 标志）".to_string(),
                cx,
            );
            return;
        }
        if flags.chars().any(|flag| !matches!(flag, 'g' | 'i')) {
            self.show_message_modal(
                "vim",
                format!("E488: Trailing characters: {flags}"),
                cx,
            );
            return;
        }
        if replacement == "~" {
            self.show_message_modal(
                "vim",
                "暂不支持 :s 的「~」复用上次替换串".to_string(),
                cx,
            );
            return;
        }
        let global = flags.contains('g');
        let case_insensitive = flags.contains('i');
        let Ok(regex) = regex::RegexBuilder::new(pattern)
            .multi_line(true)
            .case_insensitive(case_insensitive)
            .build()
        else {
            return;
        };
        // vim 的 & 与 \1..\9 展开成交换机位；反向引用交给 Rust 的 ${n} 写法。
        let replacement = vim_replacement_to_expansion(replacement, delimiter);

        let buffer_range = self.buffer.line_start(first)..self.buffer.line_range(last).end;
        let segment = self.buffer.slice(buffer_range.clone());
        let mut replaced = String::with_capacity(segment.len());
        let mut copied_until = 0;
        let mut next_eligible = 0;
        let mut matched = false;
        for captures in regex.captures_iter(&segment) {
            let Some(found) = captures.get(0) else { continue };
            if found.start() < next_eligible {
                continue;
            }
            replaced.push_str(&segment[copied_until..found.start()]);
            captures.expand(&replacement, &mut replaced);
            copied_until = found.end();
            matched = true;
            if !global {
                // 从下一行继续找首个匹配，显式跨换行的正则仍可一次消费多行。
                let Some(newline) = segment[found.start()..].find('\n') else { break };
                next_eligible = found.start() + newline + 1;
            }
        }
        if !matched {
            self.show_message_modal("vim", format!("E486: Pattern not found: {pattern}"), cx);
            return;
        }
        replaced.push_str(&segment[copied_until..]);
        if replaced == segment {
            return;
        }
        self.prepare_undo_capture(crate::components::UndoCaptureKind::NonCoalescible, cx);
        self.write_back_cross_block_source_edit(buffer_range.clone(), &replaced, cx);
        self.mark_dirty_written_back(cx);
        self.finalize_pending_undo_capture(cx);
        // 光标落回替换段首。
        self.apply_selection_snapshot_in_current_mode(
            &crate::editor::UndoSelectionSnapshot {
                range: buffer_range.start..buffer_range.start,
                reversed: false,
            },
            cx,
        );
        cx.notify();
    }
}

/// 按分隔符切分，反斜杠转义的分隔符不算。
/// vim 的替换串 → Rust regex 的展开语法：`&` 是整个命中，`\1`..`\9` 是分组，
/// `\&`、`\\`、`\{分隔符}` 是字面量，`\n` 是换行。
///
/// `\u`/`\U`/`\l`/`\L` 的大小写翻转不实现（regex crate 的 expand 没有这个能力），
/// 原样交给展开器，不做猜测。
fn vim_replacement_to_expansion(replacement: &str, delimiter: char) -> String {
    let mut out = String::new();
    let mut characters = replacement.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\\' => match characters.next() {
                Some(digit) if digit.is_ascii_digit() => {
                    out.push('$');
                    out.push('{');
                    out.push(digit);
                    out.push('}');
                }
                Some('n') => out.push('\n'),
                Some('&') => out.push('&'),
                Some('\\') => out.push('\\'),
                Some(other) if other == delimiter => out.push(other),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            },
            '&' => {
                out.push('$');
                out.push('{');
                out.push('0');
                out.push('}');
            }
            other => out.push(other),
        }
    }
    out
}

fn resolve_ex_range((first, last): (usize, usize), last_line: usize) -> Option<(usize, usize)> {
    let resolve = |address| if address == usize::MAX { last_line } else { address };
    let (first, last) = (resolve(first), resolve(last));
    (first <= last && last <= last_line).then_some((first, last))
}

fn split_escaped(text: &str, delimiter: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == delimiter {
            parts.push(&text[start..index]);
            start = index + ch.len_utf8();
        }
    }
    parts.push(&text[start..]);
    parts
}

// ---- 模块门面（vim.rs 执行器调用）----

/// 浮层需要 Window 构造输入框：执行器只挂 pending 标记，render 里落地
/// （与公式编辑器同一套「pending + apply」惯例）。
pub(super) fn vim_request_cmdline(editor: &mut Editor, kind: CmdlineKind, cx: &mut Context<Editor>) {
    editor.vim.pending_cmdline = Some(kind);
    cx.notify();
}

/// 命令行浮层（`: ` / `/`）：底部一条输入栏，与 vim 的命令行同位。
/// Enter/Esc 由按键拦截层截获（见 `vim_key_down` 的 cmdline 分支），输入
/// 框自己只管文本。
pub(crate) fn render_vim_cmdline_overlay(
    editor: &mut Editor,
    _window: &mut Window,
    cx: &mut Context<Editor>,
) -> AnyElement {
    let Some(state) = editor.vim.cmdline.clone() else {
        return div().into_any_element();
    };
    let input = state.input.clone();
    div()
        .absolute()
        .bottom_0()
        .left_0()
        .w_full()
        .flex()
        .items_center()
        .px_4()
        .h(px(36.0))
        .bg(cx.theme().background)
        .border_t_1()
        .border_color(cx.theme().border)
        .child(
            Input::new(&input)
                .id("vim-cmdline")
                .appearance(false)
                .p_0(),
        )
        .into_any_element()
}

/// render 期落地命令行浮层。
pub(crate) fn apply_pending_vim_cmdline(
    editor: &mut Editor,
    window: &mut Window,
    cx: &mut Context<Editor>,
) {
    let Some(kind) = editor.vim.pending_cmdline.take() else {
        return;
    };
    editor.vim_open_cmdline_inner(kind, window, cx);
}

pub(super) fn vim_search_word(
    editor: &mut Editor,
    reverse: bool,
    whole_word: bool,
    window: &mut Window,
    cx: &mut Context<Editor>,
) {
    editor.vim_search_word_inner(reverse, whole_word, window, cx);
}

pub(super) fn vim_search_next(
    editor: &mut Editor,
    reverse: bool,
    cx: &mut Context<Editor>,
) {
    editor.vim_search_next_inner(reverse, cx);
}

pub(super) fn vim_select_search_match(
    editor: &mut Editor,
    reverse: bool,
    cx: &mut Context<Editor>,
) {
    editor.vim_select_search_match_inner(reverse, cx);
}

pub(super) fn vim_save_and_close(
    editor: &mut Editor,
    window: &mut Window,
    cx: &mut Context<Editor>,
) {
    editor.vim_close_current_tab(TabCloseMode::Save, window, cx);
}

pub(super) fn vim_close_discarding(
    editor: &mut Editor,
    window: &mut Window,
    cx: &mut Context<Editor>,
) {
    editor.vim_close_current_tab(TabCloseMode::Discard, window, cx);
}

/// 浮层按键：Enter 提交、Esc 关闭。返回 true 表示已消费。
pub(super) fn vim_cmdline_key_down(
    editor: &mut Editor,
    keystroke: &gpui::Keystroke,
    window: &mut Window,
    cx: &mut Context<Editor>,
) -> bool {
    let Some(command_line) = editor.vim.cmdline.clone() else {
        return false;
    };
    let is_commit_or_close = keystroke.key == "enter" || keystroke.key == "escape";
    if is_commit_or_close
        && command_line
            .input
            .update(cx, |input, cx| input.marked_text_range(window, cx).is_some())
    {
        // 组词期间 Enter/Esc 属于输入法：抢下来会把组合中的字连丢掉。
        return false;
    }
    if keystroke.key == "up" || keystroke.key == "down" {
        let going_back = keystroke.key == "up";
        return editor.vim_recall_cmdline_history(&command_line, going_back, window, cx);
    }
    match keystroke.key.as_str() {
        "enter" => {
            editor.vim_commit_cmdline_inner(window, cx);
            true
        }
        "escape" => {
            editor.vim_close_cmdline_inner(cx);
            true
        }
        _ => false,
    }
}
