//! 选中工具栏、右键菜单、命令面板与快捷键共用的行内格式与批注入口。
//!
//! 行内记号不能横跨块边界，所以跨块选区按块切段，撤销仍只算一次。

use std::ops::Range;

use gpui::*;

use super::{Editor, ViewMode, modal::ModalSpec};
use crate::components::{
    AddAnnotation, AnnotationGroupId, Block, BoldSelection, ClearFormatSelection, CodeSelection,
    CollapsedCaretAffinity, HighlightSelection, InlineFormat, InlineTextTree, ItalicSelection,
    StrikethroughSelection, SubscriptSelection, SuperscriptSelection, UnderlineSelection, UndoCaptureKind,
};
use crate::config::EditorSettings;
use crate::i18n::I18nManager;

/// 选区上的一次行内改动：开关某一种格式，或者把选区里所有样式记号剥掉。
#[derive(Clone, Copy)]
enum InlineSelectionEdit {
    Format(InlineFormat),
    ClearStyles,
}

type AnnotationEdit = (Entity<Block>, InlineTextTree, usize);

impl Editor {
    #[cfg(test)]
    pub(crate) fn add_annotation_to_selection(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        self.annotation_targets(cx)
            .is_some_and(|targets| self.apply_annotation(targets, text, cx))
    }

    fn annotation_targets(&self, cx: &App) -> Option<Vec<(EntityId, Range<usize>)>> {
        if !EditorSettings::critic_markup(cx)
            || self.is_read_only()
            || self.view_mode != ViewMode::Rendered
            || !self.writes_through_the_buffer()
            || self.table_text_selection.is_some()
        {
            return None;
        }

        let Some(selection) = self.normalized_cross_block_selection(cx) else {
            let entity = self.current_edit_target_from_state(cx)?;
            let block = entity.read(cx);
            let range = block.current_to_clean_range(block.selected_range.clone());
            return (!block.uses_raw_text_editing() && block.record.title.can_annotate(&range))
                .then(|| vec![(entity.entity_id(), range)]);
        };

        let mut targets = Vec::new();
        for index in selection.start_index..=selection.end_index {
            let entity = &self.document.visible_blocks().get(index)?.entity;
            let block = entity.read(cx);
            let start = if index == selection.start_index {
                selection.start.offset
            } else {
                0
            };
            let end = if index == selection.end_index {
                selection.end.offset
            } else {
                block.clean_visible_len()
            };
            let range = start..end;
            if range.is_empty() {
                continue;
            }
            if block.uses_raw_text_editing() || !block.record.title.can_annotate(&range) {
                return None;
            }
            targets.push((entity.entity_id(), range));
        }
        (!targets.is_empty()).then_some(targets)
    }

    pub(super) fn annotation_is_available(&self, cx: &App) -> bool {
        self.annotation_targets(cx).is_some()
    }

    pub(super) fn open_annotation_prompt(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.modal_is_open() {
            return false;
        }
        if self.pdf_is_active() {
            return self.open_pdf_annotation_prompt(window, cx);
        }
        let strings = cx.global::<I18nManager>().strings_arc();
        if !EditorSettings::critic_markup(cx)
            && self.view_mode == ViewMode::Rendered
            && !self.is_read_only()
            && self.has_text_selection(cx)
        {
            self.show_message_modal(
                strings.annotation_confirm.clone(),
                strings.annotation_enable_hint.clone(),
                cx,
            );
            return true;
        }
        let Some(targets) = self.annotation_targets(cx) else {
            return false;
        };
        let buffer_version = (self.buffer.identity(), self.buffer.revision());
        self.show_annotation_modal(
            ModalSpec {
                title: strings.annotation_confirm.clone().into(),
                detail: None,
                buttons: vec![
                    strings.open_link_cancel.clone().into(),
                    strings.annotation_confirm.clone().into(),
                ],
                default_index: 1,
                cancel_index: 0,
            },
            strings.annotation_input.clone().into(),
            SharedString::default(),
            window,
            cx,
            move |text, editor, cx| {
                if buffer_version != (editor.buffer.identity(), editor.buffer.revision())
                    || !editor.apply_annotation(targets, text, cx)
                {
                    let strings = cx.global::<I18nManager>().strings_arc();
                    editor.show_message_modal(
                        strings.annotation_confirm.clone(),
                        strings.annotation_selection_changed.clone(),
                        cx,
                    );
                }
            },
        );
        true
    }

