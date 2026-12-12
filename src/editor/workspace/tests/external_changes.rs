use super::super::Editor;
use gpui::{TestAppContext, px};
use std::fs;
use std::time::Duration;

#[gpui::test]
fn watcher_reload_ignores_late_results_for_the_same_file(cx: &mut TestAppContext) {
    use gpui::AppContext as _;
    use super::tabs_sessions::{init_review_workspace_app, review_workspace_fixture};
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "watch-order");
    let path = root.join("正文.md");
    fs::write(&path, "初版").unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update_in(cx, |editor, window, cx| editor.open_workspace_file(path.clone(), window, cx));
    let (send, received) = futures::channel::oneshot::channel();
    editor.update(cx, |editor, cx| {
        let pending = cx.background_spawn(async move { received.await.expect("旧读盘结果") });
        editor.receive_external_document_load(path.clone(), editor.recovery_id, pending, false, cx);
    });
    fs::write(&path, "中间版").unwrap();
    let intermediate = crate::editor::encoding::load_document(&path);
    fs::write(&path, "最终版").unwrap();
    editor.update(cx, |editor, cx| editor.reload_externally_changed_document(&path, cx));
    cx.run_until_parked();
    assert_eq!(editor.read_with(cx, |editor, _| editor.buffer.text()), "最终版");
    // 新请求可以取消旧任务，也可以在交付时丢弃旧结果。
    drop(send.send(intermediate));
    cx.run_until_parked();
    assert_eq!(editor.read_with(cx, |editor, _| editor.buffer.text()), "最终版");
}

#[gpui::test]
fn watcher_reload_only_decodes_open_clean_documents(cx: &mut TestAppContext) {
    use crate::editor::encoding::FULL_DECODES;
    use super::tabs_sessions::{init_review_workspace_app, review_workspace_fixture};
    init_review_workspace_app(cx);
    let root = crate::file_url::canonical_path(review_workspace_fixture(cx, "watch-targets"));
    let note = root.join("后台.md");
    let active = root.join("活动.md");
    let unopened = root.join("未打开.bin");
    fs::write(&note, "旧").unwrap();
    fs::write(&active, "另一篇").unwrap();
    fs::write(&unopened, [0; 16]).unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update_in(cx, |editor, window, cx| {
        editor.open_workspace_file(note.clone(), window, cx);
        editor.buffer.edit(0..0, "未保存");
        editor.mark_dirty_written_back(cx);
        editor.open_workspace_file(active, window, cx);
    });
    cx.run_until_parked();
    FULL_DECODES.set(0);
    editor.update(cx, |editor, cx| {
        editor.on_watched_path_changed(&note, cx);
        editor.on_watched_path_changed(&unopened, cx);
        editor.on_watched_path_changed(&root, cx);
        assert!(editor.workspace.pending_changed_paths.contains(&unopened), "文件树仍要接收事件");
    });
    cx.run_until_parked();
    assert_eq!(FULL_DECODES.get(), 0, "未打开的文件及非活动脏标签均无需解码");
}

/// 撑起可滚动的正文：每段一行，段间空行分开。给同级的标签用例复用。
pub(super) fn long_markdown(paragraphs: usize) -> String {
    (1..=paragraphs)
        .map(|index| format!("第 {index} 段：一行用来把正文撑出视口的中文内容。"))
        .collect::<Vec<_>>()
        .join("\n\n")
        + "\n"
}

/// 外部改动判定看的是**内容版本**，不是时间戳：同长度、同 mtime 的一次改写
/// 也必须刷进界面。
///
/// 「文档在外部修改后没有刷新」这条报修（Windows 验收）最像时间戳判据的失效形状：
/// 快速保存只落在一个 mtime 刻度里，或者同步盘把时间戳原样贴回去。这里的夹具把两种
/// 情况一起造出来——替换文本与原文**逐字节等长**、写完再把 mtime 设回原来那一纳秒——
/// 只有按内容比对的实现才认得出这是一次改动。
#[gpui::test]
async fn an_external_edit_lands_in_the_view_with_the_same_size_and_mtime(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-external-same-size-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(&root);
    let path = root.join("note.md");
    // 9 字节；替换文本 `# 改文\n` 同样 9 字节（每个汉字 3 字节）。
    fs::write(&path, "# 原文\n").unwrap();
    let stamp = fs::metadata(&path).expect("metadata").modified().expect("mtime");
    let size_before = fs::metadata(&path).expect("metadata").len();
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
            editor.open_workspace_file(path.clone(), window, cx);
        })
    });
    cx.run_until_parked();
    editor.read_with(cx, |editor, cx| {
        assert_eq!(editor.document.markdown_text(cx), "# 原文");
    });

    fs::write(&path, "# 改文\n").unwrap();
    let handle = fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("open to stamp the mtime");
    handle.set_modified(stamp).expect("set_modified");
    let after = fs::metadata(&path).expect("metadata after");
    assert_eq!(after.len(), size_before, "夹具前提：替换必须等字节数");
    assert_eq!(
        after.modified().expect("mtime after"),
        stamp,
        "夹具前提：mtime 与改前同一刻度"
    );

    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.reload_externally_changed_document(&path, cx)
        })
    });
    cx.run_until_parked();
    editor.read_with(cx, |editor, cx| {
        assert_eq!(
            editor.document.markdown_text(cx),
            "# 改文",
            "等长、同 mtime 的外部改动没刷进界面"
        );
    });
}

