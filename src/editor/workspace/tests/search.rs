use super::super::{
    Editor, SearchMatcher, SearchOptions, WorkspaceTab, collect_workspace_files_on_disk,
    count_matches_in_source, is_likely_text_file, replace_in_source, search_utf8_to_utf16,
    search_utf16_to_utf8, search_workspace_files,
};
use crate::components::UndoCaptureKind;
use gpui::{
    ClipboardItem, EntityInputHandler, Modifiers,
    TestAppContext, px,
};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

#[test]
fn sidebar_search_defaults_to_the_current_document() {
    assert_eq!(
        super::super::WorkspaceState::default().search_scope,
        super::super::WorkspaceSearchScope::Document,
    );
}

#[gpui::test]
async fn opening_a_workspace_defaults_to_current_document_search(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("velora-search-default-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).expect("创建夹具目录");
    let _config = crate::config::override_test_config_root(root.join("config"));
    let current = root.join("current.md");
    fs::write(&current, "当前文档 needle\n").expect("当前文档");
    fs::write(root.join("other.md"), "其他文档 needle\n").expect("其他文档");
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    cx.on_quit({
        let root = root.clone();
        move || fs::remove_dir_all(root).expect("清理夹具")
    });
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update_in(cx, |editor, window, cx| {
        editor.set_workspace_root(root, cx);
        editor.open_workspace_file(current, window, cx);
        editor.set_workspace_tab(WorkspaceTab::Search, cx);
        editor.workspace.search_query = "needle".into();
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        assert_eq!(
            editor.workspace.search_results.len(),
            1,
            "默认只显示当前文档的命中"
        );
        assert_eq!(
            editor.workspace.search_results.first().expect("命中").label,
            "current.md"
        );
    });
    editor.update(cx, |editor, cx| {
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        assert_eq!(
            editor.workspace.search_results.len(),
            2,
            "手动切换后搜索所有文件"
        );
    });
}

#[test]
fn search_cache_detects_a_rewrite_with_a_restored_mtime() {
    // 审查发现：搜索内容缓存只比 mtime。粗粒度文件系统（秒级/更粗）里
    // 内容改了但 mtime 没变时，搜索会一直读到旧内容。
    let path = std::env::temp_dir().join(format!(
        "velora-search-cache-len-{}.md",
        uuid::Uuid::new_v4()
    ));
    fs::write(&path, "alpha").unwrap();
    let before = fs::metadata(&path).unwrap().modified().unwrap();
    assert_eq!(
        &*super::super::cached_file_source(&path).expect("first read"),
        "alpha"
    );
    fs::write(&path, "beta beta").unwrap();
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_modified(before).unwrap();
    assert_eq!(
        &*super::super::cached_file_source(&path).expect("second read"),
        "beta beta",
        "mtime 未变但长度变了，缓存必须失效"
    );
    let _ = fs::remove_file(&path);
}

#[test]
fn search_offsets_keep_cjk_and_emoji_boundaries() {
    let text = "中😀a";
    assert_eq!(search_utf16_to_utf8(text, 1), "中".len());
    assert_eq!(search_utf16_to_utf8(text, 2), "中".len());
    assert_eq!(search_utf16_to_utf8(text, 3), "中😀".len());
    assert_eq!(search_utf8_to_utf16(text, "中😀".len()), 3);
}

/// 「这段字节开头是不是 UTF-16」只有一份判据（`file_shape::starts_with_utf16_bom`），
/// 形状判定与「值不值得预览」的嗅探共用它；这里锁住三种字节的取舍。
#[test]
fn utf16_bom_detection() {
    assert!(crate::editor::buffer::starts_with_utf16_bom(
        &[0xFF, 0xFE, b'a', 0x00]
    ));
    assert!(crate::editor::buffer::starts_with_utf16_bom(
        &[0xFE, 0xFF, 0x00, b'a']
    ));
    assert!(!crate::editor::buffer::starts_with_utf16_bom(
        b"plain utf-8 text"
    ));
    // 单字节读窗口不够判，不能误认成 UTF-16。
    assert!(!crate::editor::buffer::starts_with_utf16_bom(
        &[0xFF]
    ));
    assert!(crate::editor::buffer::starts_with_utf16_bom(
        &[0xFF, 0xFE]
    ));
}

pub(super) fn plain_matcher(query: &str) -> SearchMatcher {
    SearchMatcher::new(query, SearchOptions::default())
}

#[gpui::test]
async fn workspace_search_accepts_unicode_platform_input(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) =
        cx.add_window_view(|_window, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_document_find(cx);
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    cx.simulate_input("你好");
    editor.read_with(cx, |editor, cx| {
        assert_eq!(editor.workspace.search_query, "你好");
        assert_eq!(
            editor
                .search_input_state(super::super::SearchInputKind::Query)
                .unwrap()
                .input
                .read(cx)
                .selected_range(),
            "你好".len().."你好".len()
        );
    });
    cx.simulate_keystrokes("backspace");
    editor.read_with(cx, |editor, _| {
        assert_eq!(editor.workspace.search_query, "你");
    });
    cx.update(|_window, cx| cx.write_to_clipboard(ClipboardItem::new_string("世界".into())));
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-v"
    } else {
        "ctrl-v"
    });
    editor.read_with(cx, |editor, _| {
        assert_eq!(editor.workspace.search_query, "你世界");
    });
}

#[gpui::test]
async fn workspace_search_waits_for_ime_commit_before_searching(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, visual) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(visual, |editor, cx| editor.open_document_find(cx));
    visual.update(|window, cx| window.draw(cx).clear(cx));
    let input = editor.read_with(visual, |editor, _| {
        editor
            .search_input_state(super::super::SearchInputKind::Query)
            .unwrap()
            .input
            .clone()
    });
    let generation = editor.read_with(visual, |editor, _| editor.workspace.search_generation);
    for (value, selected) in [("ni", 2..2), ("你", 1..1)] {
        input.update_in(visual, |input, window, cx| {
            input.replace_and_mark_text_in_range(None, value, Some(selected), window, cx)
        });
        visual.run_until_parked();
        assert_eq!(input.read_with(visual, |input, _| input.value()), value);
        assert_eq!(
            editor.read_with(visual, |editor, _| editor.workspace.search_generation),
            generation
        );
    }
    input.update_in(visual, |input, window, cx| {
        input.replace_text_in_range(None, "你", window, cx)
    });
    visual.run_until_parked();
    assert_eq!(
        editor.read_with(visual, |editor, _| editor.workspace.search_query.clone()),
        "你"
    );
    assert_eq!(
        editor.read_with(visual, |editor, _| editor.workspace.search_generation),
        generation + 1
    );
}

/// 一份长于 8 KiB、且第 8192 个字节正好落在三字节汉字中间的 Markdown。
fn long_cjk_markdown() -> String {
    let mut content = String::from("# 长篇中文文档\n\n");
    while content.len() + "中文内容。".len() <= 8191 {
        content.push_str("中文内容。");
    }
    while content.len() < 8191 {
        content.push('a');
    }
    assert_eq!(content.len(), 8191);
    content.push('中');
    content.push_str("\n\n结尾段落\n");
    content
}

#[test]
fn text_sniffing_accepts_a_prefix_cut_mid_character() {
    // 8 KiB 读取窗切在多字节字符中间时，窗口内不是合法 UTF-8，整篇中文
    // 文档曾被判成二进制、只显示「无法使用文本编辑器预览该文件」；必须按文本接受。
    let root = std::env::temp_dir().join(format!("velora-sniff-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create dir");
    let path = root.join("长篇.md");
    fs::write(&path, long_cjk_markdown()).expect("write markdown");

    let bytes = fs::read(&path).expect("read back");
    assert!(bytes.len() > 8192, "用例前提：文件要长于读取窗");
    assert!(
        std::str::from_utf8(&bytes[..8192]).is_err(),
        "用例前提：8192 字节必须切在多字节字符中间"
    );
    assert!(is_likely_text_file(&path), "切在多字节字符中间的文本前缀仍是文本");

    let binary = root.join("blob.bin");
    fs::write(&binary, [0u8, 1, 2, 3, 0, 5]).expect("write binary");
    assert!(!is_likely_text_file(&binary), "含 NUL 的文件不该被当成文本");
    let invalid = root.join("invalid.md");
    fs::write(&invalid, [b'a', 0xE5, 0x20, 0x20, 0x20]).expect("write invalid utf8");
    assert!(
        !is_likely_text_file(&invalid),
        "窗口内的非法 UTF-8（非截断）仍应是二进制"
    );
    let _ = fs::remove_dir_all(root);
}

#[gpui::test]
async fn opening_a_large_cjk_markdown_file_shows_the_editor(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!("velora-cjk-open-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create dir");
    let path = root.join("长篇.md");
    fs::write(&path, long_cjk_markdown()).expect("write markdown");

    let (editor, cx) =
        cx.add_window_view(|_window, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(path.clone(), window, cx);
        });
    });
    editor.read_with(cx, |editor, cx| {
        assert!(
            editor.unsupported_preview_path.is_none(),
            "长中文 md 文件应正常打开，不该显示「无法预览」占位"
        );
        assert_eq!(editor.file_path.as_ref(), Some(&path));
        assert!(editor.document.markdown_text(cx).contains("结尾段落"));
    });
    let _ = fs::remove_dir_all(root);
}

#[gpui::test]
async fn workspace_search_matches_file_names_and_contents(cx: &mut TestAppContext) {
    let background = cx.executor();
    let root =
        std::env::temp_dir().join(format!("velora-workspace-search-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(root.join("src")).expect("create source dir");
    fs::write(
        root.join("README.md"),
        "search term is only in file content",
    )
    .expect("write md");
    fs::write(root.join("src").join("main.rs"), "fn main() {}").expect("write code");
    let files = collect_workspace_files_on_disk(&root);

    let matches = search_workspace_files(&root, &files, &SearchMatcher::new("MAIN", SearchOptions::default()), 200, &background).await;
    assert_eq!(matches.len(), 2);
    assert_eq!(matches[0].label, PathBuf::from("src").join("main.rs").to_string_lossy());
    assert_eq!(matches[0].line, None);
    assert_eq!(matches[1].line, Some(1));

    let matches = search_workspace_files(&root, &files, &SearchMatcher::new("readme", SearchOptions::default()), 200, &background).await;
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].label, "README.md");

    let matches = search_workspace_files(&root, &files, &SearchMatcher::new("content", SearchOptions::default()), 200, &background).await;
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].label, "README.md");
    assert_eq!(matches[0].line, Some(1));
    assert!(matches[0].preview.contains("content"));
    assert!(search_workspace_files(&root, &files, &SearchMatcher::new("absent", SearchOptions::default()), 200, &background).await.is_empty());

    let _ = fs::remove_dir_all(root);
}

