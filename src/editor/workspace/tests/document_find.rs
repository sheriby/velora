use super::super::{
    Editor, SearchMatcher, SearchOptions, find_document_match_from, search_document_source,
};
use super::search::plain_matcher;
use super::tabs_sessions::{init_review_workspace_app, review_workspace_fixture};
use crate::components::UndoCaptureKind;
use gpui::{
    App,
    TestAppContext,
};
use std::fs;
use std::path::Path;
use std::time::Duration;


#[test]
fn document_search_finds_ascii_and_chinese_with_source_ranges() {
    let source = "# Hello\n\n你好 Hello\n";
    let hits = search_document_source(source, &SearchMatcher::new("hello", SearchOptions::default()), Path::new("note.md"), "note.md", 200);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].line, Some(1));
    assert_eq!(hits[1].line, Some(3));
    for hit in &hits {
        let range = hit.source_range.clone().unwrap();
        assert_eq!(&source[range], "Hello");
    }
    let chinese = search_document_source(source, &SearchMatcher::new("你好", SearchOptions::default()), Path::new("note.md"), "note.md", 1);
    assert_eq!(chinese.len(), 1);
    assert_eq!(&source[chinese[0].source_range.clone().unwrap()], "你好");
}

#[test]
fn document_match_navigation_can_search_forward_and_backward() {
    let source = "Alpha 你好 alpha";
    assert_eq!(
        find_document_match_from(source, &plain_matcher("alpha"), 0, false),
        Some(0..5)
    );
    assert_eq!(
        find_document_match_from(source, &plain_matcher("alpha"), 5, false),
        Some(13..18)
    );
    assert_eq!(
        find_document_match_from(source, &plain_matcher("alpha"), source.len(), true),
        Some(13..18)
    );
    assert_eq!(
        find_document_match_from(source, &plain_matcher("你好"), 0, false),
        Some(6..12)
    );
}

#[gpui::test]
async fn document_find_navigates_beyond_sidebar_result_limit(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let source = "a ".repeat(250);
    let (editor, cx) = cx.add_window_view(move |_, cx| Editor::from_markdown(cx, source, None));
    editor.update(cx, |editor, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_query = "a".into();
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    editor.update(cx, |editor, cx| {
        assert_eq!(editor.workspace.search_results.len(), 200);
        for _ in 0..201 {
            editor.find_next_document_match(false, cx);
        }
        assert_eq!(editor.workspace.document_active_range, Some(400..401));
        assert_eq!(editor.workspace.search_active_index, None);
        editor.find_next_document_match(true, cx);
        assert_eq!(editor.workspace.document_active_range, Some(398..399));
        assert_eq!(editor.workspace.search_active_index, Some(199));
    });
}

#[gpui::test]
async fn document_find_searches_unsaved_edits_and_selects_matches(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, "# Alpha\n\nBeta".into(), None));
    editor.update(cx, |editor, cx| {
        let paragraph = editor.document.root_blocks()[1].clone();
        paragraph.update(cx, |paragraph, cx| {
            paragraph.prepare_undo_capture(UndoCaptureKind::CoalescibleText, cx);
            paragraph.replace_text_in_visible_range(4..4, " alpha", None, false, cx);
        });
    });
    cx.run_until_parked();
    editor.update(cx, |editor, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_query = "alpha".into();
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    editor.update(cx, |editor, cx| {
        assert_eq!(editor.workspace.search_results.len(), 2);
        editor.find_next_document_match(false, cx);
        assert_eq!(editor.workspace.search_active_index, Some(0));
        let heading = editor.document.root_blocks()[0].read(cx);
        assert_eq!(heading.selected_range, 0..5);
        editor.find_next_document_match(false, cx);
        assert_eq!(editor.workspace.search_active_index, Some(1));
        let paragraph = editor.document.root_blocks()[1].read(cx);
        assert_eq!(paragraph.selected_range, 5..10);
    });
    editor.update(cx, |editor, cx| {
        let paragraph = editor.document.root_blocks()[1].clone();
        paragraph.update(cx, |paragraph, cx| {
            paragraph.prepare_undo_capture(UndoCaptureKind::CoalescibleText, cx);
            paragraph.replace_text_in_visible_range(5..10, "", None, false, cx);
        });
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _cx| {
        assert_eq!(editor.workspace.search_results.len(), 1);
    });
}

#[gpui::test]
async fn document_find_enter_right_after_typing_still_jumps(cx: &mut TestAppContext) {
    // 打完查询立刻回车（120ms 去抖窗口内）也必须立刻跳转。
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, "# Alpha\n\nBeta alpha\n".into(), None)
    });
    editor.update(cx, |editor, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_query = "alpha".into();
        editor.schedule_workspace_search(cx);
        // 用户打完字立刻回车：后台搜索还没落地。
        editor.find_next_document_match(false, cx);
    });
    editor.read_with(cx, |editor, _| {
        assert_eq!(
            editor.workspace.document_active_range,
            Some(2..7),
            "回车应立刻跳到第一条命中，而不是静默什么都不做"
        );
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        assert_eq!(
            editor.workspace.document_active_range,
            Some(2..7),
            "结果落地后不能把刚跳到的命中清掉"
        );
    });
}