/// 文件被删掉又重建（换了一个 inode，尺寸可能一模一样）也要认出来。
///
/// 同步盘、`git checkout`、编辑器的「写临时文件再改名」都是这个形状：旧的那个文件
/// 没了，新文件的时间戳还可能被贴回旧的。删除那一次事件读不到内容，必须让后面的
/// 重建事件把新内容接上。
#[gpui::test]
async fn deleting_and_recreating_the_active_file_keeps_the_tree_available(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-external-recreate-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(&root);
    let path = root.join("note.md");
    fs::write(&path, "# 原文\n").unwrap();
    let sibling = root.join("sibling.md");
    fs::write(&sibling, "# 其他文件\n").unwrap();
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
            editor.open_workspace_file(path.clone(), window, cx);
        })
    });
    cx.run_until_parked();

    fs::remove_file(&path).unwrap();
    editor.update(cx, |editor, cx| editor.on_watched_path_changed(&path, cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.read_with(cx, |editor, cx| {
        assert_eq!(editor.document.markdown_text(cx), "# 原文");
        assert_eq!(
            editor.workspace.file_error, None,
            "删除活动文件不能让侧栏报工作区读取失败"
        );
    });
    let remaining_row = format!(
        "workspace-node-{}",
        super::super::stable_node_hash(&super::super::file_node_id(&sibling))
    );
    assert!(
        cx.debug_bounds(Box::leak(remaining_row.into_boxed_str())).is_some(),
        "切换文件前应仍能看到工作区中的其他文件"
    );

    fs::write(&path, "# 重建后的内容\n").unwrap();
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.reload_externally_changed_document(&path, cx)
        })
    });
    cx.run_until_parked();
    editor.read_with(cx, |editor, cx| {
        assert_eq!(
            editor.document.markdown_text(cx),
            "# 重建后的内容",
            "重建后的内容没刷进界面"
        );
    });
}

/// 重载的读盘必须交给后台 executor（评审 P175）：调用返回的那一刻主线程还没
/// 有应用任何磁盘内容——大文档一次「全量读 + 编码探测 + 解码 + 哈希」可达几十
/// 毫秒，监听事件风暴时逐条同步读会把输入卡住。park 之后结果必须照常接上。
#[gpui::test]
async fn external_change_reload_defers_the_disk_read_off_the_calling_thread(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-external-async-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(&root);
    let path = root.join("note.md");
    fs::write(&path, "# 原文\n").unwrap();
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
            editor.open_workspace_file(path.clone(), window, cx);
        })
    });
    cx.run_until_parked();
    editor.read_with(cx, |editor, cx| {
        assert_eq!(editor.document.markdown_text(cx), "# 原文");
    });

    fs::write(&path, "# 改文\n").unwrap();
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.reload_externally_changed_document(&path, cx)
        })
    });
    // 不 park：后台读盘还没回来，同步实现此刻已经把改文应用进界面了。
    editor.read_with(cx, |editor, cx| {
        assert_eq!(
            editor.document.markdown_text(cx),
            "# 原文",
            "读盘应当异步：调用返回时界面还该停在旧内容上"
        );
    });
    cx.run_until_parked();
    editor.read_with(cx, |editor, cx| {
        assert_eq!(
            editor.document.markdown_text(cx),
            "# 改文",
            "后台读盘完成后要照常刷进界面"
        );
    });
}