#[gpui::test]
async fn clicking_a_search_hit_in_a_dirty_file_lands_on_the_match(cx: &mut TestAppContext) {
    // 审查发现：工作区搜索读磁盘快照，跳转偏移却套在未保存的内存文本上，
    // 脏文件点搜索结果会跳错位置或静默落到空区间。
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-dirty-search-hit-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    // 与树/搜索产出的 canonical 路径对齐（macOS /var → /private/var）。
    let root = crate::file_url::canonical_path(&root);
    let path = root.join("note.md");
    fs::write(&path, "first para\n\nbeta target\n").unwrap();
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
            editor.open_workspace_file(path.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    // 未保存的编辑：在开头插入两行，磁盘上的 line = 3 在内存里已推到 line = 5。
    editor.update(cx, |editor, cx| {
        let block = editor.document.root_blocks()[0].clone();
        block.update(cx, |block, cx| {
            block.prepare_undo_capture(UndoCaptureKind::CoalescibleText, cx);
            block.replace_text_in_visible_range(0..0, "inserted line\n\n", None, false, cx);
        });
    });
    cx.run_until_parked();

    editor.update(cx, |editor, cx| {
        editor.workspace.search_query = "beta".into();
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    // 行号语义（用户定盘）：搜索一律看磁盘文件，行号是磁盘行号——磁盘
    // 第 3 行。点击跳转靠「文件内第 k 个含词行」对应（见 open_search_hit），
    // 未保存的两行插入不会让命中找错。
    let index = editor.read_with(cx, |editor, _| {
        editor
            .workspace
            .search_results
            .iter()
            .position(|hit| hit.path == path && hit.line == Some(3))
            .expect("磁盘快照应把命中记在第 3 行")
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.open_search_hit(index, window, cx));
    });
    editor.read_with(cx, |editor, cx| {
        let range = editor
            .workspace
            .document_active_range
            .clone()
            .expect("点击结果应跳到命中");
        let source = editor.current_document_source(cx);
        assert_eq!(
            &source[range],
            "beta",
            "脏文件里的跳转必须落在命中文本上"
        );
    });
}

#[gpui::test]
async fn workspace_search_cache_picks_up_modified_content(cx: &mut TestAppContext) {
    // 内容缓存：mtime 未变走内存；文件被改写后必须反映新内容（性能优化
    // 不能牺牲正确性）。
    let background = cx.executor();
    let root =
        std::env::temp_dir().join(format!("velora-search-cache-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create dir");
    let note = root.join("note.md");
    fs::write(&note, "alpha only").expect("write");

    let files = collect_workspace_files_on_disk(&root);
    let matcher = SearchMatcher::new("alpha", SearchOptions::default());
    assert_eq!(search_workspace_files(&root, &files, &matcher, 200, &background).await.len(), 1);
    // 第二轮：命中缓存仍能找到。
    assert_eq!(search_workspace_files(&root, &files, &matcher, 200, &background).await.len(), 1);

    // 改写文件后缓存必须失效。
    fs::write(&note, "beta instead").expect("rewrite");
    // 缓存的失效依据是 mtime，而文件系统的 mtime 粒度可能是一秒甚至更粗：
    // 两次写在几十毫秒内发生时时间戳可能一模一样，缓存就会以为文件没变。
    // 这里显式把 mtime 往后推，让「文件已改」这件事与文件系统粒度无关。
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&note) {
        let _ = file.set_modified(
            std::time::SystemTime::now() + std::time::Duration::from_secs(2),
        );
    }
    let files = collect_workspace_files_on_disk(&root);
    let fresh = SearchMatcher::new("beta", SearchOptions::default());
    assert_eq!(
        search_workspace_files(&root, &files, &fresh, 200, &background).await.len(),
        1,
        "改写后应搜到新内容"
    );
    let stale = SearchMatcher::new("alpha", SearchOptions::default());
    assert!(
        search_workspace_files(&root, &files, &stale, 200, &background).await.is_empty(),
        "改写后不应再搜到旧内容"
    );

    let _ = fs::remove_dir_all(root);
}

#[gpui::test]
async fn workspace_search_returns_content_hits_after_typing(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root =
        std::env::temp_dir().join(format!("velora-content-search-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("notes.md"), "first line\n独特的内容在这里\n").unwrap();
    cx.on_quit({
        let root = root.clone();
        move || {
            let _ = fs::remove_dir_all(root);
        }
    });
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root, cx);
        editor.workspace.active_tab = super::super::WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
        editor.workspace.search_query = "独特".into();
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.read_with(cx, |editor, _| {
        assert_eq!(editor.workspace.search_results.len(), 1);
        assert_eq!(editor.workspace.search_results[0].line, Some(2));
        assert_eq!(editor.workspace.search_results[0].label, "notes.md");
    });
}

#[gpui::test]
async fn search_result_file_header_opens_the_file_and_has_no_empty_row(cx: &mut TestAppContext) {
    // 文件头必须整行可点并代表该组第一条命中：此前文件名本身点不了，只有它
    // 下面一条没有内容的空行能点。原因是文件名命中（line=None）也渲染了一行
    // （py(4) 且无内容），而文件头完全没有点击处理。
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-search-header-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::write(
        root.join("assets").join("velora-banner.png"),
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/images/preview.png")),
    ).unwrap();
    fs::write(root.join("velora-notes.md"), "开头\nvelora 命中行\n").unwrap();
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
        editor.workspace.active_tab = super::super::WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
        editor.workspace.search_query = "velora".into();
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));

    let hits = editor.read_with(cx, |editor, _| {
        editor
            .workspace
            .search_results
            .iter()
            .map(|hit| (hit.label.clone(), hit.line))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        hits,
        vec![
            (PathBuf::from("assets").join("velora-banner.png").to_string_lossy().into_owned(), None),
            ("velora-notes.md".to_string(), None),
            ("velora-notes.md".to_string(), Some(2)),
        ],
        "目录在前，文件名命中在前，内容命中带行号"
    );

    // 文件名命中不再有独立空行；内容命中仍然渲染自己的行。
    assert!(
        cx.debug_bounds("workspace-search-hit-0").is_none(),
        "文件名命中不应再渲染一条看不见的空行"
    );
    assert!(
        cx.debug_bounds("workspace-search-hit-1").is_none(),
        "文件名命中不应再渲染一条看不见的空行"
    );
    assert!(cx.debug_bounds("workspace-search-hit-2").is_some());

    let header = cx
        .debug_bounds("workspace-search-file-0")
        .expect("首个文件头应渲染为可点击行");
    assert!(
        header.size.height > px(16.0),
        "点击区应覆盖整行文件头，实测高度 {:?}",
        header.size.height
    );
    assert!(header.size.width > px(60.0));

    cx.simulate_click(header.center(), Modifiers::none());
    cx.update(|window, cx| window.draw(cx).clear(cx));
    // macOS 的 /var 会被打开流程规范化为 /private/var，断言前统一 canonicalize。
    let banner = crate::file_url::canonical_path(&root.join("assets").join("velora-banner.png"));
    editor.read_with(cx, |editor, _| {
        assert_eq!(
            editor
                .image_preview
                .as_ref()
                .map(|preview| crate::file_url::canonical_path(&preview.path)),
            Some(banner.clone()),
            "点图片文件名应打开图片预览"
        );
    });

    // 同一组里既有文件名命中又有内容命中时，文件头也负责打开文件。
    let notes_header = cx
        .debug_bounds("workspace-search-file-1")
        .expect("第二个文件头应渲染");
    cx.simulate_click(notes_header.center(), Modifiers::none());
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let notes = crate::file_url::canonical_path(&root.join("velora-notes.md"));
    editor.read_with(cx, |editor, _| {
        assert_eq!(
            editor
                .file_path
                .as_ref()
                .map(|path| crate::file_url::canonical_path(path)),
            Some(notes.clone()),
            "点文件头应打开对应的 Markdown 文件"
        );
        assert!(editor.unsupported_preview_path.is_none());
    });
}

#[gpui::test]
async fn re_search_keeps_previous_results_visible(cx: &mut TestAppContext) {
    // 点击搜索结果后侧栏不得闪空：此前会先空白再恢复。触发重新搜索的来源
    // 很多（watcher 刷新文件树、重新调度等），根因是重新搜索一开始就清空
    // `search_results`，面板在 120ms 去抖窗口里只剩「…」。
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-search-keep-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::write(root.join("assets").join("velora-banner.png"), [0u8, 1, 2, 3]).unwrap();
    fs::write(root.join("velora-notes.md"), "开头\nvelora 命中行\n").unwrap();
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
        editor.workspace.active_tab = super::super::WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
        editor.workspace.search_query = "velora".into();
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let baseline = editor.read_with(cx, |editor, _| editor.workspace.search_results.len());
    assert_eq!(baseline, 3);

    // 模拟「打开文件后 watcher 触发文件树刷新」：这会重新调度搜索。
    editor.update(cx, |editor, cx| editor.refresh_workspace_tree(cx));
    editor.read_with(cx, |editor, _| {
        assert!(editor.workspace.search_pending, "重新搜索应处于进行中");
        assert_eq!(
            editor.workspace.search_results.len(),
            baseline,
            "重新搜索期间应继续显示旧结果，而不是先清空"
        );
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.debug_bounds("workspace-search-file-0").is_some(),
        "重新搜索期间侧栏不应闪成空白"
    );
    assert!(cx.debug_bounds("workspace-search-hit-2").is_some());

    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        assert!(!editor.workspace.search_pending);
        assert_eq!(editor.workspace.search_results.len(), baseline);
    });

    // 查询被清空时必须立刻丢掉旧结果（面板回到空态），不能留着过期结果。
    editor.update(cx, |editor, cx| {
        editor.workspace.search_query.clear();
        editor.schedule_workspace_search(cx);
    });
    editor.read_with(cx, |editor, _| {
        assert!(editor.workspace.search_results.is_empty());
        assert!(!editor.workspace.search_pending);
    });
}


use crate::components::BlockKind;

#[gpui::test]
async fn workspace_search_jump_scrolls_to_unpainted_matches(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    // 早命中在文档开头、晚命中在末尾：跳转必须双向跟随——向下跳进从未
    // 绘制过的区域（目标块没有布局边界，精确居中无从算起），向上跳反向
    // 滚回首屏。未浏览过一遍之前跳转曾不响应；浏览=全部画过=边界齐。
    let mut big = String::from("## Top\n\n开头段落就有测试命中\n");
    for index in 0..200 {
        big.push_str(&format!(
            "\n段落 {}：需要一些正文文本把布局撑开，越远越不容易被绘制。\n",
            index
        ));
    }
    big.push_str("\n## 沟通风格\n\n- 专业、技术、简洁\n\n末尾再来一次性能测试，制造深处的命中。\n");
    let root = std::env::temp_dir().join(format!("velora-search-jump-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).expect("mkdir");
    std::fs::write(root.join("big.md"), &big).expect("write big");
    std::fs::write(root.join("start.md"), "# start\n\nseed\n").expect("write start");
    let big_path = crate::file_url::canonical_path(&root.join("big.md"));

    let (editor, cx) =
        cx.add_window_view(|_window, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
    });
    cx.run_until_parked();

    // 端到端复刻：搜索面板开在「所有文件」范围，查询后点击另一篇文档的命中
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(root.join("start.md"), window, cx);
            editor.workspace.is_open = true;
            editor.workspace.active_tab = WorkspaceTab::Search;
            editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
            editor.workspace.search_query = "测试".into();
            editor.schedule_workspace_search(cx);
        });
    });
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_millis(400));
    cx.run_until_parked();
    let (early_index, later_index) = editor.read_with(cx, |editor, _cx| {
        let mut early = None;
        let mut later = None;
        for (index, hit) in editor.workspace.search_results.iter().enumerate() {
            if hit.path != big_path {
                continue;
            }
            if hit.line.is_some_and(|line| line < 100) {
                early = early.or(Some(index));
            } else {
                later = Some(index);
            }
        }
        (early.expect("early hit"), later.expect("late hit"))
    });

    // 1) 先跳文档末尾的命中：视口必须滚进从未绘制过的深处
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_search_hit(later_index, window, cx);
        });
    });
    for _ in 0..16 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }
    let scroll_at_later = editor.read_with(cx, |editor, _cx| {
        f32::from(editor.scroll_handle.offset().y)
    });
    assert!(
        scroll_at_later < -2000.0,
        "向下跳转必须滚进深处：scroll_y={scroll_at_later}"
    );
    // 居中断言（文档中部的命中）：活动命中中心应贴住视口垂直中线。
    {
        let drift = editor.read_with(cx, |editor, cx| {
            editor
                .active_entity_id
                .and_then(|id| {
                    editor
                        .document
                        .visible_blocks()
                        .into_iter()
                        .find(|visible| visible.entity.entity_id() == id)
                        .map(|visible| visible.entity.clone())
                })
                .and_then(|target| target.read(cx).active_range_or_cursor_bounds())
                .map(|bounds| {
                    let target_center =
                        f32::from(bounds.top()) + f32::from(bounds.size.height) * 0.5;
                    let viewport_center = f32::from(editor.scroll_handle.bounds().top())
                        + f32::from(editor.scroll_handle.bounds().size.height) * 0.5;
                    (target_center - viewport_center).abs()
                })
        });
        let drift = drift.expect("mid-doc hit must have bounds after jump");
        assert!(
            drift <= 2.0,
            "文档中部的命中跳转后应垂直居中（偏差 {drift}px > 2px）"
        );
    }

    // 2) 再向上跳回开头的命中：视口必须反向滚回首屏
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_search_hit(early_index, window, cx);
        });
    });
    for _ in 0..16 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }
    let scroll_at_early = editor.read_with(cx, |editor, _cx| {
        f32::from(editor.scroll_handle.offset().y)
    });
    assert!(
        scroll_at_early.abs() < 500.0,
        "向上跳转必须反向滚回首屏：scroll_y={scroll_at_early}"
    );

    // 3) 活动块选区落在命中上、高亮与活动标记齐备
    editor.read_with(cx, |editor, cx| {
        let active = editor
            .active_entity_id
            .and_then(|id| {
                editor
                    .document
                    .visible_blocks()
                    .into_iter()
                    .find(|visible| visible.entity.entity_id() == id)
                    .map(|visible| visible.entity.clone())
            })
            .expect("active block");
        let block = active.read(cx);
        assert!(
            !block.selected_range.is_empty(),
            "活动块应有命中的选区"
        );
        assert!(
            block
                .search_highlight_ranges
                .iter()
                .any(|range| range == &block.selected_range),
            "选区应落在某个测试命中上"
        );
        assert_eq!(
            block.search_active_range,
            Some(block.selected_range.clone()),
            "活动命中应有更深的独立标记"
        );
        assert!(editor.cross_block_selection.is_none());
    });

    // 4) 工作区范围循环跳转（Enter / 上一个下一个小按钮）：此前是空操作
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            let before = editor.workspace.search_active_index;
            editor.advance_search_match(false, window, cx);
            assert_ne!(
                editor.workspace.search_active_index, before,
                "工作区范围下 Enter 必须推进到下一个命中"
            );
            editor.advance_search_match(true, window, cx);
            assert_eq!(editor.workspace.search_active_index, before, "反向应绕回");
        });
    });
    let _ = std::fs::remove_dir_all(root);
}