#[gpui::test]
async fn document_find_jump_keeps_the_query_field_focused(cx: &mut TestAppContext) {
    // 跳转后焦点必须留在查询框：否则继续敲字会直接改写文档（数据损坏）。
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let original = "# Alpha\n\nBeta alpha\n";
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, original.into(), None)
    });
    editor.update(cx, |editor, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_query = "alpha".into();
        editor.schedule_workspace_search(cx);
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.update(|window, cx| {
        editor.read_with(cx, |editor, _| {
            let focus = editor.workspace.search_focus.as_ref().expect("find focus");
            assert!(focus.is_focused(window), "打开查找面板后焦点应在查询框");
        });
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    editor.update(cx, |editor, cx| {
        editor.find_next_document_match(false, cx);
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.update(|window, cx| {
        editor.read_with(cx, |editor, _| {
            let focus = editor.workspace.search_focus.as_ref().expect("find focus");
            assert!(focus.is_focused(window), "跳转后焦点应留在查询框");
        });
    });
    // 继续敲字：必须进查询，不是进正文。
    let before = editor.read_with(cx, |editor, cx| editor.current_document_source(cx));
    cx.simulate_input("X");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.read_with(cx, |editor, cx| {
        assert!(
            editor.workspace.search_query.contains('X'),
            "键入应进查询框，实际查询 = {:?}",
            editor.workspace.search_query
        );
        assert_eq!(
            editor.current_document_source(cx),
            before,
            "跳转后键入不许改写正文"
        );
    });
}

#[gpui::test]
async fn document_find_highlights_survive_a_view_mode_switch(cx: &mut TestAppContext) {
    // 切渲染/源码模式后文档内搜索高亮必须保留，不能直到改查询才回来。
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, "# Alpha\n\nBeta alpha\n".into(), None)
    });
    let highlighted_roots = |editor: &Editor, cx: &App| -> usize {
        editor
            .document
            .root_blocks()
            .iter()
            .filter(|block| !block.read(cx).search_highlight_ranges.is_empty())
            .count()
    };
    editor.update(cx, |editor, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_query = "alpha".into();
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    editor.read_with(cx, |editor, cx| {
        assert_eq!(highlighted_roots(editor, cx), 2, "渲染模式两个块各有一条命中");
    });
    editor.update(cx, |editor, cx| editor.toggle_view_mode(cx));
    cx.run_until_parked();
    editor.read_with(cx, |editor, cx| {
        assert_eq!(highlighted_roots(editor, cx), 1, "源码模式是单块文档，命中仍要高亮");
    });
    editor.update(cx, |editor, cx| editor.toggle_view_mode(cx));
    cx.run_until_parked();
    editor.read_with(cx, |editor, cx| {
        assert_eq!(highlighted_roots(editor, cx), 2, "切回渲染模式命中仍要高亮");
    });
}

#[gpui::test]
async fn document_find_jump_unfolds_the_section_containing_the_match(
    cx: &mut TestAppContext,
) {
    // 折叠标题里的命中必须搜得到、看得到（块被过滤后会既不挂载也不滚动）。
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, "# A\n\nhidden needle\n\n# B\n\nneedle again\n".into(), None)
    });
    editor.update(cx, |editor, cx| {
        let heading = editor.document.root_blocks()[0].clone();
        heading.update(cx, |block, _cx| block.folded = true);
        editor.fold_state_version = editor.fold_state_version.wrapping_add(1);
        editor.open_document_find(cx);
        editor.workspace.search_query = "needle".into();
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    editor.update(cx, |editor, cx| {
        editor.find_next_document_match(false, cx);
    });
    editor.read_with(cx, |editor, cx| {
        assert!(
            !editor.document.root_blocks()[0].read(cx).folded,
            "命中在折叠章节内时应先展开标题"
        );
        assert_eq!(
            editor.workspace.document_active_range,
            Some(12..18),
            "应跳到折叠章节内的第一条命中"
        );
    });
}

#[gpui::test]
async fn closing_the_sidebar_clears_document_find_highlights(cx: &mut TestAppContext) {
    // 关侧栏后正文里的搜索高亮必须随之清掉，不能留着无从清除。
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, "# Alpha\n\nBeta alpha\n".into(), None)
    });
    editor.update(cx, |editor, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_query = "alpha".into();
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    let highlighted_roots = |editor: &Editor, cx: &App| -> usize {
        editor
            .document
            .root_blocks()
            .iter()
            .filter(|block| !block.read(cx).search_highlight_ranges.is_empty())
            .count()
    };
    editor.read_with(cx, |editor, cx| {
        assert_eq!(highlighted_roots(editor, cx), 2, "前置：两条命中都高亮");
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.toggle_workspace_drawer(window, cx));
    });
    cx.run_until_parked();
    editor.read_with(cx, |editor, cx| {
        assert!(!editor.workspace.is_open, "前置：侧栏已收起");
        assert_eq!(highlighted_roots(editor, cx), 0, "收起侧栏后不应残留搜索高亮");
    });
}