    pub(super) fn open_annotation_note(
        &mut self,
        entity_id: EntityId,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_is_open() {
            return;
        }
        let Some(entity) = self.focusable_entity_by_id(entity_id) else {
            return;
        };
        let Some(note) = entity.read(cx).record.title.annotation_notes().into_iter().find(|note| note.range == range) else {
            return;
        };
        let strings = cx.global::<I18nManager>().strings_arc();
        if self.is_read_only() {
            self.show_message_modal(strings.annotation_input.clone(), note.text, cx);
            return;
        }
        let buffer_version = (self.buffer.identity(), self.buffer.revision());
        let original = note.text.clone();
        self.show_annotation_modal(
            ModalSpec {
                title: strings.annotation_edit.clone().into(),
                detail: None,
                buttons: vec![strings.open_link_cancel.clone().into(), strings.preferences_save.clone().into()],
                default_index: 1,
                cancel_index: 0,
            },
            strings.annotation_input.clone().into(),
            note.text.into(),
            window,
            cx,
            move |text, editor, cx| {
                if text == original {
                    return;
                }
                let revision = (editor.buffer.identity(), editor.buffer.revision());
                if revision != buffer_version || editor.is_read_only() {
                    let strings = cx.global::<I18nManager>().strings_arc();
                    editor.show_message_modal(strings.annotation_edit.clone(), strings.annotation_selection_changed.clone(), cx);
                    return;
                }
                editor.replace_annotation_note(entity_id, range, Some(text), cx);
            },
        );
    }

    pub(super) fn replace_annotation_note(
        &mut self,
        entity_id: EntityId,
        range: Range<usize>,
        text: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only() || self.view_mode != ViewMode::Rendered || !self.critic_markup {
            return;
        }
        let Some(entity) = self.focusable_entity_by_id(entity_id) else {
            return;
        };
        let caret = range.start + text.map_or(0, str::len);
        let source = &entity.read(cx).record.title;
        let Some((mut title, group)) = source.replace_annotation_note(range, text) else {
            return;
        };

        let mut edits = Vec::new();
        if let Some(group) = group.filter(|_| text.is_none()) {
            self.flush_pending_materialization(cx);
            let (other_edits, shared_group) = self.annotation_group_edits(
                entity_id,
                group,
                title.has_annotation_group_note(group),
                cx,
            );
            edits = other_edits;
            if !shared_group && let Some(cleaned) = title.without_annotation_group_highlights(group) {
                title = cleaned;
            }
        }
        edits.push((entity, title, caret));

        self.prepare_undo_capture(UndoCaptureKind::NonCoalescible, cx);
        for (entity, title, caret) in edits {
            entity.update(cx, |block, cx| {
                block.apply_title_edit_preserving_kind(title, caret, None, None, None, None, cx);
            });
        }
        self.focus_block(entity_id);
        self.finalize_pending_undo_capture_at_end_of_batch(cx);
    }

    fn annotation_group_edits(
        &self,
        target: EntityId,
        group: AnnotationGroupId,
        mut shared_group: bool,
        cx: &App,
    ) -> (Vec<AnnotationEdit>, bool) {
        let mut preceding = Vec::new();
        let mut following = Vec::new();
        let mut passed_target = false;
        let mut pending: Vec<_> = self.document.root_blocks().iter().rev().cloned().collect();
        while let Some(entity) = pending.pop() {
            let block = entity.read(cx);
            pending.extend(block.children.iter().rev().cloned());
            if let Some(table) = &block.table_runtime {
                pending.extend(table.rows.iter().rev().flat_map(|row| row.iter().rev()).cloned());
                pending.extend(table.header.iter().rev().cloned());
            }
            if entity.entity_id() == target {
                passed_target = true;
                continue;
            }
            if block.record.title.has_annotation_group_note(group) {
                // 源码整段复制会复用标识，以另一条便签作为两组高亮的边界。
                shared_group = true;
                if !passed_target {
                    preceding.clear();
                }
                continue;
            }
            if let Some(title) = block.record.title.without_annotation_group_highlights(group) {
                let caret = block.current_to_clean_range(block.selected_range.clone()).end;
                let edits = if passed_target { &mut following } else { &mut preceding };
                edits.push((entity, title, caret));
            }
        }
        if !shared_group {
            preceding.extend(following);
        }
        (preceding, shared_group)
    }

    pub(crate) fn on_add_annotation(
        &mut self,
        _: &AddAnnotation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.open_annotation_prompt(window, cx) {
            cx.stop_propagation();
        }
    }

