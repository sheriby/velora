use super::super::{Editor, WorkspaceSearchScope};
use super::tabs_sessions::{init_review_workspace_app, review_workspace_fixture};
use gpui::{TestAppContext, point, px};
use std::{fs, process::Command, time::Instant};

fn rss_kib() -> u64 {
    let output = Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .expect("读取探针进程 RSS");
    assert!(output.status.success());
    std::str::from_utf8(&output.stdout).unwrap().trim().parse().unwrap()
}

#[gpui::test]
#[ignore = "审计墙钟测量，单进程运行"]
async fn audit_workspace_perf_replace_all(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    for rows in [250, 500, 1000] {
        for _ in 0..5 {
            let source = "待处理 velora。\n\n".repeat(rows);
            let expected = "待处理 after_。\n\n".repeat(rows);
            let (editor, view) =
                cx.add_window_view(move |_, cx| Editor::from_markdown(cx, source, None));
            editor.update(view, |editor, cx| {
                editor.open_document_find(cx);
                editor.workspace.search_query = "velora".into();
                editor.workspace.replace_query = "after_".into();
                editor.schedule_workspace_search(cx);
                assert_eq!(editor.search_result_count(WorkspaceSearchScope::Document), rows);
            });
            let started = Instant::now();
            let replaced = editor.update_in(view, |editor, window, cx| {
                editor.replace_all_document_matches(window, cx)
            });
            let update = started.elapsed();
            view.run_until_parked();
            println!("replace\t{rows}\t{}\t{}", update.as_nanos(), started.elapsed().as_nanos());
            assert_eq!(replaced, rows);
            assert_eq!(editor.read_with(view, |editor, _| editor.buffer.text()), expected);
            view.update(|window, _| window.remove_window());
        }
    }
}

#[cfg(target_os = "macos")]
#[gpui::test]
#[ignore = "审计墙钟和 RSS 测量，单进程运行"]
async fn audit_workspace_perf_tabs_and_scroll(cx: &mut TestAppContext) {
    init_review_workspace_app(cx);
    let root = review_workspace_fixture(cx, "audit-workspace-perf");
    let paths: Vec<_> = (0..8).map(|index| root.join(format!("{index}.md"))).collect();
    let unit = format!("# 标题\n\n{}\n\n", "普通正文和 English 文本。".repeat(5));
    let source = unit.repeat(900);
    for path in &paths {
        fs::write(path, &source).unwrap();
    }

    let (editor, view) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    let record = |stage, view: &mut gpui::VisualTestContext| {
        view.run_until_parked();
        let (tabs, bytes) = editor.read_with(view, |editor, _| {
            (editor.workspace.open_documents.len(),
             editor.workspace.open_documents.iter().map(|tab| tab.markdown.len()).sum::<usize>())
        });
        println!("tabs\t{stage}\t{tabs}\t{bytes}\t{}", rss_kib());
        tabs
    };
    assert_eq!(record("start", view), 0);
    for (index, path) in paths.iter().enumerate() {
        let started = Instant::now();
        editor.update_in(view, |editor, window, cx| {
            editor.open_workspace_file(path.clone(), window, cx);
        });
        println!("open\t{}\t{}", index + 1, started.elapsed().as_nanos());
        if [1, 4, 8].contains(&(index + 1)) {
            assert_eq!(record("opened", view), index + 1);
        }
    }

    for turn in 0..16 {
        let path = &paths[turn % paths.len()];
        let started = Instant::now();
        editor.update_in(view, |editor, window, cx| {
            editor.open_workspace_file(path.clone(), window, cx);
        });
        println!("switch\t{turn}\t{}", started.elapsed().as_nanos());
    }

    view.update(|window, cx| window.draw(cx).clear(cx));
    view.run_until_parked();
    for frame in 1..=40 {
        editor.update(view, |editor, _| {
            let maximum = editor.scroll_handle.max_offset().y;
            editor.scroll_handle.set_offset(point(px(0.0), -maximum * (frame as f32 / 40.0)));
        });
        let started = Instant::now();
        view.update(|window, cx| window.draw(cx).clear(cx));
        view.run_until_parked();
        println!("scroll\t{frame}\t{}", started.elapsed().as_nanos());
    }
    for (index, path) in paths.iter().enumerate() {
        editor.update_in(view, |editor, window, cx| {
            editor.close_workspace_document(path, window, cx);
        });
        if [4, 8].contains(&(index + 1)) {
            assert_eq!(record("closed", view), paths.len() - index - 1);
        }
    }
}