#[gpui::test]
async fn document_find_refreshes_after_switching_tabs(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-document-find-tabs-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let first = root.join("first.md");
    let second = root.join("second.md");
    fs::write(&first, "needle in first").unwrap();
    fs::write(&second, "needle in second").unwrap();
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
            editor.set_workspace_root(root, cx);
            editor.open_workspace_file(first.clone(), window, cx);
            editor.open_document_find(cx);
            editor.workspace.search_query = "needle".into();
            editor.schedule_workspace_search(cx);
        });
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _cx| {
        assert_eq!(editor.workspace.search_results.len(), 1);
        assert_eq!(editor.workspace.search_results[0].path, first);
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(second.clone(), window, cx);
        });
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _cx| {
        assert_eq!(editor.workspace.search_results.len(), 1);
        assert_eq!(editor.workspace.search_results[0].path, second);
    });
}

#[gpui::test]
async fn cmd_f_opens_current_document_find_in_sidebar(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
        crate::app_menu::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|_window, cx| {
        Editor::from_markdown(cx, "hello\n\nhello".into(), None)
    });
    cx.update(|window, cx| {
        window.activate_window();
        window.draw(cx).clear(cx);
    });
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-f" } else { "ctrl-f" });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.read_with(cx, |editor, _cx| {
        assert!(editor.workspace.is_open);
        assert!(editor.workspace.active_tab == super::super::WorkspaceTab::Search);
        assert_eq!(
            editor.workspace.search_scope,
            super::super::WorkspaceSearchScope::Document
        );
    });
    cx.simulate_input("hello");
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.read_with(cx, |editor, _cx| {
        assert_eq!(editor.workspace.search_results.len(), 2);
    });
    cx.simulate_keystrokes("enter");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.read_with(cx, |editor, _cx| {
        assert_eq!(editor.workspace.search_active_index, Some(0));
    });
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-g" } else { "ctrl-g" });
    editor.read_with(cx, |editor, _cx| {
        assert_eq!(editor.workspace.search_active_index, Some(1));
    });
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-shift-g" } else { "ctrl-shift-g" });
    editor.read_with(cx, |editor, _cx| {
        assert_eq!(editor.workspace.search_active_index, Some(0));
    });
}