/// 有未保存编辑时，外部改动**不能**被静默写进界面（那是丢用户的字），也**不能**
/// 被反向盖回磁盘：本地内容留在屏幕上，盘上那一版保持不动，冲突由保存路径处理。
#[gpui::test]
async fn an_external_edit_does_not_clobber_unsaved_local_edits(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-external-dirty-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(&root);
    let path = root.join("note.md");
    fs::write(&path, "# 原文\n").unwrap();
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
            editor.open_workspace_file(path.clone(), window, cx);
        })
    });
    cx.run_until_parked();
    editor.update(cx, |editor, cx| {
        let first = editor.document.first_root().expect("first block").clone();
        first.update(cx, |block, _cx| {
            block
                .record
                .set_title(crate::components::InlineTextTree::plain(
                    "本地未保存的改动".to_string(),
                ));
            block.sync_render_cache();
        });
        editor.mark_dirty(cx);
    });
    fs::write(&path, "# 外部改动\n").unwrap();

    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.reload_externally_changed_document(&path, cx)
        })
    });
    editor.read_with(cx, |editor, cx| {
        assert!(
            editor.document.markdown_text(cx).contains("本地未保存的改动"),
            "脏文档被外部内容顶掉了"
        );
    });
    assert_eq!(
        fs::read_to_string(&path).expect("read file"),
        "# 外部改动\n",
        "重载判定也不许顺手写盘"
    );
}

/// 外部改动读不出来时不能什么都不做（静默失效），要让用户看见并补一次复查。
///
/// 「文档在外部修改后没有刷新」的另一条可复现形状：监听事件到得很及时，但那一瞬间
/// 盘上的内容读不出来——别的程序正在写（半截的 UTF-16、读到 NUL 的字节流）、文件被
/// 同步盘换成了占位符、或者句柄还被上一个写者独占。`reload_externally_changed_document`
/// 以前把 `load_document` 的错误直接 `let Ok(..) else { return }` 吞掉：界面停在旧内容、
/// 没有任何提示，而且**再也不会有第二次机会**（很多平台这一次事件就是最后一次）。
/// 现在：这一趟先给一条侧栏错误说明为什么没刷，再补一次短延时的复查，写完了就接上。
#[gpui::test]
async fn an_unreadable_external_change_is_reported_and_rechecked(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-external-unreadable-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(&root);
    let path = root.join("note.md");
    fs::write(&path, "# 原文\n").unwrap();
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
            editor.open_workspace_file(path.clone(), window, cx);
        })
    });
    cx.run_until_parked();

    // 半截/不可无损表示的字节：读盘漏斗会拒绝（UTF-16 BOM + NUL + 孤立单元）。
    // 读盘在后台跑（评审 P175），先 park 让读盘与落地走完再断言提示。
    fs::write(&path, [0xFF, 0xFE, 0x00, 0x00, 0xFF, 0xD8]).expect("write junk");
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.reload_externally_changed_document(&path, cx)
        })
    });
    cx.run_until_parked();
    editor.read_with(cx, |editor, _cx| {
        assert!(
            editor.workspace.file_error.is_some(),
            "读不出外部改动也要说得出为什么，不能安静地留着旧正文"
        );
        assert!(
            !editor.document_dirty,
            "读不出来不是用户的编辑，不该把文档置脏"
        );
    });

    // 写完了：补的那一次复查要把新内容接上。
    fs::write(&path, "# 外部改完的内容\n").expect("write the finished file");
    cx.executor().advance_clock(Duration::from_millis(1_000));
    cx.run_until_parked();
    editor.read_with(cx, |editor, cx| {
        assert_eq!(
            editor.document.markdown_text(cx),
            "# 外部改完的内容",
            "补一次复查之后仍要能刷进界面"
        );
    });
    editor.read_with(cx, |editor, _cx| {
        assert!(
            editor.workspace.file_error.is_none(),
            "接上新内容之后那条提示该收回去"
        );
    });
}

#[gpui::test]
async fn workspace_events_flush_while_more_files_keep_changing(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!("velora-busy-workspace-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).expect("创建目录");
    let root = crate::file_url::canonical_path(&root);
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
        editor.ensure_workspace_files_walk(cx);
    });
    cx.run_until_parked();
    let first = root.join("first.md");
    let second = root.join("second.md");
    fs::write(&first, "第一份").expect("创建文件");
    editor.update(cx, |editor, cx| editor.on_watched_path_changed(&first, cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    fs::write(&second, "第二份").expect("继续创建文件");
    editor.update(cx, |editor, cx| editor.on_watched_path_changed(&second, cx));
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        assert!(
            editor.workspace.files_on_disk.contains(&first),
            "持续变动不能推迟已经排队的更新"
        );
        assert!(
            editor.workspace.files_on_disk.contains(&second),
            "同一窗口内的事件应合并更新"
        );
        assert_eq!(editor.workspace.files_walk_count, 1);
        assert_eq!(
            editor.workspace.paths_sort_count, 1,
            "同一批事件的父目录只能重排一次"
        );
    });
    fs::remove_dir_all(root).expect("清理夹具");
}

