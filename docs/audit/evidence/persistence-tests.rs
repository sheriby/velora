//! 文件保存、恢复与历史回归模块。
//!
//! 在隔离副本中复制到 `src/editor/tests/persist_audit.rs`，并在 `src/editor/tests.rs`
//! 追加 `mod persist_audit;`。运行 `cargo test --bin velora audit_persist_ -- --nocapture --test-threads=1`。
//! 每个用例都在系统临时目录创建自己的文件和应用配置，覆盖涉及的实际产品方法。
//! 所有主断言描述期望行为，同时有保持当前正确行为的对照断言。

use super::common::*;

#[gpui::test]
async fn audit_persist_history_corruption_does_not_block_document_save(
    cx: &mut TestAppContext,
) {
    use crate::config::file_history::{
        HistoryPolicy, HistorySource, list_versions, record_snapshot_at,
    };
    use std::time::SystemTime;
    init_editor_test_app(cx);
    let root = std::env::temp_dir().join(format!(
        "velora-audit-history-fault-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let _config = crate::config::override_test_config_root(root.join("config"));
    let control = root.join("control.md");
    let path = root.join("with-history.md");
    fs::write(&control, "盘上初稿\n").unwrap();
    fs::write(&path, "盘上初稿\n").unwrap();

    let policy = HistoryPolicy::default();
    let now = SystemTime::now();
    record_snapshot_at(
        &path,
        "盘上初稿\n".as_bytes(),
        HistorySource::Manual,
        policy,
        now,
    )
    .unwrap();
    let version = list_versions(&path, policy, now).unwrap().pop().unwrap();
    fs::write(version.path.with_extension("json"), b"{").unwrap();

    crate::editor::persistence::write_atomic(&control, "控制文件更新\n".as_bytes()).unwrap();
    assert_eq!(fs::read_to_string(&control).unwrap(), "控制文件更新\n");
    let attempt =
        crate::editor::persistence::write_atomic(&path, "用户要求保存的正文\n".as_bytes());
    let on_disk = fs::read_to_string(&path).unwrap();
    eprintln!("历史元数据故障时写盘：{attempt:?}，正文：{on_disk:?}");
    fs::remove_dir_all(root).unwrap();
    assert_eq!(on_disk, "用户要求保存的正文\n");
}

#[gpui::test]
async fn audit_persist_retained_history_keeps_a_stable_reference_after_pruning(
    _cx: &mut TestAppContext,
) {
    use crate::config::file_history::{
        HistoryPolicy, HistorySource, list_versions, read_snapshot_bytes, record_snapshot_at,
    };
    use std::time::SystemTime;
    let root = std::env::temp_dir().join(format!(
        "velora-audit-history-prune-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let _config = crate::config::override_test_config_root(root.join("config"));
    let path = root.join("note.md");
    let policy = HistoryPolicy {
        max_entries: 2,
        ..Default::default()
    };
    let start = SystemTime::now() - Duration::from_secs(20);
    let initial = "原稿\n".repeat(1000);
    let retained = format!("{initial}版本乙\n");
    let latest = format!("{retained}版本丙\n");
    for (index, source) in [&initial, &retained].into_iter().enumerate() {
        record_snapshot_at(
            &path,
            source.as_bytes(),
            HistorySource::Manual,
            policy,
            start + Duration::from_secs(index as u64),
        )
        .unwrap();
    }
    let reference = list_versions(&path, policy, start + Duration::from_secs(2))
        .unwrap()
        .remove(0);
    assert_eq!(
        reference
            .path
            .extension()
            .and_then(|extension| extension.to_str()),
        Some("delta")
    );
    assert_eq!(
        read_snapshot_bytes(&reference.path).unwrap(),
        retained.as_bytes()
    );
    record_snapshot_at(
        &path,
        latest.as_bytes(),
        HistorySource::Manual,
        policy,
        start + Duration::from_secs(3),
    )
    .unwrap();
    let still_retained = list_versions(&path, policy, start + Duration::from_secs(4))
        .unwrap()
        .into_iter()
        .find(|version| version.path.file_stem() == reference.path.file_stem())
        .unwrap();
    assert_eq!(
        still_retained
            .path
            .extension()
            .and_then(|extension| extension.to_str()),
        Some("md")
    );
    assert_eq!(
        read_snapshot_bytes(&still_retained.path).unwrap(),
        retained.as_bytes()
    );
    let old_reference = read_snapshot_bytes(&reference.path);
    eprintln!(
        "保留版本换表示后，旧引用结果：{:?}",
        old_reference.as_ref().map(Vec::len)
    );
    fs::remove_dir_all(root).unwrap();
    assert!(
        old_reference
            .as_deref()
            .is_ok_and(|bytes| bytes == retained.as_bytes()),
        "旧引用仍需读取被保留的版本：{old_reference:?}"
    );
}

#[gpui::test]
#[cfg(unix)]
async fn audit_persist_clean_tab_reloads_events_for_a_symlink_target(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let root = std::env::temp_dir().join(format!(
        "velora-audit-reload-alias-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(root);
    let _config = crate::config::override_test_config_root(root.join("config"));
    let target = root.join("actual.md");
    let alias = root.join("shortcut.md");
    let base = "原始文件\n";
    let latest = "外部修改\n";
    fs::write(&target, base).unwrap();
    std::os::unix::fs::symlink(&target, &alias).unwrap();
    assert_eq!(
        crate::file_url::canonical_path(&target),
        crate::file_url::canonical_path(&alias)
    );
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update_in(cx, |editor, window, cx| {
        editor.open_workspace_file(alias.clone(), window, cx)
    });
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.file_path.as_ref().unwrap().clone()),
        alias
    );
    fs::write(&target, latest).unwrap();
    editor.update(cx, |editor, cx| {
        editor.reload_externally_changed_document(&target, cx)
    });
    cx.run_until_parked();
    let via_target = editor.read_with(cx, |editor, _| editor.buffer.text());
    editor.update(cx, |editor, cx| {
        editor.reload_externally_changed_document(&alias, cx)
    });
    cx.run_until_parked();
    let via_alias = editor.read_with(cx, |editor, _| editor.buffer.text());
    eprintln!("目标路径事件正文：{via_target:?}，标签路径事件正文：{via_alias:?}");
    assert_eq!(via_alias, latest, "相同路径拼写的基本重载是正控");
    fs::remove_dir_all(root).unwrap();
    assert_eq!(via_target, latest);
}

fn replace_open_document_for_close_probe(
    editor: &mut Editor,
    text: &str,
    cx: &mut gpui::Context<Editor>,
) {
    let block = editor.document.first_root().unwrap().clone();
    block.update(cx, |block, _| {
        block.record.set_title(InlineTextTree::plain(text));
        block.sync_render_cache();
    });
    editor.mark_dirty(cx);
}

#[gpui::test]
async fn audit_persist_cached_tab_close_keeps_edits_made_after_confirmation(
    cx: &mut TestAppContext,
) {
    init_editor_test_app(cx);
    let root =
        std::env::temp_dir().join(format!("velora-audit-close-race-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(root);
    let _config = crate::config::override_test_config_root(root.join("config"));
    let control = root.join("control.md");
    let path = root.join("note.md");
    let other = root.join("other.md");
    for path in [&control, &path, &other] {
        fs::write(path, "磁盘初稿").unwrap();
    }
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));

    editor.update_in(cx, |editor, window, cx| {
        editor.open_workspace_file(control.clone(), window, cx);
        replace_open_document_for_close_probe(editor, "普通关闭保存", cx);
        editor.open_workspace_file(other.clone(), window, cx);
        editor.close_workspace_tabs(std::slice::from_ref(&control), window, cx);
        assert!(editor.modal_is_open());
        editor.dismiss_modal(0, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&control).unwrap(), "普通关闭保存");
    assert!(!editor.read_with(cx, |editor, _| {
        editor.workspace_open_document_paths().contains(&control)
    }));

    editor.update_in(cx, |editor, window, cx| {
        editor.open_workspace_file(path.clone(), window, cx);
        replace_open_document_for_close_probe(editor, "确认时的草稿", cx);
        editor.open_workspace_file(other.clone(), window, cx);
        editor.close_workspace_tabs(std::slice::from_ref(&path), window, cx);
        assert!(editor.modal_is_open());
        editor.dismiss_modal(0, window, cx);
        // 暂存任务尚未回到前台，模拟用户立即切回仍留在栏中的标签并继续输入。
        editor.open_workspace_file(path.clone(), window, cx);
        replace_open_document_for_close_probe(editor, "确认后的新输入", cx);
        assert_eq!(editor.buffer.text(), "确认后的新输入");
        assert!(editor.document_dirty);
    });
    cx.run_until_parked();
    let disk = fs::read_to_string(&path).unwrap();
    let (still_open, latest_draft) = editor.read_with(cx, |editor, _| {
        (
            editor.workspace_open_document_paths().contains(&path),
            editor.buffer.text(),
        )
    });
    eprintln!("旧快照完成后磁盘：{disk:?}，标签仍开：{still_open}，活动缓冲区：{latest_draft:?}");
    fs::remove_dir_all(root).unwrap();
    assert!(disk == "确认后的新输入" || (still_open && latest_draft == "确认后的新输入"));
}

#[gpui::test]
async fn audit_persist_manual_save_does_not_stop_other_tabs_autosave(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let root =
        std::env::temp_dir().join(format!("velora-audit-reschedule-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(root);
    let _config = crate::config::override_test_config_root(root.join("config"));
    let control = root.join("control.md");
    let path = root.join("background.md");
    let foreground = root.join("foreground.md");
    for path in [&control, &path, &foreground] {
        fs::write(path, "磁盘初稿").unwrap();
    }
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));

    editor.update_in(cx, |editor, window, cx| {
        editor.open_workspace_file(control.clone(), window, cx);
        replace_open_document_for_close_probe(editor, "后台正常自动保存", cx);
        editor.open_workspace_file(foreground.clone(), window, cx);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&control).unwrap(), "后台正常自动保存");

    editor.update_in(cx, |editor, window, cx| {
        editor.open_workspace_file(path.clone(), window, cx);
        replace_open_document_for_close_probe(editor, "尚待自动保存的后台编辑", cx);
        editor.open_workspace_file(foreground.clone(), window, cx);
        replace_open_document_for_close_probe(editor, "当前手动保存的编辑", cx);
        assert!(editor.save_to_existing_path(&foreground, window, cx));
    });
    cx.run_until_parked();
    assert_eq!(
        fs::read_to_string(&foreground).unwrap(),
        "当前手动保存的编辑"
    );
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    let disk = fs::read_to_string(&path).unwrap();
    let snapshot_exists = crate::config::read_recovery_snapshots()
        .unwrap()
        .iter()
        .any(|snapshot| snapshot.source_path.as_ref() == Some(&path));
    let still_dirty = editor.read_with(cx, |editor, _| {
        editor.workspace_tab_state_for_test(&path).unwrap().0
    });
    eprintln!("另页手动保存后后台磁盘：{disk:?}，恢复快照：{snapshot_exists}，仍脏：{still_dirty}");
    fs::remove_dir_all(root).unwrap();
    assert_eq!(disk, "尚待自动保存的后台编辑");
}
