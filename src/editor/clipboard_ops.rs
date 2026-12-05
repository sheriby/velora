//! 命令面板与快速打开借走窗口焦点时，「粘贴为纯文本」在编辑器层的收口。
//!
//! 实现只在块里那一处：这一段在焦点不在任何一块上时代为认出当前编辑目标，
//! 调块里那同一条路径（跨块选区、剪贴板图片那些分支都跟着一起走）。
//! 焦点还在块上时原样往下传，⌘⇧V 那一条不动。

use gpui::*;

use super::Editor;
use crate::components::{Paste, PasteAsPlainText};

impl Editor {
    pub(super) fn on_table_paste_capture(
        &mut self,
        _: &Paste,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only() {
            cx.propagate();
            return;
        }
        let Some(binding) = self.focused_edit_target_entity_id(window, cx)
            .and_then(|id| self.table_cell_binding(id))
        else {
            cx.propagate();
            return;
        };
        let corner = self.table_text_selection
            .filter(|selection| selection.table_block_id == binding.table_block.entity_id())
            .and_then(|selection| selection.rectangle_start());
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            cx.propagate();
            return;
        };
        if !(text.contains('\t') || corner.is_some() && text.contains(['\r', '\n'])) {
            cx.propagate();
            return;
        }
        let start = corner.unwrap_or(binding.position);
        if !parse_clipboard_table(&text).is_some_and(|rows| {
            self.paste_table_cells(&binding.table_block, start, rows, cx)
        }) {
            let strings = cx.global::<crate::i18n::I18nManager>().strings_arc();
            self.show_message_modal(
                strings.context_menu_paste.clone(), strings.table_paste_invalid_range.clone(), cx,
            );
        }
        cx.stop_propagation();
    }

    pub(crate) fn on_paste_as_plain_text_capture(
        &mut self,
        action: &PasteAsPlainText,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.block_focus_is_live(window, cx) {
            cx.propagate();
            return;
        }
        let Some(target) = self.current_edit_target_from_state(cx) else {
            return;
        };
        target.update(cx, |block, block_cx| {
            block.on_paste_as_plain_text(action, window, block_cx);
        });
        cx.stop_propagation();
    }
}

/// Numbers 与 Excel 会给带制表符、换行或引号的格加引号。末行的行尾只结束
/// 当前行，行内或行尾的空格子仍然占一列。
fn parse_clipboard_table(text: &str) -> Option<Vec<Vec<String>>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    let mut at_start = true;
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if at_start => {
                quoted = true;
                at_start = false;
            }
            '\t' if !quoted => {
                row.push(std::mem::take(&mut cell));
                at_start = true;
            }
            '\r' | '\n' if !quoted => {
                if ch == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
                at_start = true;
            }
            ch => {
                cell.push(ch);
                at_start = false;
            }
        }
    }
    if quoted {
        return None;
    }
    if !row.is_empty() || !at_start {
        row.push(cell);
        rows.push(row);
    }
    (!rows.is_empty()).then_some(rows)
}