#[gpui::test]
async fn file_events_reuse_the_index_and_unaffected_loaded_directories(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!("velora-index-reuse-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(root.join("keep/deep")).expect("创建目录");
    fs::write(root.join("keep/deep/note.md"), "保持不变").expect("写入文件");
    let root = crate::file_url::canonical_path(&root);
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
        editor.ensure_workspace_files_walk(cx);
    });
    cx.run_until_parked();
    let keep_id = super::super::file_node_id(&root.join("keep"));
    editor.update(cx, |editor, cx| editor.toggle_workspace_node(&keep_id, cx));
    cx.run_until_parked();
    let added = root.join("added.md");
    fs::write(&added, "第一次写入").expect("新建文件");
    editor.update(cx, |editor, cx| editor.on_watched_path_changed(&added, cx));
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        assert!(
            editor.workspace.files_on_disk.contains(&added),
            "增量名单应包含新文件"
        );
        assert_eq!(
            editor.workspace.files_walk_count, 1,
            "新建文件不能重建整个工作区名单"
        );
        let tree = editor.workspace.file_tree.as_ref().expect("文件树");
        let keep = super::super::find_workspace_node(std::slice::from_ref(tree), &keep_id)
            .expect("未变动的目录");
        assert!(keep.children_loaded, "未变动目录的已加载内容必须复用");
        assert_eq!(keep.children.len(), 1);
    });
    fs::write(&added, "第二次写入").expect("修改文件");
    editor.update(cx, |editor, cx| editor.on_watched_path_changed(&added, cx));
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    fs::remove_file(&added).expect("删除文件");
    editor.update(cx, |editor, cx| editor.on_watched_path_changed(&added, cx));
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        assert!(
            !editor.workspace.files_on_disk.contains(&added),
            "删除后应移除名单条目"
        );
        assert_eq!(
            editor.workspace.files_walk_count, 1,
            "修改和删除也不能重复全盘扫描"
        );
    });
    let created_dir = root.join("new/nested");
    fs::create_dir_all(&created_dir).expect("创建新子树");
    fs::write(created_dir.join("fresh.md"), "新文件").expect("写入新子树");
    let source = root.join("new");
    editor.update(cx, |editor, cx| editor.on_watched_path_changed(&source, cx));
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    let destination = root.join("NEW");
    fs::rename(&source, &destination).expect("仅改名字大小写");
    editor.update(cx, |editor, cx| {
        editor.on_watched_path_changed(&source, cx);
        editor.on_watched_path_changed(&destination, cx);
    });
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        assert_eq!(
            editor.workspace.files_on_disk,
            vec![
                destination.join("nested/fresh.md"),
                root.join("keep/deep/note.md"),
            ],
            "目录改名后名单应无重复、无旧路径，并保持排序"
        );
        assert_eq!(
            editor.workspace.files_walk_count, 1,
            "新目录和改名只扫描受影响的子树"
        );
    });
    editor.update(cx, |editor, cx| editor.set_workspace_root(root.clone(), cx));
    editor.read_with(cx, |editor, _| {
        assert_eq!(
            editor.workspace.files_on_disk_root.as_ref(),
            Some(&root),
            "再次打开同一工作区应复用已经建立的文件名单"
        );
        assert_eq!(editor.workspace.files_walk_count, 1);
    });
    let missed = root.join("missed.md");
    fs::write(&missed, "遗漏的事件").expect("模拟监听事件丢失");
    editor.update(cx, |editor, cx| editor.refresh_workspace_tree(cx));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        assert!(
            editor.workspace.files_on_disk.contains(&missed),
            "显式重新同步应修复遗漏事件"
        );
        assert_eq!(
            editor.workspace.files_walk_count, 2,
            "仅重新同步时才再次全盘扫描"
        );
    });
    fs::remove_dir_all(root).expect("清理夹具");
}

