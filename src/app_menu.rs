//! Native application menu, app-level actions, and window close routing.
//! 应用名称与命令路径为 velora，更新检查与偏好设置共用应用菜单。
//!
//! This module owns menu construction and the actions that operate on the
//! active editor window. The Quit action is routed to the current window so the
//! existing unsaved-changes dialog remains authoritative for that window.

pub(super) use std::path::{Path, PathBuf};

pub(super) use anyhow::Context as _;
pub(super) use futures::channel::oneshot;
pub(super) use gpui::*;

pub(super) use crate::commands::{CommandMenu, CommandSpec};
pub(super) use crate::components::{
    SplitEditorLeft, SplitEditorRight, SplitEditorUp, SplitEditorDown,
    AddLanguageConfig, AddThemeConfig, BoldSelection, CheckForUpdates, CloseTab, CloseWindow,
    ExportHtml, ExportPdf,
    ExportPng, FindInDocument, FindNextMatch, FindPreviousMatch, InstallCliTool, NoRecentFiles,
    NewDocument, NewWindow, OpenCommandPalette, OpenFile, OpenFolder, OpenPreferences, OpenRecentFile, PrintDocument,
    FormatDocument, QuitApplication, SaveDocument,
    FileHistory,
    SaveDocumentAs,
    SelectLanguage, SelectTheme, ShowAbout, ToggleFocusMode, ToggleFullscreen,
    ToggleSidebar, ToggleTypewriterMode, ToggleVimMode, ToggleViewMode, UninstallCliTool, ZoomIn, ZoomOut,
    ZoomReset,
};
use crate::config::{
    RecoverySnapshot, apply_configured_language, apply_configured_theme,
    config_dialog_start_dir,
    import_language_config_and_select, import_theme_config_and_select, open_preferences_window,
    read_recent_folders, read_session, record_recent_file,
    remove_recent_file,
};
#[cfg(target_os = "macos")]
use crate::components::CreateDesktopShortcut;
use crate::editor::{Editor, InfoDialogKind};
use crate::export::ExportFormat;
use crate::i18n::{I18nManager, I18nStrings};
use crate::theme::ThemeManager;
use crate::window_chrome::velora_window_options_on_display;

/// Global app-menu state for platform menu lifecycle hooks.
#[derive(Default)]
pub(crate) struct AppMenuState {
    window_closed_subscription: Option<Subscription>,
}

impl Global for AppMenuState {}

fn window_title(file_path: Option<&Path>) -> SharedString {
    if let Some(path) = file_path {
        // OsStr::to_string_lossy returns Cow<str>; calling .to_string() on
        // it always allocates a fresh String, even for the valid-UTF-8 path
        // (the common case). Borrow the Cow directly into format! — its
        // Display impl writes the borrowed bytes straight into the output
        // String, no intermediate allocation.
        format!(
            "Velora - {}",
            path.file_name()
                .map(|name| name.to_string_lossy())
                .unwrap_or_else(|| path.to_string_lossy())
        )
        .into()
    } else {
        SharedString::new("Velora")
    }
}

/// 记住的窗口位置/大小和它所在的显示器。显示器一并以 `display_id` 交给平台：
/// gpui 的 Windows 后端只在 frame 中心点落在目标显示器上时才采用它，否则整块
/// 换成显示器默认 bounds（位置和大小一起丢）。
struct RestoredWindow {
    bounds: Bounds<Pixels>,
    display_id: Option<DisplayId>,
}

/// Opens an editor window for the given Markdown content and optional path.
/// Restores the last window frame when remembering is enabled; centers the
/// window (keeping the remembered size) when the open position is set to
/// center; only falls back to the configured default size when no frame was
/// remembered.
fn restored_window_bounds(cx: &mut App) -> RestoredWindow {
    let (default_w, default_h) = crate::config::EditorSettings::default_window_size(cx);
    let default_size = size(px(default_w as f32), px(default_h as f32));
    let frame = crate::config::saved_window_frame().ok().flatten();
    let frame_size = frame.map(|frame| {
        size(
            px(frame.width as f32).max(px(480.0)),
            px(frame.height as f32).max(px(320.0)),
        )
    });
    // 「打开位置 = 居中打开」只改位置：大小仍用记住的 frame，「默认窗口尺寸」
    // 只在没有记住 frame 时生效。之前这个模式把大小一起换成默认值，用户设了它
    // 就永远开成默认大小——大小记忆看起来像坏了。
    if crate::config::EditorSettings::window_open_position(cx)
        == crate::config::WindowOpenPosition::Center
    {
        return RestoredWindow {
            bounds: Bounds::centered(None, frame_size.unwrap_or(default_size), cx),
            display_id: None,
        };
    }
    let centered = RestoredWindow {
        bounds: Bounds::centered(None, default_size, cx),
        display_id: None,
    };
    let Some(frame) = frame else {
        return centered;
    };
    let mut bounds = Bounds::new(
        point(px(frame.x as f32), px(frame.y as f32)),
        frame_size.expect("frame size was computed above"),
    );
    let center = bounds.center();
    // 记忆的 frame 还在某块屏上：原样恢复，并把该屏交给平台。
    if let Some(display) = cx
        .displays()
        .into_iter()
        .find(|display| display.bounds().contains(&center))
    {
        return RestoredWindow {
            bounds,
            display_id: Some(display.id()),
        };
    }
    // 记忆的 frame 不在任何显示器上（副屏拔掉、分辨率变小）：挪回主屏，能整块
    // 放下就整块放下，放不下时至少保证中心点留在屏内（平台按中心点判断可用性）。
    // 尺寸照旧，否则平台会把大小一起换成默认值——「永远打开成默认大小」。
    let Some(display) = cx.primary_display() else {
        return RestoredWindow {
            bounds,
            display_id: None,
        };
    };
    let screen = display.bounds();
    // 能整块放下时就是「整块进屏」，放不下时退化成「中心点留在屏内」。
    let right_edge = f32::from(screen.right()) - f32::from(bounds.size.width);
    let bottom_edge = f32::from(screen.bottom()) - f32::from(bounds.size.height);
    let left = f32::from(screen.left());
    let top = f32::from(screen.top());
    let x = f32::from(bounds.origin.x).clamp(right_edge.min(left), right_edge.max(left));
    let y = f32::from(bounds.origin.y).clamp(bottom_edge.min(top), bottom_edge.max(top));
    bounds.origin = point(px(x), px(y));
    RestoredWindow {
        bounds,
        display_id: Some(display.id()),
    }
}

