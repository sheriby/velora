//! AccessKit 用可选字符的序号表示端点，正文和选区持有 UTF-8 字节偏移。

use super::*;
use crate::components::BlockEvent;
use gpui::accesskit::{Action, ActionData, Node, NodeId, Role, TextPosition, TextSelection};
use unicode_segmentation::UnicodeSegmentation;

struct TextRun {
    id: NodeId,
    // 含行尾端点；下一行的第一个端点与其对应同一字节。
    offsets: Vec<usize>,
}

impl TextRun {
    fn offset(runs: &[Self], position: TextPosition) -> Option<usize> {
        runs.iter()
            .find(|run| run.id == position.node)?
            .offsets
            .get(position.character_index)
            .copied()
    }

    fn position(runs: &[Self], byte: usize) -> Option<TextPosition> {
        let index =
            runs.partition_point(|run| run.offsets.first().is_some_and(|start| *start <= byte));
        let run = runs.get(index.saturating_sub(1))?;
        Some(TextPosition {
            node: run.id,
            character_index: run
                .offsets
                .partition_point(|offset| *offset < byte)
                .min(run.offsets.len().saturating_sub(1)),
        })
    }

    fn for_line(id: NodeId, line: &str, base: usize) -> (Self, Node) {
        let mut offsets = Vec::new();
        for (start, cluster) in line.grapheme_indices(true) {
            offsets.push(base + start);
            // AccessKit 的长度是 u8；超长字簇仅在完整标量之间拆段。
            if cluster.len() > usize::from(u8::MAX) {
                let mut chunk_start = 0;
                for (offset, ch) in cluster.char_indices() {
                    if offset + ch.len_utf8() - chunk_start > usize::from(u8::MAX) {
                        offsets.push(base + start + offset);
                        chunk_start = offset;
                    }
                }
            }
        }
        offsets.push(base + line.len());
        let mut node = Node::new(Role::TextRun);
        node.set_value(line.to_owned());
        node.set_character_lengths(
            offsets
                .windows(2)
                .map(|pair| (pair[1] - pair[0]) as u8)
                .collect::<Vec<_>>(),
        );
        (Self { id, offsets }, node)
    }
}

pub(super) struct AccessibleText {
    value: SharedString,
    generation: u64,
    anchor: usize,
    focus: usize,
    read_only: bool,
    runs: std::sync::Arc<Vec<TextRun>>,
}

impl AccessibleText {
    pub(super) fn new(block: &Block, selection: Range<usize>) -> Self {
        let (anchor, focus) = if block.selection_reversed {
            (selection.end, selection.start)
        } else {
            (selection.start, selection.end)
        };
        Self {
            value: block.shared_display_text(),
            generation: block.display_generation(),
            anchor,
            focus,
            read_only: block.is_read_only(),
            runs: Default::default(),
        }
    }

    pub(super) fn build(&mut self, builder: &mut gpui::A11ySubtreeBuilder) {
        let mut base = 0;
        let mut runs = Vec::new();
        let trailing_line = self.value.is_empty() || self.value.ends_with('\n');
        for (index, line) in self
            .value
            .split_inclusive('\n')
            .chain(trailing_line.then_some(""))
            .enumerate()
        {
            let id = builder.synthetic_node_id(("text", index));
            let (run, node) = TextRun::for_line(id, line, base);
            if !builder.push_child(id, node) {
                return;
            }
            runs.push(run);
            base += line.len();
        }
        let Some((anchor, focus)) =
            TextRun::position(&runs, self.anchor).zip(TextRun::position(&runs, self.focus))
        else {
            return;
        };
        self.runs = std::sync::Arc::new(runs);
        let parent = builder.parent_node();
        parent.set_text_selection(TextSelection { anchor, focus });
        parent.add_action(Action::Focus);
        parent.add_action(Action::SetTextSelection);
        if self.read_only {
            parent.set_read_only();
        } else {
            parent.add_action(Action::SetValue);
        }
    }