#[gpui::test]
async fn document_search_hit_inside_table_jumps(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    // 复刻 BASELINE_0408.md：多列表格、中文表头、粗体单元格、行内代码
    let mut md = String::from("# 基线\n\n引导段落，让文档有一点高度。\n\n");
    for index in 0..40 {
        md.push_str(&format!("\n填充段落 {}，撑开布局。\n", index));
    }
    md.push_str("\n| Shape | 排列 | 数据类型 | SwiGLU | VECTOR | 精度验证 | 备注 |\n");
    md.push_str("|---|---|---|---|---|---|---|\n");
    md.push_str("| 1 | 1 | GELU | ✅ | ✅ | 性能测试通过 | `baseline` |\n");
    md.push_str("| 1 | 6 | Histc | ✅ | ✅ | **执行性能测试** | x |\n");
    md.push_str("| 1 | 7 | Sum | ❌ | ✅ | 测试失败 | y |\n");
    for index in 0..40 {
        md.push_str(&format!("\n尾部段落 {}，继续撑开。\n", index));
    }
    let (editor, cx) =
        cx.add_window_view(move |_, cx| Editor::from_markdown(cx, md, None));
    cx.update(|_window, cx| {
        editor.update(cx, |editor, cx| {
            editor.workspace.is_open = true;
            editor.workspace.active_tab = WorkspaceTab::Search;
            editor.workspace.search_scope = super::super::WorkspaceSearchScope::Document;
            editor.workspace.search_query = "测试".into();
            editor.schedule_workspace_search(cx);
        });
    });
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_millis(400));
    cx.run_until_parked();
    // 点击表格区域的命中（最后一个），断言选区落在表格内且滚动发生
    let hit_index = editor.read_with(cx, |editor, _cx| {
        editor.workspace.search_results.len().saturating_sub(1)
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_search_hit(hit_index, window, cx);
        });
    });
    for _ in 0..16 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }
    editor.read_with(cx, |editor, cx| {
        // 回归（表格里的搜索命中此前点了没反应）：
        // 1) 滚动必须把表格滚进视口；2) 滚动锚点是宿主表格块而非
        // 单元格（cell 实体随表格重建而亡，锚它=悬空 id=永无坐标）。
        let scroll_y = f32::from(editor.scroll_handle.offset().y);
        assert!(
            scroll_y.abs() > 800.0,
            "表格内命中点击后必须滚动到表格：scroll_y={scroll_y}"
        );
        let anchor_kind = editor.active_entity_id.and_then(|id| {
            editor
                .document
                .block_entity_by_id(id)
                .map(|block| block.read(cx).kind().clone())
        });
        assert_eq!(
            anchor_kind,
            Some(BlockKind::Table),
            "滚动锚点应是宿主表格块（cell 会随重建变悬空 id），实际 {anchor_kind:?}"
        );
        // 命中选区应落在某个表格单元格里
        let cell_selected = editor
            .build_source_target_mappings(cx)
            .iter()
            .any(|mapping| {
                let block = mapping.entity.read(cx);
                block.table_cell_position().is_some()
                    && !block.selected_range.is_empty()
                    && !block.search_highlight_ranges.is_empty()
            });
        assert!(
            cell_selected,
            "命中的单元格应有选区与高亮"
        );
    });
}

#[gpui::test]
async fn workspace_search_reports_all_hits_and_jumps_by_proximity(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    // 复刻 BASELINE_0408.md：一张几十行的表格，"测试"在大量表格行里。
    // 此前每文件硬编码 3 条命中，结果不全；行号取磁盘原文
    // 而跳转锚定序列化文本（规范化后行数变化→行号错位、点了乱跳）。
    // 表格放文档末尾（贴近 BASELINE_0408 实况）：跳转必须滚进未绘制区域。
    let mut md = String::from("# 基线\n\n引导段落。\n");
    for index in 0..30 {
        md.push_str(&format!("\n前置段落 {}，把表格推到文档末尾。\n", index));
    }
    md.push_str("\n| Level | 备注 |\n|---|---|\n");
    for index in 1..=30 {
        md.push_str(&format!("| {index} | 性能测试跳过 |\n"));
    }
    let root = std::env::temp_dir().join(format!("velora-all-hits-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).expect("mkdir");
    std::fs::write(root.join("baseline.md"), &md).expect("write");
    std::fs::write(root.join("start.md"), "# start\n\nseed\n").expect("write start");
    let baseline = crate::file_url::canonical_path(&root.join("baseline.md"));

    let (editor, cx) =
        cx.add_window_view(|_window, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(root.join("start.md"), window, cx);
            editor.workspace.is_open = true;
            editor.workspace.active_tab = WorkspaceTab::Search;
            editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
            editor.workspace.search_query = "测试".into();
            editor.schedule_workspace_search(cx);
        });
    });
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_millis(400));
    cx.run_until_parked();

    let (baseline_hits, first_baseline_index) = editor.read_with(cx, |editor, _cx| {
        let hits: Vec<&super::super::WorkspaceSearchHit> = editor
            .workspace
            .search_results
            .iter()
            .filter(|hit| hit.path == baseline)
            .collect();
        let first = editor
            .workspace
            .search_results
            .iter()
            .position(|hit| hit.path == baseline);
        (hits.len(), first)
    });
    assert!(
        baseline_hits >= 30,
        "表格里 30 行「测试」必须全量报告，实际 {baseline_hits} 条（每文件 3 条上限回归）"
    );

    // 点击最后一条命中：跳转必须落在含「测试」的行上（就近重定位），
    // 且视口滚到目标。
    let last_index = editor.read_with(cx, |editor, _cx| {
        editor
            .workspace
            .search_results
            .iter()
            .rposition(|hit| hit.path == baseline)
            .expect("baseline hits")
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_search_hit(last_index, window, cx);
        });
    });
    for _ in 0..16 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }
    editor.read_with(cx, |editor, cx| {
        let scroll_y = f32::from(editor.scroll_handle.offset().y);
        assert!(
            scroll_y.abs() > 500.0,
            "点击表格区命中必须滚动：scroll_y={scroll_y}"
        );
        let active = editor
            .active_entity_id
            .and_then(|id| {
                editor
                    .document
                    .visible_blocks()
                    .into_iter()
                    .find(|visible| visible.entity.entity_id() == id)
                    .map(|visible| visible.entity.clone())
            });
        // 选区/高亮在命中的单元格上（锚点是宿主表格，自身无选区）
        if let Some(table) = active {
            let has_cell_highlight = table.read(cx).table_runtime.as_ref().is_some_and(
                |runtime| {
                    runtime.rows.iter().flatten().any(|cell| {
                        cell.read_with(cx, |block, _| {
                            !block.selected_range.is_empty()
                                || !block.search_highlight_ranges.is_empty()
                        })
                    })
                },
            );
            assert!(
                has_cell_highlight,
                "命中的单元格应有选区或高亮"
            );
        }
        let _ = first_baseline_index;
    });
    let _ = std::fs::remove_dir_all(root);
}

#[gpui::test]
async fn cycling_hits_within_one_viewport_still_centers(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    // 多个命中相距不远时点「下一个」，视口曾不动/不居中。文档要有
    // 足够滚动空间（两屏以上），两个命中相距约半屏，逐个点击时每次都应把
    // 当前命中精确居中。
    let mut md = String::from("# 标题\n\n第一段 alpha 在这里\n");
    for index in 0..30 {
        md.push_str(&format!("\n填充段落 {}，撑开滚动空间。\n", index));
    }
    md.push_str("\n第二段 alpha 在那里\n");
    for index in 30..60 {
        md.push_str(&format!("\n尾部段落 {}，继续撑开。\n", index));
    }
    let (editor, cx) =
        cx.add_window_view(move |_, cx| Editor::from_markdown(cx, md.to_string(), None));
    editor.update(cx, |editor, cx| {
        editor.workspace.is_open = true;
        editor.workspace.active_tab = WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Document;
        editor.workspace.search_query = "alpha".into();
        editor.schedule_workspace_search(cx);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_millis(400));
    cx.run_until_parked();
    let hit_count = editor.read_with(cx, |editor, _cx| {
        editor.workspace.search_results.len()
    });
    assert_eq!(hit_count, 2, "应有恰好两个 alpha 命中");

    // 点击第一个命中，等稳定后记录其居中状态
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.open_search_hit(0, window, cx));
    });
    for _ in 0..12 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }
    let drift_of = |cx: &mut TestAppContext| -> Option<f32> {
        editor.read_with(cx, |editor, cx| {
            editor
                .active_entity_id
                .and_then(|id| {
                    editor
                        .document
                        .visible_blocks()
                        .into_iter()
                        .find(|visible| visible.entity.entity_id() == id)
                        .map(|visible| visible.entity.clone())
                })
                .and_then(|target| target.read(cx).active_range_or_cursor_bounds())
                .map(|bounds| {
                    let target_center =
                        f32::from(bounds.top()) + f32::from(bounds.size.height) * 0.5;
                    let viewport_center = f32::from(editor.scroll_handle.bounds().top())
                        + f32::from(editor.scroll_handle.bounds().size.height) * 0.5;
                    (target_center - viewport_center).abs()
                })
        })
    };
    // 第一个命中在文档头部，居中被顶部钳制（设计行为），不断言其 drift。

    // 点「下一个」：第二个命中必须重新居中（视口要动）
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.advance_search_match(false, window, cx));
    });
    for _ in 0..12 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }
    let second_drift = drift_of(cx);
    let second_drift = second_drift.expect("第二个命中应有边界可测");
    assert!(
        second_drift <= 2.0,
        "点「下一个」必须把新命中精确居中，实际偏差 {second_drift}px"
    );
}

/// 工作区扫描出来的「当前文件」命中，跳转必须落在缓冲区里的那段字节上。
///
/// 未编辑过的文档里磁盘行号与缓冲区行号是同一份，命中区间按缓冲区字节算
/// 才对得上——这条守住这一点。它不替代 `match_ordinal` 那层对应：文档脏了
/// （有未保存的编辑）时磁盘行号就会与缓冲区错位，见
/// `clicking_a_search_hit_in_a_dirty_file_lands_on_the_match`。
#[gpui::test]
async fn same_file_workspace_hit_jumps_by_the_file_line(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-same-file-hit-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("note.md");
    // Setext 标题占两行、表格列宽填过空格：序列化会同时改行号与字节数。
    let source = concat!(
        "标题\n",
        "=====\n",
        "\n",
        "| 名称 | 数量 |\n",
        "| ---- | ---- |\n",
        "| 甲   | 目标 |\n",
        "\n",
        "结尾段落\n",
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
    let (editor, cx) =
        cx.add_window_view(move |_, cx| Editor::from_loaded_document(cx, document, Some(open_path)));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
        editor.workspace.is_open = true;
        editor.workspace.active_tab = WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
        editor.workspace.search_query = "目标".into();
        editor.schedule_workspace_search(cx);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();

    // 树扫描的命中路径是 canonicalize 过的（macOS 下 /var ↔ /private/var）。
    let scanned_path = crate::file_url::canonical_path(&path);
    let hit_index = editor.read_with(cx, |editor, _cx| {
        editor
            .workspace
            .search_results
            .iter()
            .position(|hit| hit.path == scanned_path && hit.source_range.is_none())
            .expect("工作区扫描应给出当前文件的命中")
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_search_hit(hit_index, window, cx)
        });
    });
    cx.run_until_parked();

    editor.read_with(cx, |editor, _cx| {
        let range = editor
            .workspace
            .document_active_range
            .clone()
            .expect("跳转后应有活动命中区间");
        assert_eq!(
            editor.buffer.slice(range),
            "目标",
            "按文件行号跳转没落在命中文字上"
        );
    });
}

/// 回归（2026-10-05）：刚打开的代码文件只同步建首块（512 行），
/// 其余进 PendingSourceTail 后台续建——第一次点击 512 行之外的命中时投影块
/// 还不存在，选区被钳进首块末尾，再点才对。跳转前必须把续建落地。
#[gpui::test]
async fn first_click_into_a_freshly_opened_code_file_lands_in_the_right_chunk(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-first-click-chunk-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("big.rs");
    let mut lines = Vec::new();
    for index in 1..=1200 {
        if index == 600 || index == 1100 {
            lines.push(format!("// 第 {index} 行 针脚标记"));
        } else {
            lines.push(format!("// 第 {index} 行"));
        }
    }
    fs::write(&path, lines.join("\n")).expect("write fixture");
    cx.on_quit({
        let root = root.clone();
        move || {
            let _ = fs::remove_dir_all(root);
        }
    });

    // 从空编辑器出发：点中的文件此前从未打开——复刻「第一次点击」。
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
        editor.workspace.is_open = true;
        editor.workspace.active_tab = WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
        editor.workspace.search_query = "针脚".into();
        editor.schedule_workspace_search(cx);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();

    let scanned_path = crate::file_url::canonical_path(&path);
    let hit_index = editor.read_with(cx, |editor, _cx| {
        editor
            .workspace
            .search_results
            .iter()
            .position(|hit| hit.path == scanned_path && hit.line == Some(600))
            .expect("第 600 行的命中应在结果里")
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_search_hit(hit_index, window, cx)
        });
    });
    cx.run_until_parked();

    editor.read_with(cx, |editor, cx| {
        assert!(matches!(
            editor.view_mode,
            crate::editor::ViewMode::Source
        ));
        // 续建已落地：1200 行 = 512+512+176 三根投影块。
        assert_eq!(editor.document.root_count(), 3);
        let active_id = editor.active_entity_id.expect("跳转后应有活动块");
        let roots = editor.document.root_blocks();
        let chunk_index = roots
            .iter()
            .position(|block| block.entity_id() == active_id)
            .expect("活动块应是一根源码投影块");
        assert_eq!(
            chunk_index, 1,
            "第一次点击也要落进包含命中的第二根投影块"
        );
        let block = roots[chunk_index].read(cx);
        let range = block.selected_range.clone();
        assert_eq!(
            block.display_text().get(range).map(str::to_owned).as_deref(),
            Some("针脚"),
            "选区应恰好盖住命中词"
        );
    });
}

