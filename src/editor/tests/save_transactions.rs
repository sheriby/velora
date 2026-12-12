use super::common::*;

#[gpui::test]
fn priority_save_as_utf8_preserves_original(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("原件.md");
    let target = root.path().join("副本.md");
    let original = encoding_rs::GB18030.encode("正文\r\n").0.into_owned();
    fs::write(&path, &original).unwrap();
    let document = crate::editor::encoding::load_document(&path).unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_loaded_document(cx, document, Some(path.clone())));
    editor.update_in(cx, |editor, window, cx| {
        editor.buffer.edit(0..0, "\u{e5e5}");
        editor.document_dirty = true;
        editor.save_document_as(window, cx);
        let modal = editor.modal_spec().expect("应能选择 UTF-8");
        assert!(modal.buttons[1].contains("UTF-8"));
        editor.dismiss_modal(1, window, cx);
    });
    cx.run_until_parked();
    cx.simulate_new_path_selection(|_| Some(target.clone()));
    cx.run_until_parked();
    assert_eq!(fs::read(&path).unwrap(), original);
    let bytes = "\u{e5e5}正文\r\n".as_bytes();
    assert_eq!(fs::read(target).unwrap(), bytes);
    editor.read_with(cx, |editor, _| assert_eq!(editor.document_bytes_for_save().unwrap(), bytes));
}

#[gpui::test]
async fn core_repair_saving_before_open_version_registration_preserves_external_changes(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let path = temp_markdown_path("save-before-open-hash");
    fs::write(&path, "old").unwrap();
    cx.on_quit({ let path = path.clone(); move || fs::remove_file(path).unwrap() });
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "scratch".into(), None));
    editor.update_in(cx, |editor, window, cx| {
        editor.replace_document_from_markdown("old".into(), Some(path.clone()), cx);
        assert!(editor.file_version.is_none(), "后台登记不能在当前更新内提前完成");
        let block = editor.document.first_root().unwrap().clone();
        block.update(cx, |block, _| {
            block.record.set_title(InlineTextTree::plain("ours"));
            block.sync_render_cache();
        });
        editor.mark_dirty(cx);
        fs::write(&path, "external").unwrap();
        editor.save_to_existing_path(&path, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&path).unwrap(), "external");
    assert!(editor.read_with(cx, |editor, _| editor.document_dirty && editor.modal_is_open()));
    let recovery_id = editor.read_with(cx, |editor, _| editor.recovery_id);
    cx.cx.on_quit(move || crate::config::remove_recovery_snapshot(recovery_id).unwrap());
}

#[gpui::test]
async fn core_repair_early_valid_save_is_not_reset_by_the_open_hash_callback(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let path = temp_markdown_path("early-valid-save");
    fs::write(&path, "old").unwrap();
    cx.on_quit({ let path = path.clone(); move || fs::remove_file(path).unwrap() });
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "scratch".into(), None));
    editor.update_in(cx, |editor, window, cx| {
        editor.replace_document_from_markdown("old".into(), Some(path.clone()), cx);
        let block = editor.document.first_root().unwrap().clone();
        block.update(cx, |block, _| {
            block.record.set_title(InlineTextTree::plain("ours"));
            block.sync_render_cache();
        });
        editor.mark_dirty(cx);
        assert!(editor.save_to_existing_path(&path, window, cx));
    });
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&path).unwrap(), "ours");
    assert_eq!(editor.read_with(cx, |editor, _| editor.file_version), Some(crate::config::DiskVersion::of("ours".as_bytes())));
    let recovery_id = editor.read_with(cx, |editor, _| editor.recovery_id);
    cx.cx.on_quit(move || crate::config::remove_recovery_snapshot(recovery_id).unwrap());
}

