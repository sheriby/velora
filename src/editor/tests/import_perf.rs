//! G8 渐进导入的功能正确性：分块任务边界与整篇导入逐字节一致、结构编辑
//! 冲掉挂起任务、流式导入完整落盘。墙钟预算那条（打开耗时）在
//! `perf_budgets.rs`，随整族性能闸门默认 `#[ignore]`。
use super::common::*;

/// roadmap G8：分块导入的任务边界必须与一次整篇导入逐字节一致。
///
/// 小预算把一份小文档切成很多块，覆盖空白行串、列表/段落紧邻、定界符、
/// 表格、围栏、公式、前导 frontmatter 等边界。
#[gpui::test]
async fn progressive_import_matches_single_pass_import(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let markdown = progressive_import_fixture();

    let baseline = progressive_test_editor(cx, markdown.clone(), usize::MAX);
    let (expected_text, expected_blocks, expected_raw) = cx.read(|cx| {
        baseline.read_with(cx, |editor, cx| {
            assert!(editor.document.pending_tail().is_none());
            (
                editor.document.markdown_text(cx),
                editor.document.visible_blocks().len(),
                editor.document.raw_source_text(cx),
            )
        })
    });

    for budget in [1, 2, 3, 5, 8] {
        let editor = progressive_test_editor(cx, markdown.clone(), budget);
        // 未建完时文本就已完整到可保存：已建块是序列化结果，尾段是逐行原文，
        // 重新导入这份文本必须得到与整篇导入相同的文档（保存不丢内容）。
        let mid_stream = cx.read(|cx| {
            editor.read_with(cx, |editor, cx| {
                assert!(editor.document.pending_tail().is_some());
                editor.document.markdown_text(cx)
            })
        });
        assert!(mid_stream.contains("末尾段落"), "预算 {budget}：尾段内容缺失");
        let reparsed = progressive_test_editor(cx, mid_stream, usize::MAX);
        let reparsed_text = cx.read(|cx| {
            reparsed.read_with(cx, |editor, cx| editor.document.markdown_text(cx))
        });
        assert_eq!(
            reparsed_text, expected_text,
            "预算 {budget}：未建完的文本重新导入后与整篇导入不一致"
        );

        let deadline = Instant::now() + Duration::from_secs(30);
        while cx
            .read(|cx| editor.read_with(cx, |editor, _cx| editor.document.pending_tail().is_some()))
        {
            assert!(Instant::now() < deadline, "预算 {budget}：续建未完成");
            cx.run_until_parked();
        }

        cx.read(|cx| {
            editor.read_with(cx, |editor, cx| {
                assert_eq!(
                    editor.document.visible_blocks().len(),
                    expected_blocks,
                    "预算 {budget}：块数与整篇导入不一致"
                );
                assert_eq!(
                    editor.document.markdown_text(cx),
                    expected_text,
                    "预算 {budget}：建完后文本与整篇导入不一致"
                );
                assert_eq!(
                    editor.document.raw_source_text(cx),
                    expected_raw,
                    "预算 {budget}：原文视图与整篇导入不一致"
                );
            })
        });
    }
}

/// roadmap G8：结构编辑（真实的块插入入口）必须先补建完剩余块再改树。
#[gpui::test]
async fn structural_edit_flushes_the_pending_import(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let markdown = progressive_import_fixture();
    let baseline = progressive_test_editor(cx, markdown.clone(), usize::MAX);
    let baseline_count = cx.read(|cx| {
        baseline.read_with(cx, |editor, _cx| editor.document.visible_blocks().len())
    });

    let editor = progressive_test_editor(cx, markdown.clone(), 2);
    cx.read(|cx| {
        editor.read_with(cx, |editor, _cx| {
            assert!(editor.document.pending_tail().is_some());
        })
    });

    cx.update(|cx| {
        editor.update(cx, |editor, cx| {
            let block = Editor::new_block(cx, BlockRecord::paragraph("新插入的块"));
            editor.document.insert_blocks_at(None, 0, vec![block], cx);
        });
    });

    cx.read(|cx| {
        editor.read_with(cx, |editor, cx| {
            let text = editor.document.markdown_text(cx);
            assert!(
                editor.document.pending_tail().is_none(),
                "结构编辑后不应再有挂起的尾段"
            );
            assert!(text.contains("新插入的块"));
            assert!(text.contains("末尾段落"), "尾段内容在结构编辑后丢失");
            assert_eq!(
                editor.document.visible_blocks().len(),
                baseline_count + 1,
                "补建 + 插入后的块数不符"
            );
        })
    });
}