/// 回归（2026-10-05）：源码分块各自按「块内最后行号」算行号栏宽，
/// 第二块算到 1024 行宽出一位，512 上下两段行号没有右对齐。栏宽必须按
/// 全文档总行数统一。
#[gpui::test]
async fn source_chunk_gutters_share_one_width_basis(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-gutter-basis-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("wide.rs");
    let lines: Vec<String> = (1..=1200).map(|index| format!("// 第 {index} 行")).collect();
    fs::write(&path, lines.join("\n")).expect("write fixture");
    cx.on_quit({
        let root = root.clone();
        move || {
            let _ = fs::remove_dir_all(root);
        }
    });

    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_workspace_root(root.clone(), cx);
            editor.open_workspace_file(path, window, cx);
            // 这条用例量的是行号栏与内容列的 inset（左缘 24px），侧栏占位就量不到左缘。
            editor.workspace.is_open = false;
        });
    });
    cx.run_until_parked();

    // 渲染几帧后，每根块都记录了自己的栏宽：三块必须一致。
    for _ in 0..4 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }
    editor.read_with(cx, |editor, cx| {
        let roots = editor.document.root_blocks();
        assert_eq!(roots.len(), 3, "1200 行应切成三根投影块");
        let widths: Vec<f32> = roots
            .iter()
            .map(|block| f32::from(block.read(cx).last_gutter_width))
            .collect();
        assert!(
            widths.iter().all(|width| *width > 0.0),
            "源码分块都应带行号栏：{widths:?}"
        );
        assert!(
            widths[0] == widths[1] && widths[1] == widths[2],
            "分块的行号栏宽必须一致（右对齐）：{widths:?}"
        );
        // 基准 = 全文档总行数（1200 → 4 位），而不是块内最后行号。
        for block in roots {
            assert_eq!(
                block.read(cx).source_line_gutter_basis(),
                1200,
                "行号栏宽度基准应为全文档总行数"
            );
        }
        // 行号视图的内容列要贴近窗口左缘：左 inset = 半个滚动 padding(12) +
        // 块壳 padding(12) = 24px（原来 24+12+12=48，空隙过大，减半）。
        let first = roots[0].read(cx);
        let content_left = f32::from(first.last_bounds.expect("块应有布局").left())
            - f32::from(first.last_gutter_width);
        assert!(
            content_left < 30.0,
            "行号视图内容列应贴近窗口左缘：content_left={content_left}"
        );
    });
}

/// 回归（2026-10-05）：源码文档按 512 行切块后，搜索跳转的选区被
/// 钳进第一根投影块——512 行之外的命中点击后全部停在 512 行。选区必须
/// 落进**包含它的那一根**投影块。
#[gpui::test]
async fn source_mode_jump_lands_in_the_chunk_containing_the_hit(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let mut lines = Vec::new();
    for index in 1..=1200 {
        if index == 600 || index == 1100 {
            lines.push(format!("第 {index} 行 针脚标记"));
        } else {
            lines.push(format!("第 {index} 行"));
        }
    }
    let source = lines.join("\n");
    let (editor, cx) = cx.add_window_view(move |_, cx| Editor::from_markdown(cx, source, None));
    editor.update(cx, |editor, cx| {
        editor.toggle_view_mode(cx);
        assert!(matches!(editor.view_mode, crate::editor::ViewMode::Source));
        // 1200 行 → 512+512+176 三根投影块
        assert_eq!(editor.document.root_count(), 3);
        editor.open_document_find(cx);
        editor.workspace.search_query = "针脚".into();
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();

    // 命中分别在第二、第三根块里（600 行 / 1100 行），逐个点击。
    for (hit_index, expected_chunk) in [(0usize, 1usize), (1usize, 2usize)] {
        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                editor.open_search_hit(hit_index, window, cx);
            });
        });
        cx.run_until_parked();
        editor.read_with(cx, |editor, cx| {
            let active_id = editor.active_entity_id.expect("跳转后应有活动块");
            let roots = editor.document.root_blocks();
            let chunk_index = roots
                .iter()
                .position(|block| block.entity_id() == active_id)
                .expect("活动块应是一根源码投影块");
            assert_eq!(
                chunk_index, expected_chunk,
                "跳转应落进包含命中的那根投影块"
            );
            let block = roots[chunk_index].read(cx);
            let range = block.selected_range.clone();
            assert_eq!(
                block.display_text().get(range).map(str::to_owned).as_deref(),
                Some("针脚"),
                "选区应恰好盖住命中词"
            );
        });
    }
}

/// 回归（2026-10-05）：点击搜索结果跳转后，活动高亮落在命中词
/// 前面的字上（截图：绿块盖住「（含测试）」的「含」，真正的命中没高亮）。
/// 既有测试只守「buffer 区间 == 命中词」「选区 == 活动区间」——换算到块
/// 显示文本这一步整体偏移时它们照样全绿。这条直接断言：每个块上高亮/
/// 活动区间在显示文本里切出来的必须是命中词。结构复刻
/// docs/architecture/overview.md（2026-10-12 同步过文本）：第 5 行是带
/// 5 个内联链接的引用行，第 9 行段落里含「含测试」。
#[gpui::test]
async fn workspace_hit_highlight_covers_the_match_text_in_the_block(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = std::env::temp_dir().join(format!(
        "velora-hit-highlight-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("overview.md");
    let source = concat!(
        "# Velora Architecture Overview（总览）\n",
        "\n",
        "> 面向后续 agent 的代码导览。写作于 2026-09-28，基于 `perf` 分支；2026-09-30 随「巨型文件拆分」重构更新模块地图，2026-10-12 复核模块清单与计数。**与代码冲突时以代码为准。**\n",
        "> 行号会漂移，函数名不会——引用以 `文件:函数名` 为主。\n",
        "> 分册：[editor-core.md](./editor-core.md)（文档模型/编辑/undo/持久化） · [render-pipeline.md](./render-pipeline.md)（渲染/虚拟化/缓存） · [workspace-ui.md](./workspace-ui.md)（工作区/配置/主题/命令） · [testing-and-build.md](./testing-and-build.md)（测试/基准/构建/vendored 补丁） · [performance.md](./performance.md)（性能基线与优化台账）\n",
        "\n",
        "## Velora 是什么\n",
        "\n",
        "原生 Markdown 编辑器（对标 Typora/Obsidian），Rust + **vendored GPUI 0.2.2**（`[patch.crates-io]` 指向 `vendor/gpui`，带 7 组本地补丁，见 testing-and-build.md §5）。单 bin crate（~157k 行含测试，2026-10-12 实测，`src/main.rs`），无 workspace。发版 macOS + Windows（各平台原生构建 `release`）。\n",
        "\n",
        "### 文件组织约定（2026-09-30 重构后）\n",
        "\n",
        "除两个已声明的例外（`editor/render/paint.rs` 的单函数 `Render::render`、`block/render/paint_parts.rs` 的单函数 `Element::paint`），**所有源文件 ≤1000 行**。大模块一律按「`foo.rs` 根 + `foo/` 子目录」拆分：根放类型定义与模块声明，子文件按职责承载 `impl` 块；测试统一放 `<name>/tests.rs` 或 `<name>/tests/` 子目录（`mod tests;` 挂载），不再内联在源文件尾部。跨子模块共享的自由函数在根以 `pub(super) use child::*` 聚合导出。\n",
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
    let (editor, cx) =
        cx.add_window_view(move |_, cx| Editor::from_loaded_document(cx, document, Some(open_path)));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
        editor.workspace.is_open = true;
        editor.workspace.active_tab = WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
        editor.workspace.search_query = "测试".into();
        editor.schedule_workspace_search(cx);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();

    // 点第 5 行（引用分册行）的命中。
    let hit_index = editor.read_with(cx, |editor, _cx| {
        editor
            .workspace
            .search_results
            .iter()
            .position(|hit| hit.line == Some(5))
            .expect("第 5 行的命中应在结果里")
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_search_hit(hit_index, window, cx)
        });
    });
    cx.run_until_parked();
    for _ in 0..8 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }

    editor.read_with(cx, |editor, cx| {
        let active = editor
            .workspace
            .document_active_range
            .clone()
            .expect("跳转后应有活动命中区间");
        assert_eq!(
            editor.buffer.slice(active),
            "测试",
            "活动命中区间必须恰好是命中词"
        );

        let mut checked = 0usize;
        for visible in editor.document.visible_blocks() {
            let block = visible.entity.read(cx);
            let text = block.display_text();
            let ranges = block
                .search_highlight_ranges
                .iter()
                .map(|range| ("highlight", range.clone()))
                .chain(
                    block
                        .search_active_range
                        .iter()
                        .map(|range| ("active", range.clone())),
                );
            for (label, range) in ranges {
                checked += 1;
                let sliced = text.get(range.clone());
                assert_eq!(
                    sliced.as_deref(),
                    Some("测试"),
                    "{label} 高亮错位：range={range:?}，块显示文本={text:?}"
                );
            }
        }
        assert!(checked > 0, "至少应有一个块带高亮");

        // 诊断：扫描段落块 markdown→current 偏移表，找整体偏移的起点。
        for visible in editor.document.visible_blocks() {
            let block = visible.entity.read(cx);
            if !block.display_text().starts_with("原生 Markdown") {
                continue;
            }
            let map = block.record.title.markdown_offset_map();
            let md = map.markdown().to_string();
            eprintln!(
                "[SWEEP] markdown={md:?}\n[SWEEP] visible={:?}",
                block.display_text()
            );
            let mut shift_start = None;
            let mut last_shift = 0i64;
            for offset in 0..=md.len() {
                let current = block.markdown_range_to_current_range(offset..offset).start;
                let expected = offset as i64 - 8; // 前缀共剥掉 8 字节记号
                let shift = current as i64 - expected;
                if shift != last_shift {
                    eprintln!(
                        "[SWEEP] md={offset} ({:?}) current={current} shift={shift}",
                        md.get(offset.saturating_sub(6)..offset + 6)
                    );
                    last_shift = shift;
                    if shift_start.is_none() && offset > 0 {
                        shift_start = Some(offset);
                    }
                }
            }
        }
    });
}