/// 读取侧的坐标必须是文件坐标：Search 面板显示的行号与跳转用的字节区间，
/// 说的都应该是磁盘上那份文本，而不是块树重新序列化出来的那份。
///
/// 夹具同时踩两种「序列化会改写形状」的写法：Setext 标题被压成 ATX（少一行），
/// 表格列宽被重新填充（字节数变了）。只要读的是重新序列化的结果，行号与
/// 字节区间就都会漂。
#[gpui::test]
async fn document_find_reports_the_file_position_of_a_lossy_shape_hit(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-find-file-position-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("note.md");
    let source = concat!(
        "标题\n",
        "=====\n",
        "\n",
        "| 名称 | 数量 |\n",
        "| ---- | ---- |\n",
        "| 甲   | 目标 |\n",
    );
    fs::write(&path, source).expect("write fixture");
    cx.on_quit({
        let root = root.clone();
        move || {
            let _ = fs::remove_dir_all(root);
        }
    });

    let document = crate::editor::encoding::load_document(&path).expect("read fixture");
    let open_path = path.clone();
    let (editor, cx) = cx.add_window_view(move |_, cx| {
        Editor::from_loaded_document(cx, document, Some(open_path))
    });
    editor.update(cx, |editor, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_query = "目标".into();
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();

    editor.read_with(cx, |editor, _cx| {
        assert_eq!(editor.workspace.search_results.len(), 1);
        let hit = &editor.workspace.search_results[0];
        assert_eq!(
            hit.line,
            Some(6),
            "命中在文件里的第 6 行；Setext 标题被重新序列化压成一行就会报成第 5 行"
        );
        let range = hit.source_range.clone().unwrap();
        assert_eq!(
            editor.buffer.slice(range),
            "目标",
            "字节区间是从重新序列化的文本里算出来的，落到缓冲区就错位"
        );
    });
}

/// 查找下一个必须按**当前**文本算，不是后台搜索那一刻的快照。
///
/// 命中落地之后用户还能继续打字：在命中之前插几个字节，整段就往后移。这时
/// 「查找下一个」若拿旧快照算区间，跳过去的「命中」是改动之前的位置——光标落在
/// 别的词或空白上，替换也会改错地方。
#[gpui::test]
async fn document_find_navigates_the_edited_text_not_the_search_snapshot(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, "标题段落\n\n正文一段。\n".into(), None)
    });
    editor.update(cx, |editor, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_query = "正文".into();
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    editor.update(cx, |editor, _cx| {
        assert_eq!(editor.workspace.search_results.len(), 1, "夹具应该命中一次");
    });

    // 命中之后在它前面插入字节：整段往后移。
    editor.update(cx, |editor, cx| {
        let heading = editor.document.root_blocks()[0].clone();
        heading.update(cx, |heading, cx| {
            heading.prepare_undo_capture(UndoCaptureKind::CoalescibleText, cx);
            heading.replace_text_in_visible_range(0..0, "插入的字", None, false, cx);
        });
    });
    cx.run_until_parked();

    editor.update(cx, |editor, cx| {
        editor.find_next_document_match(false, cx);
        let range = editor
            .workspace
            .document_active_range
            .clone()
            .expect("查找下一个应该落在命中上");
        let source = editor.current_document_source(cx);
        assert!(range.end <= source.len(), "命中区间越界：{:?} / 文本 {} 字节", range, source.len());
        assert_eq!(
            &source[range.clone()],
            "正文",
            "跳到了改动之前的位置：缓冲区现在是 {:?}",
            source.chars().take(40).collect::<String>()
        );
    });
}