#[gpui::test]
async fn external_file_events_refresh_the_workspace_tree(cx: &mut TestAppContext) {
    // 审查发现：watcher 只转发 Modify/Create 且从不刷新文件树，外部新建/
    // 删除/改名的文件在树、⌘P、工作区搜索的文件列表里永远是旧的。
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-watcher-tree-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    // macOS 上 /var 是 /private/var 的符号链接：set_workspace_root 会把根
    // canonicalize，树里的路径全是 /private/var/...；测试断言用的路径必须
    // 与之同源，否则 path == 断言永远失败。
    let root = crate::file_url::canonical_path(&root);
    let existing = root.join("a.md");
    fs::write(&existing, "# a\n").unwrap();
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
        editor.ensure_workspace_files_walk(cx);
        editor.workspace.is_open = true;
    });
    cx.run_until_parked();

    // 外部新建：树/文件列表要出现它。
    let added = root.join("b.md");
    fs::write(&added, "# b\n").unwrap();
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| editor.on_watched_path_changed(&added, cx));
    });
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        assert!(
            editor.workspace_text_files().iter().any(|path| path == &added),
            "外部新建的文件应出现在工作区文件列表"
        );
    });

    // 外部删除：树/文件列表不能再列出它。
    fs::remove_file(&existing).unwrap();
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| editor.on_watched_path_changed(&existing, cx));
    });
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        assert!(
            !editor.workspace_text_files().iter().any(|path| path == &existing),
            "外部删除的文件不应再出现在工作区文件列表"
        );
    });
}

#[gpui::test]
async fn opening_a_single_file_starts_the_workspace_watcher(cx: &mut TestAppContext) {
    // 审查发现：只有打开文件夹才会启动 watcher；只打开一个文件时外部修改
    // 永远不会重载（D3 静默失效）。
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-single-file-watch-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("note.md");
    fs::write(&path, "# note\n").unwrap();
    cx.on_quit({
        let root = root.clone();
        move || {
            let _ = fs::remove_dir_all(root);
        }
    });

    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| {
        editor.replace_document_from_markdown("# note\n".into(), Some(path.clone()), cx);
    });
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        assert!(editor.workspace.root.is_some(), "打开单文件应隐含工作区根");
        // 测试里不起真实 OS watcher（fd 限制），断言“决定监听哪根”的接缝；
        // 实际的 notify 监听由真实运行验证。
        assert_eq!(
            editor.watched_workspace_root.as_deref(),
            editor.workspace.root.as_deref(),
            "隐含根也必须进入监听状态"
        );
    });
}

/// 外部改动重载只换内容，不换阅读现场：视图模式与视口位置都不许被重置。
#[gpui::test]
async fn reloading_an_externally_changed_document_keeps_source_mode_and_viewport(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-reload-source-view-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(&root);
    let path = root.join("long.md");
    fs::write(&path, long_markdown(400)).unwrap();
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
            editor.open_workspace_file(path.clone(), window, cx)
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // 用户现场：源码模式 + 视口停在文档中段。
    editor.update(cx, |editor, cx| editor.toggle_view_mode(cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.update(cx, |editor, cx| {
        editor.set_vertical_scroll_offset(px(-3000.0), cx);
    });
    let (mode_before, offset_before) = editor.read_with(cx, |editor, _| {
        (editor.view_mode, editor.scroll_handle.offset().y)
    });
    assert_eq!(
        mode_before,
        crate::editor::ViewMode::Source,
        "前置：应已切到源码模式"
    );
    assert!(
        offset_before < px(0.0),
        "前置：视口应已离开文档顶部，实测 {offset_before:?}"
    );

    // 外部改动：末尾追加一段，内容版本变了才会触发重载。走 watcher 的真实入口。
    fs::write(&path, format!("{}\n\n新增的一段。\n", long_markdown(400))).unwrap();
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| editor.on_watched_path_changed(&path, cx))
    });
    cx.run_until_parked();
    // 重载会挂上滚动校正帧；视口若被拽回顶部就发生在这些帧里。
    for _ in 0..8 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    editor.read_with(cx, |editor, _| {
        assert_eq!(
            editor.view_mode,
            crate::editor::ViewMode::Source,
            "外部重载把源码模式跳回了所见即所得"
        );
        assert_eq!(
            editor.scroll_handle.offset().y,
            offset_before,
            "外部重载把视口弹回了文档顶部"
        );
        // 块树要跟着模式走：源码视图按 512 行切缓冲区（这篇 400 段只有两根），
        // 渲染态才是 markdown 解析出的 400 根。只对模式不对树时，位置换算会把块起点
        // 当行首去问行号，`TextBuffer::line_of` 直接断言失败。
        assert!(
            editor.document.root_count() < 20,
            "源码模式下块树没跟着模式建，实测 {} 根（渲染态解析会是 400 根）",
            editor.document.root_count()
        );
    });
}

