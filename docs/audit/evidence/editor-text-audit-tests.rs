use super::common::*;

#[gpui::test]
async fn audit_fs_01_recovery_must_not_overwrite_the_restart_disk_version(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let root = std::env::temp_dir().join(format!("velora-audit-recovery-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(root);
    let _config = crate::config::override_test_config_root(root.join("config"));
    let path = root.join("note.md");
    let original = "崩溃前的文件\n";
    let disk_after_restart = "外部编辑的新版本\n";
    let recovered = "崩溃前尚未保存的草稿\n";
    fs::write(&path, original).unwrap();
    let snapshot = crate::config::RecoverySnapshot {
        id: uuid::Uuid::new_v4(),
        source_path: Some(path.clone()),
        markdown: recovered.into(),
    };
    crate::config::save_recovery_snapshot(&snapshot).unwrap();
    fs::write(&path, disk_after_restart).unwrap();

    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    let merged = editor.update_in(cx, |editor, window, cx| {
        editor.open_workspace_file(path.clone(), window, cx);
        editor.merge_recovery_snapshot(&path, recovered, snapshot.id, window, cx)
    });
    if merged {
        assert_eq!(editor.read_with(cx, |editor, _| editor.buffer.text()), recovered);
    }
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    let actual = fs::read_to_string(&path).unwrap();
    fs::remove_dir_all(&root).unwrap();
    assert_eq!(actual, disk_after_restart);
}

#[gpui::test]
async fn audit_md_01_thematic_break_beats_a_list_marker(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let source = include_str!("fixtures/md-01-thematic-break.md");
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source.into(), None));
    editor.read_with(cx, |editor, cx| {
        let first = editor.document.first_root().unwrap().read(cx);
        assert_eq!(first.kind(), BlockKind::Separator);
        assert_eq!(editor.buffer.text(), source);
    });
}

#[gpui::test]
async fn audit_md_02_non_one_ordered_marker_cannot_interrupt_a_paragraph(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let source = include_str!("fixtures/md-02-list-interruption.md");
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source.into(), None));
    editor.read_with(cx, |editor, cx| {
        let first = editor.document.first_root().unwrap().read(cx);
        assert_eq!(first.kind(), BlockKind::Paragraph);
        assert!(first.display_text().contains("2. 中文续行"), "{}", first.display_text());
        assert_eq!(editor.buffer.text(), source);
    });
}

#[gpui::test]
async fn audit_md_03_gfm_table_accepts_a_body_row_without_any_pipe(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let source = include_str!("fixtures/md-03-table-short-row.md");
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source.into(), None));
    editor.read_with(cx, |editor, cx| {
        let first = editor.document.first_root().unwrap().read(cx);
        let table = first.record.table.as_ref().unwrap();
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[1][0].visible_text(), "只有一格");
        assert!(table.rows[1][1].visible_text().is_empty());
        assert_eq!(editor.buffer.text(), source);
    });
}

#[gpui::test]
async fn audit_ime_01_cancel_replacement_preserves_the_original_selection(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let original = "甲😀乙";
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, original.into(), None));
    redraw(cx);
    let block = editor.read_with(cx, |editor, _| editor.document.first_root().unwrap().clone());
    block.update(cx, |block, _| block.selected_range = "甲".len().."甲😀".len());
    block.update_in(cx, |block, window, cx| {
        block.replace_and_mark_text_in_range(None, "拼", Some(1..1), window, cx);
    });
    assert_eq!(editor.read_with(cx, |editor, _| editor.buffer.text()), "甲拼乙");
    // Windows IMM 的取消分支把空文本交给该入口。
    block.update_in(cx, |block, window, cx| block.replace_text_in_range(None, "", window, cx));
    assert_eq!(editor.read_with(cx, |editor, _| editor.buffer.text()), original);
}