/// 文档内搜索的高亮换算不该把整篇重拼一遍。
///
/// 命中的字节偏移要换算进块，靠的是**这一块自己**的映射：没命中的块连文本都不必取。
/// 旧实现先整篇重拼 source mapping、又把整篇文本复制出来扫一遍，于是查询没改、只是
/// 重算高亮也要付全文的钱（10 MiB 文档 = 每趟一次大搬运）。
#[gpui::test]
async fn document_find_highlights_map_only_the_blocks_with_hits(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(
            cx,
            concat!(
                "# 章一\n",
                "\n",
                "正文里有 alpha\n",
                "\n",
                "章二\n",
                "=====\n",
                "\n",
                "| 名称 | alpha |\n",
                "| ---- | ---- |\n",
                "| 甲   | 乙   |\n",
            )
            .to_string(),
            None,
        )
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.update(cx, |editor, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_query = "alpha".into();
    });

    let builds_before = editor.read_with(cx, |editor, _| editor.source_mapping_full_builds.get());
    editor.update(cx, |editor, cx| editor.sync_document_search_highlights(cx));
    let builds_after = editor.read_with(cx, |editor, _| editor.source_mapping_full_builds.get());
    assert_eq!(
        builds_after - builds_before,
        0,
        "刷一次文档内搜索高亮重拼了整篇 source mapping"
    );

    let texts = editor.read_with(cx, |editor, cx| {
        editor
            .search_highlighted_blocks
            .values().flatten()
            .map(|block| block.read_with(cx, |block, _cx| block.display_text().to_string()))
            .collect::<Vec<_>>()
    });
    assert!(
        texts.iter().any(|text| text == "正文里有 alpha"),
        "正文里的命中该有高亮：{texts:?}"
    );
    assert!(
        texts.iter().any(|text| text == "alpha"),
        "表格那一格里的命中也该有高亮：{texts:?}"
    );
}

/// 全文替换的计数不许虚报：映射在非规范前缀的块上会漂，替换不了的命中要保守
/// 跳过（换算出的可见切片必须等于搜到的原文），能替换的逐块直改、只付一次
/// 映射构建。
#[gpui::test]
async fn replace_all_replaces_exactly_the_hits_it_reports(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, "> 引用甲\n\n正文甲、又是甲。\n".into(), None)
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
    editor.update(cx, |editor, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_query = "甲".into();
        editor.workspace.replace_query = "乙".into();
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();

    let replaced = cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.replace_all_document_matches(window, cx))
    });
    cx.run_until_parked();

    assert_eq!(replaced, 3, "替换计数与命中数不符");
    let buffer = editor.read_with(cx, |editor, _cx| editor.buffer.text());
    assert_eq!(
        buffer, "> 引用乙\n\n正文乙、又是乙。\n",
        "替换后的文本不对：{buffer:?}"
    );
}

/// 切标签后文档范围的搜索现场必须按新文档重算（评审报告维度二建议 7）：
/// search_results 与跳转锚点里的字节区间说的是上一篇文档的 buffer——
/// 命中表按缓冲区身份自失效，结果列表不会。不重算的话切到没有该词的
/// 文档，列表还挂着旧行，点一条就在新文档的错误字节上选中。
#[gpui::test]
async fn switching_tabs_reruns_the_document_search(cx: &mut TestAppContext) {
    use crate::editor::workspace::WorkspaceOpenMode;

    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir()
        .join(format!("velora-tab-search-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create root");
    let with_word = root.join("a.md");
    fs::write(&with_word, "alpha here\n").expect("write a");
    let without_word = root.join("b.md");
    fs::write(&without_word, "没有那个词\n").expect("write b");

    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root.clone(), cx);
            editor.open_workspace_file_in_mode(
                with_word.clone(),
                WorkspaceOpenMode::Pinned,
                window,
                cx,
            );
            editor.open_document_find(cx);
            editor.workspace.search_query = "alpha".into();
            editor.schedule_workspace_search(cx);
        });
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _cx| {
        assert_eq!(
            editor.workspace.search_results.len(),
            1,
            "前置：第一篇文档应有一条命中"
        );
    });

    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file_in_mode(
                without_word.clone(),
                WorkspaceOpenMode::Pinned,
                window,
                cx,
            );
        });
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _cx| {
        assert!(
            editor.workspace.search_results.is_empty(),
            "切到没有该词的文档后结果列表必须归零（实际 {} 行）",
            editor.workspace.search_results.len()
        );
    });
    let _ = fs::remove_dir_all(root);
}