/// 渲染态同理：视口与光标都留在原处。
#[gpui::test]
async fn reloading_an_externally_changed_rendered_document_keeps_viewport_and_caret(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-reload-rendered-view-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(&root);
    let path = root.join("long.md");
    fs::write(&path, long_markdown(400)).unwrap();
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
            editor.open_workspace_file(path.clone(), window, cx)
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));

    editor.update(cx, |editor, cx| {
        editor.set_vertical_scroll_offset(px(-3000.0), cx);
        // 把光标放到文档中段的某一段上（第 150 段）。
        let block = editor.document.root_blocks()[150].clone();
        editor.active_entity_id = Some(block.entity_id());
        block.update(cx, |block, _cx| block.selected_range = 3..3);
    });
    for _ in 0..5 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    let offset_before = editor.read_with(cx, |editor, _| editor.scroll_handle.offset().y);
    let anchor_before = editor.read_with(cx, |editor, cx| {
        editor.capture_document_view(&editor.buffer.text(), cx).row_anchor
    });
    let caret_before = editor.read_with(cx, |editor, cx| {
        editor.capture_source_selection_snapshot(cx)
    });
    assert!(offset_before < px(0.0), "前置：视口应已离开顶部");
    assert!(
        caret_before.range.start > 0,
        "前置：光标应在文档中段，实测 {:?}",
        caret_before.range
    );

    fs::write(&path, format!("{}\n\n新增的一段。\n", long_markdown(400))).unwrap();
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.reload_externally_changed_document(&path, cx)
        })
    });
    cx.run_until_parked();
    for _ in 0..8 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    editor.read_with(cx, |editor, cx| {
        assert_eq!(
            editor.view_mode,
            crate::editor::ViewMode::Rendered,
            "外部重载不该改动视图模式"
        );
        assert_eq!(editor.scroll_handle.offset().y, offset_before, "追加内容后的外部重载不应滚动视口");
        assert_eq!(
            editor.capture_document_view(&editor.buffer.text(), cx).row_anchor,
            anchor_before,
            "外部重载把阅读位置挪走了"
        );
    });
    let caret_after = editor.read_with(cx, |editor, cx| {
        editor.capture_source_selection_snapshot(cx)
    });
    assert_eq!(
        caret_after.range, caret_before.range,
        "外部重载把光标丢回了文档开头"
    );
}

/// 大代码文件（按 512 行切成投影块）外部重载后光标必须留在同一行：视口不滚，
/// 落点却跑回文件开头的话，下一次打字就打进了屏外的那一块。
#[gpui::test]
async fn reloading_a_chunked_code_document_keeps_the_caret(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-reload-chunked-code-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let root = crate::file_url::canonical_path(&root);
    let path = root.join("big.rs");
    let source = || {
        (1..=1100)
            .map(|index| format!("fn line_{index}() {{}}\n"))
            .collect::<String>()
    };
    fs::write(&path, source()).unwrap();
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
            editor.open_workspace_file(path.clone(), window, cx)
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.read_with(cx, |editor, _cx| {
        assert_eq!(
            editor.document.root_count(),
            3,
            "用例前提：1100 行按 512 行切成三根投影块"
        );
    });

    // 光标放进第 3 块（前两整块之外的落点，正是旧口径读错的地方）。
    editor.update(cx, |editor, cx| {
        let block = editor.document.root_blocks()[2].clone();
        editor.active_entity_id = Some(block.entity_id());
        block.update(cx, |block, _cx| block.selected_range = 5..5);
    });
    let caret_before = editor.read_with(cx, |editor, cx| {
        editor.capture_source_selection_snapshot(cx)
    });
    assert!(
        caret_before.range.start > 15_000,
        "前置：光标应在第 3 块（前两整块约 17 KB 之后），实测 {:?}",
        caret_before.range
    );

    fs::write(&path, format!("{}// 外部追加\n", source())).unwrap();
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.reload_externally_changed_document(&path, cx)
        })
    });
    cx.run_until_parked();

    let caret_after = editor.read_with(cx, |editor, cx| {
        editor.capture_source_selection_snapshot(cx)
    });
    assert_eq!(
        caret_after.range, caret_before.range,
        "外部重载把大代码文件的光标丢了"
    );
    editor.read_with(cx, |editor, _cx| {
        assert_eq!(editor.view_mode, crate::editor::ViewMode::Source);
    });
}