fn staged_external_change(cx: &mut TestAppContext, save_mode: u8) {
    init_editor_test_app(cx);
    let path = temp_markdown_path("staged-conflict");
    fs::write(&path, "old").unwrap();
    cx.on_quit({ let path = path.clone(); move || fs::remove_file(path).unwrap() });
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "old".into(), Some(path.clone())));
    let recovery_id = editor.read_with(cx, |editor, _| editor.recovery_id);
    cx.cx.on_quit(move || crate::config::remove_recovery_snapshot(recovery_id).unwrap());
    editor.update(cx, |editor, cx| {
        let block = editor.document.first_root().unwrap().clone();
        block.update(cx, |block, _| {
            block.record.set_title(InlineTextTree::plain("ours"));
            block.sync_render_cache();
        });
        editor.mark_dirty(cx);
        editor.save_commit_hook = Some(Box::new({
            let path = path.clone();
            move |_, _| fs::write(path, "external").unwrap()
        }));
    });
    match save_mode {
        1 => editor.update_in(cx, |editor, window, cx| editor.save_dirty_workspace_documents_and_close(window, cx)),
        2 => { editor.update_in(cx, |editor, window, cx| editor.save_to_existing_path(&path, window, cx)); }
        _ => cx.executor().advance_clock(Duration::from_secs(1)),
    }
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(path).unwrap(), "external");
    assert!(!cx.cx.windows().is_empty());
    editor.read_with(cx, |editor, _| {
        assert!(editor.document_dirty);
        assert!(editor.modal_is_open());
    });
}

#[gpui::test]
async fn core_repair_autosave_rechecks_external_changes_at_commit(cx: &mut TestAppContext) {
    staged_external_change(cx, 0);
}

#[gpui::test]
async fn core_repair_save_and_close_rechecks_external_changes_at_commit(cx: &mut TestAppContext) {
    staged_external_change(cx, 1);
}

#[gpui::test]
async fn core_repair_manual_save_rechecks_external_changes_at_commit(cx: &mut TestAppContext) {
    staged_external_change(cx, 2);
}

#[gpui::test]
async fn core_repair_save_as_rejects_a_snapshot_from_before_reload(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let path = temp_markdown_path("save-as-before-reload");
    let target = temp_markdown_path("save-as-after-reload");
    cx.on_quit({ let target = target.clone(); move || { if target.exists() { fs::remove_file(target).unwrap(); } } });
    let editor = cx.new(|cx| Editor::from_markdown(cx, "old".into(), Some(path.clone())));
    editor.update(cx, |editor, cx| {
        let identity = editor.document_save_identity();
        let bytes = editor.document_bytes_for_save().unwrap();
        let text = editor.document_text_for_save();
        editor.replace_document_from_markdown("reloaded".into(), Some(path.clone()), cx);
        let result = editor.complete_save_request(target.clone(), identity, text, bytes, cx);
        assert!(result.is_err());
        assert_eq!(editor.file_path.as_ref(), Some(&path));
        assert_eq!(editor.buffer.text(), "reloaded");
        assert!(!target.exists());
    });
    if target.exists() { fs::remove_file(target).unwrap(); }
}

#[gpui::test]
async fn core_repair_save_as_accepts_the_current_snapshot(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let path = temp_markdown_path("save-as-current-source");
    let target = temp_markdown_path("save-as-current-target");
    fs::write(&path, "current\n").unwrap();
    cx.on_quit({
        let (path, target) = (path.clone(), target.clone());
        move || { fs::remove_file(path).unwrap(); if target.exists() { fs::remove_file(target).unwrap(); } }
    });
    let document = crate::editor::encoding::load_document(&path).unwrap();
    let editor = cx.new(|cx| Editor::from_loaded_document(cx, document, Some(path.clone())));
    editor.update(cx, |editor, cx| {
        let identity = editor.document_save_identity();
        let bytes = editor.document_bytes_for_save().unwrap();
        let text = editor.document_text_for_save();
        editor.complete_save_request(target.clone(), identity, text, bytes, cx).unwrap();
        assert_eq!(editor.file_path.as_ref(), Some(&target));
        assert_eq!(fs::read(&target).unwrap(), editor.document_bytes_for_save().unwrap());
        assert!(!editor.document_dirty);
    });
}

#[derive(Clone, Copy)]
enum EncodingSaveMode {
    Manual,
    SaveAs,
    History,
    Drop,
    CloseTabs,
    ConflictFirst,
    ConflictLast,
    SwitchRoot,
    ConfirmSwitchRoot,
    Autosave,
    Close,
}

