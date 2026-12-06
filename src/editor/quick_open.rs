//! Quick file switcher (⌘P / roadmap E1): fuzzy-match workspace file names
//! and open the selection in the current window.

use std::collections::BinaryHeap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::*;
use gpui::prelude::FluentBuilder as _;
use gpui_kit::assets::IconName;

use super::Editor;
use crate::i18n::I18nManager;
use gpui_kit::component::{
    ActiveTheme as _, Icon,
    input::{Enter as InputEnter, Escape as InputEscape, Input, InputEvent, InputState},
    list::ListItem,
    scroll::ScrollableElement as _,
    tooltip::Tooltip,
};

#[cfg(test)]
pub(super) mod probe {
    use std::cell::Cell;
    use std::time::Duration;

    #[derive(Clone, Copy, Debug, Default)]
    pub(crate) struct Pass {
        pub(crate) prepare: Duration,
        pub(crate) filter: Duration,
        pub(crate) rank: Duration,
        pub(crate) candidates: usize,
        pub(crate) matched: usize,
    }

    thread_local! {
        pub(crate) static LAST: Cell<Pass> = Cell::new(Pass::default());
    }
}

const QUICK_OPEN_RESULT_LIMIT: usize = 12;

struct QuickOpenCandidate {
    file_index: usize,
    name: Box<str>,
}

pub(in crate::editor) struct QuickOpenSearch {
    candidates: Vec<QuickOpenCandidate>,
    query: String,
    matches: Vec<(usize, usize)>,
}

impl QuickOpenSearch {
    fn new<'a>(paths: impl Iterator<Item = (usize, &'a PathBuf)>) -> Self {
        let candidates = paths.map(|(file_index, path)| QuickOpenCandidate {
            file_index,
            name: path.file_name()
                .map(|name| name.to_string_lossy().to_lowercase())
                .unwrap_or_default()
                .into_boxed_str(),
        }).collect();
        Self { candidates, query: String::new(), matches: Vec::new() }
    }

    fn top_files(&mut self, query: &str) -> Vec<usize> {
        #[cfg(test)]
        let filter_started = std::time::Instant::now();
        let candidates = &self.candidates;
        let match_at = |index| {
            let candidate: &QuickOpenCandidate = candidates.get(index)?;
            fuzzy_first_match_index(&candidate.name, query)
        };
        // 续写子序列只能缩小命中集合。退格、在中途改字和更换文件名单都要回到完整候选。
        let narrows = !self.query.is_empty() && query.starts_with(self.query.as_str());
        #[cfg(test)]
        let visited = if narrows { self.matches.len() } else { candidates.len() };
        if narrows {
            self.matches.retain_mut(|(index, position)| {
                if let Some(first) = match_at(*index) {
                    *position = first;
                    true
                } else {
                    false
                }
            });
        } else {
            self.matches.clear();
            self.matches.extend((0..candidates.len())
                .filter_map(|index| match_at(index).map(|position| (index, position))));
        }
        self.query.clear();
        self.query.push_str(query);
        #[cfg(test)]
        let (filter, rank_started) = (filter_started.elapsed(), std::time::Instant::now());

        // 堆顶是当前最差的一条。路径名单中的原始顺序打破同名同分的平局。
        let mut top = BinaryHeap::with_capacity(QUICK_OPEN_RESULT_LIMIT);
        for &(index, position) in &self.matches {
            let Some(candidate) = candidates.get(index) else { continue; };
            let ranked = (quick_open_rank(&candidate.name, query, position), candidate.file_index);
            if top.len() < QUICK_OPEN_RESULT_LIMIT {
                top.push(ranked);
            } else if let Some(mut worst) = top.peek_mut()
                && ranked < *worst
            {
                *worst = ranked;
            }
        }
        let results = top.into_sorted_vec().into_iter().map(|(_, index)| index).collect();
        #[cfg(test)]
        probe::LAST.set(probe::Pass {
            filter,
            rank: rank_started.elapsed(),
            candidates: visited,
            matched: self.matches.len(),
            ..Default::default()
        });
        results
    }
}

/// Overlay state for the quick switcher. `None` while closed.
pub(in crate::editor) struct QuickOpenState {
    pub(super) query: String,
    pub(super) selected: usize,
    pub(super) results: Vec<PathBuf>,
    pub(super) input: Entity<InputState>,
    scroll: ScrollHandle,
    _subscription: Subscription,
}

