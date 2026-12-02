use super::common::*;
use super::loading_chunks::chunk_boundary_source;

/// 混合可视块里的 `[[wikilink]]` 与同块普通链接同一口径：Cmd/Ctrl+click 才
/// 打开，普通单击落回编辑。此前 wikilink 单击即打开——想点进词里放光标、
/// 或拖选结束停在词上的那一下释放，都会直接跳走。
#[gpui::test]
async fn wikilink_in_a_mixed_block_requires_the_modifier_to_open(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let root = temp_fixture_dir().join(format!(
        "velora-wikilink-modifier-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).expect("create root");
    let target = root.join("alpha.md");
    fs::write(&target, "# alpha\n").expect("write target");
    let (editor, cx) = cx.add_window_view(|_window, cx| {
        Editor::from_markdown(cx, "[[alpha]] $x$\n\n正文\n".to_string(), None)
    });
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
    });
    cx.run_until_parked();
    // 混合只在未聚焦时渲染：先让焦点落在第二块，第一块才会走可视分段路径。
    let focus_body = |editor: &mut Editor| {
        let body = editor.document.root_blocks()[1].clone();
        editor.focus_block(body.entity_id());
    };
    editor.update(cx, |editor, _cx| focus_body(editor));
    redraw(cx);
    redraw(cx);
    let point = cx
        .debug_bounds("inline-wikilink-segment")
        .map(|bounds| bounds.center())
        .expect("wikilink 分段该有几何");

    cx.simulate_click(point, Modifiers::none());
    cx.run_until_parked();
    redraw(cx);
    editor.read_with(cx, |editor, _cx| {
        assert!(
            editor.file_path.is_none(),
            "普通单击不该打开 wikilink 目标：{:?}",
            editor.file_path
        );
        assert_eq!(
            editor.active_entity_id,
            editor.document.root_blocks().first().map(|block| block.entity_id()),
            "普通单击应把光标放进这一块"
        );
    });

    editor.update(cx, |editor, _cx| focus_body(editor));
    redraw(cx);
    redraw(cx);
    cx.simulate_click(point, Modifiers::secondary_key());
    cx.run_until_parked();
    editor.read_with(cx, |editor, _cx| {
        assert_eq!(
            editor.file_path.as_deref(),
            Some(crate::file_url::canonical_path(&target).as_path()),
            "Cmd/Ctrl+click 应打开 wikilink 目标"
        );
    });
    let _ = fs::remove_dir_all(root);
}

#[gpui::test]
async fn wikilink_creates_missing_file_at_workspace_root(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = temp_fixture_dir().join(format!("velora-wikilink-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).expect("create root");
    let (editor, cx) =
        cx.add_window_view(|_window, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
    });
    let created = root.join("fresh note.md");
    let created_for_assert = created.clone();
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_wikilink("fresh note".into(), window, cx);
        });
        window.draw(cx).clear(cx);
    });
    // The open path is canonicalized by set_workspace_root, so compare
    // against the canonical form of the created file.
    cx.run_until_parked();
    let canonical_created = crate::file_url::canonical_path(&created_for_assert);
    editor.read_with(cx, |editor, _cx| {
        assert_eq!(editor.file_path, Some(canonical_created.clone()));
    });
    assert!(created.is_file(), "wikilink target should be created");
    let _ = std::fs::remove_dir_all(root);
}