pub(crate) fn open_editor_window(
    cx: &mut App,
    markdown: String,
    file_path: Option<PathBuf>,
) -> crate::ui::ContentWindowHandle<Editor> {
    open_editor_window_from_document(
        cx,
        crate::editor::encoding::LoadedDocument::from_text(markdown),
        file_path,
    )
}

/// 从一次真实读盘开窗：原始字节跟着进编辑器，「打开后没编辑就保存」才可能
/// 一个字节都不改。只有文本可用时（空白启动、测试）走 `open_editor_window`。
pub(crate) fn open_editor_window_from_document(
    cx: &mut App,
    document: crate::editor::encoding::LoadedDocument,
    file_path: Option<PathBuf>,
) -> crate::ui::ContentWindowHandle<Editor> {
    let RestoredWindow { bounds, display_id } = restored_window_bounds(cx);
    let title = window_title(file_path.as_deref());
    let handle = crate::ui::open_window(
            velora_window_options_on_display(title, bounds, display_id),
            cx,
            move |_window, cx| cx.new(move |cx| Editor::from_loaded_document(cx, document, file_path)),
        )
        .unwrap();

    handle
        .update(cx, |editor, window, cx| {
            window.activate_window();
            editor.force_install_close_guard(cx, window);
            editor.install_window_frame_recorder(window, cx);
            // 直接打开文件启动（Windows 关联双击 / macOS 双击 / CLI 带路径）不经过
            // set_workspace_root，侧栏启动状态（设置与记忆）要在开窗这一处落位。
            editor.apply_sidebar_startup_state_from_disk(cx);
        })
        .expect("newly opened editor window should be updateable");

    handle
}

pub(crate) fn open_recovered_editor_window(cx: &mut App, snapshot: RecoverySnapshot) {
    let recovered_title = cx
        .global::<I18nManager>()
        .strings()
        .recovered_document_title
        .clone();
    let title = format!("Velora - {recovered_title}");
    let RestoredWindow { bounds, display_id } = restored_window_bounds(cx);
    let handle = crate::ui::open_window(
            velora_window_options_on_display(title.into(), bounds, display_id),
            cx,
            move |_window, cx| cx.new(move |cx| Editor::from_recovery(cx, snapshot)),
        )
        .unwrap();
    handle
        .update(cx, |editor, window, cx| {
            window.activate_window();
            editor.force_install_close_guard(cx, window);
            editor.install_window_frame_recorder(window, cx);
            editor.apply_sidebar_startup_state_from_disk(cx);
        })
        .expect("newly opened recovered document should be updateable");
}

pub(crate) fn open_workspace_window(cx: &mut App, root: PathBuf) -> anyhow::Result<()> {
    let handle = open_editor_window(cx, String::new(), None);
    handle.update(cx, move |editor, _window, cx| {
        editor.set_workspace_root(root, cx);
        editor.show_welcome = true;
    })?;
    Ok(())
}

/// Restores the last session (workspace root + open tabs). Returns `false`
/// when there is nothing to restore so callers can fall back to normal
/// startup (roadmap A4).
pub(crate) fn restore_last_session(cx: &mut App) -> bool {
    let session = match read_session() {
        Ok(session) => session,
        Err(_) => return false,
    };
    let root = session.root.as_ref().map(PathBuf::from).filter(|root| root.is_dir());
    if root.is_none() && !session.tabs.iter().any(|path| crate::editor::workspace::untitled_document_id(Path::new(path)).is_some()) {
        return false;
    }
    let mut tabs: Vec<PathBuf> = session
        .tabs
        .iter()
        .map(PathBuf::from)
        .filter(|path| path.is_file() || crate::editor::workspace::untitled_document_id(path).is_some())
        .collect();
    let restore_order = tabs.clone();
    let restored_active = session.active.as_ref().map(PathBuf::from);
    // Reorder so the previously active tab opens last and ends up focused.
    if let Some(active) = session.active.as_ref().map(PathBuf::from) {
        if active.is_file() || crate::editor::workspace::untitled_document_id(&active).is_some() {
            tabs.retain(|tab| tab != &active);
            tabs.push(active);
        }
    }

    let handle = open_editor_window(cx, String::new(), None);
    if let Some(layout) = &session.editor_groups {
        if let Err(error) = handle.update(cx, |editor, window, cx| {
            if let Some(root) = root { editor.set_workspace_root(root, cx); }
            editor.restore_split_session(layout, window, cx);
        }) { eprintln!("恢复分屏会话失败：{error}"); return false; }
        return true;
    }
    // 活动标签先同步打开（决定窗口内容与焦点），其余标签分散到后续事件循环打开，
    // 避免恢复大量标签阻塞首帧（roadmap G5）。
    let mut deferred: Vec<PathBuf> = Vec::new();
    if let Some(active) = tabs.last().cloned() {
        tabs.pop();
        deferred = tabs;
        let _ = handle.update(cx, |editor, window, cx| {
            editor.show_welcome = false;
            if let Some(root) = root { editor.set_workspace_root(root, cx); }
            editor.restore_untitled_tabs(&restore_order, cx);
            editor.open_workspace_file(active, window, cx);
        });
    } else {
        let _ = handle.update(cx, |editor, _window, cx| {
            editor.show_welcome = true;
            if let Some(root) = root { editor.set_workspace_root(root, cx); }
        });
    }
    if !deferred.is_empty() {
        cx.spawn(async move |cx| {
            for tab in deferred {
                // 让出一帧，保证首帧先渲染。
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(16))
                    .await;
                let _ = handle.update(cx, |editor, window, cx| {
                    editor.open_workspace_file(tab, window, cx);
                });
            }
            if let Err(error) = handle.update(cx, |editor, window, cx| {
                editor.restore_workspace_tab_order(&restore_order, cx);
                if let Some(active) = restored_active {
                    editor.open_workspace_file_in_mode(active, crate::editor::workspace::WorkspaceOpenMode::Activate, window, cx);
                }
            }) { eprintln!("恢复文档标签顺序失败：{error}"); }
        })
        .detach();
    }
    true
}

