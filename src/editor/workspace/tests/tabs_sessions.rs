use super::super::{DocumentKind, Editor, WorkspaceOpenMode, WorkspaceSearchScope};
use crate::components::Block;
use gpui::{
    EntityInputHandler, Modifiers, ScrollDelta, ScrollWheelEvent,
    TestAppContext, TouchPhase, point, px,
};
use std::fs;
use std::time::Duration;

pub(super) fn init_review_workspace_app(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
}

pub(super) fn review_workspace_fixture(cx: &mut TestAppContext, label: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("velora-review-{label}-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    cx.on_quit({ let root = root.clone(); move || fs::remove_dir_all(root).unwrap() });
    root
}

#[gpui::test]
async fn review_save_and_close_defers_while_an_ime_composition_is_open(
    cx: &mut TestAppContext,
) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "close-ime");
    let path = root.join("notes.md");
    fs::write(&path, "旧\n").unwrap();
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root.clone(), cx);
            editor.open_workspace_file(path.clone(), window, cx);
        })
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
    let block = editor.read_with(cx, |editor, _| editor.document.first_root().unwrap().clone());
    block.update(cx, |block, _| block.selected_range = 0..0);
    block.update_in(cx, |block, window, cx| {
        block.replace_and_mark_text_in_range(None, "新", Some(1..1), window, cx)
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();

    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.snapshot_current_document(cx);
            assert!(editor.document_dirty, "夹具前提：组合已经把这一页改脏");
            let closing = editor.workspace.open_documents.clone();
            assert!(closing.iter().any(|tab| tab.dirty), "夹具前提：这一页的标签是脏的");
            editor.finish_close_workspace_tabs(&closing, true, window, cx);
        })
    });

    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "旧\n",
        "组合没落定就不该写盘：写出去的是半个词"
    );
    assert!(
        editor.read_with(cx, |editor, _| editor
            .workspace
            .open_documents
            .iter()
            .any(|tab| tab.path == path)),
        "延后保存时标签得留着，不能让用户以为已经关掉了"
    );
}

/// 「保存并关闭」必须写**当前缓冲区**，而不是弹框那一刻的标签快照。
///
/// 模态会阻止正文输入，但等待确认期间仍可能有异步文档写入。
/// 必须保存决定执行时的内容，不能用打开弹窗时的快照覆盖之后的修改。
#[gpui::test]
async fn review_save_and_close_writes_the_live_buffer_after_the_dialog_opens(
    cx: &mut TestAppContext,
) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "close-live-buffer");
    let path = root.join("notes.md");
    fs::write(&path, "旧\n").unwrap();
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    let recovery = editor.read_with(cx, |editor, _| editor.recovery_id);
    cx.cx
        .on_quit(move || crate::config::remove_recovery_snapshot(recovery).unwrap());
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root.clone(), cx);
            editor.open_workspace_file(path.clone(), window, cx);
            let block = editor.document.first_root().unwrap().clone();
            block.update(cx, |block, cx| block.focus_handle.focus(window, cx));
        })
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
    cx.simulate_input("甲");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();

    // 点标签 X：先快照、再弹「保存并关闭」。
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.close_workspace_tabs(&[path.clone()], window, cx);
            assert!(editor.modal_is_open(), "脏标签关闭该先问一句");
        })
    });
    // 模拟确认期间到达的异步文档修改，不将窗口焦点移出模态。
    let block = editor.read_with(cx, |editor, _| editor.document.first_root().unwrap().clone());
    block.update_in(cx, |block, window, cx| block.replace_text_in_range(None, "乙", window, cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
    let live = editor.read_with(cx, |editor, _| editor.buffer.text());
    assert!(live.contains("甲乙"), "夹具前提：确认期间的异步修改进入缓冲区：{live:?}");

    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.dismiss_modal(0, window, cx))
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();

    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        live,
        "磁盘该是缓冲区当前内容：拿弹框前的快照落盘就把这一步打的字丢在盘外了"
    );
}


/// 一趟里既有冲突又有纯写盘失败：只出一个框，而且必须是带解除入口的冲突框。
///
/// 提交循环里逐个失败各自弹框，而 `show_modal` 是**替换**语义：后弹的「保存失败」
/// （只有一个「好」）把冲突框顶掉，而 `workspace.external_change_conflict` 是单槽位，
/// 只剩最后一个 path——用户再也看不到「重载 / 另存为」，`has_external_autosave_conflict`
/// 还让后续每一趟自动保存早退，看起来就是「自动保存永久停摆」。
#[gpui::test]
#[cfg(unix)]
async fn review_autosave_aggregates_conflict_and_write_failure_into_one_modal(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;
    init_review_workspace_app(cx);

    let root = review_workspace_fixture(cx, "autosave-mixed-failures");
    let conflict_root = root.join("conflict");
    let blocked_root = root.join("blocked");
    fs::create_dir_all(&conflict_root).unwrap();
    fs::create_dir_all(&blocked_root).unwrap();
    let conflict = conflict_root.join("conflict.md");
    let blocked = blocked_root.join("blocked.md");
    fs::write(&conflict, "old").unwrap();
    fs::write(&blocked, "old").unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, "old".into(), Some(conflict.clone()))
    });
    let recovery_id = editor.read_with(cx, |editor, _| editor.recovery_id);
    cx.cx
        .on_quit(move || crate::config::remove_recovery_snapshot(recovery_id).unwrap());

    let dirtied = |editor: &mut Editor, cx: &mut gpui::Context<Editor>| {
        let block = editor.document.first_root().unwrap().clone();
        block.update(cx, |block, _| {
            block
                .record
                .set_title(crate::components::InlineTextTree::plain("ours"));
            block.sync_render_cache();
        });
        editor.mark_dirty(cx);
    };
    // 活动文档先脏，再打开第二篇把它挤到后台，第二篇也弄脏：两页都进这一趟自动保存。
    editor.update(cx, |editor, cx| dirtied(editor, cx));
    editor.update_in(cx, |editor, window, cx| {
        editor.set_workspace_root(root.clone(), cx);
        editor.open_workspace_file(blocked.clone(), window, cx);
    });
    editor.update(cx, |editor, cx| dirtied(editor, cx));
    editor.update(cx, |editor, cx| editor.snapshot_current_document(cx));
    assert_eq!(
        editor.read_with(cx, |editor, _| editor
            .workspace
            .open_documents
            .iter()
            .filter(|tab| tab.dirty)
            .count()),
        2,
        "夹具前提：两页都是脏的"
    );

    // 提交那一刻：A 的盘上内容被别人换掉（冲突），B 的目录变成不可写（纯写盘失败）。
    editor.update(cx, |editor, _cx| {
        editor.save_commit_hook = Some(Box::new({
            let conflict = conflict.clone();
            let blocked_root = blocked_root.clone();
            move |_, _| {
                fs::write(&conflict, "external").unwrap();
                fs::set_permissions(&blocked_root, fs::Permissions::from_mode(0o500)).unwrap();
            }
        }));
    });

    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    // 收尾：目录放开，不然清理与后续读取都被挡住。
    fs::set_permissions(&blocked_root, fs::Permissions::from_mode(0o755)).unwrap();

    let strings = cx.update(|_window, cx| cx.global::<crate::i18n::I18nManager>().strings().clone());
    editor.read_with(cx, |editor, _cx| {
        assert!(
            editor.has_external_autosave_conflict(),
            "冲突要记下来，后续自动保存都靠它把写盘停住"
        );
        let spec = editor.modal_spec().expect("一趟失败至少要给一个框");
        assert_eq!(
            spec.title, strings.external_change_title,
            "冲突框被「保存失败」顶掉了：用户手里只剩一块「好」，实测 {:?}",
            spec.title
        );
        assert_eq!(
            spec.buttons.len(),
            3,
            "「重载 / 另存为 / 继续编辑」三个入口不能被顶掉，实测 {:?}",
            spec.buttons
        );
        assert!(
            editor.workspace.file_error.is_some(),
            "另一篇的写盘失败要走红字，不能跟着冲突框一起丢"
        );
    });
    assert_eq!(
        fs::read_to_string(&blocked).unwrap(),
        "old",
        "写不进去的那一篇盘上不该变"
    );
    assert_eq!(fs::read_to_string(&conflict).unwrap(), "external");
}

