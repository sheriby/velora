use super::super::{Editor, WorkspaceSearchScope};
use super::tabs_sessions::{init_review_workspace_app, review_workspace_fixture};
use crate::components::UndoCaptureKind;
use gpui::{Context, TestAppContext};
use std::{fs, time::Instant};

#[gpui::test]
async fn audit_replace_cross_block_replace_then_close(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "second-replace-close");
    let path = root.join("note.md");
    let source = "head\n\nalpha\n\nmid\n\ntail\n";
    fs::write(&path, source).unwrap();
    let (editor, view) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update_in(view, |editor, window, cx| {
        editor.open_workspace_file(path.clone(), window, cx);
        assert!(!editor.document_dirty);
        editor.open_document_find(cx);
        editor.workspace.search_query = r"alpha\n\nmid".into();
        editor.workspace.search_use_regex = true;
        editor.workspace.replace_query = "Z".into();
        editor.request_replace_all_matches(cx);
        assert!(editor.modal_is_open());
        editor.dismiss_modal(1, window, cx);
    });
    view.run_until_parked();
    editor.update_in(view, |editor, window, cx| {
        assert_eq!(editor.buffer.text(), "head\n\nZ\n\ntail\n");
        println!(
            "replace_close dirty={} revision={}",
            editor.document_dirty, editor.document_revision
        );
        editor.close_workspace_document(&path, window, cx);
    });
    view.run_until_parked();
    let prompt = editor.read_with(view, |editor, _| editor.modal_is_open());
    let tab = editor.read_with(view, |editor, _| {
        editor
            .workspace
            .open_documents
            .iter()
            .any(|tab| tab.path == path)
    });
    let disk = fs::read_to_string(&path).unwrap();
    println!("replace_close prompt={prompt} tab={tab} disk={disk:?}");
    assert!(
        prompt || disk == "head\n\nZ\n\ntail\n",
        "关闭标签应询问保存或保留新正文"
    );
}

#[gpui::test]
async fn audit_replace_overlapping_fuzzy_replace_preserves_suffix(cx: &mut TestAppContext) {
    use super::super::{SearchMatcher, replace_in_source};
    init_review_workspace_app(cx);
    let (editor, view) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "aaaZ".into(), None));
    editor.update_in(view, |editor, window, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_query = "aa".into();
        editor.workspace.search_fuzzy = true;
        editor.workspace.replace_query.clear();
        let hits = editor.document_matches(cx).unwrap();
        assert_eq!(
            hits.iter().map(|hit| hit.range.clone()).collect::<Vec<_>>(),
            [0..2, 1..3]
        );
        let disk = replace_in_source(
            "aaaZ",
            &SearchMatcher::new("aa", editor.search_options()),
            "",
        );
        assert_eq!(disk, "aZ");
        editor.request_replace_all_matches(cx);
        editor.dismiss_modal(1, window, cx);
    });
    view.run_until_parked();
    let after = editor.read_with(view, |editor, _| editor.buffer.text());
    println!("fuzzy_replace actual={after:?}");
    assert!(after.ends_with('Z'), "两个命中的并集都没有覆盖 Z");
}

#[gpui::test]
async fn audit_replace_replace_current_cross_block(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let (editor, view) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, "head\n\nalpha\n\nmid\n\ntail".into(), None)
    });
    editor.update_in(view, |editor, window, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_query = r"alpha\n\nmid".into();
        editor.workspace.search_use_regex = true;
        editor.workspace.replace_query = "Z".into();
        editor.schedule_workspace_search(cx);
        assert_eq!(editor.workspace.document_active_range, Some(6..16));
        assert!(editor.replace_current_search_match(window, cx));
    });
    view.run_until_parked();
    assert_eq!(
        editor.read_with(view, |editor, _| editor.buffer.text()),
        "head\n\nZ\n\ntail"
    );
}

// 密集、不相交命中的隔离实验。稀疏命中需另做分组，以限制撤销负载。
fn dense_replace(editor: &mut Editor, cx: &mut Context<Editor>) -> usize {
    let hits = editor.document_matches(cx).unwrap();
    let source = editor.current_document_source(cx);
    let replacement = editor.workspace.replace_query.clone();
    let affected = hits.first().unwrap().range.start..hits.last().unwrap().range.end;
    let mut text = String::new();
    let mut cursor = affected.start;
    for hit in hits.iter() {
        text.push_str(&source[cursor..hit.range.start]);
        text.push_str(&replacement);
        cursor = hit.range.end;
    }
    editor.prepare_undo_capture(UndoCaptureKind::NonCoalescible, cx);
    editor.write_back_cross_block_source_edit(affected, &text, cx);
    editor.finalize_pending_undo_capture(cx);
    editor.workspace.document_active_range = None;
    editor.mark_dirty_written_back(cx);
    hits.len()
}

fn individual_buffer_edits(editor: &mut Editor, cx: &mut Context<Editor>) -> usize {
    let hits = editor.document_matches(cx).unwrap();
    let edits = hits
        .iter()
        .map(|hit| crate::ai::ProposedEdit {
            range: hit.range.clone(),
            replacement: editor.workspace.replace_query.clone(),
        })
        .collect::<Vec<_>>();
    editor.apply_ai_source_edits(&edits, cx);
    editor.workspace.document_active_range = None;
    hits.len()
}