#[gpui::test]
async fn wikilink_opens_existing_workspace_file(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = temp_fixture_dir().join(format!("velora-wikilink-open-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).expect("create root");
    let existing = root.join("nested/target.md");
    std::fs::create_dir_all(root.join("nested")).expect("创建嵌套目录");
    std::fs::write(&existing, "# target\n").expect("write");

    let (editor, cx) =
        cx.add_window_view(|_window, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_wikilink("target".into(), window, cx);
        });
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
    assert!(!root.join("target.md").exists(), "名单未就绪时不能创建同名副本");
    let canonical_existing = crate::file_url::canonical_path(&existing);
    editor.read_with(cx, |editor, _cx| {
        assert_eq!(editor.file_path.as_deref(), Some(canonical_existing.as_path()));
    });
    let _ = std::fs::remove_dir_all(root);
}

#[gpui::test]
async fn crash_recovery_drill_snapshot_restore_save(cx: &mut TestAppContext) {
    // roadmap G6：「写快照 → 崩溃 → 恢复 → 保存」全链路演练。
    init_editor_test_app(cx);

    let source_path = temp_markdown_path("crash-drill");
    fs::write(&source_path, "saved before crash").expect("seed file");
    let cleanup_source = source_path.clone();
    cx.on_quit(move || {
        let _ = fs::remove_file(&cleanup_source);
    });

    // Phase 1 — 编辑后写入恢复快照（与自动保存使用同一持久化函数）。
    let (editor, cx) = cx.add_window_view({
        let path = source_path.clone();
        move |_window, cx| Editor::from_markdown(cx, "saved before crash".into(), Some(path))
    });
    let recovery_id = editor.read_with(cx, |editor, _cx| editor.recovery_id);
    let unsaved = "edited after save, not yet on disk";
    editor.update(cx, |editor, cx| {
        let block = editor.document.first_root().expect("block").clone();
        block.update(cx, |block, _cx| {
            block
                .record
                .set_title(InlineTextTree::plain(unsaved.to_string()));
            block.sync_render_cache();
        });
        editor.mark_dirty(cx);
    });
    crate::config::save_recovery_snapshot(&crate::config::RecoverySnapshot {
        base_version: None,
        id: recovery_id,
        source_path: Some(source_path.clone()),
        markdown: unsaved.into(),
    })
    .expect("write snapshot");
    assert!(crate::config::read_recovery_snapshots()
        .expect("read snapshots")
        .iter()
        .any(|snapshot| snapshot.id == recovery_id));

    // Phase 2 — 崩溃：直接丢弃编辑器实体（不走任何关闭流程）。磁盘文件
    // 仍是旧内容，只有恢复快照里有未保存编辑。
    drop(editor);
    assert_eq!(
        fs::read_to_string(&source_path).expect("read disk"),
        "saved before crash"
    );

    // Phase 3 — 恢复：from_recovery 打开未保存内容（dirty 副本）。
    let (editor, cx) = cx.add_window_view({
        let snapshot_path = source_path.clone();
        move |_window, cx| {
            Editor::from_recovery(
                cx,
                crate::config::RecoverySnapshot {
                    base_version: None,
                    id: recovery_id,
                    source_path: Some(snapshot_path),
                    markdown: unsaved.into(),
                },
            )
        }
    });
    editor.read_with(cx, |editor, cx| {
        assert!(editor.is_recovered_document);
        assert_eq!(editor.document.markdown_text(cx), unsaved);
    });

    // Phase 4 — 保存：磁盘内容更新，恢复快照被清理。
    // 真实应用中恢复文档经对话框另存到源路径；演练直接调用同一保存内核。
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            assert!(editor.save_to_existing_path(&source_path, window, cx));
        });
    });
    cx.run_until_parked();
    assert_eq!(
        fs::read_to_string(&source_path).expect("read after save"),
        unsaved
    );
    assert!(!crate::config::read_recovery_snapshots()
        .expect("read snapshots")
        .iter()
        .any(|snapshot| snapshot.id == recovery_id));
}

#[gpui::test]
async fn tmp_debug_merge_state(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let source = chunk_boundary_source();
    let path = temp_fixture_dir().join(format!("velora-chunk-dbg-{}.log", temp_fixture_token()));
    fs::write(&path, &source).expect("write chunk fixture");

    let editor =
        cx.update(|cx| crate::app_menu::open_editor_window(cx, source.clone(), Some(path)));
    cx.run_until_parked();
    editor
        .read_with(cx, |editor, _cx| {
            for (index, visible) in editor.document.visible_blocks().iter().enumerate() {
                let text = visible.entity.read(_cx).display_text();
                println!("before block[{index}] id={:?} len={}", visible.entity.entity_id(), text.len());
            }
        })
        .expect("open");
    editor
        .update(cx, |editor, window, cx| {
            let blocks = editor.document.flatten_visible_blocks();
            let second = blocks[1].entity.clone();
            second.update(cx, |block, cx| {
                block.selected_range = 0..0;
                block.on_delete_back(&DeleteBack, window, cx);
            });
        })
        .expect("edit");
    editor
        .read_with(cx, |editor, _cx| {
            let blocks = editor.document.visible_blocks();
            println!("pre-park: {} blocks", blocks.len());
            for (index, visible) in blocks.iter().enumerate() {
                let text = visible.entity.read(_cx).display_text();
                println!("pre-park block[{index}] id={:?} len={}", visible.entity.entity_id(), text.len());
            }
        })
        .expect("read");
    cx.run_until_parked();
    editor
        .read_with(cx, |editor, _cx| {
            let blocks = editor.document.visible_blocks();
            println!("after merge: {} blocks", blocks.len());
            for (index, visible) in blocks.iter().enumerate() {
                let text = visible.entity.read(_cx).display_text();
                println!("block[{index}] id={:?} len={}", visible.entity.entity_id(), text.len());
            }
        })
        .expect("read");
}