#[gpui::test]
async fn review_workspace_replace_preserves_all_supported_file_shapes(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "replace-shape");
    let before = "old\r\n下一行\r\n";
    let after = "new\r\n下一行\r\n";
    let utf8_bom = |text: &str| [vec![0xef, 0xbb, 0xbf], text.as_bytes().to_vec()].concat();
    let utf16_be = |text: &str| {
        let mut bytes = vec![0xfe, 0xff];
        for unit in text.encode_utf16() { bytes.extend_from_slice(&unit.to_be_bytes()); }
        bytes
    };
    let cases = [
        ("crlf", before.as_bytes().to_vec(), after.as_bytes().to_vec()),
        ("bom", utf8_bom(before), utf8_bom(after)),
        ("utf16le", utf16_le_with_bom(before), utf16_le_with_bom(after)),
        ("utf16be", utf16_be(before), utf16_be(after)),
        ("gb18030", encoding_rs::GB18030.encode(before).0.into_owned(), encoding_rs::GB18030.encode(after).0.into_owned()),
    ];
    let files = cases.iter().map(|(name, bytes, _)| {
        let path = root.join(format!("{name}.md")); fs::write(&path, bytes).unwrap(); path
    }).collect::<Vec<_>>();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| editor.update(cx, |editor, cx| {
        editor.workspace.files_on_disk = files.clone();
        editor.workspace.open_documents.push(super::super::WorkspaceDocumentTab {
            kind: DocumentKind::Text,
            path: files[0].clone(), recovery_id: uuid::Uuid::new_v4(),
            file_version: crate::config::DiskVersion::of(before.as_bytes()),
            markdown: before.replace("\r\n", "\n").into(), file_shape: None, dirty: true, preview: false, view: None,
        });
        editor.workspace.search_query = "old".into();
        editor.workspace.replace_query = "new".into();
        // 脏标签同步替换，其余闭文件由后台写盘；总计数不再是返回值。
        let _ = editor.replace_all_workspace_matches(window, cx);
    }));
    cx.run_until_parked();
    for (path, (_, _, expected)) in files.iter().zip(&cases) {
        assert_eq!(fs::read(path).unwrap(), *expected, "{}", path.display());
    }
}

#[gpui::test]
async fn review_workspace_replace_does_not_overwrite_external_changes(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "replace-conflict");
    let path = root.join("notes.md"); fs::write(&path, "external").unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| editor.update(cx, |editor, cx| {
        editor.workspace.files_on_disk = vec![path.clone()];
        editor.workspace.open_documents.push(super::super::WorkspaceDocumentTab {
            kind: DocumentKind::Text,
            path: path.clone(), recovery_id: uuid::Uuid::new_v4(),
            file_version: crate::config::DiskVersion::of("old".as_bytes()),
            markdown: "old".to_owned().into(), file_shape: None, dirty: true, preview: false, view: None,
        });
        editor.workspace.search_query = "old".into(); editor.workspace.replace_query = "new".into();
        editor.replace_all_workspace_matches(window, cx);
        assert_eq!(fs::read_to_string(&path).unwrap(), "external");
        assert!(editor.modal_is_open());
        assert_eq!(editor.workspace.open_documents[0].markdown.as_str(), "old");
    }));
}


/// 另存为的目标正好是**另一篇脏标签**的文件时，必须拦下。
///
/// `complete_save_request` 对目标路径零盘上校验，`write_atomic` 直接盖；成功后
/// `sync_workspace_after_document_path_change` 命中已打开标签那一支，把那一页的
/// `recovery_id/markdown/dirty` 全换成我们的（`dirty = false`）——那一页的未保存
/// 内容当场失踪，它的恢复快照（旧 recovery_id）成孤儿。
#[gpui::test]
async fn review_save_as_onto_another_dirty_tab_is_refused(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "save-as-onto-dirty-tab");
    let alpha = root.join("alpha.md");
    let beta = root.join("beta.md");
    fs::write(&alpha, "alpha\n").unwrap();
    fs::write(&beta, "beta\n").unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, "alpha\n".into(), Some(alpha.clone()))
    });
    let alpha_recovery = editor.read_with(cx, |editor, _| editor.recovery_id);
    cx.cx
        .on_quit(move || crate::config::remove_recovery_snapshot(alpha_recovery).unwrap());

    // 打开 beta 并留下未保存的修改。
    editor.update_in(cx, |editor, window, cx| {
        editor.set_workspace_root(root.clone(), cx);
        editor.open_workspace_file(beta.clone(), window, cx);
    });
    editor.update(cx, |editor, cx| {
        let block = editor.document.first_root().unwrap().clone();
        block.update(cx, |block, _| {
            block
                .record
                .set_title(crate::components::InlineTextTree::plain("beta edits"));
            block.sync_render_cache();
        });
        editor.mark_dirty(cx);
    });

    // 回到 alpha，改一改，然后「另存为」选到 beta 的路径。
    editor.update_in(cx, |editor, window, cx| {
        editor.open_workspace_file(alpha.clone(), window, cx)
    });
    editor.update(cx, |editor, cx| {
        let block = editor.document.first_root().unwrap().clone();
        block.update(cx, |block, _| {
            block
                .record
                .set_title(crate::components::InlineTextTree::plain("alpha edits"));
            block.sync_render_cache();
        });
        editor.mark_dirty(cx);
    });
    let outcome = editor.update(cx, |editor, cx| {
        let identity = editor.document_save_identity();
        let bytes = editor.document_bytes_for_save().unwrap();
        let text = editor.document_text_for_save();
        editor.complete_save_request(beta.clone(), identity, text, bytes, cx)
    });
    let error = outcome.expect_err("目标已经是另一篇脏标签的文件：不能直接盖掉它");
    assert!(
        error.to_string().contains("已在另一个标签里打开"),
        "拦下的理由要说到用户听得懂：{error}"
    );

    assert_eq!(
        fs::read_to_string(&beta).unwrap(),
        "beta\n",
        "被拦下就不该动盘上那一份"
    );
    editor.read_with(cx, |editor, _| {
        let beta_tab = editor
            .workspace
            .open_documents
            .iter()
            .find(|tab| tab.path == beta)
            .expect("beta 标签还得在");
        assert!(beta_tab.dirty, "beta 的未保存状态不能被抹成干净");
        assert_eq!(beta_tab.markdown.as_str(), "beta edits\n", "beta 的未保存内容不能被换成我们的");
    });
}


/// 另一半：目标是另一篇**干净**标签的文件，也要按那一页记的盘上版本核一次。
///
/// 那一份文件在标签还开着的时候被外部改过——直接盖上去等于绕开版本闸门，
/// 把「盘上已经不是我们看到的那一篇」这件事吞掉。
#[gpui::test]
async fn review_save_as_onto_a_stale_clean_tab_is_refused(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "save-as-onto-stale-tab");
    let alpha = root.join("alpha.md");
    let beta = root.join("beta.md");
    fs::write(&alpha, "alpha\n").unwrap();
    fs::write(&beta, "beta\n").unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, "alpha\n".into(), Some(alpha.clone()))
    });
    let alpha_recovery = editor.read_with(cx, |editor, _| editor.recovery_id);
    cx.cx
        .on_quit(move || crate::config::remove_recovery_snapshot(alpha_recovery).unwrap());

    editor.update_in(cx, |editor, window, cx| {
        editor.set_workspace_root(root.clone(), cx);
        editor.open_workspace_file(beta.clone(), window, cx);
    });
    // 外部把 beta 改掉（标签里那一份还是干净的、记着旧版本）。
    fs::write(&beta, "beta 被外部改了\n").unwrap();
    editor.update_in(cx, |editor, window, cx| {
        editor.open_workspace_file(alpha.clone(), window, cx)
    });

    let outcome = editor.update(cx, |editor, cx| {
        let identity = editor.document_save_identity();
        let bytes = editor.document_bytes_for_save().unwrap();
        let text = editor.document_text_for_save();
        editor.complete_save_request(beta.clone(), identity, text, bytes, cx)
    });
    assert!(
        outcome.is_err(),
        "目标那一页记的版本与盘上对不上：不能当没看见直接盖"
    );
    assert_eq!(
        fs::read_to_string(&beta).unwrap(),
        "beta 被外部改了\n",
        "被拦下就不该动盘上那一份"
    );
}

#[gpui::test]
async fn review_save_and_close_keeps_tabs_when_a_write_fails(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "close-failure");
    let good = root.join("good.md"); fs::write(&good, "old").unwrap();
    let blocked = root.join("blocked.md"); fs::create_dir(&blocked).unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| editor.update(cx, |editor, cx| {
        for path in [&good, &blocked] {
            editor.workspace.open_documents.push(super::super::WorkspaceDocumentTab {
                kind: DocumentKind::Text,
                path: path.clone(), recovery_id: uuid::Uuid::new_v4(),
                file_version: crate::config::DiskVersion::of("old".as_bytes()),
                markdown: "edited".to_owned().into(), file_shape: None, dirty: true, preview: false, view: None,
            });
        }
        let closing = editor.workspace.open_documents.clone();
        editor.finish_close_workspace_tabs(&closing, true, window, cx);
    }));
    // 缓存标签的读盘与暂存转后台：等一轮再谈结果。
    cx.run_until_parked();
    assert_eq!(fs::read(&good).unwrap(), b"edited");
    assert!(blocked.is_dir());
    editor.read_with(cx, |editor, _| {
        assert_eq!(editor.workspace.open_documents.len(), 2);
        assert_eq!(editor.workspace.open_documents[1].markdown.as_str(), "edited");
        assert!(editor.workspace.open_documents[1].dirty);
        assert!(!editor.workspace.open_documents[0].dirty);
        assert!(editor.modal_is_open());
    });
}

