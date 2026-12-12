//! 工作区双链自动补全。

use std::collections::BinaryHeap;
use std::path::PathBuf;

use gpui::{AnyElement, Window};

use super::Editor;
use crate::theme::Theme;

/// 补全浮层的会话状态：锚定在某个块的某个 `[["` 之后，随编辑实时刷新。
pub(crate) struct WikilinkCompletion {
    pub(crate) block_id: gpui::EntityId,
    /// `[[` 之后第一个字节的偏移（查询串起点）。
    pub(crate) anchor: usize,
    pub(crate) query: String,
    pub(crate) selected: usize,
    pub(crate) results: Vec<PathBuf>,
    /// 浮层上一帧的屏幕区域：编辑器的捕获阶段点击落在其内时不关闭
    /// （行点击确认靠 bubble 阶段的同一次按下）。
    pub(crate) panel_bounds: Option<gpui::Bounds<gpui::Pixels>>,
}

/// 补全列表容量：浮动列表最多 8 行，超出靠继续输入收敛。
const WIKILINK_COMPLETION_LIMIT: usize = 8;

#[cfg(test)]
thread_local! {
    static WIKILINK_RANK_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 双链补全候选排序：前缀命中 > 词边界命中 > 子串命中，同级按文件名。
/// 排序键带上原顺序，使同名候选仍按文件名单顺序显示。只复制最终入选的路径。
fn rank_wikilink_completion<'a>(
    paths: impl Iterator<Item = &'a PathBuf>,
    query_lower: &str,
) -> Vec<PathBuf> {
    let mut top = BinaryHeap::with_capacity(WIKILINK_COMPLETION_LIMIT);
    for (index, path) in paths.enumerate() {
        #[cfg(test)]
        WIKILINK_RANK_CALLS.set(WIKILINK_RANK_CALLS.get() + 1);
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !name.contains(query_lower) {
            continue;
        }
        let stem = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let rank = if query_lower.is_empty() || stem.starts_with(query_lower) {
            0
        } else if stem
            .split(['-', '_', ' ', '.'])
            .any(|part| !part.is_empty() && part.starts_with(query_lower))
        {
            1
        } else {
            2
        };
        let candidate = (rank, name, index, path);
        if top.len() < WIKILINK_COMPLETION_LIMIT {
            top.push(candidate);
        } else if let Some(mut worst) = top.peek_mut()
            && candidate < *worst
        {
            *worst = candidate;
        }
    }
    top.into_sorted_vec().into_iter().map(|(_, _, _, path)| path.clone()).collect()
}

impl Editor {
    /// 块文本变化后刷新 `[[` 补全（`on_block_event` 的 Changed 分支调用）。
    /// 只在 Markdown 文档 + 工作区已打开时生效；无锚点/查询含 `]`/换行
    /// 即关闭。
    pub(crate) fn update_wikilink_completion_for_block(
        &mut self,
        block: &gpui::Entity<super::Block>,
        cx: &mut gpui::Context<Self>,
    ) {
        // 代码文档/降级源码是等宽源码视图，wikilink 不是其语义。
        if self.code_document || self.source_mode_fallback_required || self.workspace.root.is_none()
        {
            return self.close_wikilink_completion(cx);
        }
        let block_ref = block.read(cx);
        let text = block_ref.display_text();
        let up_to = block_ref.cursor_offset().min(text.len());
        let line_start = text[..up_to].rfind('\n').map(|index| index + 1).unwrap_or(0);
        let prefix = &text[line_start..up_to];
        let Some(anchor_rel) = prefix.rfind("[[") else {
            return self.close_wikilink_completion(cx);
        };
        let anchor = line_start + anchor_rel + 2;
        let query = &text[anchor..up_to];
        if query.contains(']') {
            return self.close_wikilink_completion(cx);
        }

        let results = rank_wikilink_completion(self.text_files_on_disk(), &query.to_lowercase());

        let unchanged = self.wikilink_completion.as_ref().is_some_and(|state| {
            state.block_id == block.entity_id()
                && state.anchor == anchor
                && state.query == query
        });
        match self.wikilink_completion.as_mut() {
            Some(state) if unchanged => {
                state.results = results;
                state.selected = state.selected.min(state.results.len().saturating_sub(1));
            }
            _ => {
                self.wikilink_completion = Some(WikilinkCompletion {
                    block_id: block.entity_id(),
                    anchor,
                    query: query.to_string(),
                    selected: 0,
                    results,
                    panel_bounds: None,
                });
            }
        }
        self.ensure_workspace_files_walk(cx);
        cx.notify();
    }