fn save_unencodable_edit(cx: &mut TestAppContext, mode: EncodingSaveMode) {
    let root = temp_fixture_dir().join(temp_fixture_token());
    fs::create_dir_all(&root).unwrap();
    let _config = crate::config::override_test_config_root(root.join("config"));
    cx.on_quit({ let root = root.clone(); move || fs::remove_dir_all(root).unwrap() });
    init_editor_test_app(cx);
    let root = crate::file_url::canonical_path(&root);
    let path = root.join("中文.md");
    let next_root = root.join("另一个工作区");
    fs::create_dir_all(&next_root).unwrap();
    let sibling = root.join("sibling.md");
    let original = encoding_rs::GB18030.encode("正文").0.into_owned();
    fs::write(&path, &original).unwrap();
    fs::write(&sibling, "旧").unwrap();
    let document = crate::editor::encoding::load_document(&path).unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_loaded_document(cx, document, Some(path.clone())));
    let recovery_id = editor.read_with(cx, |editor, _| editor.recovery_id);
    let edit = |editor: &mut Editor, text: &str, cx: &mut gpui::Context<Editor>| {
        let block = editor.document.first_root().unwrap().clone();
        block.update(cx, |block, _| {
            block.record.set_title(InlineTextTree::plain(text));
            block.sync_render_cache();
        });
        editor.mark_dirty(cx);
    };
    let edited = "正文\u{e5e5}";
    let conflict = root.join("冲突.md");
    let mixed = matches!(mode, EncodingSaveMode::ConflictFirst | EncodingSaveMode::ConflictLast);
    let multiple = mixed || matches!(mode, EncodingSaveMode::CloseTabs | EncodingSaveMode::SwitchRoot
        | EncodingSaveMode::ConfirmSwitchRoot | EncodingSaveMode::Autosave | EncodingSaveMode::Close);
    editor.update_in(cx, |editor, window, cx| {
        edit(editor, edited, cx);
        if multiple {
            editor.open_workspace_file(sibling.clone(), window, cx);
            edit(editor, "新", cx);
        }
        if mixed {
            fs::write(&conflict, "原文").unwrap();
            editor.open_workspace_file(conflict.clone(), window, cx);
            edit(editor, "本地", cx);
            fs::write(&conflict, "外部").unwrap();
        }
        if matches!(mode, EncodingSaveMode::CloseTabs | EncodingSaveMode::ConfirmSwitchRoot | EncodingSaveMode::ConflictLast) {
            editor.open_workspace_file(path.clone(), window, cx);
        }
        match mode {
            EncodingSaveMode::Manual => editor.save_document(window, cx),
            EncodingSaveMode::SaveAs => {
                editor.save_document_as(window, cx);
                editor.dismiss_modal(0, window, cx);
            }
            EncodingSaveMode::History => editor.open_file_history(cx),
            EncodingSaveMode::Drop => {
                editor.request_dropped_markdown_replace(sibling.clone(), window, cx);
                editor.save_and_replace_pending_drop(window, cx);
            }
            EncodingSaveMode::Close => editor.save_dirty_workspace_documents_and_close(window, cx),
            EncodingSaveMode::ConflictFirst | EncodingSaveMode::ConflictLast => {
                editor.close_workspace_tabs(&[conflict.clone(), path.clone(), sibling.clone()], window, cx);
                editor.dismiss_modal(0, window, cx);
            }
            EncodingSaveMode::CloseTabs => {
                editor.close_workspace_tabs(&[path.clone(), sibling.clone()], window, cx);
                editor.dismiss_modal(0, window, cx);
            }
            EncodingSaveMode::SwitchRoot => {
                editor.snapshot_current_document(cx);
                editor.apply_workspace_root(next_root.clone(), cx);
            }
            EncodingSaveMode::ConfirmSwitchRoot => {
                editor.set_workspace_root(next_root.clone(), cx);
                editor.dismiss_modal(0, window, cx);
            }
            EncodingSaveMode::Autosave => {}
        }
    });
    if matches!(mode, EncodingSaveMode::SaveAs) {
        cx.run_until_parked();
        cx.simulate_new_path_selection(|_| Some(sibling.clone()));
    }
    if matches!(mode, EncodingSaveMode::Autosave) {
        cx.executor().advance_clock(Duration::from_secs(2));
    }
    cx.run_until_parked();
    assert_eq!(fs::read(&path).unwrap(), original, "GB18030 编码器会将不可表示的字符改写成 HTML 数字引用");
    editor.read_with(cx, |editor, _| {
        let detail = editor.modal_spec().and_then(|spec| spec.detail.as_ref()).expect("应显示编码失败");
        if mixed {
            assert_eq!(fs::read_to_string(&conflict).unwrap(), "外部");
            assert!(editor.workspace_tab_state_for_test(&conflict).unwrap().0);
            assert_eq!(editor.modal_spec().unwrap().buttons.len(), 3, "{detail}");
            assert!(detail.contains("冲突.md") && detail.contains("中文.md"), "{detail}");
        }
        assert!(detail.contains("GB18030"), "{detail}");
        assert!(editor.pending_save_then.is_none());
        assert!(!editor.pending_close_after_save);
        assert!(!editor.pending_drop_replace_after_save);
        assert!(editor.pending_drop_replace_path.is_none());
        assert_ne!(editor.workspace_root_path(), Some(next_root.as_path()));
        if !multiple {
            assert_eq!(fs::read_to_string(&sibling).unwrap(), "旧");
            assert_eq!(editor.file_path.as_ref(), Some(&path));
            assert!(editor.document_dirty);
            assert_eq!(editor.buffer.text(), edited);
        } else {
            assert!(editor.workspace_save_snapshot_is_current(recovery_id, &path, edited));
            assert_eq!(fs::read_to_string(&sibling).unwrap(), "新");
            assert!(!editor.workspace_tab_state_for_test(&sibling).unwrap().0);
            if editor.file_path.as_ref() == Some(&sibling) {
                assert!(!editor.document_dirty);
                assert_eq!(editor.file_version, Some(crate::config::DiskVersion::of("新".as_bytes())));
            }
        }
    });
    cx.executor().advance_clock(Duration::from_millis(300));
    cx.run_until_parked();
    let snapshots = crate::config::read_recovery_snapshots().unwrap();
    assert!(snapshots.iter().any(|snapshot| snapshot.id == recovery_id && snapshot.markdown == edited));
}