/// 关闭多个缓存标签时，读盘校验与临时文件暂存不在调用线程上做完：受理返回时
/// 文件还是旧内容，后台一轮之后才更新。批量关闭不再是一串同步整篇 IO。
#[gpui::test]
async fn closing_cached_tabs_defers_their_writes_to_the_background(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "close-cached-background");
    let first = root.join("first.md");
    fs::write(&first, "old one").unwrap();
    let second = root.join("second.md");
    fs::write(&second, "old two").unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            for (path, previous, next) in [
                (&first, "old one", "new one"),
                (&second, "old two", "new two"),
            ] {
                editor.workspace.open_documents.push(super::super::WorkspaceDocumentTab {
                    kind: DocumentKind::Text,
                    path: path.clone(),
                    recovery_id: uuid::Uuid::new_v4(),
                    file_version: crate::config::DiskVersion::of(previous.as_bytes()),
                    markdown: next.to_owned().into(),
                    file_shape: None,
                    dirty: true,
                    preview: false,
                    view: None,
                });
            }
            let closing = editor.workspace.open_documents.clone();
            editor.finish_close_workspace_tabs(&closing, true, window, cx);
        });
    });
    assert_eq!(
        fs::read_to_string(&first).unwrap(),
        "old one",
        "受理后就把缓存标签同步写完了：批量关闭的 IO 还在调用线程上"
    );
    assert_eq!(fs::read_to_string(&second).unwrap(), "old two");
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&first).unwrap(), "new one");
    assert_eq!(fs::read_to_string(&second).unwrap(), "new two");
    assert!(
        editor.read_with(cx, |editor, _| editor.workspace.open_documents.is_empty()),
        "后台保存完成后标签应被关掉"
    );
}

#[gpui::test]
async fn review_workspace_switch_confirms_live_unsaved_buffer(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "switch-live");
    let root_a = root.join("a"); let root_b = root.join("b");
    fs::create_dir_all(&root_a).unwrap(); fs::create_dir_all(&root_b).unwrap();
    let path = root_a.join("notes.md"); fs::write(&path, "old").unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root_a.clone(), cx);
        editor.open_workspace_file(path, window, cx);
        let block = editor.document.first_root().unwrap().clone();
        block.update(cx, |block, cx| block.focus_handle.focus(window, cx));
    }));
    cx.update(|window, cx| window.draw(cx).clear(cx)); cx.run_until_parked();
    cx.simulate_input("新");
    cx.update(|window, cx| window.draw(cx).clear(cx)); cx.run_until_parked();
    let live = editor.read_with(cx, |editor, _| { assert!(editor.document_dirty); editor.buffer.text() });
    assert!(live.contains('新'));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root_b, cx);
        assert!(editor.modal_is_open());
        assert_eq!(editor.workspace.root.as_deref(), Some(crate::file_url::canonical_path(&root_a).as_path()));
        assert_eq!(editor.buffer.text(), live);
    });
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.cancel_modal(window, cx)));
    assert_eq!(editor.read_with(cx, |editor, _| editor.buffer.text()), live);
}

#[gpui::test]
async fn review_workspace_switch_save_and_discard_choices_preserve_disk_intent(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    for choice in [0, 1] {
        let root = review_workspace_fixture(cx, "switch-choice");
        let root_a = root.join("a"); let root_b = root.join("b");
        fs::create_dir_all(&root_a).unwrap(); fs::create_dir_all(&root_b).unwrap();
        let path = root_a.join("notes.md"); fs::write(&path, "old").unwrap();
        let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
        cx.update(|window, cx| editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root_a, cx);
            editor.open_workspace_file(path.clone(), window, cx);
            let block = editor.document.first_root().unwrap().clone();
            block.update(cx, |block, cx| block.focus_handle.focus(window, cx));
        }));
        cx.update(|window, cx| window.draw(cx).clear(cx)); cx.run_until_parked();
        cx.simulate_input("新");
        cx.update(|window, cx| window.draw(cx).clear(cx)); cx.run_until_parked();
        let live = editor.read_with(cx, |editor, _| editor.buffer.text());
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root_b.clone(), cx);
            assert!(editor.modal_is_open());
        });
        cx.update(|window, cx| editor.update(cx, |editor, cx| editor.dismiss_modal(choice, window, cx)));
        // 「保存并切换」的读盘与写盘在后台，切根在完成回调里做。
        cx.run_until_parked();
        assert_eq!(editor.read_with(cx, |editor, _| editor.workspace.root.clone()), Some(crate::file_url::canonical_path(&root_b)));
        assert_eq!(fs::read_to_string(path).unwrap(), if choice == 0 { live } else { "old".into() });
    }
}

#[gpui::test]
async fn review_recovery_merge_preserves_utf16_file_shape(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "recovery-shape");
    let path = root.join("notes.md");
    let original = utf16_le_with_bom("原文\r\n");
    fs::write(&path, &original).unwrap();
    let path = crate::file_url::canonical_path(&path);
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| editor.update(cx, |editor, cx| {
        editor.open_workspace_file(path.clone(), window, cx);
        assert!(editor.merge_recovery_snapshot(&path, "恢复\n", uuid::Uuid::new_v4(), crate::config::DiskVersion::of(&original), window, cx));
        assert_eq!(editor.buffer.file_bytes(), utf16_le_with_bom("恢复\r\n"));
    }));
}

#[gpui::test]
async fn review_history_restore_decodes_utf16_snapshots(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "history-utf16");
    let path = root.join("notes.md"); fs::write(&path, utf16_le_with_bom("新\r\n")).unwrap();
    let _config_guard = crate::config::override_test_config_root(root.join("config"));
    crate::config::record_file_history_bytes(&path, &utf16_le_with_bom("旧\r\n")).unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "新\n".into(), Some(path.clone())));
    editor.update(cx, |editor, cx| {
        editor.attach_file_origin(fs::read(&path).unwrap());
        editor.open_file_history(cx);
        editor.restore_file_history_version(0, cx);
    });
    editor.update_in(cx, |editor, window, cx| editor.dismiss_modal(0, window, cx));
    editor.read_with(cx, |editor, _| {
        assert_eq!(editor.buffer.text(), "旧\n");
        assert_eq!(editor.buffer.file_bytes(), utf16_le_with_bom("旧\r\n"));
    });
}

#[test]
fn review_markdown_extensions_share_all_entry_predicates() {
    // .markdown 在打开入口可用，在搜索、重载与文件列表却被窄判据排除。
    for name in ["notes.md", "notes.markdown", "NOTES.MARKDOWN"] {
        let path = std::path::Path::new(name);
        assert!(super::super::is_markdown_file(path));
    }
    assert!(!super::super::is_markdown_file(std::path::Path::new("notes.txt")));
}


#[gpui::test]
async fn switching_workspace_drops_the_previous_workspaces_tabs(cx: &mut TestAppContext) {
    // 切换工作区之后，顶栏不得再留着上一个工作区的标签。
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root_a = std::env::temp_dir().join(format!("velora-switch-a-{}", uuid::Uuid::new_v4()));
    let root_b = std::env::temp_dir().join(format!("velora-switch-b-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root_a).unwrap();
    fs::create_dir_all(&root_b).unwrap();
    let alpha = root_a.join("alpha.md");
    let beta = root_a.join("beta.md");
    fs::write(&alpha, "# alpha\n").unwrap();
    fs::write(&beta, "# beta\n").unwrap();
    let gamma = root_b.join("gamma.md");
    fs::write(&gamma, "# gamma\n").unwrap();
    cx.on_quit({
        let (root_a, root_b) = (root_a.clone(), root_b.clone());
        move || {
            let _ = fs::remove_dir_all(root_a);
            let _ = fs::remove_dir_all(root_b);
        }
    });

    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root_a.clone(), cx);
        });
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(alpha.clone(), window, cx);
            editor.open_workspace_file(beta.clone(), window, cx);
        });
    });
    editor.read_with(cx, |editor, _| {
        assert_eq!(editor.workspace.open_documents.len(), 2, "切换前应有两个标签");
    });

    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root_b.clone(), cx);
        });
    });
    editor.read_with(cx, |editor, _| {
        assert!(
            editor.workspace.open_documents.is_empty(),
            "上一个工作区的标签必须全部收起，实测 {:?}",
            editor.workspace.open_documents.iter().map(|tab| tab.path.clone()).collect::<Vec<_>>()
        );
        assert!(editor.workspace.active_document.is_none());
        assert!(editor.show_welcome, "没有可留的标签时应回到欢迎页");
    });
}