    pub(crate) fn close_wikilink_completion(&mut self, cx: &mut gpui::Context<Self>) {
        if self.wikilink_completion.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn wikilink_completion_is_open(&self) -> bool {
        self.wikilink_completion.is_some()
    }

    /// 补全列表按键处理（intercept_keystrokes 钩子调用，先于 keymap 绑定，
    /// 否则 ↑/↓/Enter 会被焦点块的光标移动与换行绑定消费）。返回是否消费。
    pub(crate) fn wikilink_completion_key_down(
        &mut self,
        keystroke: &gpui::Keystroke,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        if !self.wikilink_completion_is_open() {
            return false;
        }
        match keystroke.key.as_str() {
            "up" => {
                if let Some(state) = self.wikilink_completion.as_mut()
                    && !state.results.is_empty()
                {
                    state.selected =
                        (state.selected + state.results.len() - 1) % state.results.len();
                    cx.notify();
                }
                cx.stop_propagation();
                true
            }
            "down" => {
                if let Some(state) = self.wikilink_completion.as_mut()
                    && !state.results.is_empty()
                {
                    state.selected = (state.selected + 1) % state.results.len();
                    cx.notify();
                }
                cx.stop_propagation();
                true
            }
            "enter" => {
                let has_results = self
                    .wikilink_completion
                    .as_ref()
                    .is_some_and(|state| !state.results.is_empty());
                if !has_results {
                    // 空结果时 Enter 是用户的换行键，不是确认键：关掉浮层但放行，
                    // 别把「[[不存在的名字」之后的换行整个吞掉。
                    self.close_wikilink_completion(cx);
                    return false;
                }
                let selected = self
                    .wikilink_completion
                    .as_ref()
                    .map(|state| state.selected)
                    .unwrap_or(0);
                cx.stop_propagation();
                self.confirm_wikilink_completion(selected, cx);
                true
            }
            "escape" => {
                cx.stop_propagation();
                self.close_wikilink_completion(cx);
                true
            }
            _ => false,
        }
    }

    fn matching_wikilinks(&self, target: &str) -> impl Iterator<Item = &PathBuf> {
        let root = self.workspace_root_path();
        let needle = target.to_lowercase();
        let normalized = needle.replace('\\', "/");
        let has_directory = normalized.contains('/');
        self.text_files_on_disk().filter(move |path| {
            if [path.file_stem(), path.file_name()].into_iter().flatten()
                .any(|name| name.to_string_lossy().to_lowercase() == needle)
            {
                return true;
            }
            if !has_directory {
                return false;
            }
            let Some(relative) = root.and_then(|root| path.strip_prefix(root).ok()) else {
                return false;
            };
            let relative = relative.to_string_lossy().replace('\\', "/").to_lowercase();
            relative == normalized
                || relative.rsplit_once('.').is_some_and(|(stem, _)| stem == normalized)
        })
    }

    pub(super) fn resolve_wikilink(&self, target: &str) -> Option<PathBuf> {
        // 完整相对路径优先，根目录的「报告.md」不能被子目录里同名的文件截走。
        let exact = self.workspace_root_path().map(|root| root.join(target.replace('\\', "/")));
        self.matching_wikilinks(target)
            .min_by_key(|path| Some(*path) != exact.as_ref())
            .cloned()
    }

    pub(crate) fn confirm_wikilink_completion(
        &mut self,
        selected: usize,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(state) = self.wikilink_completion.take() else {
            return;
        };
        let Some(path) = state.results.get(selected) else {
            cx.notify();
            return;
        };
        let mut target = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        // 截断后的八项不足以判重，其他目录或不同扩展名的同名候选可能未显示。
        if self.matching_wikilinks(&target).any(|candidate| candidate != path)
            && let Some(relative) = self.workspace_root_path().and_then(|root| path.strip_prefix(root).ok())
        {
            target = relative.to_string_lossy().replace('\\', "/");
        }
        let Some(block) = self.document.block_entity_by_id(state.block_id) else {
            cx.notify();
            return;
        };
        let end = state.anchor + state.query.len();
        let current = block.read(cx);
        let text = current.display_text();
        if self.active_entity_id != Some(state.block_id)
            || !(state.anchor..=end).contains(&current.cursor_offset())
            || !text.get(..state.anchor).is_some_and(|prefix| prefix.ends_with("[["))
            || text.get(state.anchor..end) != Some(state.query.as_str())
        {
            cx.notify();
            return;
        }
        block.update(cx, |block, block_cx| {
            block.prepare_undo_capture(
                crate::components::UndoCaptureKind::NonCoalescible,
                block_cx,
            );
            block.replace_text_in_visible_range(
                state.anchor..end,
                &format!("{target}]]"),
                None,
                false,
                block_cx,
            );
            block.move_to(state.anchor + target.len() + 2, block_cx);
        });
        cx.notify();
    }

    /// 补全浮层：锚在焦点块光标下方；下方放不下就翻到光标上方，再放不下就压到
    /// 视口内靠滚动看全。布局未跟上（caret 无界）的帧不渲染。
    pub(crate) fn render_wikilink_completion_overlay(
        &mut self,
        theme: &Theme,
        window: &Window,
        cx: &mut gpui::Context<Self>,
    ) -> Option<AnyElement> {
        use gpui::*;
        let state = self.wikilink_completion.as_ref()?;
        let block = self.document.block_entity_by_id(state.block_id)?;
        let caret_bounds = block.read(cx).active_range_or_cursor_bounds()?;
        let viewport = window.viewport_size();
        let margin = px(12.0);
        let row_count = state.results.len();
        let panel_width = px(280.0);
        // 行高 26 + 行间距 2 + 上下内边距各 4：按真实内容高度算，少一行间隙
        // 都会让末行被面板自己的滚动区裁掉。
        let content_height = if row_count == 0 {
            px(8.0)
        } else {
            px(26.0 * row_count as f32 + 2.0 * (row_count - 1) as f32 + 8.0)
        };
        let panel_height = content_height.min((viewport.height - margin * 2.0).max(px(0.0)));
        let left = caret_bounds
            .left()
            .min(viewport.width - panel_width - margin)
            .max(px(0.0));
        let below = caret_bounds.bottom() + px(4.0);
        let above = caret_bounds.top() - px(4.0) - panel_height;
        let top = if below + panel_height + margin <= viewport.height {
            below
        } else if above >= margin {
            above
        } else {
            (viewport.height - panel_height - margin).max(px(0.0))
        };
        let state = self.wikilink_completion.as_mut()?;
        state.panel_bounds = Some(Bounds::new(
            point(left, top),
            size(panel_width, panel_height),
        ));
        let selected = state.selected;
        let result_count = state.results.len();
        let c = &theme.colors;
        let t = &theme.typography;

        let mut rows = Vec::new();
        for (index, path) in self
            .wikilink_completion
            .as_ref()
            .map(|state| state.results.clone())
            .unwrap_or_default()
            .iter()
            .enumerate()
            .take(if result_count > 0 { result_count } else { 0 })
        {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default();
            let dir = path
                .parent()
                .and_then(|parent| parent.file_name())
                .map(|parent| parent.to_string_lossy().to_string());
            let is_selected = index == selected;
            let confirm = cx.listener(move |editor, _event: &MouseDownEvent, _window, cx| {
                editor.confirm_wikilink_completion(index, cx);
            });
            rows.push(
                div()
                    .id(gpui::ElementId::Name(format!("wikilink-entry-{index}").into()))
                    .debug_selector(move || format!("wikilink-entry-{index}"))
                    .h(px(26.0))
                    .w_full()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .bg(if is_selected {
                        c.selection
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .hover(|this| this.bg(c.dialog_secondary_button_hover))
                    .on_mouse_down(MouseButton::Left, confirm)
                    .child(
                        div()
                            .text_size(px(t.dialog_body_size * 0.9))
                            .text_color(c.text_default)
                            .child(name),
                    )
                    .children(dir.map(|dir| {
                        div()
                            .text_size(px(t.dialog_body_size * 0.75))
                            .text_color(c.dialog_muted)
                            .child(dir)
                    })),
            );
        }

        Some(
            div()
                .id("wikilink-completion")
                .debug_selector(|| "wikilink-completion".to_string())
                .absolute()
                .left(left)
                .top(top)
                .w(panel_width)
                .max_h(panel_height)
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .p(px(4.0))
                .rounded(px(8.0))
                .bg(c.dialog_surface)
                .border(px(1.0))
                .border_color(c.dialog_border)
                .shadow_lg()
                .occlude()
                .children(rows)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod ranking_tests {
    use super::rank_wikilink_completion;
    use std::path::PathBuf;

    #[test]
    fn wikilink_completion_ranks_each_candidate_once_and_keeps_stable_ties() {
        let mut paths: Vec<_> = (0..512)
            .map(|index| PathBuf::from(format!("notes-{index}/my-topic.md")))
            .collect();
        paths.push(PathBuf::from("last/topic.md"));
        let expected = std::iter::once(paths.last().unwrap().clone())
            .chain(paths.iter().take(7).cloned())
            .collect::<Vec<_>>();
        super::WIKILINK_RANK_CALLS.set(0);
        let results = rank_wikilink_completion(paths.iter(), "topic");
        assert_eq!(results, expected);
        assert_eq!(super::WIKILINK_RANK_CALLS.get(), 513);
    }

    /// 前缀命中排第一，其次词边界命中，最后才是任意位置的子串；
    /// 同级按文件名。截断发生在排序之后，前缀命中不会被走盘顺序挤掉。
    #[test]
    fn wikilink_completion_ranks_prefix_matches_before_substrings() {
        let paths: Vec<PathBuf> = [
            "zzz-alpha.md",
            "xalpha.md",
            "notes-alpha.md",
            "alpha.md",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect();
        let results = rank_wikilink_completion(paths.iter(), "alpha");
        let names: Vec<&str> = results
            .iter()
            .map(|path| path.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec!["alpha.md", "notes-alpha.md", "zzz-alpha.md", "xalpha.md"]
        );
    }
}