#[gpui::test]
#[ignore = "审计墙钟测量，单进程运行"]
async fn audit_replace_bench_dense_replace(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    for (rows, sparse) in [(250, false), (500, false), (1000, false), (1000, true)] {
        for trial in 0..5 {
            for offset in 0..3 {
                let variant = (trial + offset) % 3;
                let source = if sparse {
                    format!(
                        "待处理 velora。\n\n{}待处理 velora。\n\n",
                        "普通段落 other_。\n\n".repeat(rows - 2)
                    )
                } else {
                    "待处理 velora。\n\n".repeat(rows)
                };
                let expected_count = if sparse { 2 } else { rows };
                let expected = source.replace("velora", "after_");
                let (editor, view) =
                    cx.add_window_view(|_, cx| Editor::from_markdown(cx, source.clone(), None));
                editor.update(view, |editor, cx| {
                    editor.open_document_find(cx);
                    editor.workspace.search_query = "velora".into();
                    editor.workspace.replace_query = "after_".into();
                    editor.schedule_workspace_search(cx);
                    assert_eq!(
                        editor.search_result_count(WorkspaceSearchScope::Document),
                        expected_count
                    );
                });
                let initial_scans =
                    editor.read_with(view, |editor, _| editor.document_match_scans.get());
                let start = Instant::now();
                let count = editor.update_in(view, |editor, window, cx| match variant {
                    0 => editor.replace_all_document_matches(window, cx),
                    1 => dense_replace(editor, cx),
                    _ => individual_buffer_edits(editor, cx),
                });
                view.run_until_parked();
                let elapsed = start.elapsed().as_nanos();
                let (scans, history) = editor.read_with(view, |editor, _| {
                    assert_eq!(editor.buffer.text(), expected);
                    assert!(editor.document_dirty);
                    (
                        editor.document_match_scans.get() - initial_scans,
                        editor.undo_history_byte_len(),
                    )
                });
                assert_eq!(count, expected_count);
                println!(
                    "dense\t{rows}\t{sparse}\t{trial}\t{variant}\t{elapsed}\t{scans}\t{history}"
                );
                if variant != 0 {
                    editor.update(view, |editor, cx| editor.undo_document(cx));
                    assert_eq!(
                        editor.read_with(view, |editor, _| editor.buffer.text()),
                        source
                    );
                    editor.update(view, |editor, cx| editor.redo_document(cx));
                    assert_eq!(
                        editor.read_with(view, |editor, _| editor.buffer.text()),
                        expected
                    );
                }
                view.update(|window, _| window.remove_window());
            }
        }
    }
}

#[gpui::test]
async fn audit_replace_mixed_hit_order_keeps_all_writes(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    for (source, expected) in [
        ("omega here\n\nalpha\n\nmid\n", "Q\n\nQ\n"),
        ("alpha\n\nmid\n\nomega here\n", "Q\n\nQ\n"),
    ] {
        let (editor, view) =
            cx.add_window_view(|_, cx| Editor::from_markdown(cx, source.into(), None));
        editor.update_in(view, |editor, window, cx| {
            editor.open_document_find(cx);
            editor.workspace.search_query = r"alpha\n\nmid|omega here".into();
            editor.workspace.search_use_regex = true;
            editor.workspace.replace_query = "Q".into();
            assert_eq!(editor.replace_all_document_matches(window, cx), 2);
        });
        view.run_until_parked();
        let after = editor.read_with(view, |editor, _| editor.buffer.text());
        println!("mixed-order before={source:?} result={after:?}");
        assert_eq!(after, expected);
        view.update(|window, _| window.remove_window());
    }
}

#[gpui::test]
async fn audit_replace_compare_replacement_markup(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    for (source, replacement) in [
        ("key", "**bold**"),
        ("head\n\nkey\n\ntail", "- list"),
        ("__key__", "[x](example.org)"),
        ("key", "("),
    ] {
        let mut outputs = Vec::new();
        for variant in 0..2 {
            let (editor, view) =
                cx.add_window_view(|_, cx| Editor::from_markdown(cx, source.into(), None));
            editor.update_in(view, |editor, window, cx| {
                editor.open_document_find(cx);
                editor.workspace.search_query = "key".into();
                editor.workspace.replace_query = replacement.into();
                if variant == 0 {
                    assert_eq!(editor.replace_all_document_matches(window, cx), 1);
                } else {
                    assert_eq!(dense_replace(editor, cx), 1);
                }
            });
            view.run_until_parked();
            outputs.push(editor.read_with(view, |editor, _| editor.buffer.text()));
            view.update(|window, _| window.remove_window());
        }
        println!(
            "markup source={source:?} replacement={replacement:?} original={:?} batch={:?}",
            outputs[0], outputs[1]
        );
        if replacement == "(" {
            assert_eq!(outputs[1], "(");
            assert_eq!(outputs[0], "(", "查找框的替换文本应从原文中替掉整个命中");
        }
    }
}