impl Editor {
    pub(crate) fn on_quick_open_action(
        &mut self,
        _: &crate::components::QuickOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_quick_open(window, cx);
    }

    /// Top-centered overlay panel: query line + fuzzy result rows.
    pub(super) fn render_quick_open_overlay(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let strings = cx.global::<I18nManager>().strings();
        let placeholder = strings.quick_open_placeholder.clone();
        let no_results = strings.quick_open_no_results.clone();
        let Some(state) = self.quick_open.as_ref() else {
            return div().into_any_element();
        };
        let input = state.input.clone();
        if input.read(cx).presentation().placeholder().as_ref() != placeholder.as_str() {
            input.update(cx, |input, cx| {
                input.set_placeholder(placeholder.clone(), window, cx)
            });
        }
        let mut rows: Vec<AnyElement> = Vec::new();
        let results = &state.results;
        if results.is_empty() {
            rows.push(
                div()
                    .p_3()
                    .text_color(cx.theme().muted_foreground)
                    .child(no_results)
                    .into_any_element(),
            );
        } else {
            for (index, path) in results.iter().enumerate() {
                let selected = index == state.selected;
                let label = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.to_string_lossy().into_owned());
                let directory = path
                    .parent()
                    .map(|parent| {
                        self.workspace_root_path()
                            .and_then(|root| parent.strip_prefix(root).ok())
                            .unwrap_or(parent)
                            .to_string_lossy()
                            .into_owned()
                    })
                    .unwrap_or_default();
                let entry_path = path.clone();
                let full_path = path.to_string_lossy().into_owned();
                rows.push(
                    ListItem::new(Arc::<Path>::from(entry_path.clone()))
                        .accessibility_label(full_path.clone())
                        .role(Role::ListBoxOption)
                        .aria_selected(selected)
                        .selected(selected)
                        .rounded_md()
                        .tooltip(move |window, cx| {
                            Tooltip::new(full_path.clone()).build(window, cx)
                        })
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().min_w_0().truncate().child(label))
                                .when(!directory.is_empty(), |row| {
                                    row.child(
                                        div()
                                            .max_w(relative(0.5))
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(directory),
                                    )
                                }),
                        )
                        .on_click(cx.listener(move |editor, event, window, cx| {
                            editor.quick_open = None;
                            // ⌘P 是「点开看看」：单击开预览标签，双击转固定（与文件树同一判定）。
                            let mode = Self::tree_click_open_mode(event);
                            editor.open_workspace_file_in_mode(
                                entry_path.clone(),
                                mode,
                                window,
                                cx,
                            );
                        }))
                        .into_any_element(),
                );
            }
        }

        div()
            .id("quick-open-overlay")
            .debug_selector(|| "quick-open-overlay".into())
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .occlude()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(64.0))
            .px_4()
            .on_mouse_down(MouseButton::Left, {
                let editor = cx.entity().downgrade();
                move |_, _, cx| {
                    if let Err(error) = editor.update(cx, |editor, cx| editor.close_quick_open(cx))
                    {
                        eprintln!("关闭快速打开面板失败：{error}");
                    }
                }
            })
            .child(
                div()
                    .id("quick-open-panel")
                    .debug_selector(|| "quick-open-panel".into())
                    .w_full()
                    .max_w(px(560.0))
                    .max_h(relative(1.0))
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .bg(cx.theme().popover)
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius_lg)
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .capture_key_down(cx.listener(|editor, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.modifiers != Modifiers::none()
                            || editor.quick_open_is_composing(window, cx)
                        {
                            return;
                        }
                        let delta = match event.keystroke.key.as_str() {
                            "up" => -1,
                            "down" => 1,
                            _ => return,
                        };
                        editor.quick_open_move_selection(delta, cx);
                        cx.stop_propagation();
                    }))
                    .on_action(cx.listener(|editor, _: &InputEnter, window, cx| {
                        if !editor.quick_open_is_composing(window, cx) {
                            editor.quick_open_confirm(window, cx);
                        }
                    }))
                    .on_action(
                        cx.listener(|editor, _: &InputEscape, _, cx| editor.close_quick_open(cx)),
                    )
                    .child(
                        div()
                            .px_3()
                            .flex_shrink_0()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                Input::new(&input)
                                    .id("quick-open-input")
                                    .accessibility_id("quick-open-input")
                                    .aria_label(placeholder)
                                    .prefix(
                                        Icon::new(IconName::Search)
                                            .text_color(cx.theme().muted_foreground),
                                    )
                                    .appearance(false)
                                    .p_0()
                                    .on_paste(move |clipboard, window, cx| {
                                        let Some(text) = clipboard
                                            .text()
                                            .filter(|text| text.contains(['\r', '\n']))
                                        else {
                                            return false;
                                        };
                                        input.update(cx, |input, cx| {
                                            input.replace(
                                                text.replace(['\r', '\n'], " "),
                                                window,
                                                cx,
                                            )
                                        });
                                        true
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id("quick-open-results")
                            .debug_selector(|| "quick-open-results".into())
                            .role(Role::ListBox)
                            .relative()
                            .w_full()
                            .min_h_0()
                            .max_h(rems(18.75))
                            .flex()
                            .flex_col()
                            .p_1()
                            .overflow_y_scroll()
                            .track_scroll(&state.scroll)
                            .children(rows)
                            .vertical_scrollbar(&state.scroll),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn toggle_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quick_open.is_some() {
            self.close_quick_open(cx);
            return;
        }
        // 两个全局浮层互斥：渲染侧是 if/else 互斥，互不关闭的话后开者会变成
        // 「有状态、有焦点、没有 UI」的幽灵浮层，按键全打进看不见的输入框。
        if self.command_palette.is_some() {
            self.close_command_palette(cx);
        }
        self.dismiss_contextual_overlays(cx);
        self.overlay_focus_restore_target = self.focused_edit_target_entity_id(window, cx);
        let input = cx.new(|cx| InputState::new(window, cx));
        let focus = input.read(cx).focus_handle(cx);
        let subscription = cx.subscribe_in(
            &input,
            window,
            |editor, source, event: &InputEvent, window, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let value = source.read(cx).value().to_string();
                let composing = source.update(cx, |input, cx| {
                    input.marked_text_range(window, cx).is_some()
                });
                let Some(state) = editor
                    .quick_open
                    .as_mut()
                    .filter(|state| state.input == *source)
                else {
                    return;
                };
                state.query = value;
                state.selected = 0;
                if !composing {
                    editor.refresh_quick_open_results(cx);
                }
                cx.notify();
            },
        );
        self.quick_open = Some(QuickOpenState {
            query: String::new(),
            selected: 0,
            results: Vec::new(),
            input,
            scroll: ScrollHandle::new(),
            _subscription: subscription,
        });
        window.focus(&focus, cx);
        self.refresh_quick_open_results(cx);
    }

    pub(super) fn close_quick_open(&mut self, cx: &mut Context<Self>) {
        if self.quick_open.take().is_some() {
            self.restore_focus_after_overlay(cx);
            cx.notify();
        }
    }

    /// Recomputes the fuzzy file list for the current query. Matching runs on
    /// the lowercase file name; empty queries list every workspace file.
    pub(super) fn refresh_quick_open_results(&mut self, cx: &mut Context<Self>) {
        self.ensure_workspace_files_walk(cx);
        let query = self
            .quick_open
            .as_ref()
            .map(|state| state.query.trim().to_lowercase())
            .unwrap_or_default();
        let files = if query.is_empty() {
            self.workspace_openable_file_refs()
                .take(QUICK_OPEN_RESULT_LIMIT)
                .map(|(_, path)| path.clone())
                .collect()
        } else {
            #[cfg(test)]
            let started = std::time::Instant::now();
            if self.workspace.quick_open_search.is_none() {
                self.workspace.quick_open_search = Some(QuickOpenSearch::new(self.workspace_openable_file_refs()));
            }
            #[cfg(test)]
            let prepare = started.elapsed();
            let indices = self.workspace.quick_open_search.as_mut()
                .map(|search| search.top_files(&query))
                .unwrap_or_default();
            #[cfg(test)]
            {
                let mut pass = probe::LAST.get();
                pass.prepare = prepare;
                probe::LAST.set(pass);
            }
            indices.into_iter().filter_map(|index| self.workspace_file_at(index).cloned()).collect()
        };
        if let Some(state) = self.quick_open.as_mut() {
            state.results = files;
            state.selected = state.selected.min(state.results.len().saturating_sub(1));
            state.scroll.scroll_to_item(state.selected);
        }
        cx.notify();
    }

    fn quick_open_move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(state) = self.quick_open.as_mut() else {
            return;
        };
        let len = state.results.len();
        if len == 0 {
            return;
        }
        let current = state.selected as isize;
        let next = (current + delta).rem_euclid(len as isize) as usize;
        state.selected = next;
        state.scroll.scroll_to_item(next);
        cx.notify();
    }

    fn quick_open_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self
            .quick_open
            .as_ref()
            .and_then(|state| state.results.get(state.selected).cloned())
        else {
            return;
        };
        self.quick_open = None;
        // 回车打开也按预览（与鼠标单击同口径，见 VS Code 的
        // `workbench.editor.enablePreviewFromQuickOpen`）；改过它就自动转固定。
        self.open_workspace_file_in_mode(
            path,
            crate::editor::workspace::WorkspaceOpenMode::Preview,
            window,
            cx,
        );
    }

    fn quick_open_is_composing(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.quick_open
            .as_ref()
            .map(|state| state.input.clone())
            .is_some_and(|input| {
                input.update(cx, |input, cx| {
                    input.marked_text_range(window, cx).is_some()
                })
            })
    }
}

