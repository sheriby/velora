    use super::super::Editor;
    use crate::components::{
        Block, BlockEvent, BlockKind, InlineTextTree,
        ExitCodeBlock, Newline,
    };
    use gpui::{App, AppContext, Entity, TestAppContext};

    #[gpui::test]
    async fn delimiter_row_enter_forms_native_table(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let editor = cx.new(|cx| {
            Editor::from_markdown(cx, "| Name | Score |\n\n| --- | --- |".to_string(), None)
        });

        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let delimiter = editor.document.root_blocks()[1].clone();
                delimiter.update(cx, |block, block_cx| {
                    block.move_to(block.visible_len(), block_cx);
                    block.on_newline(&Newline, window, block_cx);
                });
            });
        });

        editor.update(cx, |editor, cx| {
            let roots = editor.document.root_blocks();
            assert_eq!(roots.len(), 2);
            assert_eq!(roots[0].read(cx).kind(), BlockKind::Table);
            let table = roots[0].read(cx).record.table.clone().expect("table");
            assert_eq!(table.header.len(), 2);
            assert_eq!(table.header[0].serialize_markdown(), "Name");
            assert!(table.rows.is_empty());
            assert_eq!(roots[1].read(cx).kind(), BlockKind::Paragraph);
            assert_eq!(
                editor.document.markdown_text(cx),
                "| Name | Score |\n| --- | --- |\n\n"
            );
        });

        // Reversible in one step back to the two source paragraphs.
        editor.update(cx, |editor, cx| {
            editor.undo_document(cx);
            assert_eq!(
                editor.document.markdown_text(cx),
                "| Name | Score |\n\n| --- | --- |"
            );
        });
    }

    #[gpui::test]
    async fn pipe_row_below_table_is_absorbed_as_a_row(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let editor = cx.new(|cx| {
            Editor::from_markdown(cx, "| Name | Score |\n\n| --- | --- |".to_string(), None)
        });

        // Form the table.
        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let delimiter = editor.document.root_blocks()[1].clone();
                delimiter.update(cx, |block, block_cx| {
                    block.move_to(block.visible_len(), block_cx);
                    block.on_newline(&Newline, window, block_cx);
                });
            });
        });

        // Type a body row into the paragraph below the table and press Enter.
        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let row = editor.document.root_blocks()[1].clone();
                row.update(cx, |block, block_cx| {
                    block.replace_text_in_visible_range(
                        0..0,
                        "| Alice | 10 |",
                        None,
                        false,
                        block_cx,
                    );
                    block.move_to(block.visible_len(), block_cx);
                    block.on_newline(&Newline, window, block_cx);
                });
            });
        });

        editor.update(cx, |editor, cx| {
            let roots = editor.document.root_blocks();
            assert_eq!(roots[0].read(cx).kind(), BlockKind::Table);
            let table = roots[0].read(cx).record.table.clone().expect("table");
            assert_eq!(table.rows.len(), 1);
            assert_eq!(table.rows[0][0].serialize_markdown(), "Alice");
            assert_eq!(table.rows[0][1].serialize_markdown(), "10");
            assert_eq!(roots[1].read(cx).kind(), BlockKind::Paragraph);
            assert_eq!(roots[1].read(cx).display_text(), "");
        });
    }

    #[gpui::test]
    async fn pipeless_delimiter_row_enter_forms_native_table(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let editor =
            cx.new(|cx| Editor::from_markdown(cx, "Name | Score\n\n---- | ----".to_string(), None));

        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let delimiter = editor.document.root_blocks()[1].clone();
                delimiter.update(cx, |block, block_cx| {
                    block.move_to(block.visible_len(), block_cx);
                    block.on_newline(&Newline, window, block_cx);
                });
            });
        });

        editor.update(cx, |editor, cx| {
            let roots = editor.document.root_blocks();
            assert_eq!(roots.len(), 2);
            assert_eq!(roots[0].read(cx).kind(), BlockKind::Table);
            let table = roots[0].read(cx).record.table.clone().expect("table");
            assert_eq!(table.header.len(), 2);
            assert_eq!(table.header[0].serialize_markdown(), "Name");
            assert_eq!(table.header[1].serialize_markdown(), "Score");
            assert!(table.rows.is_empty());
            assert_eq!(roots[1].read(cx).kind(), BlockKind::Paragraph);
        });
    }

    #[gpui::test]
    async fn pipeless_row_below_table_is_absorbed_as_a_row(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let editor =
            cx.new(|cx| Editor::from_markdown(cx, "Name | Score\n\n---- | ----".to_string(), None));

        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let delimiter = editor.document.root_blocks()[1].clone();
                delimiter.update(cx, |block, block_cx| {
                    block.move_to(block.visible_len(), block_cx);
                    block.on_newline(&Newline, window, block_cx);
                });
            });
        });

        // A pipeless body row with the table's column count is absorbed.
        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let row = editor.document.root_blocks()[1].clone();
                row.update(cx, |block, block_cx| {
                    block.replace_text_in_visible_range(0..0, "Alice | 10", None, false, block_cx);
                    block.move_to(block.visible_len(), block_cx);
                    block.on_newline(&Newline, window, block_cx);
                });
            });
        });

        editor.update(cx, |editor, cx| {
            let roots = editor.document.root_blocks();
            assert_eq!(roots[0].read(cx).kind(), BlockKind::Table);
            let table = roots[0].read(cx).record.table.clone().expect("table");
            assert_eq!(table.rows.len(), 1);
            assert_eq!(table.rows[0][0].serialize_markdown(), "Alice");
            assert_eq!(table.rows[0][1].serialize_markdown(), "10");
            assert_eq!(roots[1].read(cx).kind(), BlockKind::Paragraph);
        });
    }

    #[gpui::test]
    async fn ragged_pipeless_row_below_table_is_padded_to_width(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let editor = cx
            .new(|cx| Editor::from_markdown(cx, "A | B | C\n\n--- | --- | ---".to_string(), None));

        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let delimiter = editor.document.root_blocks()[1].clone();
                delimiter.update(cx, |block, block_cx| {
                    block.move_to(block.visible_len(), block_cx);
                    block.on_newline(&Newline, window, block_cx);
                });
            });
        });

        // Two cells typed under a three-column table: absorbed as a row and
        // padded to the header width, matching how pasted ragged rows behave.
        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let row = editor.document.root_blocks()[1].clone();
                row.update(cx, |block, block_cx| {
                    block.replace_text_in_visible_range(0..0, "one | two", None, false, block_cx);
                    block.move_to(block.visible_len(), block_cx);
                    block.on_newline(&Newline, window, block_cx);
                });
            });
        });

        editor.update(cx, |editor, cx| {
            let table = editor.document.root_blocks()[0]
                .read(cx)
                .record
                .table
                .clone()
                .expect("table");
            assert_eq!(table.rows.len(), 1);
            assert_eq!(table.rows[0].len(), 3);
            assert_eq!(table.rows[0][0].serialize_markdown(), "one");
            assert_eq!(table.rows[0][1].serialize_markdown(), "two");
            assert_eq!(table.rows[0][2].serialize_markdown(), "");
        });
    }

    #[gpui::test]
    async fn lone_pipe_row_without_table_context_stays_a_paragraph(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let editor = cx.new(|cx| Editor::from_markdown(cx, String::new(), None));

        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let block = editor.document.root_blocks()[0].clone();
                block.update(cx, |block, block_cx| {
                    block.replace_text_in_visible_range(0..0, "| a | b |", None, false, block_cx);
                    block.move_to(block.visible_len(), block_cx);
                    block.on_newline(&Newline, window, block_cx);
                });
            });
        });

        editor.update(cx, |editor, cx| {
            let roots = editor.document.root_blocks();
            assert_eq!(roots[0].read(cx).kind(), BlockKind::Paragraph);
            assert_eq!(roots[0].read(cx).display_text(), "| a | b |");
        });
    }

    #[gpui::test]
    async fn table_cell_enter_still_moves_to_next_row(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let markdown = ["| A | B |", "| --- | --- |", "| 1 | 2 |", "| 3 | 4 |"].join("\n");
        let editor = cx.new(|cx| Editor::from_markdown(cx, markdown, None));

        let mut next_cell_id = None;
        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let table = editor.document.first_root().expect("table root").clone();
                let (cell, expected_next_cell_id) = {
                    let table = table.read(cx);
                    let runtime = table.table_runtime.as_ref().expect("table runtime");
                    (runtime.rows[0][0].clone(), runtime.rows[1][0].entity_id())
                };
                next_cell_id = Some(expected_next_cell_id);
                cell.update(cx, |block, block_cx| {
                    block.on_newline(&Newline, window, block_cx);
                });
            });
        });

        editor.update(cx, |editor, _cx| {
            assert_eq!(editor.document.visible_blocks().len(), 1);
            assert_eq!(editor.pending_focus, next_cell_id);
        });
    }

    #[gpui::test]
    async fn table_cell_exit_shortcut_inserts_sibling_after_table(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let markdown = ["> [!NOTE]", "> | A | B |", "> | --- | --- |", "> | 1 | 2 |"].join("\n");
        let editor = cx.new(|cx| Editor::from_markdown(cx, markdown, None));

        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let callout = editor.document.first_root().expect("callout root").clone();
                let table = callout
                    .read(cx)
                    .children
                    .iter()
                    .find(|child| child.read(cx).kind() == BlockKind::Table)
                    .expect("nested table")
                    .clone();
                let cell = table
                    .read(cx)
                    .table_runtime
                    .as_ref()
                    .expect("table runtime")
                    .rows[0][0]
                    .clone();
                cell.update(cx, |block, block_cx| {
                    block.on_exit_code_block(&ExitCodeBlock, window, block_cx);
                });
            });
        });

        editor.update(cx, |editor, cx| {
            let callout = editor.document.first_root().expect("callout root").clone();
            let children = callout.read(cx).children.clone();
            assert_eq!(children.len(), 2);
            assert_eq!(children[0].read(cx).kind(), BlockKind::Table);
            assert_eq!(children[1].read(cx).kind(), BlockKind::Paragraph);
            assert_eq!(children[1].read(cx).display_text(), "");
            assert_eq!(editor.pending_focus, Some(children[1].entity_id()));
        });
    }

    fn table_root(editor: &Editor, cx: &App) -> Entity<Block> {
        editor
            .document
            .visible_blocks()
            .iter()
            .map(|visible| visible.entity.clone())
            .find(|block| block.read(cx).kind() == BlockKind::Table)
            .expect("table root")
    }

    #[gpui::test]
    async fn arrow_down_from_last_row_exits_table_to_following_block(cx: &mut TestAppContext) {
        let markdown = ["| A | B |", "| --- | --- |", "| 1 | 2 |", "", "after"].join("\n");
        let editor = cx.new(|cx| Editor::from_markdown(cx, markdown, None));

        editor.update(cx, |editor, cx| {
            let table = table_root(editor, cx);
            let cell = table
                .read(cx)
                .table_runtime
                .as_ref()
                .expect("table runtime")
                .rows
                .last()
                .and_then(|row| row.first())
                .cloned()
                .expect("last row cell");
            editor.on_block_event(
                cell,
                &BlockEvent::RequestTableCellMoveVertical { delta: 1 },
                cx,
            );

            let following = editor.document.visible_blocks()[1].entity.clone();
            assert_eq!(following.read(cx).display_text(), "after");
            assert_eq!(editor.pending_focus, Some(following.entity_id()));
        });
    }

    #[gpui::test]
    async fn arrow_down_skips_a_stray_closing_tag(cx: &mut TestAppContext) {
        let markdown = ["alpha", "", "</div>", "", "beta"].join("\n");
        let editor = cx.new(|cx| Editor::from_markdown(cx, markdown, None));

        editor.update(cx, |editor, cx| {
            let visible = editor.document.flatten_visible_blocks();
            assert_eq!(visible.len(), 3);
            let stray = visible[1].entity.clone();
            assert!(stray.read(cx).renders_nothing());

            let alpha = visible[0].entity.clone();
            editor.on_block_event(
                alpha,
                &BlockEvent::RequestFocusNext { preferred_x: None },
                cx,
            );

            // The caret lands on the visible block below, not in the invisible
            // stray-tag row.
            let beta = visible[2].entity.clone();
            assert_eq!(beta.read(cx).display_text(), "beta");
            assert_eq!(editor.pending_focus, Some(beta.entity_id()));
        });
    }

    #[gpui::test]
    async fn arrow_up_from_header_exits_table_to_preceding_block(cx: &mut TestAppContext) {
        let markdown = ["before", "", "| A | B |", "| --- | --- |", "| 1 | 2 |"].join("\n");
        let editor = cx.new(|cx| Editor::from_markdown(cx, markdown, None));

        editor.update(cx, |editor, cx| {
            let table = table_root(editor, cx);
            let cell = table
                .read(cx)
                .table_runtime
                .as_ref()
                .expect("table runtime")
                .header
                .first()
                .cloned()
                .expect("header cell");
            editor.on_block_event(
                cell,
                &BlockEvent::RequestTableCellMoveVertical { delta: -1 },
                cx,
            );

            let preceding = editor.document.visible_blocks()[0].entity.clone();
            assert_eq!(preceding.read(cx).display_text(), "before");
            assert_eq!(editor.pending_focus, Some(preceding.entity_id()));
        });
    }

    #[gpui::test]
    async fn arrow_down_into_table_focuses_header_cell(cx: &mut TestAppContext) {
        let markdown = ["before", "", "| A | B |", "| --- | --- |", "| 1 | 2 |"].join("\n");
        let editor = cx.new(|cx| Editor::from_markdown(cx, markdown, None));

        editor.update(cx, |editor, cx| {
            let paragraph = editor
                .document
                .first_root()
                .expect("paragraph root")
                .clone();
            editor.on_block_event(
                paragraph,
                &BlockEvent::RequestFocusNext { preferred_x: None },
                cx,
            );

            let header_cell = table_root(editor, cx)
                .read(cx)
                .table_runtime
                .as_ref()
                .expect("table runtime")
                .header
                .first()
                .map(|cell| cell.entity_id());
            assert_eq!(editor.pending_focus, header_cell);
        });
    }

    #[gpui::test]
    async fn arrow_up_into_table_focuses_last_row_cell(cx: &mut TestAppContext) {
        let markdown = ["| A | B |", "| --- | --- |", "| 1 | 2 |", "", "after"].join("\n");
        let editor = cx.new(|cx| Editor::from_markdown(cx, markdown, None));

        editor.update(cx, |editor, cx| {
            let paragraph = editor.document.visible_blocks()[1].entity.clone();
            assert_eq!(paragraph.read(cx).display_text(), "after");
            editor.on_block_event(
                paragraph,
                &BlockEvent::RequestFocusPrev { preferred_x: None },
                cx,
            );

            let last_row_cell = table_root(editor, cx)
                .read(cx)
                .table_runtime
                .as_ref()
                .expect("table runtime")
                .rows
                .last()
                .and_then(|row| row.first())
                .map(|cell| cell.entity_id());
            assert_eq!(editor.pending_focus, last_row_cell);
        });
    }

    #[gpui::test]
    async fn block_up_from_table_cell_exits_to_preceding_block(cx: &mut TestAppContext) {
        let markdown = ["before", "", "| A | B |", "| --- | --- |", "| 1 | 2 |"].join("\n");
        let editor = cx.new(|cx| Editor::from_markdown(cx, markdown, None));

        editor.update(cx, |editor, cx| {
            // Start from a body cell, not the header, to confirm Block Up leaves
            // the whole table instead of stepping to the cell above.
            let cell = table_root(editor, cx)
                .read(cx)
                .table_runtime
                .as_ref()
                .expect("table runtime")
                .rows
                .last()
                .and_then(|row| row.first())
                .cloned()
                .expect("body cell");
            editor.on_block_event(cell, &BlockEvent::RequestBlockUp, cx);

            let preceding = editor.document.visible_blocks()[0].entity.clone();
            assert_eq!(preceding.read(cx).display_text(), "before");
            assert_eq!(editor.pending_focus, Some(preceding.entity_id()));
        });
    }

    #[gpui::test]
    async fn block_down_into_table_focuses_header_cell(cx: &mut TestAppContext) {
        let markdown = ["before", "", "| A | B |", "| --- | --- |", "| 1 | 2 |"].join("\n");
        let editor = cx.new(|cx| Editor::from_markdown(cx, markdown, None));

        editor.update(cx, |editor, cx| {
            let paragraph = editor
                .document
                .first_root()
                .expect("paragraph root")
                .clone();
            editor.on_block_event(paragraph, &BlockEvent::RequestBlockDown, cx);

            let header_cell = table_root(editor, cx)
                .read(cx)
                .table_runtime
                .as_ref()
                .expect("table runtime")
                .header
                .first()
                .map(|cell| cell.entity_id());
            assert_eq!(editor.pending_focus, header_cell);
        });
    }

    #[gpui::test]
    async fn down_out_of_code_block_focuses_following_block(cx: &mut TestAppContext) {
        let editor =
            cx.new(|cx| Editor::from_markdown(cx, "```rust\nab\n```\n\nafter".to_string(), None));

        editor.update(cx, |editor, cx| {
            let code = editor.document.first_root().expect("code root").clone();
            assert!(code.read(cx).kind().is_code_block());
            // Down from the language field emits RequestFocusNext; with a block
            // below, focus lands there rather than creating anything.
            editor.on_block_event(
                code,
                &BlockEvent::RequestFocusNext { preferred_x: None },
                cx,
            );

            let following = editor.document.visible_blocks()[1].entity.clone();
            assert_eq!(following.read(cx).display_text(), "after");
            assert_eq!(editor.document.root_count(), 2);
            assert_eq!(editor.pending_focus, Some(following.entity_id()));
        });
    }

    #[gpui::test]
    async fn down_out_of_trailing_code_block_creates_and_focuses_paragraph(
        cx: &mut TestAppContext,
    ) {
        let editor = cx.new(|cx| Editor::from_markdown(cx, "```rust\nab\n```".to_string(), None));

        editor.update(cx, |editor, cx| {
            let code = editor.document.first_root().expect("code root").clone();
            assert_eq!(editor.document.root_count(), 1);
            editor.on_block_event(
                code,
                &BlockEvent::RequestFocusNext { preferred_x: None },
                cx,
            );

            let roots = editor.document.root_blocks();
            assert_eq!(roots.len(), 2);
            assert_eq!(roots[1].read(cx).kind(), BlockKind::Paragraph);
            assert_eq!(roots[1].read(cx).display_text(), "");
            assert_eq!(editor.pending_focus, Some(roots[1].entity_id()));
        });
    }

    #[gpui::test]
    async fn down_out_of_trailing_math_block_creates_and_focuses_paragraph(
        cx: &mut TestAppContext,
    ) {
        // Same miss as code blocks, one of the other multi-line widget blocks.
        let editor = cx.new(|cx| Editor::from_markdown(cx, "$$\nx^2\n$$".to_string(), None));

        editor.update(cx, |editor, cx| {
            let math = editor.document.first_root().expect("math root").clone();
            assert_eq!(math.read(cx).kind(), BlockKind::MathBlock);
            editor.on_block_event(
                math,
                &BlockEvent::RequestFocusNext { preferred_x: None },
                cx,
            );

            let roots = editor.document.root_blocks();
            assert_eq!(roots.len(), 2);
            assert_eq!(roots[1].read(cx).kind(), BlockKind::Paragraph);
            assert_eq!(editor.pending_focus, Some(roots[1].entity_id()));
        });
    }

    #[gpui::test]
    async fn down_at_end_of_trailing_paragraph_creates_nothing(cx: &mut TestAppContext) {
        // Regression guard: ordinary text blocks must not sprout a paragraph.
        let editor = cx.new(|cx| Editor::from_markdown(cx, "hello".to_string(), None));

        editor.update(cx, |editor, cx| {
            let paragraph = editor.document.first_root().expect("paragraph").clone();
            editor.on_block_event(
                paragraph,
                &BlockEvent::RequestFocusNext { preferred_x: None },
                cx,
            );

            // No trailing paragraph is invented for an ordinary text block.
            assert_eq!(editor.document.root_count(), 1);
        });
    }