/// 搜索结果面板每帧只该建视口那一窗行。
///
/// 现象：工作区搜索的命中表封顶 200 条，而「一个文件一条命中」时是 200 个文件头
/// 加 200 条命中 = 400 行元素（本机实测一帧 62 ms，dev 构建），在搜索框里打字、
/// 按方向键每帧都要等这一遭。
#[gpui::test]
async fn search_results_render_only_the_rows_in_the_viewport(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("velora-search-window-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create root");
    for index in 0..200 {
        fs::write(
            root.join(format!("note-{index:04}.md")),
            format!("needle 出现在这里 {index}\n"),
        )
        .expect("write note");
    }
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, "needle\n".into(), None));
    editor.update(cx, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx);
        editor.workspace.is_open = true;
        editor.workspace.active_tab = WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
        editor.workspace.search_query = "needle".into();
        editor.schedule_workspace_search(cx);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));

    let (rows, hits, files) = editor.read_with(cx, |editor, _| {
        let hits = editor.workspace.search_results.len();
        let files = editor
            .workspace
            .search_results
            .iter()
            .map(|hit| hit.path.clone())
            .collect::<std::collections::HashSet<_>>()
            .len();
        (editor.panel_rows_rendered.get(), hits, files)
    });
    assert_eq!(hits, 200, "前置：搜索返回 200 条命中");
    assert_eq!(files, 200, "前置：200 个文件各有一条命中");
    assert!(rows > 0, "搜索结果面板一帧都没渲染，闸门测不到东西");
    assert!(
        rows <= 200,
        "一帧建了 {rows} 行搜索结果元素（200 条命中 + {files} 个文件头 = 400 行）：面板没有按视口裁剪"
    );

    // 滚动之后窗口要跟着走：滚到第 300 行附近，那一行得落在窗口里。
    editor.update(cx, |editor, _| {
        editor
            .workspace
            .tree_scroll_handle
            // 负值才是真滚轮会产生的偏移（gpui 的内容偏移是已滚过距离的相反数）。
            .set_offset(gpui::point(gpui::px(0.0), gpui::px(-(6.0 + 300.0 * 24.0))));
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let (first, rows) = editor.read_with(cx, |editor, _| {
        (
            editor.panel_first_row_rendered.get(),
            editor.panel_rows_rendered.get(),
        )
    });
    assert!(
        (first as usize) <= 300 && 300 < first as usize + rows as usize,
        "滚到第 300 行后窗口是 {first}..{}：窗口没跟着滚动走",
        first as usize + rows as usize
    );

    let _ = fs::remove_dir_all(root);
}
#[gpui::test]
async fn sidebar_search_inputs_show_a_caret_and_replace_controls_accept_empty_text(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "a1b1".into(), None));
    editor.update(cx, |editor, cx| {
        editor.workspace.active_tab = super::super::WorkspaceTab::Search;
        editor.workspace.replace_visible = true;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Document;
        editor.workspace.search_query = "1".into();
        editor.workspace.replace_query.clear();
        editor.schedule_workspace_search(cx);
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
    let input = cx.debug_bounds("workspace-search-query").expect("搜索框");
    cx.simulate_click(input.center(), gpui::Modifiers::none());
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        editor.read_with(cx, |editor, cx| editor
            .search_input_state(super::super::SearchInputKind::Query)
            .unwrap()
            .input
            .read(cx)
            .cursor_layout()
            .is_some()),
        "聚焦搜索框应显示文字光标"
    );
    let replace_input = cx.debug_bounds("workspace-search-replace").expect("替换框");
    cx.simulate_click(replace_input.center(), gpui::Modifiers::none());
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        editor.read_with(cx, |editor, cx| editor
            .search_input_state(super::super::SearchInputKind::Replace)
            .unwrap()
            .input
            .read(cx)
            .cursor_layout()
            .is_some()),
        "聚焦空替换框也应显示文字光标"
    );
    cx.simulate_input("你🙂");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(editor.read_with(cx, |editor, cx| {
        editor
            .search_input_state(super::super::SearchInputKind::Replace)
            .unwrap()
            .input
            .read(cx)
            .cursor_layout()
            .is_some()
    }));
    editor.read_with(cx, |editor, cx| {
        assert_eq!(editor.workspace.replace_query, "你🙂");
        assert_eq!(
            editor
                .search_input_state(super::super::SearchInputKind::Replace)
                .unwrap()
                .input
                .read(cx)
                .selected_range(),
            "你🙂".len().."你🙂".len()
        );
    });
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    cx.simulate_keystrokes("backspace");
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(
        cx.debug_bounds("workspace-search-replace-all").is_some(),
        "替换为空仍应提供删除匹配项的入口"
    );
    let replace = cx
        .debug_bounds("workspace-search-replace-all")
        .expect("全部替换");
    let case = cx.debug_bounds("workspace-search-case").expect("Aa 选项");
    assert!(
        (replace.center().y - case.center().y).abs() < px(1.0),
        "替换图标应与 Aa 同行"
    );
    cx.simulate_click(replace.center(), gpui::Modifiers::none());
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.read_with(cx, |editor, _| {
        assert_eq!(editor.buffer.text(), "a1b1", "确认前不能替换");
        assert!(editor.modal_is_open(), "全部替换必须先确认");
    });
    editor.update_in(cx, |editor, window, cx| editor.cancel_modal(window, cx));
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.buffer.text()),
        "a1b1"
    );
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let current = cx
        .debug_bounds("workspace-search-replace-current")
        .expect("替换单条");
    cx.simulate_click(current.center(), Modifiers::none());
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.buffer.text()),
        "ab1",
        "空替换也应能删除单条匹配"
    );
    cx.update(|window, cx| window.draw(cx).clear(cx));

    cx.simulate_click(replace.center(), gpui::Modifiers::none());
    editor.update_in(cx, |editor, window, cx| editor.dismiss_modal(1, window, cx));
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.buffer.text()),
        "ab",
        "确认替换为空应删除匹配文本"
    );
}

#[gpui::test]
async fn replace_all_nonempty_text_requires_confirmation_before_changing_the_document(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "1 1".into(), None));
    editor.update(cx, |editor, cx| {
        editor.workspace.active_tab = super::super::WorkspaceTab::Search;
        editor.workspace.replace_visible = true;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Document;
        editor.workspace.search_query = "1".into();
        editor.workspace.replace_query = "2".into();
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let button = cx
        .debug_bounds("workspace-search-replace-all")
        .expect("全部替换入口");
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    editor.read_with(cx, |editor, _| {
        assert_eq!(editor.buffer.text(), "1 1", "点击全部替换不能立即修改文件");
        assert!(editor.modal_is_open());
    });
}

#[gpui::test]
async fn search_input_uses_a_text_cursor_and_files_have_no_filter_header(cx: &mut TestAppContext) {
    use gpui::{Div, IntoElement, Stateful, Styled};
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "正文".into(), None));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.debug_bounds("workspace-tree-header").is_none(),
        "文件树应移除过滤和排序栏"
    );
    editor.update_in(cx, |editor, window, cx| {
        let mut element = editor
            .render_search_input(
                super::super::SearchInputKind::Query,
                String::new(),
                window,
                cx,
            )
            .into_any_element();
        let style = element
            .downcast_mut::<Stateful<Div>>()
            .expect("输入框根元素")
            .style();
        assert_eq!(
            style.mouse_cursor,
            Some(gpui::CursorStyle::IBeam),
            "输入框悬停应为文字光标"
        );
    });
}

#[gpui::test]
async fn workspace_replace_all_keeps_disk_files_unchanged_until_explicit_confirmation(
    cx: &mut TestAppContext,
) {
    let root =
        std::env::temp_dir().join(format!("velora-replace-confirm-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).expect("创建工作区");
    let path = root.join("note.md");
    fs::write(&path, "a1b1").expect("写入夹具");
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "正文".into(), None));
    editor.update(cx, |editor, cx| {
        editor.workspace.root = Some(root.clone());
        editor.workspace.files_on_disk = vec![path.clone()];
        editor.workspace.files_on_disk_root = Some(root.clone());
        editor.workspace.active_tab = WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
        editor.workspace.replace_visible = true;
        editor.workspace.search_query = "1".into();
        editor.workspace.replace_query = "2".into();
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let button = cx
        .debug_bounds("workspace-search-replace-all")
        .expect("全部替换入口");
    cx.simulate_click(button.center(), Modifiers::none());
    assert_eq!(
        fs::read_to_string(&path).expect("读取夹具"),
        "a1b1",
        "确认前不能写磁盘"
    );
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_keystrokes("enter");
    assert_eq!(
        fs::read_to_string(&path).expect("读取夹具"),
        "a1b1",
        "回车默认取消，不能误确认"
    );
    assert!(!editor.read_with(cx, |editor, _| editor.modal_is_open()));
    editor.update(cx, |editor, cx| {
        editor.workspace.replace_query.clear();
        editor.request_replace_all_matches(cx);
    });
    editor.update_in(cx, |editor, window, cx| editor.dismiss_modal(1, window, cx));
    // 确认后闭文件的读改写交给后台任务，跑完再断言磁盘。
    cx.run_until_parked();
    assert_eq!(
        fs::read_to_string(&path).expect("读取夹具"),
        "ab",
        "明确确认后，空替换应删除磁盘文件中的匹配内容"
    );
    fs::remove_dir_all(&root).expect("清理夹具");
}

// 输入框原先只聚焦，没有按照文字布局处理鼠标落点。
#[gpui::test]
async fn sidebar_search_mouse_places_the_caret_and_drags_unicode_text(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "正文".into(), None));
    for (kind, selector) in [
        (
            super::super::SearchInputKind::Query,
            "workspace-search-query",
        ),
        (
            super::super::SearchInputKind::Replace,
            "workspace-search-replace",
        ),
    ] {
        editor.update(cx, |editor, cx| {
            editor.workspace.active_tab = WorkspaceTab::Search;
            editor.workspace.replace_visible = true;
            editor.workspace.search_query = "我的文稿🙂".into();
            editor.workspace.replace_query = "我的文稿🙂".into();
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = cx.debug_bounds(selector).expect("输入框");
        let input = editor.read_with(cx, |editor, _| {
            editor.search_input_state(kind).unwrap().input.clone()
        });
        cx.simulate_click(
            gpui::point(bounds.left() + px(9.0), bounds.center().y),
            Modifiers::none(),
        );
        input.read_with(cx, |input, _| {
            let selected = input.selected_range();
            assert_eq!(selected, 0..0, "点击文字左侧应将光标移到开头");
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let middle = input.read_with(cx, |input, _| {
            input
                .range_to_bounds(&("我的".len().."我的".len()))
                .expect("中文字间的插入位置")
                .center()
        });
        cx.simulate_click(middle, Modifiers::none());
        input.read_with(cx, |input, _| {
            let selected = input.selected_range();
            assert_eq!(
                selected,
                ("我的".len().."我的".len()),
                "点击文字中间应按实际字形定位"
            );
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let start = input.read_with(cx, |input, _| {
            input.range_to_bounds(&(0..0)).expect("首字符位置").center()
        });
        cx.simulate_mouse_down(start, gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(
            gpui::point(bounds.right() + px(5.0), bounds.center().y),
            gpui::MouseButton::Left,
            Modifiers::none(),
        );
        cx.simulate_mouse_up(
            gpui::point(bounds.right() + px(5.0), bounds.center().y),
            gpui::MouseButton::Left,
            Modifiers::none(),
        );
        input.read_with(cx, |input, _| {
            let selected = input.selected_range();
            assert_eq!(
                selected,
                (0.."我的文稿🙂".len()),
                "拖出输入框也应选中到文本末尾"
            );
        });
        cx.simulate_input("新");
        editor.read_with(cx, |editor, _| {
            let value = match kind {
                super::super::SearchInputKind::Query => &editor.workspace.search_query,
                super::super::SearchInputKind::Replace => &editor.workspace.replace_query,
            };
            assert_eq!(value, "新", "输入应覆盖鼠标选中的文字");
        });
    }
}

#[test]
fn sidebar_replace_icons_are_embedded_in_the_application() {
    use gpui::AssetSource;
    for path in [
        "icon/workspace/replace.svg",
        "icon/workspace/replace-all.svg",
    ] {
        let asset = crate::VeloraAssets.load(path).expect("加载资源");
        assert!(asset.is_some(), "替换图标必须注册到应用资源表：{path}");
        assert!(!asset.expect("已注册资源").is_empty());
    }
}

// 单条替换在工作区范围被禁用，文档范围还要求先手动跳到命中。
#[gpui::test]
async fn sidebar_replace_current_works_without_first_selecting_a_document_match(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, "我的文稿 我的文稿".into(), None));
    editor.update(cx, |editor, cx| {
        editor.workspace.active_tab = WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Document;
        editor.workspace.replace_visible = true;
        editor.workspace.search_query = "我的文稿".into();
        editor.workspace.replace_query = "新文稿".into();
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let button = cx
        .debug_bounds("workspace-search-replace-current")
        .expect("单条替换");
    cx.simulate_click(button.center(), Modifiers::none());
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.buffer.text()),
        "新文稿 我的文稿",
        "点击替换应直接替换首条命中"
    );
}

#[gpui::test]
async fn sidebar_replace_current_is_hidden_in_all_files_scope(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, "我的文稿".into(), None));
    editor.update(cx, |editor, cx| {
        editor.workspace.active_tab = WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
        editor.workspace.replace_visible = true;
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.debug_bounds("workspace-search-replace-current")
            .is_none(),
        "所有文件范围不应出现无法使用的单条替换图标"
    );
    assert!(
        cx.debug_bounds("workspace-search-replace-all").is_some(),
        "所有文件范围保留全部替换"
    );
    editor.update(cx, |editor, cx| {
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Document;
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.debug_bounds("workspace-search-replace-current")
            .is_some(),
        "切回当前文档再显示单条替换"
    );
}

// 结果列表只展示每行首条且封顶 200 条，确认弹窗必须统计实际替换总数。
#[gpui::test]
async fn sidebar_replace_confirmation_is_concise_and_counts_all_occurrences(
    cx: &mut TestAppContext,
) {
    let root = std::env::temp_dir().join(format!("velora-replace-count-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).expect("创建工作区");
    let path = root.join("note.md");
    fs::write(
        &path,
        "我的文稿 我的文稿
我的文稿",
    )
    .expect("写入夹具");
    cx.update(|cx| {
        crate::i18n::I18nManager::init_with_language_id(cx, "zh-CN");
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, "我的文稿 ".repeat(250), None));
    editor.update(cx, |editor, cx| {
        editor.workspace.active_tab = WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Document;
        editor.workspace.search_query = "我的文稿".into();
        editor.workspace.replace_query = "新文稿".into();
        editor.request_replace_all_matches(cx);
        let spec = editor.modal_spec().expect("确认弹窗");
        assert_eq!(
            spec.detail.as_ref().map(|detail| detail.as_ref()),
            Some(
                "「我的文稿」 → 「新文稿」
共 250 处"
            )
        );
        assert_eq!(
            spec.buttons
                .iter()
                .map(|label| label.as_ref())
                .collect::<Vec<_>>(),
            vec!["取消", "确认"]
        );
        editor.workspace.root = Some(root.clone());
        editor.workspace.files_on_disk = vec![path.clone()];
        editor.workspace.files_on_disk_root = Some(root.clone());
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
        editor.workspace.replace_query.clear();
        editor.request_replace_all_matches(cx);
        let spec = editor.modal_spec().expect("工作区确认弹窗");
        assert_eq!(
            spec.detail.as_ref().map(|detail| detail.as_ref()),
            Some(
                "「我的文稿」 → 「」
共 3 处"
            ),
            "一行多次命中也必须全部计数"
        );
    });
    fs::remove_dir_all(root).expect("清理夹具");
}

// 搜索重调度原先无条件清空活动命中，默认首条和手动选择都会丢失。
#[gpui::test]
async fn sidebar_document_match_focus_defaults_to_first_and_survives_replace_input_clicks(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, "one one one".into(), None));
    editor.update(cx, |editor, cx| {
        editor.workspace.active_tab = WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Document;
        editor.workspace.replace_visible = true;
        editor.workspace.search_query = "one".into();
        editor.schedule_workspace_search(cx);
        cx.notify();
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        editor.read_with(cx, |editor, _| editor
            .workspace
            .document_active_range
            .clone()),
        Some(0..3),
        "第一处匹配默认就是活动命中"
    );
    let second = cx
        .debug_bounds("workspace-search-hit-1")
        .expect("第二处匹配");
    cx.simulate_click(second.center(), Modifiers::none());
    editor.update(cx, |editor, cx| editor.schedule_workspace_search(cx));
    assert_eq!(
        editor.read_with(cx, |editor, _| editor
            .workspace
            .document_active_range
            .clone()),
        Some(4..7),
        "相同查询刷新不能清掉手动选择"
    );
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let replacement = cx
        .debug_bounds("workspace-search-replace")
        .expect("替换输入框");
    cx.simulate_click(replacement.center(), Modifiers::none());
    cx.simulate_input("X");
    assert_eq!(
        editor.read_with(cx, |editor, _| editor
            .workspace
            .document_active_range
            .clone()),
        Some(4..7),
        "填写替换内容不能丢失活动命中"
    );
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let button = cx
        .debug_bounds("workspace-search-replace-current")
        .expect("单条替换");
    cx.simulate_click(button.center(), Modifiers::none());
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.buffer.text()),
        "one X one",
        "必须替换手动选中的第二处"
    );
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        editor.read_with(cx, |editor, _| editor
            .workspace
            .document_active_range
            .clone()),
        Some(6..9),
        "替换后下一处保持活动高亮"
    );
}

#[gpui::test]
async fn sidebar_search_keeps_query_replacement_and_match_when_switching_tabs(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, "我的文稿 我的文稿".into(), None));
    editor.update(cx, |editor, cx| {
        editor.workspace.active_tab = WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Document;
        editor.workspace.search_query = "我的文稿".into();
        editor.workspace.replace_query = "新文稿".into();
        editor.workspace.replace_visible = true;
        editor.document_matches(cx);
        editor.workspace.document_active_range = Some(13..25);
        editor.set_workspace_tab(WorkspaceTab::Files, cx);
        assert_eq!(
            editor.workspace.search_query, "我的文稿",
            "切到文件树不能清空搜索内容"
        );
        editor.set_workspace_tab(WorkspaceTab::Search, cx);
        assert_eq!(editor.workspace.search_query, "我的文稿");
        assert_eq!(editor.workspace.replace_query, "新文稿");
        assert!(editor.workspace.replace_visible);
        assert_eq!(
            editor.workspace.document_active_range,
            Some(13..25),
            "返回搜索应保留活动匹配"
        );
    });
}

#[gpui::test]
async fn clicking_a_bold_search_match_keeps_highlight_through_initial_refresh(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let markdown = "- 提交、推送、打标签、发版都**先拿到明确授权**再做；推送标签是不可逆的公开动作。\n\n第二处明确授权。";
    let expected = markdown.find("明确").expect("首条匹配");
    let expected = expected..expected + "明确".len();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, markdown.into(), None));
    editor.update(cx, |editor, cx| {
        editor.workspace.active_tab = WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Document;
        editor.workspace.search_query = "明确".into();
        editor.schedule_workspace_search(cx);
        cx.notify();
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    editor.update(cx, |editor, cx| editor.schedule_workspace_search(cx));
    let first = cx
        .debug_bounds("workspace-search-hit-0")
        .expect("第一条匹配");
    cx.simulate_click(first.center(), Modifiers::none());
    for _ in 0..3 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(150));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        editor.read_with(cx, |editor, cx| {
            assert_eq!(
                editor.workspace.document_active_range.as_ref(),
                Some(&expected),
                "搜索刷新不能清掉刚点击的粗体匹配"
            );
            assert!(
                editor.document.visible_blocks().iter().any(|entry| entry
                    .entity
                    .read(cx)
                    .search_active_range
                    .is_some()),
                "正文必须持续显示活动高亮"
            );
        });
        assert!(cx.debug_bounds("editor-selection-toolbar").is_none());
    }
}