/// 快速切换候选的排序键：前缀命中 > 词边界命中 > 子串命中 > 仅模糊命中；
/// 同层看首命中位置、再短名优先，最后按名字保稳定。
fn quick_open_rank<'a>(name: &'a str, query: &str, first_match: usize) -> (u8, usize, usize, &'a str) {
    let length = name.len();
    let (tier, position) = if name.starts_with(query) {
        (0, 0)
    } else if let Some(position) = name.find(query) {
        let word_boundary = position > 0
            && name[..position]
                .chars()
                .next_back()
                .is_some_and(|ch| !ch.is_alphanumeric());
        ((if word_boundary { 1 } else { 2 }), position)
    } else {
        (3, first_match)
    };
    (tier, position, length, name)
}

/// 文件名和查询已转为小写；只需匹配子序列并记录其首字符的位置。
fn fuzzy_first_match_index(name: &str, query: &str) -> Option<usize> {
    let mut candidates = name.char_indices();
    let mut first = None;
    for query_char in query.chars() {
        let (index, _) = candidates
            .by_ref()
            .find(|(_, candidate)| *candidate == query_char)?;
        first.get_or_insert(index);
    }
    first
}

#[cfg(test)]
mod tests {
    use super::{QuickOpenSearch, fuzzy_first_match_index, quick_open_rank};
    use std::path::PathBuf;