    fn apply_annotation(
        &mut self,
        targets: Vec<(EntityId, Range<usize>)>,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if text.trim().is_empty() || self.is_read_only() || !EditorSettings::critic_markup(cx) {
            return false;
        }
        let Some(last) = targets.last().map(|(entity_id, _)| *entity_id) else {
            return false;
        };
        let group = (targets.len() > 1).then(AnnotationGroupId::new);
        // 对话框打开时记住选区，提交前先确认各段仍可编辑，避免只写进去一半。
        let changes = targets.into_iter()
            .map(|(entity_id, range)| {
                let entity = self.focusable_entity_by_id(entity_id)?;
                let comment = (entity_id == last).then_some(text);
                let cursor = range.end + comment.map_or(0, str::len);
                let title = entity.read(cx).record.title.annotate(range, comment, group)?;
                Some((entity, title, cursor))
            })
            .collect::<Option<Vec<_>>>();
        let Some(changes) = changes else {
            return false;
        };

        self.prepare_undo_capture(UndoCaptureKind::NonCoalescible, cx);
        self.clear_cross_block_selection(cx);
        for (entity, title, cursor) in changes {
            entity.update(cx, |block, cx| {
                block.apply_title_edit_preserving_kind(
                    title,
                    cursor,
                    None,
                    None,
                    None,
                    Some(CollapsedCaretAffinity::OuterEnd),
                    cx,
                );
            });
        }
        self.focus_block(last);
        self.finalize_pending_undo_capture_at_end_of_batch(cx);
        cx.notify();
        true
    }

    /// 在当前选区上开关一种行内格式，返回是否改到了内容。
    ///
    /// 跨块选区按可见块顺序切成几段，每段用所在块自己的可见文本坐标；同一次操作
    /// 只开一个撤销组，一次撤销回到原样。
    pub(crate) fn toggle_inline_format_on_selection(
        &mut self,
        format: InlineFormat,
        cx: &mut Context<Self>,
    ) -> bool {
        self.apply_inline_selection_edit(InlineSelectionEdit::Format(format), cx)
    }

    /// 「清除格式」：剥掉选区里的行内样式记号。块级记号（`#`、`-`、`>`、围栏）与链接不动，
    /// 那两样不是「样式」。跨块与撤销口径与开关一种格式完全同一条。
    pub(crate) fn clear_inline_format_on_selection(&mut self, cx: &mut Context<Self>) -> bool {
        self.apply_inline_selection_edit(InlineSelectionEdit::ClearStyles, cx)
    }

    /// 「清除格式」现在点得动吗：要有选区、写得动缓冲区，并且选区里确实挂着成对的行内样式。
    /// 右键菜单那一行与选中工具栏那颗格子共用这一条判定；键盘不查它——按下去没有可剥的就
    /// 什么都不做，与「菜单里灰掉的行按同一个键没反应」是同一条口径的两面。
    pub(crate) fn clear_format_is_available(&self, cx: &App) -> bool {
        if self.is_read_only() {
            return false;
        }

        if !self.has_text_selection(cx) || !self.writes_through_the_buffer() {
            return false;
        }
        let Some(normalized) = self.normalized_cross_block_selection(cx) else {
            let Some(target) = self.current_edit_target_from_state(cx) else {
                return false;
            };
            return target.read(cx).has_inline_styles_in_selection();
        };
        let block_count = normalized.end_index - normalized.start_index + 1;
        (0..block_count).any(|position| {
            let Some(entity) = self
                .document
                .visible_blocks()
                .get(normalized.start_index + position)
                .map(|block| block.entity.clone())
            else {
                return false;
            };
            // 选区存的是干净坐标，块自己认的是显示坐标：换算完再问它有没有样式。
            let block = entity.read(cx);
            let len = block.clean_visible_len();
            let start = if position == 0 {
                normalized.start.offset.min(len)
            } else {
                0
            };
            let end = if position + 1 == block_count {
                normalized.end.offset.min(len)
            } else {
                len
            };
            let range = block.clean_range_to_display_range(start..end);
            !range.is_empty() && block.has_inline_styles_in_range(range)
        })
    }