#[gpui::test]
async fn single_click_previews_and_double_click_pins_tabs(cx: &mut TestAppContext) {
    // 用户需求：单击打开为预览标签——切换到其它文件时未修改的预览标签被
    // 替换、不再占据标签栏；双击打开固定常驻；已修改的预览不会被替换。
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!("velora-preview-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    let paths: Vec<std::path::PathBuf> = ["a", "b", "c", "d", "e"]
        .iter()
        .map(|name| {
            let path = root.join(format!("{name}.md"));
            fs::write(&path, format!("# {name}\n")).unwrap();
            path
        })
        .collect();
    cx.on_quit({
        let root = root.clone();
        move || {
            let _ = fs::remove_dir_all(root);
        }
    });
    let preview = super::super::WorkspaceOpenMode::Preview;
    let pinned = super::super::WorkspaceOpenMode::Pinned;

    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root.clone(), cx);
        });
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file_in_mode(paths[0].clone(), preview, window, cx);
        });
    });
    editor.read_with(cx, |editor, _| {
        let tabs = &editor.workspace.open_documents;
        assert_eq!(tabs.len(), 1);
        assert!(tabs[0].preview, "单击打开的应是预览标签");
    });

    // 单击另一个文件：旧的未修改预览标签被替换。
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file_in_mode(paths[1].clone(), preview, window, cx);
        });
    });
    editor.read_with(cx, |editor, _| {
        let tabs = &editor.workspace.open_documents;
        assert_eq!(tabs.len(), 1, "切走后未修改的预览标签应被替换");
        assert_eq!(tabs[0].path, paths[1]);
    });

    // 双击打开：固定，之后切走不再被替换。
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file_in_mode(paths[0].clone(), pinned, window, cx);
        });
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file_in_mode(paths[2].clone(), preview, window, cx);
        });
    });
    editor.read_with(cx, |editor, _| {
        let tabs = &editor.workspace.open_documents;
        assert_eq!(tabs.len(), 2, "固定标签保留，预览标签只有当前一个");
        assert!(
            tabs.iter().any(|tab| tab.path == paths[0] && !tab.preview),
            "双击打开的标签应为固定"
        );
    });

    // 编辑过的预览标签当场转固定，切走不再被替换（用户需求：动过就不是临时窗口）。
    // 走真实的打字路径（`finish_dirty` 是唯一的转正点），不手改 `tab.dirty`——旧写法
    // 直接置位绕过了转正，把「预览可以带脏」这件不存在的事钉成了规矩。
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file_in_mode(paths[3].clone(), preview, window, cx);
        });
    });
    cx.run_until_parked();
    let block = editor.read_with(cx, |editor, _| {
        editor.document.first_root().expect("a block").clone()
    });
    cx.update(|window, cx| {
        block.update(cx, |block, cx| {
            block.selected_range = 0..0;
            <Block as EntityInputHandler>::replace_text_in_range(block, None, "X", window, cx);
        });
    });
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        let tab = editor
            .workspace
            .open_documents
            .iter()
            .find(|tab| tab.path == paths[3])
            .expect("编辑的这篇应有标签");
        assert!(editor.document_dirty, "前置：打字要留下未保存修改");
        assert!(
            !tab.preview,
            "第一次改动就要把预览标签转成固定，否则切走会被当成干净预览销毁"
        );
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file_in_mode(paths[4].clone(), preview, window, cx);
        });
    });
    editor.read_with(cx, |editor, _| {
        let tabs = &editor.workspace.open_documents;
        assert!(
            tabs.iter().any(|tab| tab.path == paths[3]),
            "已修改（已转固定）的标签切走后应保留"
        );
        assert_eq!(tabs.len(), 3);
    });
}

#[gpui::test]
async fn switching_workspace_keeps_inner_tabs_and_reopens_one(cx: &mut TestAppContext) {
    // 新根目录是旧根的子目录：子目录里的标签要留下，且活动标签被收起时
    // 下一帧补开剩下的那个。
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!("velora-switch-inner-{}", uuid::Uuid::new_v4()));
    let inner = root.join("sub");
    fs::create_dir_all(&inner).unwrap();
    let outer = root.join("outer.md");
    let inside = inner.join("inside.md");
    fs::write(&outer, "# outer\n").unwrap();
    fs::write(&inside, "# inside\n").unwrap();
    cx.on_quit({
        let root = root.clone();
        move || {
            let _ = fs::remove_dir_all(root);
        }
    });

    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root.clone(), cx);
        });
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(inside.clone(), window, cx);
            editor.open_workspace_file(outer.clone(), window, cx);
        });
    });
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(inner.clone(), cx);
        });
    });
    editor.read_with(cx, |editor, _| {
        let kept = editor
            .workspace
            .open_documents
            .iter()
            .map(|tab| tab.path.clone())
            .collect::<Vec<_>>();
        assert_eq!(kept, vec![inside.clone()], "只应留下新根目录内的标签");
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.read_with(cx, |editor, _| {
        // 活动标签被收起后，补开剩下的那个（延后一帧，那时才拿得到 Window）。
        assert_eq!(
            editor.file_path.as_deref(),
            Some(inside.as_path()),
            "应补开新根目录内剩下的标签，file_path={:?} active={:?}",
            editor.file_path,
            editor.workspace.active_document
        );
        assert!(editor.pending_workspace_tab_activation.is_none());
        assert!(!editor.show_welcome, "还有标签时不该回到欢迎页");
    });
}

#[gpui::test]
async fn switching_workspace_saves_dirty_stale_tabs_instead_of_losing_them(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root_a = std::env::temp_dir().join(format!("velora-switch-dirty-a-{}", uuid::Uuid::new_v4()));
    let root_b = std::env::temp_dir().join(format!("velora-switch-dirty-b-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root_a).unwrap();
    fs::create_dir_all(&root_b).unwrap();
    let doc = root_a.join("notes.md");
    fs::write(&doc, "# 原文\n").unwrap();
    let active = root_a.join("active.md");
    fs::write(&active, "干净的活动标签").unwrap();
    cx.on_quit({
        let (root_a, root_b) = (root_a.clone(), root_b.clone());
        move || {
            let _ = fs::remove_dir_all(root_a);
            let _ = fs::remove_dir_all(root_b);
        }
    });

    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root_a.clone(), cx);
        });
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(doc.clone(), window, cx);
            editor.open_workspace_file(active.clone(), window, cx);
        });
    });
    // 造一个未保存的脏标签。
    editor.update(cx, |editor, _cx| {
        editor.workspace.open_documents[0].dirty = true;
        editor.workspace.open_documents[0].markdown = "# 未保存的修改\n".to_owned().into();
    });
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root_b.clone(), cx);
        });
    });
    editor.read_with(cx, |editor, _| {
        assert!(editor.workspace.open_documents.is_empty(), "脏标签也应被收起");
    });
    assert_eq!(
        fs::read_to_string(&doc).unwrap(),
        "# 未保存的修改\n",
        "切换工作区不能吞掉未保存的内容"
    );
}

#[gpui::test]
async fn clicking_a_file_keeps_the_tree_scroll_offset(cx: &mut TestAppContext) {
    // 长文件树滚到下面后点一个文件，树刷新后不得自动置顶。
    // 根因是打开文件时把已扫描的树清成 None，重扫落地前的那一帧侧栏只剩
    // 「…」（内容高度 ≈30px），gpui 的 div 会把记住的偏移按新的 scroll_max
    // 夹到 0 并写回，重扫完成后偏移已经没了。
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-tree-scroll-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    for index in 0..80 {
        fs::write(
            root.join(format!("note-{index:02}.md")),
            format!("# note {index}\n"),
        )
        .unwrap();
    }
    cx.on_quit({
        let root = root.clone();
        move || {
            let _ = fs::remove_dir_all(root);
        }
    });

    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
        editor.workspace.is_open = true;
    });
    cx.run_until_parked();
    // 压矮窗口，让 80 行的树必须滚动才有下方内容。
    cx.update(|window, _cx| window.resize(gpui::size(px(320.0), px(260.0))));
    cx.update(|window, cx| window.draw(cx).clear(cx));

    cx.simulate_event(ScrollWheelEvent {
        position: point(px(60.0), px(200.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-600.0))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::default(),
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let scrolled =
        editor.read_with(cx, |editor, _| editor.workspace.tree_scroll_handle.offset().y);
    assert!(
        scrolled < px(0.0),
        "滚轮应把长树滚下去（gpui 的偏移向下为负），实测 {scrolled:?}"
    );

    let target = root.join("note-70.md");
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(target.clone(), window, cx);
        });
    });
    // 重扫落地前的那一帧：树不能被丢掉。
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.read_with(cx, |editor, _| {
        assert!(
            editor.workspace.file_tree.is_some(),
            "同一根目录下点开文件不应丢掉已扫描的树"
        );
    });
    let after_click =
        editor.read_with(cx, |editor, _| editor.workspace.tree_scroll_handle.offset().y);
    assert_eq!(after_click, scrolled, "点文件那一刻滚动位置不应被重置");

    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let settled =
        editor.read_with(cx, |editor, _| editor.workspace.tree_scroll_handle.offset().y);
    assert_eq!(settled, scrolled, "重扫落地后滚动位置仍应保持");
}