    #[test]
    fn quick_open_ranking_prefers_prefix_and_word_boundaries() {
        let mut names = vec![
            "xsettings.rs",
            "asset_setters.rs",
            "settings.rs",
            "my_settings.rs",
        ];
        names.sort_by_key(|name| quick_open_rank(name, "sett", 0));
        assert_eq!(
            names,
            vec!["settings.rs", "my_settings.rs", "asset_setters.rs", "xsettings.rs"],
            "前缀命中应先于词边界、词边界先于中间子串"
        );
    }

    #[test]
    fn fuzzy_matches_in_order_after_normalizing_names_and_queries() {
        assert_eq!(fuzzy_first_match_index(&"Main.RS".to_lowercase(), "mrs"), Some(0));
        assert_eq!(fuzzy_first_match_index("main.rs", "msr"), None);
        assert_eq!(fuzzy_first_match_index("会议报告.md", "报告"), Some(6));
        assert_eq!(fuzzy_first_match_index("main.rs", "xyz"), None);
    }

    #[test]
    fn quick_open_top_results_keep_stable_ties_and_consider_late_matches() {
        let mut paths: Vec<_> = (0..20).map(|index| PathBuf::from(format!("folder-{index:02}/my-report.md"))).collect();
        paths.push(PathBuf::from("last/report.md"));
        let mut search = QuickOpenSearch::new(paths.iter().enumerate());
        let expected: Vec<_> = std::iter::once(20).chain(0..11).collect();
        assert_eq!(search.top_files("rep"), expected);
    }
}