/// 格子里打字只改一格：不许为它把整张表的记录克隆一遍（读全部格子实体 +
/// 重建整份 `TableData`，百行百列表上单格打字付整表的克隆钱）。整表同步保留给
/// 结构操作做正确性兜底。
#[gpui::test]
async fn typing_in_a_table_cell_does_not_resync_the_whole_table_record(
    cx: &mut TestAppContext,
) {
    let cx = cx.add_empty_window();
    let editor = cx.new(|cx| {
        Editor::from_markdown(cx, "| 甲 | 乙 |\n| --- | --- |\n| 丙 | 丁 |\n".to_string(), None)
    });

    let cell = editor.read_with(cx, |editor, _cx| {
        editor
            .table_cells
            .values()
            .find(|binding| {
                binding.position == crate::components::TableCellPosition { row: 1, column: 0 }
            })
            .map(|binding| binding.cell.clone())
            .expect("夹具该有 (1,0) 格子")
    });

    let before = editor.read_with(cx, |editor, _cx| editor.table_record_full_syncs.get());
    cell.update(cx, |cell, cx| {
        cell.replace_text_in_visible_range(0..0, "X", None, false, cx);
    });
    let after = editor.read_with(cx, |editor, _cx| editor.table_record_full_syncs.get());
    assert_eq!(
        after - before,
        0,
        "格子里打字触发了整表记录同步（应只增量写活动格）"
    );

    // 行为等价：记录里这一格的内容必须跟上（保存与结构操作读的是它）。
    editor.update(cx, |editor, cx| {
        let table = editor
            .document
            .root_blocks()
            .iter()
            .find(|block| block.read(cx).kind() == BlockKind::Table)
            .cloned()
            .expect("夹具该有表格块");
        let table_data = table
            .read(cx)
            .record
            .table
            .clone()
            .expect("表格块该有记录");
        assert_eq!(table_data.rows[0][0].visible_text(), "X丙");
        assert_eq!(table_data.rows[0][1].visible_text(), "丁", "别的格子被同步弄脏了");
    });

    // 正控：结构操作（格子里回车 → 表后插段落）仍走整表同步兜底。
    let before_structural = editor.read_with(cx, |editor, _cx| {
        editor.table_record_full_syncs.get()
    });
    cell.update(cx, |_cell, cx| {
        cx.emit(BlockEvent::RequestNewline {
            trailing: InlineTextTree::plain(String::new()),
            source_already_mutated: false,
        });
    });
    let after_structural = editor.read_with(cx, |editor, _cx| {
        editor.table_record_full_syncs.get()
    });
    assert_eq!(
        after_structural - before_structural,
        1,
        "结构操作前的整表同步兜底丢了"
    );
    editor.update(cx, |editor, cx| {
        let roots = editor.document.root_blocks();
        assert_eq!(roots.len(), 2, "表后该多出一个空段落");
        assert_eq!(roots[1].read(cx).kind(), BlockKind::Paragraph);
    });
}

    /// ragged 表（某行格子比表头少，合并单元格的历史文档）上按 → 越过最后
    /// 一格时要离开表格，不能静默不动。
    #[gpui::test]
    async fn horizontal_move_on_a_ragged_table_leaves_the_table(cx: &mut TestAppContext) {
        let editor = cx.new(|cx| {
            Editor::from_markdown(
                cx,
                "| a | b | c |\n| --- | --- | --- |\n| 1 | 2 | 3 |\n\n尾段\n".to_string(),
                None,
            )
        });
        editor.update(cx, |editor, cx| {
            let table = editor.document.root_blocks()[0].clone();
            let last_cell = {
                let runtime = table
                    .read(cx)
                    .table_runtime
                    .as_ref()
                    .expect("原生表格应有运行时");
                runtime.rows[0][1].clone()
            };
            // 模拟合并单元格：把最后一行截成两格。
            table.update(cx, |block, _cx| {
                if let Some(runtime) = block.table_runtime.as_mut().map(std::sync::Arc::make_mut) {
                    runtime.rows[0].pop();
                }
            });
            let trailing_block = editor.document.root_blocks()[1].entity_id();
            editor.focus_block(last_cell.entity_id());
            let binding = editor
                .table_cell_binding(last_cell.entity_id())
                .expect("最后一行第二格应有绑定");
            assert_eq!(
                binding.position,
                crate::components::TableCellPosition { row: 1, column: 1 },
                "夹具选错了格子"
            );
            editor.on_table_cell_event(
                binding,
                &BlockEvent::RequestTableCellMoveHorizontal { delta: 1 },
                cx,
            );
            assert_ne!(
                editor.active_entity_id,
                Some(last_cell.entity_id()),
                "焦点还停在原格：右移静默失败"
            );
            assert_eq!(
                editor.active_entity_id,
                Some(trailing_block),
                "越过 ragged 表尾后应把焦点交给相邻块"
            );
        });
    }

    /// ragged 表上垂直移动：目标行短于表头时列号按该行实际格数钳制。
    #[gpui::test]
    async fn vertical_move_on_a_ragged_table_clamps_to_the_short_row(cx: &mut TestAppContext) {
        let editor = cx.new(|cx| {
            Editor::from_markdown(
                cx,
                "| a | b | c |\n| --- | --- | --- |\n| 1 | 2 | 3 |".to_string(),
                None,
            )
        });
        editor.update(cx, |editor, cx| {
            let table = editor.document.root_blocks()[0].clone();
            let header_cell = {
                let runtime = table
                    .read(cx)
                    .table_runtime
                    .as_ref()
                    .expect("原生表格应有运行时");
                runtime.header[2].clone()
            };
            table.update(cx, |block, _cx| {
                if let Some(runtime) = block.table_runtime.as_mut().map(std::sync::Arc::make_mut) {
                    runtime.rows[0].pop();
                }
            });
            editor.focus_block(header_cell.entity_id());
            let binding = editor
                .table_cell_binding(header_cell.entity_id())
                .expect("表头第三格应有绑定");
            editor.on_table_cell_event(
                binding,
                &BlockEvent::RequestTableCellMoveVertical { delta: 1 },
                cx,
            );
            let focused = editor
                .active_entity_id
                .and_then(|id| editor.table_cell_binding(id))
                .expect("落点应仍在表格里");
            assert_eq!(
                focused.position,
                crate::components::TableCellPosition { row: 1, column: 1 },
                "短行上的列号没有按该行格数钳制"
            );
        });
    }