/// 标签之间来回切，每篇的阅读现场（视图模式 / 视口 / 光标）都得是自己那份：
/// 切走时记在标签上、切回来交还。同源缺陷——切换以前等于重开一篇，模式跳回
/// 渲染态、视口弹回顶部，与外部改动重载那笔是一个根。
#[gpui::test]
async fn switching_tabs_keeps_each_documents_reading_position(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-tab-reading-position-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    // macOS 的 /var → /private/var 符号链接：树里与标签的路径都按 canonical 走。
    let root = crate::file_url::canonical_path(&root);
    let alpha = root.join("alpha.md");
    let beta = root.join("beta.md");
    let text = super::external_changes::long_markdown(400);
    // 落点要取在字符边界上：整篇是中文，任意字节位会把选区劈进多字节字符中间。
    let mut caret = 1234usize;
    while !text.is_char_boundary(caret) {
        caret -= 1;
    }
    fs::write(&alpha, &text).unwrap();
    fs::write(&beta, &text).unwrap();
    cx.on_quit({
        let root = root.clone();
        move || {
            let _ = fs::remove_dir_all(root);
        }
    });

    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
        editor.workspace.is_open = false;
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(alpha.clone(), window, cx)
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // alpha 的现场：源码模式、滚到中段、光标放在缓冲区中段的一个字符边界上。
    editor.update(cx, |editor, cx| editor.toggle_view_mode(cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.update(cx, |editor, cx| {
        editor.set_vertical_scroll_offset(px(-3000.0), cx);
        let block = editor.document.root_blocks()[0].clone();
        editor.active_entity_id = Some(block.entity_id());
        block.update(cx, |block, _cx| block.selected_range = caret..caret);
    });
    let alpha_view = editor.read_with(cx, |editor, cx| {
        editor.capture_document_view(&editor.buffer.text(), cx)
    });
    assert!(
        matches!(alpha_view.view_mode, crate::editor::ViewMode::Source)
            && alpha_view.scroll_y < 0.0
            && alpha_view.selection.range == (caret..caret),
        "前置：alpha 应在源码模式、已滚开、光标在中段，实测 {alpha_view:?}"
    );

    // beta：本次会话第一次读它——渲染态、文档顶部，不许继承 alpha 的现场。
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(beta.clone(), window, cx)
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.read_with(cx, |editor, _| {
        assert_eq!(
            editor.view_mode,
            crate::editor::ViewMode::Rendered,
            "第一次打开 beta 不应带着 alpha 的源码模式"
        );
        assert_eq!(
            editor.scroll_handle.offset().y,
            px(0.0),
            "第一次打开 beta 应从文档顶部开始"
        );
    });

    // beta 自己的现场：滚一段。
    editor.update(cx, |editor, cx| {
        editor.set_vertical_scroll_offset(px(-1200.0), cx);
    });
    let beta_view = editor.read_with(cx, |editor, cx| {
        editor.capture_document_view(&editor.buffer.text(), cx)
    });
    assert!(beta_view.scroll_y < 0.0, "前置：beta 应已滚开，实测 {beta_view:?}");

    // 切回 alpha：模式、视口、光标按它那份交还（跑几帧，夹取与校正都在这些帧里发生）。
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(alpha.clone(), window, cx)
        })
    });
    cx.run_until_parked();
    for _ in 0..4 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    let restored = editor.read_with(cx, |editor, cx| {
        editor.capture_document_view(&editor.buffer.text(), cx)
    });
    assert_eq!(
        restored.view_mode, alpha_view.view_mode,
        "切回 alpha 把源码模式换掉了，实测 {restored:?}"
    );
    // 比的是行锚点，不是 `scroll_y`：行高逐帧量出来，没量到的行按最小行高估，
    // 同一段文字两次访问的像素位置本来就不同（见 `ScrollRowAnchor`）。
    assert_eq!(
        restored.row_anchor, alpha_view.row_anchor,
        "切回 alpha 的落点不对：应 {:?}，实测 {:?}",
        alpha_view.row_anchor, restored.row_anchor
    );
    assert_eq!(
        restored.selection.range, alpha_view.selection.range,
        "切回 alpha 的光标不对：应 {:?}，实测 {:?}",
        alpha_view.selection.range, restored.selection.range
    );

    // 再切回 beta：它那一份没被 alpha 盖掉。
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(beta.clone(), window, cx)
        })
    });
    cx.run_until_parked();
    for _ in 0..4 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    let restored = editor.read_with(cx, |editor, cx| {
        editor.capture_document_view(&editor.buffer.text(), cx)
    });
    assert_eq!(
        restored.view_mode, beta_view.view_mode,
        "切回 beta 把视图模式换掉了，实测 {restored:?}"
    );
    assert_eq!(
        restored.row_anchor, beta_view.row_anchor,
        "切回 beta 的落点不对：应 {:?}，实测 {:?}",
        beta_view.row_anchor, restored.row_anchor
    );
    assert_eq!(
        restored.selection.range, beta_view.selection.range,
        "切回 beta 的光标不对：应 {:?}，实测 {:?}",
        beta_view.selection.range, restored.selection.range
    );
}

/// 「点开看看」的入口都开成预览标签：搜索结果、⌘P、正文链接连着点也只占一个标签位，
/// 不再越点越多。改过的那一篇在 `finish_dirty` 就地转固定，不会被下一个
/// 预览替换掉。
#[gpui::test]
async fn browsing_entries_keep_a_single_preview_tab(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-preview-browsing-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(&root);
    let home = root.join("home.md");
    let alpha = root.join("alpha.md");
    let beta = root.join("beta.md");
    let gamma = root.join("gamma.md");
    for path in [&alpha, &beta, &gamma] {
        fs::write(path, "# 标题\n\n针脚 内容。\n").unwrap();
    }
    fs::write(&home, "# 首页\n\n见 [beta](beta.md)。\n").unwrap();
    cx.on_quit({
        let root = root.clone();
        move || {
            let _ = fs::remove_dir_all(root);
        }
    });

    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root.clone(), cx);
            editor.workspace.is_open = true;
            editor.open_workspace_file(home.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    let tabs_of = |editor: &gpui::Entity<Editor>, cx: &mut gpui::VisualTestContext| {
        editor.read_with(cx, |editor, _| {
            editor
                .workspace
                .open_documents
                .iter()
                .map(|tab| (tab.path.clone(), tab.preview))
                .collect::<Vec<_>>()
        })
    };

    // 1) 工作区搜索：先点 alpha 的命中，再点 beta 的命中——预览位始终只有一个。
    editor.update(cx, |editor, cx| {
        editor.workspace.search_query = "针脚".into();
        editor.workspace.search_scope = WorkspaceSearchScope::Workspace;
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    let (alpha_hit, beta_hit) = editor.read_with(cx, |editor, _| {
        let index = |name: &str| {
            editor
                .workspace
                .search_results
                .iter()
                .position(|hit| {
                    hit.path.file_name().map(|file| file == name).unwrap_or(false)
                        && hit.line == Some(3)
                })
                .expect("a workspace hit")
        };
        (index("alpha.md"), index("beta.md"))
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.open_search_hit(alpha_hit, window, cx));
    });
    cx.run_until_parked();
    assert_eq!(
        tabs_of(&editor, cx),
        vec![(home.clone(), false), (alpha.clone(), true)],
        "搜索结果应开成预览标签，且固定标签留着"
    );
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.open_search_hit(beta_hit, window, cx));
    });
    cx.run_until_parked();
    assert_eq!(
        tabs_of(&editor, cx),
        vec![(home.clone(), false), (beta.clone(), true)],
        "点第二条搜索命中要替换掉那个预览标签，而不是再加一个"
    );

    // 2) ⌘P 回车打开：仍只占那一个预览位。
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.toggle_quick_open(window, cx));
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_input("gamma.md");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        tabs_of(&editor, cx),
        vec![(home.clone(), false), (gamma.clone(), true)],
        "⌘P 打开的也应是预览标签"
    );

    // 3) 正文里点本地链接：同样替换那个预览位。
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(home.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_link_target("beta.md".into(), window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(
        tabs_of(&editor, cx),
        vec![(home.clone(), false), (beta.clone(), true)],
        "正文链接点开的是预览标签；点开 home 也不该把预览位算进去"
    );

    // 4) 预览标签被编辑 → 当场转固定；再点开别的，它留着，预览位换到新那篇。
    let block = editor.read_with(cx, |editor, _| {
        editor.document.first_root().expect("a block").clone()
    });
    cx.update(|window, cx| {
        block.update(cx, |block, cx| {
            block.selected_range = 0..0;
            <Block as EntityInputHandler>::replace_text_in_range(block, None, "X", window, cx);
        });
    });
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        let tab = editor
            .workspace
            .open_documents
            .iter()
            .find(|tab| tab.path == beta)
            .expect("beta 标签");
        assert!(!tab.preview, "编辑过的预览标签要当场转固定");
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file_in_mode(
                alpha.clone(),
                WorkspaceOpenMode::Preview,
                window,
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert_eq!(
        tabs_of(&editor, cx),
        vec![(home.clone(), false), (beta.clone(), false), (alpha.clone(), true)],
        "转过固定的那篇要留下，预览位只跟着当前这篇"
    );
}

/// 未保存的圆点要标在**活动**标签上（用户需求：像 VS Code 那样在标签上点出「这篇改过
/// 还没落盘」）。此前 `(dirty && !active)` 把正在编辑的那篇排除在外，反而是最需要标记
/// 的一个没有标记。打字即亮，自动保存落盘即灭。
#[gpui::test]
async fn the_dirty_dot_marks_the_active_tab(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-dirty-dot-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(&root);
    let alpha = root.join("alpha.md");
    fs::write(&alpha, "# alpha\n").unwrap();
    cx.on_quit({
        let root = root.clone();
        move || {
            let _ = fs::remove_dir_all(root);
        }
    });

    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(alpha.clone(), window, cx);
        });
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.debug_bounds("document-tab-dirty-0").is_none(),
        "干净的标签不该点"
    );

    // 打一个字：脏了，而自动保存的防抖还没到点。
    let block = editor.read_with(cx, |editor, _| {
        editor.document.first_root().expect("a block").clone()
    });
    cx.update(|window, cx| {
        block.update(cx, |block, cx| {
            block.selected_range = 0..0;
            <Block as EntityInputHandler>::replace_text_in_range(block, None, "X", window, cx);
        });
    });
    editor.read_with(cx, |editor, _| {
        assert!(editor.document_dirty, "前置：打字要留下未保存修改");
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.debug_bounds("document-tab-dirty-0").is_some(),
        "活动标签改了字要在标签上点出圆点"
    );

    // 自动保存落盘：圆点该跟着灭掉。
    cx.executor().advance_clock(Duration::from_millis(1_200));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        assert!(!editor.document_dirty, "前置：防抖到点后要已落盘");
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.debug_bounds("document-tab-dirty-0").is_none(),
        "落盘之后圆点要消失"
    );
    assert_eq!(
        fs::read_to_string(&alpha).unwrap(),
        // 渲染态下标题的 content 起点在 `# ` 之后：块内偏移 0 就是那个「a」。
        "# Xalpha\n",
        "圆点灭掉要对应真落盘，不是标记被擦掉"
    );
}