#[gpui::test]
async fn clicking_replace_input_cancels_an_older_pending_search_focus(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "alpha".into(), None));
    editor.update(cx, |editor, cx| {
        editor.workspace.active_tab = WorkspaceTab::Search;
        editor.workspace.search_query = "alpha".into();
        editor.workspace.replace_visible = true;
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let input = cx.debug_bounds("workspace-search-replace").expect("替换框");
    editor.update(cx, |editor, _| {
        editor.pending_focus = editor.document.first_root().map(|block| block.entity_id());
        editor.workspace.search_focus_pending = true;
        editor.workspace.search_select_all_pending = true;
    });
    cx.simulate_click(input.center(), Modifiers::none());
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_input("新");
    editor.read_with(cx, |editor, _| {
        assert!(
            !editor.workspace.search_select_all_pending,
            "点击替换框也应取消排队的查询全选"
        );
        assert_eq!(
            editor.workspace.replace_query, "新",
            "较早的搜索跳转不能抢走用户刚点击的输入框焦点"
        );
        assert_eq!(
            editor.workspace.search_query, "alpha",
            "输入替换内容不能误改搜索词"
        );
        assert_eq!(editor.buffer.text(), "alpha", "输入替换内容不能误改正文");
    });
}

#[gpui::test]
fn search_options_and_replace_actions_use_keyboard_accessible_controls(cx: &mut TestAppContext) {
    use gpui::AppContext as _;
    use gpui_kit::test::TestWindowExt as _;
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let handle = cx.update(|cx| {
        crate::ui::open_window(gpui::WindowOptions::default(), cx, |_, cx| {
            cx.new(|cx| Editor::from_markdown(cx, "a1b1".into(), None))
        })
        .unwrap()
    });
    handle
        .update(cx, |editor, window, cx| {
            window.activate_window();
            editor.workspace.is_open = true;
            editor.set_workspace_tab(WorkspaceTab::Search, cx);
            editor.workspace.replace_visible = true;
            editor.workspace.search_focus_pending = true;
            editor.workspace.search_query = "1".into();
            editor.workspace.replace_query = "X".into();
            editor.schedule_workspace_search(cx);
        })
        .unwrap();
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.executor().advance_clock(Duration::from_millis(400));
    for _ in 0..3 {
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
    }
    visual.update(|window, cx| {
        window.render_frame(cx);
        for id in [
            "workspace-search-toggle-replace",
            "workspace-search-case",
            "workspace-search-word",
            "workspace-search-regex",
            "workspace-search-fuzzy",
            "workspace-scope-document",
            "workspace-scope-workspace",
            "workspace-search-replace-current",
            "workspace-search-replace-all",
        ] {
            assert_eq!(
                window.try_find(id).and_then(|button| button.role()),
                Some(gpui::Role::Button),
                "{id} 应提供标准按钮语义"
            );
        }
        for _ in 0..24 {
            window.press("tab", cx);
            window.render_frame(cx);
            if window.find("workspace-search-case").focused() == Some(true) {
                break;
            }
        }
        assert_eq!(
            window.find("workspace-search-case").focused(),
            Some(true),
            "搜索选项应可通过 Tab 到达"
        );
        window.press("space", cx);
    });
    visual.run_until_parked();
    handle
        .read_with(&visual, |editor, _| {
            assert!(editor.workspace.search_match_case, "空格切换大小写匹配");
            assert_eq!(editor.buffer.text(), "a1b1", "更改匹配选项不修改正文");
        })
        .unwrap();
    visual.update(|window, cx| {
        window.render_frame(cx);
        window.click("workspace-search-replace-current", cx);
    });
    visual.run_until_parked();
    handle
        .read_with(&visual, |editor, _| {
            assert_eq!(editor.buffer.text(), "aXb1")
        })
        .unwrap();
}

#[gpui::test]
fn search_control_icons_are_embedded_and_paint_pixels(cx: &mut TestAppContext) {
    use gpui::AssetSource as _;
    for path in [
        "icons/case-sensitive.svg",
        "icons/whole-word.svg",
        "icons/regex.svg",
        "icons/replace.svg",
        "icons/replace-all.svg",
    ] {
        let asset = crate::VeloraAssets.load(path);
        assert!(
            asset.as_ref().is_ok_and(|bytes| bytes.is_some()),
            "搜索控件图标必须随产品嵌入：{path}"
        );
        let image =
            gpui::Image::from_bytes(gpui::ImageFormat::Svg, asset.unwrap().unwrap().into_owned());
        let pixels = cx
            .update(|cx| image.to_image_data(cx.svg_renderer()))
            .unwrap();
        assert!(
            pixels
                .as_bytes(0)
                .unwrap()
                .chunks_exact(4)
                .any(|pixel| pixel[3] > 0),
            "搜索控件图标必须实际绘制像素：{path}"
        );
    }
}

#[gpui::test]
fn invalid_search_pattern_does_not_present_a_no_matches_result(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, visual) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, "正文".into(), None));
    editor.update(visual, |editor, cx| {
        editor.workspace.is_open = true;
        editor.set_workspace_tab(WorkspaceTab::Search, cx);
        editor.workspace.search_use_regex = true;
        editor.workspace.search_query = "[".into();
        editor.schedule_workspace_search(cx);
    });
    for _ in 0..3 {
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
    }
    visual.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("workspace-search-pattern-error").role(),
            Some(gpui::Role::Alert)
        );
        assert!(
            window.try_find("workspace-search-empty").is_none(),
            "表达式未能执行时不应展示没有匹配的搜索结果"
        );
    });
}