#[gpui::test]
async fn wikilink_traversal_target_is_rejected(cx: &mut TestAppContext) {
    // `[[../../x]]` 不得穿越工作区根：在根外落文件、或打开根外任意文本文件。
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = temp_fixture_dir().join(format!("velora-wikilink-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).expect("create root");
    let (editor, cx) =
        cx.add_window_view(|_window, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
    });

    let marker = format!("escape-{}", uuid::Uuid::new_v4());
    let escaped = root
        .canonicalize()
        .expect("canonical root")
        .parent()
        .and_then(|parent| parent.parent())
        .map(|grandparent| grandparent.join(format!("{marker}.md")))
        .expect("grandparent");
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_wikilink(format!("../../{marker}"), window, cx);
        });
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();

    assert!(
        !escaped.exists(),
        "穿越目标不得在根外落文件：{}",
        escaped.display()
    );
    editor.read_with(cx, |editor, _cx| {
        assert!(
            editor.file_path.is_none(),
            "穿越目标也不得被当作工作区文件打开"
        );
    });
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_file(&escaped);
}

/// `[[目录/文件名]]` 形式的双链要按相对路径打开，而不是静默无动作。
#[gpui::test]
async fn wikilink_with_a_subdirectory_target_opens_the_relative_file(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let root = temp_fixture_dir().join(format!("velora-wikilink-sub-{}", uuid::Uuid::new_v4()));
    let notes = root.join("notes");
    std::fs::create_dir_all(&notes).expect("create notes dir");
    std::fs::write(notes.join("alpha.md"), "# alpha\n").expect("write alpha");
    let (editor, cx) =
        cx.add_window_view(|_window, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_wikilink("notes/alpha".into(), window, cx);
        });
    });
    cx.run_until_parked();
    editor.read_with(cx, |editor, _cx| {
        assert_eq!(
            editor.active_document_path(),
            Some(&crate::file_url::canonical_path(notes.join("alpha.md"))),
            "子路径双链没有打开对应文件"
        );
    });
    let _ = std::fs::remove_dir_all(&root);
}

/// 没有工作区根时，新建双链文件落在当前文档旁边，不落进程当前目录。
#[gpui::test]
async fn wikilink_without_a_workspace_root_creates_beside_the_document(
    cx: &mut TestAppContext,
) {
    init_editor_test_app(cx);
    let directory =
        temp_fixture_dir().join(format!("velora-wikilink-beside-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).expect("create directory");
    let document_path = directory.join("note.md");
    std::fs::write(&document_path, "正文\n").expect("write document");
    let (editor, cx) = cx.add_window_view({
        let path = document_path.clone();
        move |_window, cx| Editor::from_markdown(cx, "正文\n".to_string(), Some(path))
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_wikilink("fresh note".into(), window, cx);
        });
    });
    cx.run_until_parked();
    assert!(
        directory.join("fresh note.md").is_file(),
        "新文件没有建在文档旁边"
    );
    let cwd_candidate = std::env::current_dir()
        .expect("cwd")
        .join("fresh note.md");
    assert!(
        !cwd_candidate.is_file(),
        "新文件落进了进程当前目录"
    );
    let _ = std::fs::remove_dir_all(&directory);
}