#[gpui::test]
async fn the_close_tab_command_closes_the_active_tab(cx: &mut TestAppContext) {
    // 用户要求：cmd/ctrl-w 关当前标签页（浏览器肌肉记忆）。此前 ctrl-w 挂在
    // 「切换侧边栏」上，误按就把侧边栏收起来。
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!("velora-close-tab-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    let alpha = root.join("alpha.md");
    let beta = root.join("beta.md");
    fs::write(&alpha, "# alpha\n").unwrap();
    fs::write(&beta, "# beta\n").unwrap();
    cx.on_quit({
        let root = root.clone();
        move || {
            let _ = fs::remove_dir_all(root);
        }
    });

    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root.clone(), cx);
            editor.open_workspace_file(alpha.clone(), window, cx);
            editor.open_workspace_file(beta.clone(), window, cx);
        });
    });
    editor.read_with(cx, |editor, _| {
        assert_eq!(editor.workspace.open_documents.len(), 2, "前置：应有两个标签");
        assert_eq!(editor.file_path.as_deref(), Some(beta.as_path()), "前置：活动页是 beta");
    });

    // 命令派发（键位与菜单都走这一条）：活动页 beta 关掉，alpha 留着。
    cx.dispatch_action(crate::components::CloseTab);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.read_with(cx, |editor, _| {
        let open = editor.workspace.open_documents.clone();
        assert_eq!(open.len(), 1, "应只剩一个标签，实测 {open:?}");
        assert_eq!(
            editor.file_path.as_deref(),
            Some(alpha.as_path()),
            "关掉的应是活动页 beta，留下的是 alpha"
        );
    });

    // 最后一个标签也照样关（和浏览器一致），回到欢迎页；窗口不关。
    cx.dispatch_action(crate::components::CloseTab);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.read_with(cx, |editor, _| {
        assert!(editor.workspace.open_documents.is_empty(), "最后一个标签也该关掉");
        assert!(editor.show_welcome, "没有标签页时应回到欢迎页");
    });

    // 已经没页可关时是空操作，不该报错也不该关窗口。
    cx.dispatch_action(crate::components::CloseTab);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.read_with(cx, |editor, _| {
        assert!(editor.workspace.open_documents.is_empty());
        assert!(editor.file_path.is_none());
    });
}

/// 目录里留下的写盘临时文件（`.velora-*.tmp` 这类）。原子写成功就该一个都不留。
fn leftover_write_temps(dir: &std::path::Path) -> Vec<String> {
    fs::read_dir(dir)
        .expect("list the document directory")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".tmp"))
        .collect()
}

/// UTF-16LE + BOM 的夹具字节。编码表只有一份（`buffer::file_shape`），这里只是
/// 把夹具拼出来，不参与判定。
fn utf16_le_with_bom(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

#[gpui::test]
async fn core_repair_reactivating_a_dirty_tab_preserves_its_file_shape(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "dirty-reactivation");
    let first = root.join("first.md");
    let second = root.join("second.md");
    fs::write(&first, utf16_le_with_bom("原文\r\n")).unwrap();
    fs::write(&second, "other").unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| editor.update(cx, |editor, cx| {
        editor.open_workspace_file(first.clone(), window, cx);
        let block = editor.document.first_root().unwrap().clone();
        block.update(cx, |block, _| {
            block.record.set_title(crate::components::InlineTextTree::plain("编辑"));
            block.sync_render_cache();
        });
        editor.mark_dirty(cx);
        editor.open_workspace_file(second.clone(), window, cx);
        editor.open_workspace_file(first.clone(), window, cx);
        assert_eq!(editor.document_bytes_for_save().unwrap(), utf16_le_with_bom("编辑\r\n"));
    }));
}

/// 这一篇现在盘上的文本（按它自己的编码解出来）。
fn disk_text(path: &std::path::Path) -> String {
    crate::editor::encoding::decode_document_bytes(fs::read(path).expect("read the document"))
}

/// 后台标签只有快照文本、没有缓冲区可拿落盘字节（`bytes` 为 `None`）；早期实现
/// 因此把 UTF-16 洗成 UTF-8：BOM 没了、正文按错的编码重解一遍，用户的原文在磁盘
/// 上被换掉。落盘前按盘上那份文件的形状重新编码，编码器仍然只有
/// `FileShape::encode` 一个。
#[gpui::test]
async fn autosaving_a_background_dirty_tab_keeps_its_encoding_shape(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-tab-shape-utf16-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(&root);
    let first = root.join("first.md");
    let second = root.join("second.md");
    fs::write(&first, utf16_le_with_bom("第一段\n")).unwrap();
    fs::write(&second, "第二段\n").unwrap();
    cx.on_quit({
        let root = root.clone();
        move || {
            let _ = fs::remove_dir_all(root);
        }
    });

    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root.clone(), cx);
            editor.open_workspace_file(first.clone(), window, cx);
        })
    });
    cx.run_until_parked();
    editor.update(cx, |editor, cx| {
        let block = editor.document.first_root().expect("first block").clone();
        block.update(cx, |block, _cx| {
            block
                .record
                .set_title(crate::components::InlineTextTree::plain(
                    "编辑后的第一段".to_string(),
                ));
            block.sync_render_cache();
        });
        editor.mark_dirty(cx);
    });
    // 切走：这一页从此只有标签快照，没有缓冲区。
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(second.clone(), window, cx);
        })
    });
    let recovery_ids = editor.read_with(cx, |editor, _| {
        editor
            .workspace
            .open_documents
            .iter()
            .map(|tab| tab.recovery_id)
            .collect::<Vec<_>>()
    });
    cx.on_quit(move || {
        for recovery_id in recovery_ids {
            let _ = crate::config::remove_recovery_snapshot(recovery_id);
        }
    });

    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();

    let bytes = fs::read(&first).expect("read the autosaved file");
    assert!(
        bytes.starts_with(&[0xFF, 0xFE]),
        "自动保存把 UTF-16 的 BOM 洗掉了，盘上前四字节 {bytes:?}"
    );
    let text = disk_text(&first);
    assert!(
        text.starts_with("编辑后的第一段"),
        "形状要保住，内容也要是改过的那一版，实测 {text:?}"
    );
    assert!(
        !text.contains('\u{FFFD}'),
        "写出去的是按 UTF-8 编的正文，再解一遍就带替换符了：{text:?}"
    );
}

#[gpui::test]
fn autosaving_a_background_tab_preserves_mixed_line_endings_after_joining_lines(
    cx: &mut TestAppContext,
) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "mixed-line-endings");
    let root = crate::file_url::canonical_path(&root);
    let first = root.join("first.md");
    let second = root.join("second.md");
    fs::write(&first, "甲\r\n乙\n丙\r\n").expect("混排行尾夹具");
    fs::write(&second, "其他文档\n").expect("后台切换夹具");
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update_in(cx, |editor, window, cx| {
        editor.set_workspace_root(root, cx);
        editor.open_workspace_file(first.clone(), window, cx);
        editor.prepare_undo_capture(crate::components::UndoCaptureKind::NonCoalescible, cx);
        let newline = "甲".len();
        let edit = editor.buffer.edit(newline..newline + 1, "");
        editor.record_buffer_edit(edit);
        editor.rebuild_document_from_buffer(cx);
        editor.mark_dirty_written_back(cx);
        editor.finalize_pending_undo_capture(cx);
        editor.open_workspace_file(second, window, cx);
    });

    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(
        fs::read(&first).expect("读取后台自动保存的文件"),
        "甲乙\n丙\r\n".as_bytes()
    );
}