/// roadmap G8：超大文档续建完成后，保存到磁盘的仍是完整文本。
#[gpui::test]
async fn streamed_document_saves_complete_text_to_disk(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let markdown = progressive_import_fixture();
    let path = temp_markdown_path("progressive-streamed-save");
    fs::write(&path, &markdown).expect("write fixture");
    let cleanup_path = path.clone();
    cx.on_quit(move || {
        let _ = fs::remove_file(&cleanup_path);
    });

    let expected_source = markdown.clone();
    let (editor, cx) = cx.add_window_view({
        let path = path.clone();
        move |_window, cx| {
            Editor::from_markdown_with_chunk_budget(cx, markdown.clone(), Some(path), 2)
        }
    });
    redraw(cx);
    cx.read(|cx| {
        editor.read_with(cx, |editor, _cx| {
            assert!(
                editor.document.pending_tail().is_none(),
                "窗口打开后续建任务应已跑完"
            );
        })
    });

    cx.simulate_input(" x");
    redraw(cx);
    editor.read_with(cx, |editor, _cx| {
        assert!(editor.document_dirty);
    });

    cx.dispatch_action(SaveDocument);
    redraw(cx);
    // 新语义：保存写缓冲区，落盘的就是「原文件 + 那一处改动」。
    // 旧断言拿整篇重新序列化的结果来比，等于默认了未编辑的块可以被改写。
    let saved = fs::read_to_string(&path).expect("read saved markdown");
    assert_eq!(
        saved,
        format!(" x{expected_source}"),
        "续建的文档保存后不是「原文 + 一处改动」"
    );
    assert!(saved.contains("末尾段落"), "续建后的文档缺少尾段");
    editor.read_with(cx, |editor, _cx| {
        assert!(!editor.document_dirty);
    });
}

fn progressive_test_editor(
    cx: &mut TestAppContext,
    markdown: String,
    chunk_budget: usize,
) -> gpui::Entity<Editor> {
    cx.update(|cx| {
        cx.new(|cx| {
            Editor::from_markdown_with_chunk_budget(cx, markdown.clone(), None, chunk_budget)
        })
    })
}