pub(crate) fn open_file_in_new_window(cx: &mut App, path: &Path) -> anyhow::Result<()> {
    if crate::components::Block::is_supported_local_image_path(path) {
        let handle = open_editor_window(cx, String::new(), None);
        handle.update(cx, |editor, window, cx| {
            editor.open_workspace_file(path.to_path_buf(), window, cx);
        })?;
        record_recent_file_and_refresh(path, cx);
        return Ok(());
    }
    let document = crate::editor::encoding::load_document(path)
        .with_context(|| format!("failed to read '{}'", path.display()))?;
    open_editor_window_from_document(cx, document, Some(path.to_path_buf()));
    record_recent_file_and_refresh(path, cx);
    Ok(())
}

/// 把打开失败的理由送到界面层：应用内模态（禁系统原生弹窗）。
///
/// 菜单「打开文件」与最近文件那条路各自已经有 `show_window_prompt`；Finder 的
/// open 事件与 Deep-link 以前只往 stderr 写一行，用户点了没反应又不知道为什么——
/// 现在「编码不能无损写回」是一类**会**发生的拒绝，必须有地方说给用户。
///
/// 只给 macOS：唯一调用方是 Finder open 事件那条路（`main.rs` 的
/// `open_file_rx` 消费循环），Windows 与 Linux 上会变成死代码警告。
#[cfg(target_os = "macos")]
pub(crate) fn report_open_failure(cx: &mut App, error: &anyhow::Error) {
    let title = cx
        .global::<I18nManager>()
        .strings()
        .open_failed_title
        .clone();
    show_message_on_active_editor(cx, &title, &error.to_string());
}

fn record_recent_file_and_refresh(path: &Path, cx: &mut App) {
    if let Err(err) = record_recent_file(path) {
        eprintln!("failed to update recent file history: {err}");
        return;
    }
    install_menus(cx);
    cx.refresh_windows();
}

#[cfg(target_os = "macos")]
fn create_desktop_shortcut(executable: &Path, desktop: &Path) -> std::io::Result<PathBuf> {
    use std::io::ErrorKind;

    let bundle = executable
        .parent()
        .filter(|path| path.ends_with("Contents/MacOS"))
        .and_then(Path::parent)
        .and_then(Path::parent)
        .filter(|path| path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("app")))
        .ok_or(ErrorKind::InvalidInput)?;
    let shortcut = desktop.join("Velora.app");
    match std::os::unix::fs::symlink(bundle, &shortcut) {
        Ok(()) => Ok(shortcut),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            if std::fs::read_link(&shortcut).is_ok_and(|target| target == bundle) {
                Ok(shortcut)
            } else {
                Err(error)
            }
        }
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "macos")]
fn request_desktop_shortcut(cx: &mut App) {
    use std::io::ErrorKind;

    let task = cx.background_executor().spawn(async {
        let executable = std::env::current_exe()?.canonicalize()?;
        let user_dirs = directories::UserDirs::new().ok_or(ErrorKind::NotFound)?;
        let desktop = user_dirs.desktop_dir().ok_or(ErrorKind::NotFound)?;
        create_desktop_shortcut(&executable, desktop)
    });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| match result {
            Ok(shortcut) => cx.reveal_path(&shortcut),
            Err(error) => {
                let strings = cx.global::<I18nManager>().strings();
                let title = strings.desktop_shortcut_failed_title.clone();
                let detail = if error.kind() == ErrorKind::InvalidInput {
                    strings.desktop_shortcut_requires_app_bundle.clone()
                } else {
                    error.to_string()
                };
                let window = editor_window_for_folder_open(cx)
                    .unwrap_or_else(|| open_editor_window(cx, String::new(), None));
                show_message_on_active_editor_in(Some(window.into()), &title, &detail, cx);
            }
        });
    })
    .detach();
}

#[cfg(target_os = "macos")]
/// Check whether `/usr/local/bin/velora` is correctly installed for this app.
///
/// Returns `true` only if the symlink exists **and** resolves (directly or via
/// one level of canonicalization) to the currently running executable.
fn is_cli_symlink_current_app() -> bool {
    let link = std::path::Path::new("/usr/local/bin/velora");
    let Ok(target) = std::fs::read_link(link) else {
        return false; // does not exist or not a symlink
    };
    let resolved = if target.is_absolute() {
        // Canonicalize the target itself (may fail if dangling).
        std::fs::canonicalize(&target).unwrap_or(target)
    } else {
        // Relative — resolve from symlink's parent directory.
        link.parent()
            .unwrap_or(std::path::Path::new("/"))
            .join(&target)
            .canonicalize()
            .unwrap_or(target)
    };
    match std::env::current_exe() {
        Ok(exe) => resolved == exe,
        Err(_) => false,
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn applescript_string_literal(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            _ => escaped.push(ch),
        }
    }
    escaped.push('"');
    escaped
}