/// 同一处洞的行尾那一半：后台标签存的是 LF 文本，直接写出去就把 CRLF 拍平。
#[gpui::test]
async fn autosaving_a_background_dirty_tab_keeps_crlf_line_endings(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-tab-shape-crlf-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(&root);
    let first = root.join("first.md");
    let second = root.join("second.md");
    fs::write(&first, "第一段\r\n第二段\r\n").unwrap();
    fs::write(&second, "另一篇\n").unwrap();
    cx.on_quit({
        let root = root.clone();
        move || {
            let _ = fs::remove_dir_all(root);
        }
    });

    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root.clone(), cx);
            editor.open_workspace_file(first.clone(), window, cx);
        })
    });
    cx.run_until_parked();
    editor.update(cx, |editor, cx| {
        let block = editor.document.first_root().expect("first block").clone();
        block.update(cx, |block, _cx| {
            block
                .record
                .set_title(crate::components::InlineTextTree::plain(
                    "编辑后的第一段".to_string(),
                ));
            block.sync_render_cache();
        });
        editor.mark_dirty(cx);
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(second.clone(), window, cx);
        })
    });
    let recovery_ids = editor.read_with(cx, |editor, _| {
        editor
            .workspace
            .open_documents
            .iter()
            .map(|tab| tab.recovery_id)
            .collect::<Vec<_>>()
    });
    cx.on_quit(move || {
        for recovery_id in recovery_ids {
            let _ = crate::config::remove_recovery_snapshot(recovery_id);
        }
    });

    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();

    let raw = fs::read_to_string(&first).expect("read the autosaved file");
    assert!(
        raw.contains("\r\n"),
        "自动保存把 CRLF 拍平成 LF 了，实测 {raw:?}"
    );
    assert!(
        !raw.replace("\r\n", "").contains('\r') && !raw.replace("\r\n", "").contains('\n'),
        "行尾该是清一色的 CRLF，实测 {raw:?}"
    );
}

/// 「关闭标签页 → 保存并关闭」写的是后台那一页的标签快照，同样不能丢形状。
#[gpui::test]
async fn saving_a_closed_tab_keeps_its_encoding_shape(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-tab-close-shape-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(&root);
    let first = root.join("first.md");
    let second = root.join("second.md");
    fs::write(&first, utf16_le_with_bom("第一段\n")).unwrap();
    fs::write(&second, "第二段\n").unwrap();
    cx.on_quit({
        let root = root.clone();
        move || {
            let _ = fs::remove_dir_all(root);
        }
    });

    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root.clone(), cx);
            editor.open_workspace_file(first.clone(), window, cx);
        })
    });
    cx.run_until_parked();
    editor.update(cx, |editor, cx| {
        let block = editor.document.first_root().expect("first block").clone();
        block.update(cx, |block, _cx| {
            block
                .record
                .set_title(crate::components::InlineTextTree::plain(
                    "编辑后的第一段".to_string(),
                ));
            block.sync_render_cache();
        });
        editor.mark_dirty(cx);
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(second.clone(), window, cx);
        })
    });
    cx.run_until_parked();

    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.close_workspace_document(&first, window, cx);
        })
    });
    // 「保存并关闭」那一位。
    editor.update_in(cx, |editor, window, cx| {
        editor.dismiss_modal(0, window, cx);
    });
    cx.run_until_parked();

    let bytes = fs::read(&first).expect("read the saved file");
    assert!(
        bytes.starts_with(&[0xFF, 0xFE]),
        "关闭时保存后台标签把 UTF-16 洗掉了，实测 {bytes:?}"
    );
    assert!(
        disk_text(&first).starts_with("编辑后的第一段"),
        "关闭时保存的内容要是改过的那一版，实测 {:?}",
        disk_text(&first)
    );
    let leftovers = leftover_write_temps(&root);
    assert!(
        leftovers.is_empty(),
        "关闭标签的那一趟写盘要走原子写，不该留下临时文件，实测 {leftovers:?}"
    );
}

/// 换工作区时收起脏标签那一条：同一处 `std::fs::write(tab.markdown)`，同一个形状洞。
#[gpui::test]
async fn switching_workspace_keeps_the_shape_of_dirty_tabs(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root_a = std::env::temp_dir().join(format!(
        "velora-switch-shape-a-{}",
        uuid::Uuid::new_v4()
    ));
    let root_b = std::env::temp_dir().join(format!(
        "velora-switch-shape-b-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root_a).unwrap();
    fs::create_dir_all(&root_b).unwrap();
    let doc = root_a.join("notes.md");
    fs::write(&doc, utf16_le_with_bom("# 原文\n")).unwrap();
    let active = root_a.join("active.md");
    fs::write(&active, "干净的活动标签").unwrap();
    cx.on_quit({
        let (root_a, root_b) = (root_a.clone(), root_b.clone());
        move || {
            let _ = fs::remove_dir_all(root_a);
            let _ = fs::remove_dir_all(root_b);
        }
    });

    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root_a.clone(), cx);
            editor.open_workspace_file(doc.clone(), window, cx);
            editor.open_workspace_file(active.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    // 与既有的「切换工作区不能吞掉未保存的内容」同一口径造脏标签：标签里存的是
    // 缓冲区文本（LF），形状只在盘上那份文件里。
    editor.update(cx, |editor, _cx| {
        editor.workspace.open_documents[0].dirty = true;
        editor.workspace.open_documents[0].markdown = "# 未保存的修改\n".to_owned().into();
    });
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root_b.clone(), cx);
        })
    });

    let bytes = fs::read(&doc).expect("read the pruned file");
    assert!(
        bytes.starts_with(&[0xFF, 0xFE]),
        "收起脏标签时把 UTF-16 洗成了 UTF-8，实测前四字节 {bytes:?}"
    );
    assert_eq!(
        disk_text(&doc),
        "# 未保存的修改\n",
        "内容要一字不改地落回那篇文件"
    );
    let leftovers = leftover_write_temps(&root_a);
    assert!(
        leftovers.is_empty(),
        "收起脏标签的写盘也要是原子写，不该留下临时文件，实测 {leftovers:?}"
    );
}

#[gpui::test]
async fn core_repair_autosave_does_not_commit_a_discarded_background_tab(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "discard-staged");
    let first = root.join("first.md");
    let second = root.join("second.md");
    fs::write(&first, "old").unwrap();
    fs::write(&second, "second").unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "old".into(), Some(first.clone())));
    let recovery_id = editor.read_with(cx, |editor, _| editor.recovery_id);
    cx.cx.on_quit(move || crate::config::remove_recovery_snapshot(recovery_id).unwrap());
    editor.update(cx, |editor, cx| {
        let block = editor.document.first_root().unwrap().clone();
        block.update(cx, |block, _| {
            block.record.set_title(crate::components::InlineTextTree::plain("ours"));
            block.sync_render_cache();
        });
        editor.mark_dirty(cx);
    });
    editor.update_in(cx, |editor, window, cx| editor.open_workspace_file(second.clone(), window, cx));
    editor.update(cx, |editor, _| {
        editor.save_commit_hook = Some(Box::new({
            let first = first.clone();
            move |editor, _| editor.workspace.open_documents.retain(|tab| tab.path != first)
        }));
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(first).unwrap(), "old");
}


/// 三个标签来回切 + 滚轮：切回来的落点必须是走时那一段。
///
/// 断言的是**行锚点**而不是像素偏移：行高是逐帧量出来的，没量到的行按最小行高
/// 估，所以同一段文字在两次访问里的像素偏移本来就不同（整篇估值不同）。用户看到
/// 的是「切回来还是那一段」——那一段由锚点保证。
#[gpui::test]
async fn switching_three_tabs_keeps_each_position(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-three-tabs-reading-position-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(&root);
    let paths: Vec<std::path::PathBuf> = ["alpha", "beta", "gamma"]
        .iter()
        .zip([400usize, 40, 150])
        .map(|(name, paragraphs)| {
            let path = root.join(format!("{name}.md"));
            fs::write(&path, super::external_changes::long_markdown(paragraphs)).unwrap();
            path
        })
        .collect();
    cx.on_quit({
        let root = root.clone();
        move || {
            let _ = fs::remove_dir_all(root);
        }
    });

    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
        editor.workspace.is_open = false;
    });
    // 交还现场要几帧才落定（行高边摆边量），所以每一步都多画几帧再断言。
    let settle = |frames: usize, cx: &mut gpui::VisualTestContext| {
        for _ in 0..frames {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
    };
    let anchor_now = |cx: &gpui::VisualTestContext| {
        editor.read_with(cx, |editor, cx| {
            editor.capture_document_view(&editor.buffer.text(), cx).row_anchor
        })
    };

    let mut expected = vec![None; paths.len()];
    let mut active = usize::MAX;
    let mut seed = 0x2545F491u32;
    for step in 0..18 {
        let next = (seed as usize >> 3) % paths.len();
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        if next == active {
            continue;
        }
        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                editor.open_workspace_file_in_mode(
                    paths[next].clone(),
                    WorkspaceOpenMode::Activate,
                    window,
                    cx,
                )
            })
        });
        settle(14, cx);
        // 本次会话第一次读这一篇：没有期望值，按打开新文档的口径（文档顶部）。
        if let Some(expected) = expected[next] {
            assert_eq!(
                anchor_now(cx),
                Some(expected),
                "第 {step} 步切到 {} 时的落点不对：应 {expected:?}，实测 {:?}",
                paths[next].display(),
                anchor_now(cx)
            );
        }
        active = next;
        // 滚一段，再把此刻的落点记成这一篇的期望值。
        let position = editor.read_with(cx, |editor, _| editor.scroll_handle.bounds().center());
        cx.simulate_event(ScrollWheelEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.0), px(-300.0))),
            modifiers: Modifiers::none(),
            touch_phase: TouchPhase::default(),
        });
        settle(3, cx);
        let anchor = anchor_now(cx);
        assert!(anchor.is_some(), "第 {step} 步滚过之后应记下落点");
        expected[active] = anchor;
    }
    assert!(
        expected.iter().all(|anchor| anchor.is_some()),
        "三篇都该被切到过，实测 {expected:?}"
    );
    assert!(
        expected
            .iter()
            .filter_map(|anchor| *anchor)
            .map(|anchor| anchor.row)
            .collect::<std::collections::HashSet<_>>()
            .len()
            > 1,
        "前置：三篇的落点要互不相同，实测 {expected:?}"
    );
}