#[gpui::test]
async fn unencodable_manual_save_preserves_file_and_dirty_editor(cx: &mut TestAppContext) {
    save_unencodable_edit(cx, EncodingSaveMode::Manual);
}

#[gpui::test]
async fn unencodable_autosave_retains_unicode_recovery_and_saves_sibling(cx: &mut TestAppContext) {
    save_unencodable_edit(cx, EncodingSaveMode::Autosave);
}

#[gpui::test]
async fn unencodable_exit_save_retains_unicode_recovery_and_saves_sibling(cx: &mut TestAppContext) {
    save_unencodable_edit(cx, EncodingSaveMode::Close);
}

#[gpui::test]
async fn unencodable_save_as_preserves_target_and_dirty_editor(cx: &mut TestAppContext) {
    save_unencodable_edit(cx, EncodingSaveMode::SaveAs);
}

#[gpui::test]
async fn unencodable_drop_save_keeps_current_document(cx: &mut TestAppContext) {
    save_unencodable_edit(cx, EncodingSaveMode::Drop);
}

#[gpui::test]
async fn unencodable_active_tab_keeps_tabs_open_and_saves_sibling(cx: &mut TestAppContext) {
    save_unencodable_edit(cx, EncodingSaveMode::CloseTabs);
}

#[gpui::test]
async fn unencodable_root_switch_keeps_tabs_open_and_saves_sibling(cx: &mut TestAppContext) {
    save_unencodable_edit(cx, EncodingSaveMode::SwitchRoot);
}

#[gpui::test]
async fn unencodable_confirmed_root_switch_keeps_tabs_open_and_saves_sibling(cx: &mut TestAppContext) {
    save_unencodable_edit(cx, EncodingSaveMode::ConfirmSwitchRoot);
}

#[gpui::test]
async fn unencodable_file_history_reports_encoding_error(cx: &mut TestAppContext) {
    save_unencodable_edit(cx, EncodingSaveMode::History);
}

#[test]
fn unencodable_workspace_write_preserves_closed_file() {
    use crate::editor::persistence::write_versioned_tab;
    let path = temp_markdown_path("unencodable-replace");
    let raw = encoding_rs::GB18030.encode("正文").0;
    fs::write(&path, &raw).unwrap();
    let result = write_versioned_tab(&path, "正文\u{e5e5}", crate::config::DiskVersion::of(&raw), None);
    let saved = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    assert_eq!(saved, raw.as_ref());
    assert!(result.unwrap_err().to_string().contains("GB18030"));
}

#[gpui::test]
async fn unencodable_close_tabs_preserves_active_conflict_choices(cx: &mut TestAppContext) {
    save_unencodable_edit(cx, EncodingSaveMode::ConflictFirst);
}

#[gpui::test]
async fn unencodable_close_tabs_preserves_background_conflict_choices(cx: &mut TestAppContext) {
    save_unencodable_edit(cx, EncodingSaveMode::ConflictLast);
}