#[gpui::test]
fn native_search_inputs_support_undo_and_commit_ime_before_searching(cx: &mut TestAppContext) {
    use gpui::{AppContext as _, Focusable as _};
    use gpui_kit::{component::WindowExt as _, test::TestWindowExt as _};
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let handle = cx.update(|cx| {
        crate::ui::open_window(Default::default(), cx, |_, cx| {
            cx.new(|cx| Editor::from_markdown(cx, "alpha alpha".into(), None))
        })
        .unwrap()
    });
    handle
        .update(cx, |editor, window, cx| {
            window.activate_window();
            editor.open_document_find(cx);
            editor.workspace.replace_visible = true;
        })
        .unwrap();
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    for _ in 0..3 {
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
    }
    visual.update(|window, cx| {
        window.render_frame(cx);
        for id in ["workspace-search-query", "workspace-search-replace"] {
            assert_eq!(
                window.try_find(id).and_then(|field| field.role()),
                Some(gpui::Role::TextInput),
                "搜索与替换应使用标准输入控件"
            );
        }
        window.input("alpha", cx);
        window.press("secondary-a", cx);
        window.press("secondary-x", cx);
        window.press("secondary-z", cx);
    });
    visual.run_until_parked();
    handle
        .read_with(&visual, |editor, _| {
            assert_eq!(editor.workspace.search_query, "alpha");
            assert_eq!(editor.buffer.text(), "alpha alpha", "输入撤销不能修改正文");
        })
        .unwrap();
    visual.update(|window, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("beta\nbeta".into()));
        window.press("secondary-v", cx);
    });
    visual.run_until_parked();
    assert_eq!(
        handle
            .read_with(&visual, |editor, _| editor.workspace.search_query.clone())
            .unwrap(),
        "beta beta"
    );
    visual.update(|window, cx| window.press("secondary-z", cx));
    visual.run_until_parked();
    assert_eq!(
        handle
            .read_with(&visual, |editor, _| editor.workspace.search_query.clone())
            .unwrap(),
        "alpha",
        "粘贴应作为独立的一步撤销"
    );
    let input = visual
        .update(|window, cx| {
            window
                .focused_input(cx)
                .and_then(|state| state.as_input().cloned())
        })
        .expect("当前原生搜索输入");
    let document_selection = handle
        .read_with(&visual, |editor, cx| {
            editor.capture_source_selection_snapshot(cx).range
        })
        .unwrap();
    let generation = handle
        .read_with(&visual, |editor, _| editor.workspace.search_generation)
        .unwrap();
    input.update_in(&mut visual, |input, window, cx| {
        input.select_all(window, cx);
        input.replace_and_mark_text_in_range(None, "ni", Some(2..2), window, cx);
    });
    for _ in 0..2 {
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
    }
    assert_eq!(
        input.read_with(&visual, |input, _| input.value()),
        "ni",
        "重绘不能覆盖组词草稿"
    );
    visual.update(|window, cx| window.press("enter", cx));
    visual.run_until_parked();
    assert_eq!(
        handle
            .read_with(&visual, |editor, _| editor.workspace.search_generation)
            .unwrap(),
        generation,
        "拼字期间不能启动查询或把 Enter 当成跳转"
    );
    assert_eq!(
        handle
            .read_with(&visual, |editor, cx| editor
                .capture_source_selection_snapshot(cx)
                .range)
            .unwrap(),
        document_selection,
        "组词确认键不能跳转正文选区"
    );
    input.update_in(&mut visual, |input, window, cx| {
        input.replace_text_in_range(None, "你", window, cx)
    });
    visual.run_until_parked();
    handle
        .read_with(&visual, |editor, _| {
            assert_eq!(editor.workspace.search_query, "你");
            assert_eq!(
                editor.workspace.search_generation,
                generation + 1,
                "确认候选词后只启动一次搜索"
            );
            assert_eq!(editor.buffer.text(), "alpha alpha");
        })
        .unwrap();
    visual.update(|window, cx| {
        window.render_frame(cx);
        window.click("workspace-search-replace", cx);
        window.input("replacement", cx);
        window.press("secondary-z", cx);
    });
    visual.run_until_parked();
    handle
        .read_with(&visual, |editor, _| {
            assert!(
                editor.workspace.replace_query.is_empty(),
                "替换框保留独立撤销栈"
            );
            assert_eq!(
                editor.workspace.search_query, "你",
                "替换框撤销不能改动查询词"
            );
            assert_eq!(editor.buffer.text(), "alpha alpha");
        })
        .unwrap();
    visual.update(|window, cx| window.press("escape", cx));
    visual.run_until_parked();
    visual.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            input.read(cx).focus_handle(cx).is_focused(window),
            "关闭替换框后焦点回到查询框"
        );
    });
}

#[gpui::test]
fn native_search_results_keep_keyboard_navigation_in_the_list(cx: &mut TestAppContext) {
    use gpui::AppContext as _;
    use gpui_kit::test::TestWindowExt as _;
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let source = (0..200)
        .map(|index| format!("needle {index}\n\n"))
        .collect::<String>();
    let last = source.rfind("needle").unwrap();
    let handle = cx.update(|cx| {
        crate::ui::open_window(Default::default(), cx, |_, cx| {
            cx.new(|cx| Editor::from_markdown(cx, source.clone(), None))
        })
        .unwrap()
    });
    handle
        .update(cx, |editor, window, cx| {
            window.activate_window();
            editor.workspace.search_query = "needle".into();
            editor.open_document_find(cx);
        })
        .unwrap();
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    visual.executor().advance_clock(Duration::from_millis(400));
    for _ in 0..4 {
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
    }
    visual.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window
                .try_find("workspace-search-viewport")
                .and_then(|item| item.role()),
            Some(gpui::Role::Group),
            "搜索结果应由标准虚拟列表承接滚动"
        );
        let scope = window.find("workspace-panel-scroll").path().to_vec();
        let rows = gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .filter(|row| {
                row.path().starts_with(&scope) && row.role() == Some(gpui::Role::ListItem)
            })
            .collect::<Vec<_>>();
        assert!(
            !rows.is_empty() && rows.len() < 200,
            "应只创建视口内的标准结果行"
        );
        assert!(
            rows.iter()
                .all(|row| row.label().is_some_and(|label| label.contains("needle")))
        );
        for _ in 0..24 {
            window.press("tab", cx);
            window.render_frame(cx);
            if window.find("workspace-panel-scroll").focused() == Some(true) {
                break;
            }
        }
        assert_eq!(
            window.find("workspace-panel-scroll").focused(),
            Some(true),
            "结果列表应可从输入区用 Tab 到达"
        );
        window.press("end", cx);
    });
    for _ in 0..3 {
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
    }
    handle
        .read_with(&visual, |editor, cx| {
            assert_eq!(editor.workspace.search_active_index, Some(199));
            assert!(editor.panel_first_row_rendered.get() > 0);
            assert_eq!(
                editor.capture_source_selection_snapshot(cx).range,
                0..0,
                "浏览结果不能提前移动正文选区"
            );
        })
        .unwrap();
    let viewport = handle
        .read_with(&visual, |editor, _| {
            editor.workspace.tree_scroll_handle.bounds()
        })
        .unwrap();
    let row = visual
        .debug_bounds("workspace-search-hit-199")
        .expect("末尾命中已入视");
    assert!(viewport.contains(&row.center()));
    visual.update(|window, cx| window.press("enter", cx));
    for _ in 0..3 {
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
    }
    handle
        .update(&mut visual, |editor, window, cx| {
            assert_eq!(
                editor.capture_source_selection_snapshot(cx).range,
                last..last + "needle".len()
            );
            assert!(
                editor
                    .workspace
                    .search_focus
                    .as_ref()
                    .unwrap()
                    .is_focused(window)
            );
            assert_eq!(editor.buffer.text(), source);
        })
        .unwrap();
    visual.update(|window, cx| {
        window.press("secondary-a", cx);
        window.press("backspace", cx);
    });
    for _ in 0..3 {
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
    }
    handle
        .read_with(&visual, |editor, _| {
            assert!(editor.workspace.search_results.is_empty());
            assert_eq!(
                editor.workspace.tree_scroll_handle.offset().y,
                px(0.0),
                "清空结果时应由滚动视口归零"
            );
            assert_eq!(
                editor.panel_rows_rendered.get(),
                0,
                "空结果不能沿用上一帧的条目计数"
            );
        })
        .unwrap();
    visual.update(|window, cx| window.input("needle", cx));
    visual.run_until_parked();
    visual.executor().advance_clock(Duration::from_millis(400));
    for _ in 0..3 {
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
    }
    let first = visual
        .debug_bounds("workspace-search-hit-0")
        .expect("重新查询的首个命中应可见");
    let viewport = handle
        .read_with(&visual, |editor, _| {
            editor.workspace.tree_scroll_handle.bounds()
        })
        .unwrap();
    assert!(viewport.contains(&first.center()));
}

#[gpui::test]
fn native_search_results_do_not_retarget_clicks_after_results_reorder(cx: &mut TestAppContext) {
    let root =
        std::env::temp_dir().join(format!("velora-search-identity-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("a.md"), "A needle\n").unwrap();
    fs::write(root.join("b.md"), "B needle\n").unwrap();
    let root = crate::file_url::strip_verbatim_prefix(&root.canonicalize().unwrap());
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, visual) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, "初始正文".into(), None));
    editor.update(visual, |editor, cx| {
        editor.set_workspace_root(root.clone(), cx)
    });
    visual.run_until_parked();
    editor.update(visual, |editor, cx| {
        editor.workspace.is_open = true;
        editor.workspace.active_tab = WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
        editor.workspace.search_query = "needle".into();
        editor.workspace.search_results = ["a.md", "b.md"]
            .into_iter()
            .map(|name| super::super::WorkspaceSearchHit {
                path: root.join(name),
                label: name.into(),
                line: Some(1),
                match_range: Some(2..8),
                source_range: None,
                match_ordinal: Some(0),
                preview: format!("{name} needle"),
            })
            .collect();
        cx.notify();
    });
    for _ in 0..3 {
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
    }
    let row = visual
        .debug_bounds("workspace-search-hit-0")
        .expect("显示中的 A 命中");
    // 模拟异步结果已到达，而下一帧尚未呈现。
    editor.update(visual, |editor, _| {
        editor.workspace.search_results.swap(0, 1)
    });
    visual.simulate_click(row.center(), Modifiers::none());
    visual.run_until_parked();
    editor.read_with(visual, |editor, _| {
        assert_ne!(
            editor.file_path,
            Some(root.join("b.md")),
            "点击 A 不能因为数组位置改变而打开 B"
        )
    });
    // 原生控件可取消跨帧点击；更新后的 A 仍应能正常打开。
    for _ in 0..3 {
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
    }
    let index = editor
        .read_with(visual, |editor, _| {
            editor
                .workspace
                .search_results
                .iter()
                .position(|hit| hit.path == root.join("a.md"))
        })
        .unwrap();
    let selector = format!("workspace-search-hit-{index}");
    let row = visual
        .debug_bounds(Box::leak(selector.into_boxed_str()))
        .expect("更新后的 A 命中");
    visual.simulate_click(row.center(), Modifiers::none());
    visual.run_until_parked();
    editor.read_with(visual, |editor, _| {
        assert_eq!(editor.file_path, Some(root.join("a.md")))
    });
    cx.on_quit(move || fs::remove_dir_all(root).unwrap());
}

#[gpui::test]
fn native_search_results_preserve_selected_hit_when_updates_reorder(cx: &mut TestAppContext) {
    use gpui::AppContext as _;
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let editor =
        cx.update(|cx| cx.new(|cx| Editor::from_markdown(cx, "needle needle".into(), None)));
    editor.update(cx, |editor, cx| {
        let hits = ["a.md", "b.md"]
            .into_iter()
            .map(|name| super::super::WorkspaceSearchHit {
                path: PathBuf::from(name),
                label: name.into(),
                line: Some(1),
                match_range: Some(0..6),
                source_range: None,
                match_ordinal: Some(0),
                preview: "needle".into(),
            })
            .collect::<Vec<_>>();
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
        editor.workspace.search_results = hits.clone();
        editor.workspace.search_active_index = Some(0);
        editor.workspace.search_pending = true;
        editor.complete_workspace_search(hits.into_iter().rev().collect(), cx);
        assert_eq!(
            editor.workspace.search_active_index,
            Some(1),
            "结果更新应保留 A 的选择，而不是选中旧位置的 B"
        );
        assert!(!editor.workspace.search_pending);
        let hits = (0..2)
            .map(|index| super::super::WorkspaceSearchHit {
                path: PathBuf::from("note.md"),
                label: "note.md".into(),
                line: Some(1),
                match_range: Some(index * 7..index * 7 + 6),
                source_range: Some(index * 7..index * 7 + 6),
                match_ordinal: None,
                preview: "needle needle".into(),
            })
            .collect::<Vec<_>>();
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Document;
        editor.workspace.search_results = hits.clone();
        editor.workspace.document_active_range = Some(0..6);
        editor.workspace.search_active_index = Some(1);
        editor.complete_workspace_search(hits, cx);
        assert_eq!(
            editor.workspace.search_active_index,
            Some(1),
            "普通刷新应保留正在浏览的文档命中"
        );
        assert_eq!(
            editor.workspace.document_active_range,
            Some(0..6),
            "浏览选择仍与已跳转位置独立"
        );
    });
}