#[gpui::test]
fn document_find_continues_from_an_activated_result(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, "needle needle needle".into(), None));
    editor.update(cx, |editor, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_query = "needle".into();
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    editor.update_in(cx, |editor, window, cx| {
        assert_eq!(editor.workspace.search_results.len(), 3);
        assert_eq!(editor.workspace.document_active_index, Some(0));
        editor.open_search_hit(2, window, cx);
        assert_eq!(editor.workspace.document_active_range, Some(14..20));
        editor.find_next_document_match(false, cx);
        assert_eq!(
            editor.workspace.document_active_range,
            Some(0..6),
            "从末项继续查找应环绕到首项，不能沿用激活前的缓存序号"
        );
        editor.open_search_hit(1, window, cx);
        editor.find_next_document_match(true, cx);
        assert_eq!(editor.workspace.document_active_range, Some(0..6));
        assert_eq!(editor.buffer.text(), "needle needle needle");
    });
}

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
fn literal_replace_all_keeps_spaces_entered_around_the_query(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let source = "debugger | a bug here | bugs";
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source.into(), None));
    editor.update_in(cx, |editor, window, cx| {
        editor.workspace.search_query = " bug ".into();
        editor.workspace.replace_query = " fixed ".into();
        assert_eq!(editor.replace_all_document_matches(window, cx), 1);
        assert_eq!(editor.buffer.text(), "debugger | a fixed here | bugs");
    });
}

#[gpui::test]
fn regex_query_keeps_spaces_in_deferred_results_and_highlights(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let source = "debugger | a bug here | bugs";
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source.into(), None));
    editor.update(cx, |editor, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_use_regex = true;
        editor.workspace.search_query = "b.g".into();
        editor.schedule_workspace_search(cx);
        assert_eq!(editor.document_matches(cx).unwrap().len(), 3);
        editor.workspace.search_query = " b.g ".into();
        editor.schedule_search(true, cx);
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    editor.update_in(cx, |editor, window, cx| {
        let start = source.find(" bug ").unwrap();
        let expected = start..start + " bug ".len();
        assert_eq!(editor.workspace.search_results.len(), 1);
        assert_eq!(editor.workspace.search_results[0].source_range, Some(expected.clone()));
        assert_eq!(editor.workspace.document_active_range, Some(expected.clone()));
        let root = editor.document.first_root().unwrap();
        assert_eq!(root.read(cx).search_highlight_ranges, vec![expected]);
        editor.workspace.replace_query = " fixed ".into();
        assert!(editor.replace_current_search_match(window, cx));
        assert_eq!(editor.buffer.text(), "debugger | a fixed here | bugs");
    });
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
fn audit_replace_pair_delimiter_is_literal(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let (editor, view) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "key".into(), None));
    editor.update_in(view, |editor, window, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_query = "key".into();
        editor.workspace.replace_query = "(".into();
        assert_eq!(editor.replace_all_document_matches(window, cx), 1);
    });
    view.run_until_parked();
    assert_eq!(editor.read_with(view, |editor, _| editor.buffer.text()), "(");
}