#[cfg(target_os = "macos")]
pub(crate) fn install_cli_tool(cx: &mut App) {
    use std::process::Command;

    let bin_link = "/usr/local/bin/velora";

    let current_exe = match std::env::current_exe() {
        Ok(path) => path,
        Err(err) => {
            show_install_cli_error(cx, &format!("Failed to get executable path: {err}"));
            return;
        }
    };

    // Only allow from a portable .app bundle (e.g. drag-installed to /Applications)
    if !current_exe
        .to_string_lossy()
        .contains(".app/Contents/MacOS/")
    {
        show_install_cli_error(
            cx,
            "Command-line tool installation requires running from an .app bundle.\n\n\
             If the app was installed via the `.pkg` installer,\n\
             the CLI command is configured automatically.",
        );
        return;
    }

    let exe_path = applescript_string_literal(&current_exe.to_string_lossy());
    let link_path = applescript_string_literal(bin_link);
    let script = format!(
        r#"set exePath to {exe_path}
set linkPath to {link_path}
do shell script "rm -f " & quoted form of linkPath & linefeed & "ln -s " & quoted form of exePath & space & quoted form of linkPath with administrator privileges"#
    );

    match Command::new("osascript").arg("-e").arg(&script).output() {
        Ok(output) => {
            if output.status.success() {
                let title = "CLI Command Installed";
                let detail = format!(
                    "Successfully installed! You can now use 'velora' from the terminal:\n\n\
                     \x1b[1mvelora README.md\x1b[0m\n\
                     \x1b[1mvelora file1.md file2.md\x1b[0m\n\n\
                     Location: {bin_link}\n\n\
                     Note: If you move or delete velora.app,\n\
                     the 'velora' command will stop working\n\
                     automatically (no cleanup needed)."
                );
                show_message_on_active_editor(cx, title, &detail);
            } else {
                // User pressed Cancel on the admin password dialog
                // or the link creation failed for another reason.
                let stderr = String::from_utf8_lossy(&output.stderr).to_string();
                let detail = if stderr.contains("User canceled") || stderr.contains("(-128)") {
                    "Installation cancelled.".to_string()
                } else {
                    format!("Installation failed: {stderr}")
                };
                show_install_cli_error(cx, &detail);
            }
        }
        Err(err) => {
            show_install_cli_error(cx, &format!("Failed to run installer: {err}"));
        }
    }
    // Refresh menus so the label changes between Install -> Uninstall.
    install_menus(cx);
}