    pub(super) fn register(
        &self,
        block: &Entity<Block>,
        id: Option<&GlobalElementId>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.runs.is_empty() {
            return;
        }
        let runs = self.runs.clone();
        let generation = self.generation;
        let selection_target = block.clone();
        let focus_target = block.clone();
        let mut actions = div()
            .id("accessible-body-actions")
            .on_a11y_action(Action::Focus, move |_, window, cx| {
                focus_target.update(cx, |block, cx| {
                    block.focus_handle.focus(window, cx);
                    cx.emit(BlockEvent::RequestFocus);
                });
            })
            .on_a11y_action(Action::SetTextSelection, move |data, window, cx| {
                let Some(ActionData::SetTextSelection(selection)) = data else {
                    return;
                };
                let Some((anchor, focus)) = TextRun::offset(&runs, selection.anchor)
                    .zip(TextRun::offset(&runs, selection.focus))
                else {
                    return;
                };
                selection_target.update(cx, |block, cx| {
                    if block.display_generation() != generation || block.has_marked_text() {
                        return;
                    }
                    block.focus_handle.focus(window, cx);
                    cx.emit(BlockEvent::RequestFocus);
                    block.move_to(anchor, cx);
                    block.select_to(focus, cx);
                });
            });
        if !self.read_only {
            let target = block.clone();
            actions = actions.on_a11y_action(Action::SetValue, move |data, window, cx| {
                let Some(ActionData::Value(value)) = data else {
                    return;
                };
                target.update(cx, |block, cx| {
                    block.set_accessible_value(generation, value, window, cx);
                });
            });
        }
        // 自绘元素的全局节点 ID 由 GPUI 管理。沿用标准交互层把回调登记在同一节点。
        actions
            .interactivity()
            .paint(id, None, bounds, None, window, cx, |_, _, _| {});
    }
}

impl Block {
    pub(crate) fn set_accessible_value(
        &mut self,
        generation: u64,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.display_generation() != generation || self.is_read_only() || self.has_marked_text() {
            return;
        }
        if self.display_text() == value {
            return;
        }
        self.focus_handle.focus(window, cx);
        cx.emit(BlockEvent::RequestFocus);
        // SetValue 指向一个节点。键入路径会替换跨块选区，也会把单字符括号扩成一对。
        self.prepare_undo_capture(crate::components::UndoCaptureKind::NonCoalescible, cx);
        self.replace_text_in_visible_range(0..self.visible_len(), value, None, false, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{NodeId, TextPosition, TextRun};

    #[test]
    fn accessibility_runs_round_trip_multiline_grapheme_selections() {
        let first = "字👩‍💻e\u{301}\n";
        let (first_run, node) = TextRun::for_line(NodeId(7), first, 0);
        assert_eq!(node.character_lengths(), &[3, 11, 3, 1]);
        let (second, _) = TextRun::for_line(NodeId(8), "末", first.len());
        let runs = vec![first_run, second];
        for (byte, node, character_index) in [(21, 8, 1), (18, 8, 0), (3, 7, 1), (0, 7, 0)] {
            let position = TextRun::position(&runs, byte).unwrap();
            assert_eq!(
                position,
                TextPosition {
                    node: NodeId(node),
                    character_index
                }
            );
            assert_eq!(TextRun::offset(&runs, position), Some(byte));
        }
        assert!(
            TextRun::offset(
                &runs,
                TextPosition {
                    node: NodeId(7),
                    character_index: 99
                }
            )
            .is_none()
        );
        let huge = format!("a{}", "\u{301}".repeat(300));
        let (_, node) = TextRun::for_line(NodeId(9), &huge, 0);
        assert_eq!(
            node.character_lengths()
                .iter()
                .map(|&length| usize::from(length))
                .sum::<usize>(),
            huge.len()
        );
    }
}