    /// 选区上的一次行内改动，两条入口共用这一段切块与记账。
    fn apply_inline_selection_edit(
        &mut self,
        edit: InlineSelectionEdit,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.is_read_only() {
            return false;
        }

        let Some(normalized) = self.normalized_cross_block_selection(cx) else {
            let Some(target) = self.current_edit_target_from_state(cx) else {
                return false;
            };
            return target.update(cx, |block, cx| match edit {
                InlineSelectionEdit::Format(format) => block.toggle_inline_format(format, cx),
                InlineSelectionEdit::ClearStyles => block.clear_inline_format(cx),
            });
        };
        let block_count = normalized.end_index - normalized.start_index + 1;
        let mut changed = false;
        self.prepare_undo_capture(UndoCaptureKind::NonCoalescible, cx);
        for position in 0..block_count {
            let block_index = normalized.start_index + position;
            let Some(entity) = self
                .document
                .visible_blocks()
                .get(block_index)
                .map(|block| block.entity.clone())
            else {
                continue;
            };
            let (start, end) = {
                // 选区存干净坐标，块那一侧认显示坐标。
                let block = entity.read(cx);
                let len = block.clean_visible_len();
                let start = if position == 0 {
                    normalized.start.offset.min(len)
                } else {
                    0
                };
                let end = if position + 1 == block_count {
                    normalized.end.offset.min(len)
                } else {
                    len
                };
                let range = block.clean_range_to_display_range(start..end);
                (range.start, range.end)
            };
            if start >= end {
                continue;
            }
            if entity.update(cx, |block, cx| match edit {
                InlineSelectionEdit::Format(format) => block.toggle_inline_format_in_range(
                    format,
                    start..end,
                    Some(normalized.reversed),
                    cx,
                ),
                InlineSelectionEdit::ClearStyles => {
                    block.clear_inline_styles_in_range(start..end, Some(normalized.reversed), cx)
                }
            }) {
                changed = true;
            }
        }
        self.finalize_pending_undo_capture(cx);
        if changed {
            cx.notify();
        }
        changed
    }

    /// 键盘、右键菜单与命令面板都到这里为止：焦点在某一块上时交给块自己（块里那条
    /// 路径不动），跨块选区与「焦点被浮层借走」这两种由这一段收掉；后一种为什么要
    /// 在编辑器层接手，见 `Self::block_focus_is_live`。
    fn handle_inline_format_capture(
        &mut self,
        format: InlineFormat,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.cross_block_selection.is_none() && self.block_focus_is_live(window, cx) {
            cx.propagate();
            return;
        }
        self.toggle_inline_format_on_selection(format, cx);
        cx.stop_propagation();
    }

    pub(crate) fn on_bold_capture(
        &mut self,
        _: &BoldSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 没选中文字时加粗本来就是空操作（`Block::toggle_inline_format` 在空选区上
        // 直接返回 false），这一段留给「切换侧边栏」：用户要求 cmd/ctrl-b 兼作侧
        // 边栏开关，空选区才当开关用。有选区时还是加粗；工具栏与右键菜单那两条
        // 入口在空选区时本来就把加粗置灰，不受影响。
        if !self.has_text_selection(cx) {
            self.toggle_workspace_drawer(window, cx);
            cx.stop_propagation();
            return;
        }
        self.handle_inline_format_capture(InlineFormat::Bold, window, cx);
    }

    pub(crate) fn on_italic_capture(
        &mut self,
        _: &ItalicSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle_inline_format_capture(InlineFormat::Italic, window, cx);
    }

    pub(crate) fn on_underline_capture(
        &mut self,
        _: &UnderlineSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle_inline_format_capture(InlineFormat::Underline, window, cx);
    }

    pub(crate) fn on_strikethrough_capture(
        &mut self,
        _: &StrikethroughSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle_inline_format_capture(InlineFormat::Strikethrough, window, cx);
    }

    pub(crate) fn on_highlight_capture(
        &mut self,
        _: &HighlightSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pdf_is_active() {
            if self.add_pdf_highlight_from_selection(cx) {
                cx.stop_propagation();
            }
            return;
        }
        self.handle_inline_format_capture(InlineFormat::Highlight, window, cx);
    }

    pub(crate) fn on_code_capture(
        &mut self,
        _: &CodeSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle_inline_format_capture(InlineFormat::Code, window, cx);
    }

    pub(crate) fn on_superscript_capture(
        &mut self,
        _: &SuperscriptSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle_inline_format_capture(InlineFormat::Superscript, window, cx);
    }

    pub(crate) fn on_subscript_capture(
        &mut self,
        _: &SubscriptSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle_inline_format_capture(InlineFormat::Subscript, window, cx);
    }

    pub(crate) fn on_clear_format_capture(
        &mut self,
        _: &ClearFormatSelection,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.clear_inline_format_on_selection(cx) {
            cx.stop_propagation();
        }
    }
}