/// 一份刻意包含各种任务边界的短文档：frontmatter、懒惰续行、未闭合反引号、
/// 空行串、列表与段落紧邻、有序列表、引用、围栏、表格、定界符、缩进代码、
/// 公式、任务项、结尾无换行。
fn progressive_import_fixture() -> String {
    [
        "---",
        "title: 边界",
        "---",
        "",
        "开头段落",
        "紧跟的第二行",
        "",
        "# 标题",
        "正文 `未闭合的反引号",
        "",
        "后面的行补上闭合 `",
        "",
        "- 一",
        "- 二",
        "  - 嵌套项",
        "",
        "   ",
        "",
        "1. 甲",
        "2. 乙",
        "",
        "> 引用",
        "> 续行",
        "",
        "```rust",
        "fn main() {}",
        "```",
        "",
        "| a | b |",
        "| --- | --- |",
        "| 1 | 2 |",
        "表格后的段落",
        "",
        "标题二",
        "===",
        "",
        "段落紧邻列表",
        "- 紧邻项",
        "",
        "---",
        "中段分隔线后的内容",
        "---",
        "",
        "",
        "",
        "   缩进代码",
        "",
        "$$",
        "x^2",
        "$$",
        "",
        "- [ ] 任务",
        "",
        "1. 续号甲",
        "2. 续号乙",
        "",
        "末尾段落",
    ]
    .join("\n")
}
/// 懒导入还留着尾部时，落在前段根块里的粘贴不该整篇重建：区间之外的
/// 材料化块原样保留，未物化的尾部继续挂着。
#[gpui::test]
async fn multiline_paste_before_the_pending_tail_keeps_the_tail(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let markdown = (0..10)
        .map(|index| format!("paragraph {index}\n\n"))
        .collect::<String>();
    let editor = progressive_test_editor(cx, markdown, 3);
    let roots = cx.read(|cx| {
        editor.read_with(cx, |editor, _cx| editor.document.root_blocks().to_vec())
    });
    assert!(
        roots.len() >= 2,
        "夹具应已物化至少两根根块，实际 {}",
        roots.len()
    );
    cx.read(|cx| {
        editor.read_with(cx, |editor, _cx| {
            assert!(editor.document.pending_tail().is_some(), "夹具应留有尾部");
        })
    });
    let unrelated = roots.last().expect("有根块").entity_id();
    let first = roots[0].clone();
    cx.update(|cx| {
        editor.update(cx, |editor, cx| {
            editor.on_block_event(
                first,
                &crate::components::BlockEvent::RequestPasteMultiline {
                    leading: crate::components::InlineTextTree::plain(String::new()),
                    lines: vec!["甲".to_string(), "乙".to_string()],
                    trailing: crate::components::InlineTextTree::plain(String::new()),
                },
                cx,
            );
        });
    });
    cx.read(|cx| {
        editor.read_with(cx, |editor, _cx| {
            assert!(
                editor.document.pending_tail().is_some(),
                "前段粘贴不该把未物化尾部整段建完"
            );
            assert!(
                editor
                    .document
                    .root_blocks()
                    .iter()
                    .any(|root| root.entity_id() == unrelated),
                "粘贴之外的根块被换掉了"
            );
        })
    });
}
/// 首次回车落在前段根块时不该把剩余尾部整段物化：结构命令只动这一根，
/// 未物化尾部保持挂起，最后一根材料化根块原样保留。
#[gpui::test]
async fn newline_before_the_pending_tail_keeps_the_tail(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let markdown = (0..10)
        .map(|index| format!("paragraph {index}\n\n"))
        .collect::<String>();
    let editor = progressive_test_editor(cx, markdown, 3);
    let (roots, last_root, first) = cx.read(|cx| {
        editor.read_with(cx, |editor, _cx| {
            assert!(editor.document.pending_tail().is_some(), "夹具应留有尾部");
            let roots = editor.document.root_blocks().to_vec();
            (
                roots.clone(),
                roots.last().map(|root| root.entity_id()),
                roots[0].clone(),
            )
        })
    });
    assert!(roots.len() >= 2, "夹具应已物化至少两根根块");
    let last_root = last_root.expect("有根块");
    cx.update(|cx| {
        editor.update(cx, |editor, cx| {
            editor.on_block_event(
                first,
                &crate::components::BlockEvent::RequestNewline {
                    trailing: crate::components::InlineTextTree::plain(String::new()),
                    source_already_mutated: false,
                },
                cx,
            );
        });
    });
    cx.read(|cx| {
        editor.read_with(cx, |editor, _cx| {
            assert!(
                editor.document.pending_tail().is_some(),
                "前段回车不该把未物化尾部整段建完"
            );
            assert!(
                editor
                    .document
                    .root_blocks()
                    .iter()
                    .any(|root| root.entity_id() == last_root),
                "回车之外的根块被换掉了"
            );
        });
    });
}
#[gpui::test]
async fn remediation_newline_in_workspace_tab_preserves_focus_and_tail_spans(
    cx: &mut TestAppContext,
) {
    init_editor_test_app(cx);
    let path = temp_markdown_path("opening-newline");
    let source = (0..700)
        .map(|index| format!("第{index}段。\n\n"))
        .collect::<String>();
    fs::write(&path, &source).unwrap();
    cx.on_quit({
        let path = path.clone();
        move || fs::remove_file(path).unwrap()
    });
    let (editor, view) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, "起始页".into(), None));
    editor.update_in(view, |editor, window, cx| {
        editor.open_workspace_file(path, window, cx);
        assert!(editor.document.pending_tail().is_some());
        let first = editor.document.first_root().unwrap().clone();
        editor.on_block_event(
            first,
            &BlockEvent::RequestNewline {
                trailing: InlineTextTree::plain("新段"),
                source_already_mutated: false,
            },
            cx,
        );
        let focused = editor.active_entity_id.unwrap();
        let edited = editor.buffer.text();
        assert!(edited.contains("新段"));
        while editor.document.pending_tail().is_some() {
            editor.materialize_pending_chunk(73, cx);
        }
        assert_eq!(editor.buffer.text(), edited);
        let active = editor.document.block_entity_by_id(focused).unwrap();
        assert_eq!(active.read(cx).display_text(), "新段");
        let last = editor.document.root_blocks().iter()
            .find(|root| root.read(cx).display_text() == "第699段。").unwrap();
        let span = editor.document.source_span_of(last.entity_id()).unwrap();
        assert_eq!(editor.buffer.slice(span), "第699段。");
        editor.undo_document(cx);
        assert_eq!(editor.buffer.text(), source);
    });
}