#[cfg(target_os = "macos")]
pub(crate) fn uninstall_cli_tool(cx: &mut App) {
    use std::process::Command;

    let bin_link = "/usr/local/bin/velora";

    if !is_cli_symlink_current_app() {
        show_install_cli_error(cx, "CLI command is not installed for this app.");
        return;
    }

    let link_path = applescript_string_literal(bin_link);
    let script = format!(
        r#"set linkPath to {link_path}
do shell script "rm -f " & quoted form of linkPath with administrator privileges"#
    );

    match Command::new("osascript").arg("-e").arg(&script).output() {
        Ok(output) => {
            if output.status.success() {
                show_message_on_active_editor(
                    cx,
                    "CLI Command Uninstalled",
                    "CLI command has been removed successfully.",
                );
            } else {
                let stderr = String::from_utf8_lossy(&output.stderr).to_string();
                let detail = if stderr.contains("User canceled") || stderr.contains("(-128)") {
                    "Uninstall cancelled.".to_string()
                } else {
                    format!("Uninstall failed: {stderr}")
                };
                show_install_cli_error(cx, &detail);
            }
        }
        Err(err) => {
            show_install_cli_error(cx, &format!("Failed to run uninstaller: {err}"));
        }
    }
    // Refresh menus so the label changes between Install -> Uninstall.
    install_menus(cx);
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn install_cli_tool(cx: &mut App) {
    show_install_cli_error(
        cx,
        "Command-line tool installation is only available on macOS.",
    );
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn uninstall_cli_tool(cx: &mut App) {
    show_install_cli_error(
        cx,
        "Command-line tool uninstallation is only available on macOS.",
    );
}

fn show_install_cli_error(cx: &mut App, detail: &str) {
    show_message_on_active_editor(cx, "Install Command-Line Tool Failed", detail);
}

pub(crate) fn record_recent_file_from_editor(path: &Path, cx: &mut App) {
    record_recent_file_and_refresh(path, cx);
}

fn show_window_prompt(window: Option<AnyWindowHandle>, title: &str, detail: &str, cx: &mut App) {
    // 应用内模态，不用系统原生弹窗（用户要求）。
    show_message_on_active_editor_in(window, title, detail, cx);
}

pub(crate) fn report_preferences_failure(detail: &str, cx: &mut App) {
    let title = cx.global::<I18nManager>().strings().open_failed_title.clone();
    let window = editor_window_for_folder_open(cx).map(Into::into);
    show_message_on_active_editor_in(window, &title, detail, cx);
}

/// 在指定（或当前）编辑器窗口里弹应用内模态提示；拿不到编辑器窗口时退回 stderr。
///
/// 这类提示一律不许静默丢掉。窗口句柄这条路有个坑：若调用发生在**该窗口自己的事件
/// 派发里**（菜单点击、快捷键处理），那一刻窗口已被 take 出应用状态
/// （`App::update_window_id` 里的 `cx.windows.get_mut(id)?.take()?`），按句柄再 update
/// 只会得到「window not found」。同步一下不行就排到下一跳重试（那时派发已结束、窗口
/// 回到表里），两次都不成才写日志。
fn show_message_on_active_editor_in(
    window: Option<AnyWindowHandle>,
    title: &str,
    detail: &str,
    cx: &mut App,
) {
    let Some(handle) = window.and_then(|window| crate::ui::window_content::<Editor>(window, cx)) else {
        eprintln!("{title}: {detail}");
        return;
    };
    let title = title.to_string();
    let detail = detail.to_string();
    let attempt = handle.update(cx, {
        let title = title.clone();
        let detail = detail.clone();
        move |editor, _window, cx| {
            editor.show_message_modal(title, detail, cx);
        }
    });
    if attempt.is_ok() {
        return;
    }
    cx.defer(move |cx| {
        let attempt = handle.update(cx, |editor, _window, cx| {
            editor.show_message_modal(title.clone(), detail.clone(), cx);
        });
        if let Err(error) = attempt {
            eprintln!("无法显示提示（{title}: {detail}）：{error}");
        }
    });
}

fn show_message_on_active_editor(cx: &mut App, title: &str, detail: &str) {
    show_message_on_active_editor_in(cx.active_window(), title, detail, cx);
}

fn with_active_editor<R>(
    cx: &mut App,
    update: impl FnOnce(&mut Editor, &mut Window, &mut Context<Editor>) -> R,
) -> Option<R> {
    let window = crate::ui::window_content::<Editor>(cx.active_window()?, cx)?;
    let active = window.read_with(cx, |editor, _| editor.active_split_editor()).ok().flatten();
    let result = if let Some(active) = active {
        AnyWindowHandle::from(window).update(cx, |_, window, cx| active.update(cx, |editor, cx| update(editor, window, cx)))
    } else { window.update(cx, update) };
    match result {
        Ok(result) => Some(result),
        Err(error) => {
            // 同上：窗口正被自己的事件派发 take 着时这里必失败。动作本身没法重试
            // （闭包只跑一次），至少不能默默变成「点了没反应」。
            eprintln!("无法在活动窗口里执行菜单动作（窗口正被自己的事件派发占用）：{error}");
            None
        }
    }
}

fn show_info_dialog_on_active_editor(cx: &mut App, kind: InfoDialogKind) {
    let target = cx.active_window().and_then(|window| crate::ui::window_content::<Editor>(window, cx));
    // 原生菜单动作仍在窗口派发栈中，退出这一轮事件后才能通过句柄更新窗口。
    cx.defer(move |cx| {
        if let Some(target) = target
            && let Err(error) = target.update(cx, |editor, _window, cx| editor.show_info_dialog(kind, cx))
        {
            eprintln!("无法显示应用信息：{error}");
        }
    });
}

fn request_update_check_on_active_editor(cx: &mut App) {
    // 原生菜单仍在窗口派发栈中，退出这一轮事件后才能重新读取活动窗口。
    cx.defer(|cx| {
        let _ = with_active_editor(cx, |editor, window, cx| {
            editor.request_check_updates(window, cx);
        });
    });
}

/// roadmap F4 打印：先把当前文档写成临时导出 HTML（含 F3 主题配置），
/// 再在后台线程渲染为临时 PDF 并交给系统预览/打印，避免阻塞 UI。
fn print_document(editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>) {
    let html_path = crate::export::print::print_temp_html_path();
    if let Err(err) = editor.export_document_to_path(ExportFormat::Html, &html_path, cx) {
        // cx 就是当前正在 update 的这个 Editor 的 Context：错误分支只能直接
        // 弹模态，再走 entity.update 是重入（GPUI 双重租借 panic，本仓历史
        // 上因此 coredump）。
        let _ = window;
        let title = cx
            .global::<I18nManager>()
            .strings()
            .export_failed_title
            .clone();
        editor.show_message_modal(title, err.to_string(), cx);
        return;
    }

    let editor_entity = cx.entity();
    cx.spawn(async move |_this: WeakEntity<Editor>, cx: &mut AsyncApp| {
        let (sender, receiver) = oneshot::channel();
        let spawn_result = std::thread::Builder::new()
            .name("velora-print".to_string())
            .spawn(move || {
                let result = crate::export::print::print_pdf_from_export_html(&html_path)
                    .map(|path| path.to_string_lossy().into_owned())
                    .map_err(|err| err.to_string());
                let _ = sender.send(result);
            });

        if let Err(err) = spawn_result {
            let detail = format!("failed to start print task: {err}");
            show_export_error(editor_entity.clone(), cx, &detail);
            return;
        }

        let result = receiver
            .await
            .unwrap_or_else(|_| Err("print task stopped before reporting a result".into()));
        if let Err(detail) = result {
            show_export_error(editor_entity.clone(), cx, &detail);
        }
    })
    .detach();
}

/// 打印/导出失败提示走应用内模态（用户要求：全软件不用系统原生弹窗）。
fn show_export_error(editor: Entity<Editor>, cx: &mut AsyncApp, detail: &str) {
    let detail = detail.to_string();
    let _ = editor.update(cx, move |editor, cx| {
        let title = cx
            .global::<I18nManager>()
            .strings()
            .export_failed_title
            .clone();
        editor.show_message_modal(title, detail, cx);
    });
}

fn recent_folders_for_menu() -> Vec<PathBuf> {
    match read_recent_folders() {
        Ok(paths) => paths,
        Err(err) => {
            eprintln!("failed to read recent folder history: {err}");
            Vec::new()
        }
    }
}

/// 「打开最近」的条目 = 最近打开过的工作区（文件夹），不含单个文件。
/// 文件历史仍供其它界面使用，但这个菜单只列工作区（用户要求）。
pub(crate) fn recent_menu_entries(folders: &[PathBuf]) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = Vec::new();
    for path in folders {
        if !entries.contains(path) {
            entries.push(path.clone());
        }
        if entries.len() == 15 {
            break;
        }
    }
    entries
}

/// Top few recent workspaces for the welcome page.
pub(crate) fn welcome_recent_entries() -> Vec<PathBuf> {
    recent_menu_entries(&recent_folders_for_menu())
        .into_iter()
        .take(5)
        .collect()
}

fn open_recent_file(cx: &mut App, path: PathBuf) {
    let error_window = cx.active_window();
    // Re-enter the app context asynchronously before touching window handles.
    // Dispatching directly inside the native-menu action stack hands us stale
    // handles ("window not found"), while the 文件 → 打开文件 flow — which
    // resolves its selection inside an AsyncApp::update — works fine.
    cx.spawn(async move |cx| {
        let _ = cx.update(move |cx| {
            open_recent_file_with_error_window(cx, path, error_window);
        });
    })
    .detach();
}

fn open_recent_file_with_error_window(
    cx: &mut App,
    path: PathBuf,
    error_window: Option<AnyWindowHandle>,
) {
    // Folders route to the working-set flow before the file-existence check,
    // otherwise every folder entry would be reported as "missing file".
    if path.is_dir() {
        open_recent_folder(cx, path, error_window);
        return;
    }
    if !path.is_file() {
        let (title, detail) = missing_recent_path_message(cx, &path);
        drop_missing_recent_path(cx, &path);
        show_window_prompt(error_window, &title, &detail, cx);
        return;
    }

    // Recent files open in the focused editor window by default — same as
    // 文件 → 打开文件 — so the workspace keeps working in one window. A new
    // window is only spawned when none exists to receive the file.
    if let Some(handle) = editor_window_for_folder_open(cx) {
        let _ = handle.update(cx, |editor, window, cx| {
            editor.open_workspace_file(path, window, cx);
        });
        return;
    }
    if let Err(err) = open_file_in_new_window(cx, &path) {
        let title = cx
            .global::<I18nManager>()
            .strings()
            .open_failed_title
            .clone();
        show_window_prompt(error_window, &title, &err.to_string(), cx);
    }
}

/// 窗内菜单（Windows / Linux，以及 macOS 上的应用内菜单栏）点「打开最近」的落点。
///
/// 调用方手里已经有编辑器实体与窗口，所以**不能**再走 `open_recent_file_with_error_window`
/// 那条「按窗口句柄查找 + `WindowHandle::update`」的路：点击处理器跑在该窗口自己的事件
/// 派发里，那一刻窗口已被 take 出应用状态，按句柄再查只会拿到「window not found」，
/// 被 `let _ =` 吞下去就是「点了没反应」（报修：最近工作区点了不切换）。
pub(crate) fn open_recent_path_in_editor(
    cx: &mut App,
    path: PathBuf,
    editor: &WeakEntity<Editor>,
    window: &mut Window,
) {
    if path.is_dir() {
        if let Err(error) = editor.update(cx, |editor, cx| editor.request_folder_destination(path, cx)) {
            eprintln!("无法切换到最近的工作区：{error}");
        }
        return;
    }
    if !path.is_file() {
        let (title, detail) = missing_recent_path_message(cx, &path);
        drop_missing_recent_path(cx, &path);
        if let Err(error) = editor.update(cx, |editor, cx| {
            editor.show_message_modal(title, detail, cx);
        }) {
            eprintln!("无法提示最近条目已不在：{error}");
        }
        return;
    }
    let opened = editor.update(cx, |editor, cx| editor.open_workspace_file(path, window, cx));
    if let Err(error) = opened {
        eprintln!("无法打开最近的文件：{error}");
    }
}

/// 最近条目已经不在磁盘上：清掉它并给出去向（提示由调用方决定用哪条路弹）。
fn drop_missing_recent_path(cx: &mut App, path: &Path) {
    if let Err(err) = remove_recent_file(path) {
        eprintln!("failed to remove missing recent file: {err}");
    }
    install_menus(cx);
    cx.refresh_windows();
}

fn missing_recent_path_message(cx: &App, path: &Path) -> (String, String) {
    let strings = cx.global::<I18nManager>().strings().clone();
    (
        strings.recent_file_missing_title.clone(),
        strings
            .recent_file_missing_message_template
            .replace("{path}", &path.to_string_lossy()),
    )
}

fn open_recent_folder(cx: &mut App, path: PathBuf, error_window: Option<AnyWindowHandle>) {
    // 与「打开文件夹」同规：由使用者在应用内对话框里选「当前窗口 / 新窗口」，
    // 不再默默替换当前窗口的工作区。没有编辑器窗口时才直接开新窗口。
    if let Some(handle) = editor_window_for_folder_open(cx) {
        prompt_folder_destination(cx, handle, path);
        return;
    }
    if let Err(err) = open_workspace_window(cx, path) {
        let title = cx
            .global::<I18nManager>()
            .strings()
            .open_failed_title
            .clone();
        show_window_prompt(error_window, &title, &err.to_string(), cx);
    }
}

pub(crate) type EditorMenuHandler = fn(&mut Editor, &mut Window, &mut Context<Editor>);

pub(crate) fn editor_menu_handler(action: &dyn Action) -> Option<EditorMenuHandler> {
    if action.as_any().is::<crate::components::AiPolish>() {
        Some(|editor, window, cx| editor.open_ai_assistant(crate::ai::AiCommand::Polish, window, cx))
    } else if action.as_any().is::<crate::components::AiTranslate>() {
        Some(|editor, window, cx| editor.open_ai_assistant(crate::ai::AiCommand::Translate, window, cx))
    } else if action.as_any().is::<crate::components::AiSummarize>() {
        Some(|editor, window, cx| editor.open_ai_assistant(crate::ai::AiCommand::Summarize, window, cx))
    } else if action.as_any().is::<crate::components::AiExplain>() {
        Some(|editor, window, cx| editor.open_ai_assistant(crate::ai::AiCommand::Explain, window, cx))
    } else if action.as_any().is::<crate::components::AiExpand>() {
        Some(|editor, window, cx| editor.open_ai_assistant(crate::ai::AiCommand::Expand, window, cx))
    } else if action.as_any().is::<crate::components::ToggleAiSidebar>() {
        Some(|editor, window, cx| editor.on_toggle_ai_sidebar(&crate::components::ToggleAiSidebar, window, cx))
    } else if action.as_any().is::<crate::components::OpenAiAssistant>() {
        Some(|editor, window, cx| editor.on_open_ai_assistant(&crate::components::OpenAiAssistant, window, cx))
    } else if action.as_any().is::<crate::components::ToggleReadingMode>() {
        Some(|editor, _, cx| editor.toggle_reading_mode(cx))
    } else if action.as_any().is::<NewDocument>() {
        Some(|editor, window, cx| editor.new_workspace_document(window, cx))
    } else if action.as_any().is::<SplitEditorLeft>() {
        Some(|editor, window, cx| editor.split_active_document(crate::editor::workspace::split::SplitDirection::Left, window, cx))
    } else if action.as_any().is::<SplitEditorRight>() {
        Some(|editor, window, cx| editor.split_active_document(crate::editor::workspace::split::SplitDirection::Right, window, cx))
    } else if action.as_any().is::<SplitEditorUp>() {
        Some(|editor, window, cx| editor.split_active_document(crate::editor::workspace::split::SplitDirection::Up, window, cx))
    } else if action.as_any().is::<SplitEditorDown>() {
        Some(|editor, window, cx| editor.split_active_document(crate::editor::workspace::split::SplitDirection::Down, window, cx))
    } else if action.as_any().is::<FormatDocument>() {
        Some(|editor, _, cx| { editor.format_document(cx); })
    } else if action.as_any().is::<FileHistory>() {
        Some(|editor, _, cx| editor.open_file_history(cx))
    } else {
        None
    }
}

fn is_editor_scoped_menu_action(action: &dyn Action) -> bool {
    editor_menu_handler(action).is_some()
        || action.as_any().is::<SaveDocument>()
        || action.as_any().is::<SaveDocumentAs>()
        || action.as_any().is::<ExportHtml>()
        || action.as_any().is::<ExportPdf>()
        || action.as_any().is::<ExportPng>()
        || action.as_any().is::<PrintDocument>()
        || action.as_any().is::<QuitApplication>()
        || action.as_any().is::<CloseTab>()
        || action.as_any().is::<CloseWindow>()
        || action.as_any().is::<CheckForUpdates>()
        || action.as_any().is::<ShowAbout>()
        || action.as_any().is::<InstallCliTool>()
        || action.as_any().is::<UninstallCliTool>()
        || action.as_any().is::<ToggleSidebar>()
        || action.as_any().is::<ToggleFullscreen>()
        || action.as_any().is::<ToggleViewMode>()
        || action.as_any().is::<ToggleFocusMode>()
        || action.as_any().is::<ToggleTypewriterMode>()
        || action.as_any().is::<ToggleVimMode>()
        || action.as_any().is::<FindInDocument>()
        || action.as_any().is::<FindNextMatch>()
        || action.as_any().is::<FindPreviousMatch>()
}

pub(crate) fn is_window_context_menu_action(action: &dyn Action) -> bool {
    action.as_any().is::<NewDocument>()
        || action.as_any().is::<NewWindow>()
        || action.as_any().is::<OpenFile>()
        || action.as_any().is::<OpenFolder>()
        || action.as_any().is::<OpenPreferences>()
        || action.as_any().is::<OpenRecentFile>()
        || action.as_any().is::<NoRecentFiles>()
        || action.as_any().is::<AddLanguageConfig>()
        || action.as_any().is::<AddThemeConfig>()
        || action.as_any().is::<InstallCliTool>()
        || action.as_any().is::<UninstallCliTool>()
        || is_editor_scoped_menu_action(action)
}

fn current_window_candidates(cx: &mut App) -> Vec<AnyWindowHandle> {
    let live_windows = cx.windows();
    let mut candidates = Vec::new();
    let mut push_unique = |window: AnyWindowHandle| {
        // 平台焦点可能晚于关窗回调更新，过期活动句柄不能阻断退出与安装交接。
        if !live_windows
            .iter()
            .any(|live| live.window_id() == window.window_id())
        {
            return;
        }
        if candidates
            .iter()
            .all(|candidate: &AnyWindowHandle| candidate.window_id() != window.window_id())
        {
            candidates.push(window);
        }
    };

    if let Some(window) = cx.active_window() {
        push_unique(window);
    }
    if let Some(windows) = cx.window_stack() {
        for window in windows {
            push_unique(window);
        }
    }
    for window in live_windows.iter().copied() {
        push_unique(window);
    }

    candidates
}

fn request_close_editor_window(window: AnyWindowHandle, cx: &mut App) -> bool {
    let Some(window) = crate::ui::window_content::<Editor>(window, cx) else {
        return false;
    };

    window
        .update(cx, |editor, window, cx| {
            editor.request_close_current_window(window, cx);
        })
        .is_ok()
}

fn request_close_current_editor_window(cx: &mut App) {
    let candidates = current_window_candidates(cx);
    if candidates.is_empty() {
        cx.quit();
        return;
    }

    for window in candidates {
        if request_close_editor_window(window, cx) {
            return;
        }
    }
}

pub(crate) fn request_quit_application(cx: &mut App) {
    // 退出常由窗口内的操作触发（⌘Q 按键、应用内菜单点击），此时该窗口正被借用，
    // 任何对该窗口的 `window.update` 都会失败并让退出静默中断；延后到本轮更新
    // 结束后再执行，旧窗口已放回，逐窗口询问与落盘都能正常进行。
    cx.defer(perform_quit_application);
}

fn perform_quit_application(cx: &mut App) {
    let candidates = current_window_candidates(cx);
    if candidates.is_empty() {
        if crate::editor::install_pending_update(cx) {
            cx.quit();
        }
        return;
    }

    for window in candidates {
        let Some(window) = crate::ui::window_content::<Editor>(window, cx) else {
            continue;
        };

        // 允许关闭的窗口在 on_window_should_close 里顺手落盘 frame（roadmap A2），
        // 因此退出路径不需要再扫一遍窗口。
        let should_close = window
            .update(cx, |editor, window, cx| {
                editor.persist_session(cx);
                editor.on_window_should_close(window, cx)
            })
            .unwrap_or(false);
        if !should_close {
            return;
        }
    }

    if crate::editor::install_pending_update(cx) {
        cx.quit();
    }
}

/// Executes one of the app-menu actions against the current application state.
pub(crate) fn dispatch_menu_action(action: &dyn Action, cx: &mut App) {
    // 原生菜单回调可能仍在窗口派发栈内，先退出当前事件再读取或更新窗口。
    let action = action.boxed_clone();
    cx.defer(move |cx| dispatch_menu_action_after_event(action.as_ref(), cx));
}

fn dispatch_menu_action_after_event(action: &dyn Action, cx: &mut App) {
    #[cfg(target_os = "macos")]
    if action.as_any().is::<CreateDesktopShortcut>() {
        request_desktop_shortcut(cx);
        return;
    }

    if let Some(handler) = editor_menu_handler(action) {
        if with_active_editor(cx, handler).is_none() {
            if action.as_any().is::<NewDocument>() {
                let editor = open_editor_window(cx, String::new(), None);
                if let Err(error) = editor.update(cx, |editor, window, cx| editor.new_workspace_document(window, cx)) {
                    eprintln!("新建文档失败：{error}");
                }
            } else {
                eprintln!("无法派发编辑器菜单动作：活动窗口不可用");
            }
        }
        return;
    }
    if action.as_any().is::<NewWindow>() {
        open_editor_window(cx, String::new(), None);
    } else if action.as_any().is::<OpenFile>() {
        prompt_and_open_files(cx);
    } else if action.as_any().is::<OpenFolder>() {
        prompt_and_open_folder(cx);
    } else if action.as_any().is::<OpenCommandPalette>() {
        let _ = with_active_editor(cx, |editor, window, cx| {
            editor.toggle_command_palette(window, cx);
        });
    } else if action.as_any().is::<ToggleViewMode>() {
        let _ = with_active_editor(cx, |editor, _, cx| editor.toggle_view_mode_from_ui(cx));
    } else if action.as_any().is::<ToggleFocusMode>() {
        let _ = with_active_editor(cx, |editor, _, cx| editor.toggle_focus_mode(cx));
    } else if action.as_any().is::<ToggleTypewriterMode>() {
        let _ = with_active_editor(cx, |editor, _, cx| editor.toggle_typewriter_mode(cx));
    } else if action.as_any().is::<ToggleVimMode>() {
        // 与 dispatch.rs 的窗内链同规：原生菜单/命令面板落这条全局链，
        // 缺分支就是「点了没反应」（守卫测试结构性看不见）。
        let _ = with_active_editor(cx, |editor, window, cx| editor.toggle_vim_mode(window, cx));
    } else if action.as_any().is::<CloseTab>() {
        // CloseTab 的常驻处理者挂在编辑器组节点上：焦点不在该子树内时
        // （窗口刚开、侧栏输入框）只有这条链能接到。
        let _ = with_active_editor(cx, |editor, window, cx| editor.close_active_tab(window, cx));
    } else if action.as_any().is::<FindInDocument>() {
        let _ = with_active_editor(cx, |editor, _, cx| editor.open_document_find(cx));
    } else if action.as_any().is::<FindNextMatch>() {
        let _ = with_active_editor(cx, |editor, window, cx| {
            editor.advance_search_match(false, window, cx)
        });
    } else if action.as_any().is::<FindPreviousMatch>() {
        let _ = with_active_editor(cx, |editor, window, cx| {
            editor.advance_search_match(true, window, cx)
        });
    } else if action.as_any().is::<OpenPreferences>() {
        open_preferences_window(cx);
    } else if let Some(action) = action.as_any().downcast_ref::<OpenRecentFile>() {
        open_recent_file(cx, PathBuf::from(&action.path));
    } else if action.as_any().is::<NoRecentFiles>() {
    } else if action.as_any().is::<AddLanguageConfig>() {
        prompt_and_import_language_config(cx);
    } else if action.as_any().is::<AddThemeConfig>() {
        prompt_and_import_theme_config(cx);
    } else if action.as_any().is::<SaveDocument>() {
        let _ = with_active_editor(cx, |editor, window, cx| editor.save_document(window, cx));
    } else if action.as_any().is::<SaveDocumentAs>() {
        let _ = with_active_editor(cx, |editor, window, cx| editor.save_document_as(window, cx));
    } else if action.as_any().is::<ExportHtml>() {
        let _ = with_active_editor(cx, |editor, window, cx| {
            editor.export_document_via_prompt(ExportFormat::Html, window, cx)
        });
    } else if action.as_any().is::<ExportPdf>() {
        let _ = with_active_editor(cx, |editor, window, cx| {
            editor.export_document_via_prompt(ExportFormat::Pdf, window, cx)
        });
    } else if action.as_any().is::<ExportPng>() {
        let _ = with_active_editor(cx, |editor, window, cx| {
            editor.export_document_via_prompt(ExportFormat::Png, window, cx)
        });
    } else if action.as_any().is::<PrintDocument>() {
        let _ = with_active_editor(cx, |editor, window, cx| {
            print_document(editor, window, cx);
        });
    } else if let Some(action) = action.as_any().downcast_ref::<SelectTheme>() {
        match apply_configured_theme(cx, &action.theme_id) {
            Ok(changed) => {
                if changed {
                    install_menus(cx);
                    cx.refresh_windows();
                }
            }
            Err(err) => {
                let title = cx
                    .global::<I18nManager>()
                    .strings()
                    .preferences_save_failed_title
                    .clone();
                show_window_prompt(cx.active_window(), &title, &err.to_string(), cx);
            }
        }
    } else if let Some(action) = action.as_any().downcast_ref::<SelectLanguage>() {
        match apply_configured_language(cx, &action.language_id) {
            Ok(changed) => {
                if changed {
                    install_menus(cx);
                    cx.refresh_windows();
                }
            }
            Err(err) => {
                let title = cx
                    .global::<I18nManager>()
                    .strings()
                    .preferences_save_failed_title
                    .clone();
                show_window_prompt(cx.active_window(), &title, &err.to_string(), cx);
            }
        }
    } else if action.as_any().is::<CheckForUpdates>() {
        request_update_check_on_active_editor(cx);
    } else if action.as_any().is::<ShowAbout>() {
        show_info_dialog_on_active_editor(cx, InfoDialogKind::About);
    } else if action.as_any().is::<InstallCliTool>() {
        install_cli_tool(cx);
    } else if action.as_any().is::<UninstallCliTool>() {
        uninstall_cli_tool(cx);
    } else if action.as_any().is::<ToggleSidebar>() {
        let _ = with_active_editor(cx, |editor, window, cx| {
            editor.toggle_workspace_drawer(window, cx);
        });
    } else if action.as_any().is::<ToggleFullscreen>() {
        let _ = with_active_editor(cx, |_editor, window, _cx| {
            window.toggle_fullscreen();
            window.refresh();
        });
    } else if action.as_any().is::<ZoomIn>() {
        let _ = with_active_editor(cx, |editor, _window, cx| editor.zoom_by(10, cx));
    } else if action.as_any().is::<ZoomOut>() {
        let _ = with_active_editor(cx, |editor, _window, cx| editor.zoom_by(-10, cx));
    } else if action.as_any().is::<ZoomReset>() {
        let _ = with_active_editor(cx, |editor, _window, cx| editor.zoom_reset(cx));
    } else if action.as_any().is::<QuitApplication>() {
        request_quit_application(cx);
    } else if action.as_any().is::<CloseWindow>() {
        request_close_current_editor_window(cx);
    }
}

mod build_menus;
mod command_menus;
mod dispatch;
pub(crate) use dispatch::dispatch_menu_action_for_editor;

pub(super) use build_menus::*;
// test-only re-export (build_menus tests alias it)
#[cfg(test)]
pub(crate) use build_menus::build_menus as build_menus_impl;
pub(crate) use build_menus::init;

#[cfg(test)]
mod tests;