#[gpui::test]
async fn switching_tabs_restores_the_first_frame_without_followup_scrolling(
    cx: &mut TestAppContext,
) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "stationary-reading-position");
    let alpha = root.join("alpha.md");
    let beta = root.join("beta.md");
    fs::write(&alpha, super::external_changes::long_markdown(400)).unwrap();
    fs::write(&beta, super::external_changes::long_markdown(40)).unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(alpha.clone(), window, cx);
            editor.workspace.is_open = false;
        })
    });
    for _ in 0..5 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    editor.update(cx, |editor, cx| {
        editor.set_vertical_scroll_offset(px(-3000.0), cx)
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let (offset, visible_index, visible_top) = editor.read_with(cx, |editor, cx| {
        let viewport = editor.scroll_handle.bounds();
        let (index, bounds) = editor
            .document
            .visible_blocks()
            .iter()
            .enumerate()
            .filter(|(_, visible)| editor.entity_is_mounted(visible.entity.entity_id()))
            .filter_map(|(index, visible)| {
                visible
                    .entity
                    .read(cx)
                    .last_bounds
                    .map(|bounds| (index, bounds))
            })
            .find(|(_, bounds)| {
                bounds.bottom() > viewport.top() && bounds.top() < viewport.bottom()
            })
            .expect("前置：视口内有可见段落");
        (editor.scroll_handle.offset().y, index, bounds.top())
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(beta.clone(), window, cx)
        })
    });
    for _ in 0..5 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(alpha.clone(), window, cx);
            editor.open_workspace_file(beta, window, cx);
            editor.open_workspace_file(alpha, window, cx);
        })
    });
    editor.read_with(cx, |editor, _| {
        assert!(editor.document.pending_tail().is_some(),
            "切回靠近开头的阅读现场时，屏外余页应留待续建");
    });
    for frame in 0..16 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        editor.read_with(cx, |editor, cx| {
            assert_eq!(
                editor.scroll_handle.offset().y,
                offset,
                "切回后的第 {frame} 帧不应滚动"
            );
            let bounds = editor.document.visible_blocks()[visible_index]
                .entity
                .read(cx)
                .last_bounds
                .expect("切回首帧应直接绘制原先可见的段落");
            assert_eq!(
                bounds.top(),
                visible_top,
                "切回后的第 {frame} 帧段落不应位移"
            );
        });
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.run_until_parked();
    }
}

#[gpui::test]
async fn typing_immediately_after_restoring_a_tab_keeps_the_caret_visible(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let source = super::external_changes::long_markdown(200);
    let path = review_workspace_fixture(cx, "restore-typing").join("alpha.md");
    fs::write(&path, &source).unwrap();
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, source.clone(), Some(path.clone())));
    for _ in 0..5 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    editor.update(cx, |editor, cx| {
        editor.set_vertical_scroll_offset(px(-1200.0), cx)
    });
    for _ in 0..3 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    let view = editor.read_with(cx, |editor, cx| {
        editor.capture_document_view(&editor.buffer.text(), cx)
    });
    editor.update(cx, |editor, cx| {
        editor.restore_document_from_markdown(source, path, Some(view), cx)
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_input("X");
    cx.run_until_parked();
    for _ in 0..16 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    editor.read_with(cx, |editor, cx| {
        assert!(
            editor.buffer.text().starts_with('X'),
            "前置：文字已输入到原先的光标处"
        );
        let active = editor
            .document
            .block_entity_by_id(editor.active_entity_id.unwrap())
            .unwrap();
        let bounds = active.read(cx).last_bounds.unwrap();
        let viewport = editor.scroll_handle.bounds();
        assert!(
            bounds.bottom() > viewport.top() && bounds.top() < viewport.bottom(),
            "输入后的光标不能被恢复逻辑拉到屏外"
        );
    });
}

#[gpui::test]
async fn switching_source_tabs_restores_the_first_frame_without_followup_scrolling(
    cx: &mut TestAppContext,
) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "stationary-source-position");
    let alpha = root.join("alpha.txt");
    let beta = root.join("beta.md");
    fs::write(
        &alpha,
        (0..4096)
            .map(|index| format!("line {index}\n"))
            .collect::<String>(),
    )
    .unwrap();
    fs::write(&beta, "short\n").unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(alpha.clone(), window, cx);
            editor.workspace.is_open = false;
            editor.flush_pending_materialization(cx);
        })
    });
    for _ in 0..5 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    editor.update(cx, |editor, cx| {
        editor.set_vertical_scroll_offset(px(-15000.0), cx)
    });
    for _ in 0..5 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    let offset = editor.read_with(cx, |editor, _| editor.scroll_handle.offset().y);
    assert!(offset <= px(-15000.0), "前置：视口深入第二个源码分块");
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(beta, window, cx)
        })
    });
    for _ in 0..5 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(alpha, window, cx)
        })
    });
    for frame in 0..16 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        editor.read_with(cx, |editor, _| {
            assert_eq!(
                editor.scroll_handle.offset().y,
                offset,
                "切回源码后的第 {frame} 帧不应滚动"
            );
        });
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.run_until_parked();
    }
}

#[gpui::test]
fn history_workspace_replace_records_a_checkpoint_and_original_disk_bytes(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "history-replace");
    let _config = crate::config::override_test_config_root(root.join("config"));
    let path = root.join("other.md"); fs::write(&path, "替换前\r\n").expect("其他文件");
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update_in(cx, |editor, window, cx| {
        editor.workspace.files_on_disk = vec![path.clone()];
        editor.workspace.search_query = "前".into(); editor.workspace.replace_query = "后".into();
        let _ = editor.replace_all_workspace_matches(window, cx);
    });
    // 闭文件的替换在后台完成，等它落盘并回主线程记历史。
    cx.run_until_parked();
    let versions = crate::config::file_history::list_versions(&path, Default::default(), std::time::SystemTime::now()).expect("历史");
    assert!(versions.iter().any(|version| std::fs::read(&version.path).expect("版本") == "替换前\r\n".as_bytes()));
    assert!(versions.iter().any(|version| version.source == crate::config::file_history::HistorySource::Manual && std::fs::read(&version.path).expect("检查点") == "替换后\r\n".as_bytes()));
}

#[gpui::test]
async fn quick_open_native_rows_keep_fuzzy_order_and_preview_opening(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    init_review_workspace_app(cx);
    let redraw = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        for _ in 0..2 {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        }
    };
    let root = review_workspace_fixture(cx, "quick-open-native");
    let root = crate::file_url::canonical_path(&root);
    for name in ["alphabet.md", "alpha.md", "other.md"] {
        std::fs::write(root.join(name), "# 内容\n").unwrap();
    }
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| editor.set_workspace_root(root.clone(), cx));
    editor.update_in(cx, |editor, window, cx| {
        editor.toggle_quick_open(window, cx)
    });
    redraw(cx);
    cx.simulate_input("am");
    editor.read_with(cx, |editor, _| {
        assert_eq!(
            editor.quick_open.as_ref().unwrap().results,
            vec![root.join("alpha.md"), root.join("alphabet.md")]
        );
    });
    cx.simulate_keystrokes("up");
    editor.read_with(cx, |editor, _| {
        assert_eq!(editor.quick_open.as_ref().unwrap().selected, 1);
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        assert_eq!(editor.file_path, Some(root.join("alphabet.md")));
        assert!(
            editor
                .workspace
                .open_documents
                .iter()
                .any(|tab| tab.preview)
        );
    });
    editor.update_in(cx, |editor, window, cx| {
        editor.toggle_quick_open(window, cx)
    });
    redraw(cx);
    cx.simulate_input("am");
    redraw(cx);
    cx.update(|window, cx| {
        window.click(
            std::sync::Arc::<std::path::Path>::from(root.join("alpha.md")),
            cx,
        );
    });
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        assert_eq!(editor.file_path, Some(root.join("alpha.md")));
        assert_eq!(editor.workspace.open_documents.len(), 1);
        assert!(editor.workspace.open_documents.first().unwrap().preview);
    });
}

#[gpui::test]
fn audit_save_as_same_file_detects_external_write_after_staging(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "same-file-changed-after-stage");
    let path = root.join("稿件.md");
    fs::write(&path, "初稿").unwrap();
    let document = crate::editor::encoding::load_document(&path).unwrap();
    let (editor, view) = cx.add_window_view(|_, cx| Editor::from_loaded_document(cx, document, Some(path.clone())));
    editor.update(view, |editor, cx| {
        crate::editor::persistence::EXTERNAL_WRITE_AFTER_STAGE.set(Some(path.clone()));
        let result = editor.complete_save_request(path.clone(), editor.document_save_identity(), "初稿".into(), "初稿".as_bytes().to_vec(), cx);
        assert_eq!(fs::read_to_string(&path).unwrap(), "外部新版");
        assert!(result.is_err());
    });
}