#[gpui::test]
#[ignore = "墙钟预算闸门：文档全部替换"]
async fn perf_bench_dense_replace(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    for (rows, sparse) in [(250, false), (500, false), (1000, false), (1000, true)] {
        for trial in 0..5 {
            {
                let variant = "production";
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
                        editor.search_result_count(
                            crate::editor::workspace::WorkspaceSearchScope::Document
                        ),
                        expected_count
                    );
                });
                let initial_scans =
                    editor.read_with(view, |editor, _| editor.document_match_scans.get());
                let start = std::time::Instant::now();
                let count = editor.update_in(view, |editor, window, cx| {
                    editor.replace_all_document_matches(window, cx)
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
                {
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
fn audit_find_typing_defers_content_scans_until_the_latest_revision(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let (editor, view) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "abc abc".into(), None));
    editor.update(view, |editor, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_query = "abc".into();
        editor.schedule_workspace_search(cx);
    });
    view.run_until_parked();
    let initial = editor.read_with(view, |editor, _| editor.document_match_scans.get());
    for inserted in ["x", "y", "z"] {
        editor.update(view, |editor, cx| {
            let block = editor.document.first_root().unwrap().clone();
            block.update(cx, |block, cx| block.replace_text_in_visible_range(1..1, inserted, None, false, cx));
        });
    }
    editor.read_with(view, |editor, _| assert_eq!(editor.document_match_scans.get(), initial));
    view.cx.executor().advance_clock(std::time::Duration::from_millis(200));
    view.run_until_parked();
    editor.update(view, |editor, cx| {
        let hits = editor.document_matches(cx).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(editor.buffer.slice(hits[0].range.clone()), "abc");
        assert_eq!(editor.document_match_scans.get(), initial + 1);
    });
}

#[gpui::test]
fn audit_perf01_dense_search_projects_only_mounted_rows_and_keeps_tail_navigation(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let text = "命中正文\n\n".repeat(4096);
    let tail = text.rfind("命中").unwrap();
    let (editor, view) = cx.add_window_view(|_, cx| {
        Editor::from_markdown_with_chunk_budget(cx, text, None, usize::MAX)
    });
    view.update(|window, cx| window.draw(cx).clear(cx));
    view.run_until_parked();
    editor.update(view, |editor, cx| {
        editor.open_document_find(cx);
        editor.workspace.search_query = "命中".into();
        let before = editor.source_mapping_builds.get();
        editor.sync_document_search_highlights(cx);
        assert_eq!(editor.document_matches(cx).unwrap().len(), 4096);
        let projections = editor.source_mapping_builds.get() - before;
        assert!(projections < 128, "首屏投影处理了 {projections} 个根块");
        editor.jump_to_document_search_range(tail..tail + "命中".len(), cx);
    });
    for _ in 0..4 {
        view.update(|window, cx| window.draw(cx).clear(cx));
        view.run_until_parked();
    }
    editor.read_with(view, |editor, cx| {
        assert_eq!(editor.capture_source_selection_snapshot(cx).range, tail..tail + "命中".len());
        let root = editor.document.root_blocks().iter().find(|root|
            editor.document.source_span_of(root.entity_id()).is_some_and(|range| range.start == tail)).unwrap();
        assert_eq!(root.read(cx).search_highlight_ranges, vec![0.."命中".len()]);
    });
}

#[gpui::test]
fn audit_perf01_typing_in_find_scans_only_the_final_query(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let (editor, view) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "甲乙丙。甲乙。".into(), None));
    view.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.open_document_find(cx));
        window.draw(cx).clear(cx);
    });
    let before = editor.read_with(view, |editor, _| editor.document_match_scans.get());
    for key in ["甲", "乙", "丙"] { view.simulate_input(key); }
    editor.read_with(view, |editor, _| {
        assert_eq!(editor.workspace.search_query, "甲乙丙");
        assert_eq!(editor.document_match_scans.get(), before, "搜索框每次输入都同步扫描全文");
    });
    view.cx.executor().advance_clock(std::time::Duration::from_millis(200));
    view.run_until_parked();
    editor.read_with(view, |editor, _| {
        let table = editor.workspace.document_matches.as_ref().unwrap();
        assert_eq!(table.query, "甲乙丙");
        assert_eq!(table.hits.len(), 1);
        assert_eq!(table.hits[0].range, 0.."甲乙丙".len());
        assert_eq!(editor.document_match_scans.get(), before + 1);
    });
}
