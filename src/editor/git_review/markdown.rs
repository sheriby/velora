//! 两份快照共用正文块渲染器。差异按原始块区间对齐，保留表格、公式和图表的整体结构。

use crate::{components::Block, editor::Editor};
use gpui::{prelude::FluentBuilder as _, *};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use similar::{Algorithm, DiffTag};
use std::{path::PathBuf, rc::Rc};

type Blocks = Vec<Entity<Block>>;

#[derive(Clone)]
struct Row {
    before: Blocks,
    after: Blocks,
    changed: bool,
}

pub(super) struct MarkdownComparison {
    // 运行时引用、脚注与图片仍由各自的只读文档持有。
    _before: Entity<Editor>,
    _after: Entity<Editor>,
    rows: Rc<Vec<Row>>,
    rendered_scroll: ListState,
    inline_scroll: ListState,
    compact_scroll: ListState,
    changed_rows: Rc<Vec<usize>>,
}

impl MarkdownComparison {
    pub(super) fn new(
        before: String,
        after: String,
        paths: (PathBuf, PathBuf),
        cx: &mut App,
    ) -> Self {
        let make_editor = |markdown, path, cx: &mut Context<Editor>| {
            let editor =
                Editor::from_markdown_with_chunk_budget(cx, markdown, Some(path), usize::MAX);
            editor.reading_mode.set(true);
            editor
        };
        let left = cx.new(|cx| make_editor(before, paths.0, cx));
        let right = cx.new(|cx| make_editor(after, paths.1, cx));
        let (before_sources, before_blocks) = source_groups(left.read(cx), cx);
        let (after_sources, after_blocks) = source_groups(right.read(cx), cx);
        let operations =
            similar::capture_diff_slices(Algorithm::Patience, &before_sources, &after_sources);
        let mut rows = Vec::new();
        for operation in operations {
            let before = operation.old_range();
            let after = operation.new_range();
            for offset in 0..before.len().max(after.len()) {
                let side = |range: &std::ops::Range<usize>, groups: &[Blocks]| {
                    (offset < range.len())
                        .then(|| groups.get(range.start + offset))
                        .flatten()
                        .cloned()
                        .unwrap_or_default()
                };
                rows.push(Row {
                    before: side(&before, &before_blocks),
                    after: side(&after, &after_blocks),
                    changed: operation.tag() != DiffTag::Equal,
                });
            }
        }
        let changed_rows = rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| row.changed.then_some(index))
            .collect::<Vec<_>>();
        let scroll = |count| ListState::new(count, ListAlignment::Top, px(360.0));
        Self {
            _before: left,
            _after: right,
            rendered_scroll: scroll(rows.len()),
            inline_scroll: scroll(rows.len()),
            compact_scroll: scroll(changed_rows.len()),
            rows: Rc::new(rows),
            changed_rows: Rc::new(changed_rows),
        }
    }

    pub(super) fn render(&self, inline: bool, only_changes: bool) -> impl IntoElement {
        let rows = self.rows.clone();
        let changed = self.changed_rows.clone();
        let state = match (inline, only_changes) {
            (false, _) => self.rendered_scroll.clone(),
            (true, false) => self.inline_scroll.clone(),
            (true, true) => self.compact_scroll.clone(),
        };
        let selector = if inline {
            "git-review-inline-body"
        } else {
            "git-review-rendered-body"
        };
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .debug_selector(move || selector.to_owned())
            .child(
                list(state, move |index, _, cx| {
                    let index = if inline && only_changes {
                        let Some(index) = changed.get(index) else {
                            return div().into_any_element();
                        };
                        *index
                    } else {
                        index
                    };
                    let Some(row) = rows.get(index) else {
                        return div().into_any_element();
                    };
                    if inline {
                        v_flex()
                            .mx_auto()
                            .w_full()
                            .max_w(rems(52.0))
                            .px_4()
                            .pb_1()
                            .gap_1()
                            .when(row.changed && !row.before.is_empty(), |column| {
                                column.child(blocks(&row.before, Some(false), cx))
                            })
                            .when(!row.after.is_empty(), |column| {
                                column.child(blocks(&row.after, row.changed.then_some(true), cx))
                            })
                            .into_any_element()
                    } else {
                        h_flex()
                            .items_stretch()
                            .w_full()
                            .gap_3()
                            .px_3()
                            .pb_1()
                            .child(blocks(
                                &row.before,
                                (row.changed && !row.before.is_empty()).then_some(false),
                                cx,
                            ))
                            .child(blocks(
                                &row.after,
                                (row.changed && !row.after.is_empty()).then_some(true),
                                cx,
                            ))
                            .into_any_element()
                    }
                })
                .size_full(),
            )
    }
}

fn source_groups(editor: &Editor, cx: &App) -> (Vec<String>, Vec<Blocks>) {
    fn flatten(block: &Entity<Block>, blocks: &mut Blocks, cx: &App) {
        blocks.push(block.clone());
        for child in &block.read(cx).children {
            flatten(child, blocks, cx);
        }
    }

    let mut sources = Vec::new();
    let mut groups = Vec::new();
    let source = editor.buffer.text();
    let roots = editor.document.root_blocks();
    let mut roots_with_spans = roots
        .iter()
        .filter_map(|root| {
            editor
                .document
                .source_span_of(root.entity_id())
                .map(|span| (root, span))
        })
        .peekable();
    while let Some((root, span)) = roots_with_spans.next() {
        let end = roots_with_spans
            .peek()
            .map_or(source.len(), |(_, next)| next.start);
        let Some(text) = source.get(span.start..end.max(span.end)) else {
            continue;
        };
        if text.trim().is_empty() {
            continue;
        }
        let mut blocks = Vec::new();
        flatten(root, &mut blocks, cx);
        sources.push(text.to_owned());
        groups.push(blocks);
    }
    (sources, groups)
}

fn blocks(content: &[Entity<Block>], added: Option<bool>, cx: &App) -> Div {
    let accent = added.map(|added| {
        if added {
            cx.theme().success
        } else {
            cx.theme().danger
        }
    });
    h_flex()
        .flex_1()
        .min_w_0()
        .items_start()
        .px_2()
        .when_some(accent, |cell, accent| {
            cell.rounded_md().bg(accent.opacity(0.075))
        })
        .child(
            div()
                .w_3()
                .flex_none()
                .pt_2()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .when_some(accent, |marker, accent| {
                    marker
                        .text_color(accent)
                        .child(if added == Some(true) { "+" } else { "−" })
                }),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .py_2()
                .children(content.iter().cloned()),
        )
}