#[gpui::test]
fn native_search_results_return_filename_activation_to_the_query(cx: &mut TestAppContext) {
    use gpui::AppContext as _;
    use gpui_kit::test::TestWindowExt as _;
    let root = std::env::temp_dir().join(format!(
        "velora-search-filename-focus-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("a.md"), "目标正文\n").unwrap();
    let root = crate::file_url::strip_verbatim_prefix(&root.canonicalize().unwrap());
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let handle = cx.update(|cx| {
        crate::ui::open_window(Default::default(), cx, |_, cx| {
            cx.new(|cx| Editor::from_markdown(cx, "初始正文".into(), None))
        })
        .unwrap()
    });
    handle
        .update(cx, |editor, _, cx| {
            editor.set_workspace_root(root.clone(), cx)
        })
        .unwrap();
    cx.run_until_parked();
    handle
        .update(cx, |editor, _, cx| {
            editor.workspace.is_open = true;
            editor.workspace.active_tab = WorkspaceTab::Search;
            editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
            editor.workspace.search_query = "a.md".into();
            editor.workspace.search_focus_pending = true;
            editor.workspace.search_results = vec![super::super::WorkspaceSearchHit {
                path: root.join("a.md"),
                label: "a.md".into(),
                line: None,
                match_range: None,
                source_range: None,
                match_ordinal: None,
                preview: String::new(),
            }];
            cx.notify();
        })
        .unwrap();
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    for _ in 0..3 {
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
    }
    handle
        .update(&mut visual, |editor, window, cx| {
            editor.focus_workspace_tree(window, cx)
        })
        .unwrap();
    visual.update(|window, cx| window.press("enter", cx));
    for _ in 0..3 {
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
    }
    handle
        .update(&mut visual, |editor, window, _| {
            assert_eq!(editor.file_path, Some(root.join("a.md")));
            assert!(
                editor
                    .workspace
                    .search_focus
                    .as_ref()
                    .unwrap()
                    .is_focused(window),
                "打开仅文件名命中后也应返回查询框"
            );
        })
        .unwrap();
    visual.update(|window, cx| window.input("z", cx));
    visual.run_until_parked();
    handle
        .read_with(&visual, |editor, _| {
            assert_eq!(editor.workspace.search_query, "za.md");
            assert_eq!(
                editor.buffer.text(),
                "目标正文\n",
                "继续查询不能误编辑刚打开的文档"
            );
        })
        .unwrap();
    cx.on_quit(move || fs::remove_dir_all(root).unwrap());
}

#[test]
fn workspace_replace_and_count_use_the_same_cross_line_engine_as_the_results_list() {
    // 结果列表走 find_all（multi_line 整文匹配），替换/确认框计数曾走逐行
    // find_in_line：跨行正则列表有命中、计数为 0、替换空手；同一查询三处
    // 必须同一集合。
    let matcher = SearchMatcher::new(
        "a\nb",
        SearchOptions {
            use_regex: true,
            ..Default::default()
        },
    );
    let source = "x a\nb y\n";
    assert_eq!(count_matches_in_source(source, &matcher), 1);
    assert_eq!(replace_in_source(source, &matcher, "Z"), "x Z y\n");
    // 字面量与非跨行正则的既有行为不变。
    let literal = SearchMatcher::new("a", SearchOptions::default());
    assert_eq!(count_matches_in_source("a\na\n", &literal), 2);
    assert_eq!(replace_in_source("a\na\n", &literal, "b"), "b\nb\n");
}

/// 文档范围的「N 个结果」读整张命中表，不读被截断到 200 条的侧栏投影：
/// 否则列表数字与 F3/Enter 还能继续跳到的命中数互相矛盾。
#[gpui::test]
async fn document_scope_result_count_reads_the_full_hit_table(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let markdown = "needle\n\n".repeat(500);
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, markdown, None)
    });
    editor.update(cx, |editor, cx| {
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Document;
        editor.workspace.search_query = "needle".into();
        let hits = editor.document_matches(cx).expect("命中表");
        assert!(hits.len() >= 400, "夹具应有大量命中，实际 {}", hits.len());
        let label = editor.buffer.text();
        let projected = editor.project_document_hits(
            &hits,
            &label,
            std::path::Path::new("current.md"),
            "current.md",
            200,
        );
        assert_eq!(projected.len(), 200, "侧栏投影保留 200 条上限");
        editor.workspace.search_results = projected;
        assert_eq!(
            editor.search_result_count(super::super::WorkspaceSearchScope::Document),
            hits.len(),
            "计数读成了投影后的列表长度"
        );
    });
}

/// 文档范围的结果列表按 ↑/↓ 后，Enter 必须跳到列表里高亮的那一处：
/// 列表导航与查询框导航共用同一份「当前命中」。
#[gpui::test]
async fn document_list_navigation_moves_the_active_hit(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let markdown = "needle one\n\nneedle two\n\nneedle three\n".repeat(1);
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, markdown, None)
    });
    editor.update(cx, |editor, cx| {
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Document;
        editor.workspace.search_query = "needle".into();
        let hits = editor.document_matches(cx).expect("命中表");
        assert!(hits.len() >= 3, "夹具应有至少三处命中");
        let text = editor.buffer.text();
        let projected = editor.project_document_hits(
            &hits,
            &text,
            std::path::Path::new("current.md"),
            "current.md",
            200,
        );
        editor.workspace.search_results = projected;

        // 先跳到第 2 处。
        editor.find_next_document_match(false, cx);
        editor.find_next_document_match(false, cx);
        assert_eq!(editor.workspace.document_active_index, Some(1));

        // 列表里按 ↑ 回到第一行，再按 Enter：应跳到第一处，
        // 而不是从旧命中继续前进到第三处。
        editor.navigate_workspace_search_results("up", cx);
        editor.find_next_document_match(false, cx);
        assert_eq!(
            editor.workspace.document_active_range,
            Some(hits[0].range.clone()),
            "Enter 跳的是旧命中的下一个，而不是列表高亮那一行"
        );
        assert_eq!(editor.workspace.document_active_index, Some(0));
    });
}

/// 全部替换的确认计数复用搜索缓存：刚搜过的文件不再整篇重新读盘解码一遍。
#[gpui::test]
async fn workspace_replace_counting_reuses_the_search_content_cache(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!(
        "velora-replace-cache-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).expect("创建工作区");
    let first = root.join("first.md");
    let second = root.join("second.md");
    fs::write(&first, "a1b").expect("写入夹具");
    fs::write(&second, "c1d").expect("写入夹具");
    cx.update(|cx| {
        crate::i18n::I18nManager::init_with_language_id(cx, "zh-CN");
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "正文".into(), None));
    assert!(super::super::cached_file_source(&first).is_some());
    assert!(super::super::cached_file_source(&second).is_some());
    crate::editor::encoding::DOCUMENT_READS.with(|reads| reads.set(0));
    editor.update(cx, |editor, cx| {
        editor.workspace.root = Some(root.clone());
        editor.workspace.files_on_disk = vec![first.clone(), second.clone()];
        editor.workspace.files_on_disk_root = Some(root.clone());
        editor.workspace.active_tab = WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
        editor.workspace.search_query = "1".into();
        editor.workspace.replace_query = "2".into();
        editor.request_replace_all_matches(cx);
        let spec = editor.modal_spec().expect("确认弹窗");
        assert_eq!(
            spec.detail.as_ref().map(|detail| detail.as_ref()),
            Some("「1」 → 「2」\n共 2 处"),
        );
    });
    let reads = crate::editor::encoding::DOCUMENT_READS.with(|reads| reads.get());
    assert_eq!(reads, 0, "计数阶段又整篇读盘了 {reads} 次，没有复用搜索缓存");
    fs::remove_dir_all(root).expect("清理夹具");
}

/// 全部替换确认后，磁盘上未被打开的文件应在后台写：UI 线程返回时文件还没动，
/// 后台跑完后才落盘。确认弹窗回调里同步读改写整库会让大 vault 冻结数秒。
#[gpui::test]
async fn workspace_replace_defers_closed_file_writes_to_the_background(
    cx: &mut TestAppContext,
) {
    let root = std::env::temp_dir().join(format!(
        "velora-replace-background-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&root).expect("创建工作区");
    let first = root.join("first.md");
    let second = root.join("second.md");
    fs::write(&first, "a1b").expect("写入夹具");
    fs::write(&second, "c1d").expect("写入夹具");
    cx.update(|cx| {
        crate::i18n::I18nManager::init_with_language_id(cx, "zh-CN");
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "正文".into(), None));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.workspace.root = Some(root.clone());
            editor.workspace.files_on_disk = vec![first.clone(), second.clone()];
            editor.workspace.files_on_disk_root = Some(root.clone());
            editor.workspace.active_tab = WorkspaceTab::Search;
            editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
            editor.workspace.search_query = "1".into();
            editor.workspace.replace_query = "2".into();
            let _ = editor.replace_all_workspace_matches(window, cx);
        });
    });
    assert_eq!(
        fs::read_to_string(&first).expect("读取夹具"),
        "a1b",
        "确认后的同步返回点还不该写盘：读改写要交给后台"
    );
    assert_eq!(fs::read_to_string(&second).expect("读取夹具"), "c1d");
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&first).expect("读取夹具"), "a2b");
    assert_eq!(fs::read_to_string(&second).expect("读取夹具"), "c2d");
    fs::remove_dir_all(root).expect("清理夹具");
}

#[gpui::test]
fn workspace_replace_keeps_spaces_in_results_confirmation_and_disk_writes(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init_with_language_id(cx, "zh-CN");
        crate::theme::ThemeManager::init(cx);
        crate::components::init(cx);
    });
    let root = super::tabs_sessions::review_workspace_fixture(cx, "replace-spaces");
    let root = crate::file_url::canonical_path(&root);
    let _config = crate::config::override_test_config_root(root.join("config"));
    let opened = root.join("已打开.md");
    let closed = root.join("未打开.md");
    let unrelated = root.join("无关.md");
    fs::write(&opened, "a bug here | bugs").unwrap();
    fs::write(&closed, "debugger | a bug here").unwrap();
    fs::write(&unrelated, "debugger | bugs").unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update_in(cx, |editor, window, cx| {
        editor.open_workspace_file(opened.clone(), window, cx);
        editor.new_workspace_document(window, cx);
        editor.workspace.root = Some(root.clone());
        editor.workspace.files_on_disk_root = Some(root.clone());
        editor.workspace.files_on_disk = vec![opened.clone(), closed.clone(), unrelated.clone()];
        editor.workspace.active_tab = WorkspaceTab::Search;
        editor.workspace.search_scope = super::super::WorkspaceSearchScope::Workspace;
        editor.workspace.search_query = " bug ".into();
        editor.workspace.replace_query = " fixed ".into();
        editor.schedule_workspace_search(cx);
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    let (results, detail) = editor.update_in(cx, |editor, window, cx| {
        let results = editor.workspace.search_results.iter()
            .map(|hit| (hit.path.clone(), hit.match_range.clone()))
            .collect::<Vec<_>>();
        editor.request_replace_all_matches(cx);
        let detail = editor.modal_spec().unwrap().detail.clone().unwrap();
        editor.dismiss_modal(1, window, cx);
        (results, detail)
    });
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&unrelated).unwrap(), "debugger | bugs");
    assert_eq!(fs::read_to_string(&closed).unwrap(), "debugger | a fixed here");
    assert_eq!(fs::read_to_string(&opened).unwrap(), "a fixed here | bugs");
    assert_eq!(detail.as_ref(), "「 bug 」 → 「 fixed 」\n共 2 处");
    assert_eq!(results, vec![(opened, Some(1..6)), (closed, Some(12..17))]);
}

#[gpui::test]
fn unencodable_workspace_replace_keeps_original_files_and_updates_utf8(cx: &mut TestAppContext) {
    super::tabs_sessions::init_review_workspace_app(cx);
    let root = super::tabs_sessions::review_workspace_fixture(cx, "replace-encoding");
    let root = crate::file_url::canonical_path(&root);
    let _config = crate::config::override_test_config_root(root.join("config"));
    let cached = root.join("已打开.md");
    let closed = root.join("未打开.md");
    let utf8 = root.join("utf8.md");
    let original = encoding_rs::GB18030.encode("中文").0;
    fs::write(&cached, &original).unwrap();
    fs::write(&closed, &original).unwrap();
    fs::write(&utf8, "中文").unwrap();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update_in(cx, |editor, window, cx| {
        editor.open_workspace_file(cached.clone(), window, cx);
        editor.new_workspace_document(window, cx);
        editor.workspace.files_on_disk = vec![cached.clone(), closed.clone(), utf8.clone()];
        editor.workspace.search_query = "文".into();
        editor.workspace.replace_query = "\u{e5e5}".into();
        editor.replace_all_workspace_matches(window, cx);
        assert!(editor.modal_spec().and_then(|spec| spec.detail.as_ref())
            .is_some_and(|detail| detail.contains("已打开.md") && detail.contains("GB18030")));
    });
    cx.run_until_parked();
    assert_eq!(fs::read(&cached).unwrap(), original.as_ref());
    assert_eq!(fs::read(&closed).unwrap(), original.as_ref());
    assert_eq!(fs::read_to_string(&utf8).unwrap(), "中\u{e5e5}");
    editor.read_with(cx, |editor, _| {
        assert!(editor.modal_spec().and_then(|spec| spec.detail.as_ref())
            .is_some_and(|detail| detail.contains("已打开.md") && detail.contains("未打开.md") && detail.contains("GB18030")));
    });
}

/// 「全部替换」的确认计数消费 cached_file_source（评审 1b0d669），执行走
/// load_document：两边必须看同一批文件。不可无损写回的文件（坏 UTF-16）
/// 计数与执行都不收——旧实现计数拿到 lossy 文本照常计数，执行却拒绝，
/// 弹窗数字与实际写入分叉。
#[test]
fn unrepresentable_files_are_skipped_by_the_shared_source() {
    let root = std::env::temp_dir().join(format!("velora-lossless-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    let broken = root.join("broken.md");
    // UTF-16 BOM + 孤立代理项：load_document 拒绝（InvalidData）。
    fs::write(&broken, [0xFF, 0xFE, 0x00, 0x00, 0xFF, 0xD8]).unwrap();
    assert!(
        super::super::cached_file_source(&broken).is_none(),
        "不可无损写回的文件不该拿到文本（执行路径必然拒绝它）"
    );
    let good = root.join("good.md");
    fs::write(&good, "中文 GBK 之外的正常内容").unwrap();
    assert!(
        super::super::cached_file_source(&good).is_some(),
        "正常文件（含中文）必须仍可搜索"
    );
    fs::remove_dir_all(root).unwrap();
}