/// 回车落在最后一根材料化根块上（紧邻未物化尾部）时同样不该整段物化：
/// 懒导入的分块边界只落在根边界，回车只改这一根与它的新兄弟。
#[gpui::test]
async fn newline_at_the_materialized_boundary_keeps_the_tail(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let markdown = (0..10)
        .map(|index| format!("paragraph {index}\n\n"))
        .collect::<String>();
    let editor = progressive_test_editor(cx, markdown, 3);
    let (last_root, first_root_id) = cx.read(|cx| {
        editor.read_with(cx, |editor, _cx| {
            assert!(editor.document.pending_tail().is_some(), "夹具应留有尾部");
            let roots = editor.document.root_blocks();
            (
                roots.last().expect("有根块").clone(),
                roots.first().expect("有根块").entity_id(),
            )
        })
    });
    cx.update(|cx| {
        editor.update(cx, |editor, cx| {
            editor.on_block_event(
                last_root,
                &crate::components::BlockEvent::RequestNewline {
                    trailing: crate::components::InlineTextTree::plain(String::new()),
                    source_already_mutated: false,
                },
                cx,
            );
        });
    });
    cx.read(|cx| {
        editor.read_with(cx, |editor, _cx| {
            assert!(
                editor.document.pending_tail().is_some(),
                "接缝上的回车不应把未物化尾部整段建完"
            );
            assert!(
                editor
                    .document
                    .root_blocks()
                    .iter()
                    .any(|root| root.entity_id() == first_root_id),
                "回车之外的根块被换掉了"
            );
        });
    });
}


#[gpui::test]
async fn audit_open_workspace_first_draw_can_edit_before_tail_is_ready(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let path = temp_markdown_path("first-draw");
    let source = "中段正文。\n\n".repeat(3000);
    fs::write(&path, &source).unwrap();
    let (editor, view) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "现有文档".into(), None));
    editor.update_in(view, |editor, window, cx| {
        editor.open_workspace_file(path.clone(), window, cx);
        assert!(editor.document.pending_tail().is_some());
        assert!(editor.document.root_count() <= 256);
        let first = editor.document.first_root().unwrap().clone();
        first.update(cx, |block, cx| block.replace_text_in_visible_range(0..0, "首键", None, false, cx));
    });
    view.run_until_parked();
    editor.read_with(view, |editor, _| {
        assert!(editor.document.pending_tail().is_none());
        assert_eq!(editor.buffer.text(), format!("首键{source}"));
        let span = editor.document.source_span_of(editor.document.root_blocks().last().unwrap().entity_id()).unwrap();
        assert!(span.end >= source.len());
    });
    fs::remove_file(path).unwrap();
}

#[gpui::test]
fn audit_tail_mapping_uses_indexed_root_location(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let text = (0..512).map(|index| format!("段{index}\n\n")).collect::<String>();
    let editor = cx.new(|cx| Editor::from_markdown_with_chunk_budget(cx, text, None, usize::MAX));
    editor.read_with(cx, |editor, cx| {
        let root = editor.document.root_blocks().iter().rev().find(|root| root.read(cx).display_text() == "段511").unwrap();
        crate::editor::tree::ROOT_LOOKUP_VISITS.set(0);
        let mapping = editor.source_mapping_for_entity(root.entity_id(), cx).unwrap();
        assert_eq!(mapping.entity.entity_id(), root.entity_id());
        assert!(crate::editor::tree::ROOT_LOOKUP_VISITS.get() <= 2);
    });
}

#[gpui::test]
fn audit_perf02_plain_tail_keeps_reference_tables_and_first_page_cells(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let text = format!("| 列 |\n| --- |\n| 单元格 |\n\n{}", "普通段落\n\n".repeat(800));
    let editor = progressive_test_editor(cx, text.clone(), 2);
    editor.update(cx, |editor, cx| {
        assert!(editor.document.pending_tail().is_some());
        let table = editor.document.visible_blocks().iter()
            .find(|visible| visible.entity.read(cx).kind() == BlockKind::Table)
            .expect("首屏表格").entity.clone();
        let cell = table.read(cx).table_runtime.as_ref().unwrap().header.first().unwrap().clone();
        let passes = editor.reference_registry_rebuilds.get();
        while editor.materialize_next_pending_chunk(cx) {}
        assert!(editor.document.pending_tail().is_none());
        assert_eq!(editor.buffer.text(), text);
        assert_eq!(table.read(cx).table_runtime.as_ref().unwrap().header.first().unwrap().entity_id(),
                   cell.entity_id(), "尾部续建不能替换用户正编辑的首屏单元格");
        assert_eq!(editor.reference_registry_rebuilds.get(), passes,
                   "没有新引用的续建不应重扫全文");
        assert!(editor.table_cell_binding(cell.entity_id()).is_some());
    });
}
