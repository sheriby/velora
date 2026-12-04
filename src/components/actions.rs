//! Action definitions and key bindings for both block editing and app-level
//! window/menu commands.
//!
//! Text-editing actions are scoped to the `"BlockEditor"` key context on each
//! block. Window and menu commands use global bindings so they remain
//! available even when focus is on non-block UI such as dialogs or buttons.

use std::any::TypeId;
use std::collections::{BTreeMap, BTreeSet};

use gpui::*;
use schemars::JsonSchema;
use serde::Deserialize;

actions!(
    velora,
    [
        Newline,
        DeleteBack,
        Delete,
        WordDeleteBack,
        WordDeleteForward,
        FocusPrev,
        FocusNext,
        MoveLeft,
        MoveRight,
        WordMoveLeft,
        WordMoveRight,
        Home,
        End,
        BlockUp,
        BlockDown,
        PageUp,
        PageDown,
        JumpToTop,
        JumpToBottom,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        WordSelectLeft,
        WordSelectRight,
        SelectHome,
        SelectEnd,
        SelectAll,
        SelectDocument,
        Copy,
        Cut,
        Paste,
        PasteAsPlainText,
        CopyAsPlainText,
        CopyAsMarkdown,
        Undo,
        Redo,
        BoldSelection,
        ItalicSelection,
        UnderlineSelection,
        CodeSelection,
        StrikethroughSelection,
        HighlightSelection,
        SuperscriptSelection,
        SubscriptSelection,
        ClearFormatSelection,
        LinkSelection,
        InsertImage,
        Heading1,
        Heading2,
        Heading3,
        Heading4,
        Heading5,
        Heading6,
        ParagraphText,
        QuoteBlock,
        BulletListBlock,
        NumberedListBlock,
        CodeFenceBlock,
        InsertMathBlock,
        InsertTable,
        IndentBlock,
        OutdentBlock,
        ExitCodeBlock,
        SaveDocument,
        FormatDocument,
        NewDocument,
        NewWindow,
        OpenFile,
        OpenFolder,
        OpenPreferences,
        NoRecentFiles,
        SaveDocumentAs,
        FileHistory,
        ExportHtml,
        ExportPdf,
        ExportPng,
        PrintDocument,
        AddLanguageConfig,
        AddThemeConfig,
        QuitApplication,
        CloseTab,
        SplitEditorLeft,
        SplitEditorRight,
        SplitEditorUp,
        SplitEditorDown,

        CloseWindow,
        CheckForUpdates,
        #[cfg(target_os = "macos")]
        CreateDesktopShortcut,
        ShowAbout,
        InstallCliTool,
        UninstallCliTool,
        DismissTransientUi,
        ToggleViewMode,
        ToggleReadingMode,
        ToggleFocusMode,
        ToggleVimMode,
        ToggleTypewriterMode,
        FindInDocument,
        FindNextMatch,
        FindPreviousMatch,
        QuickOpen,
        OpenCommandPalette,
        OpenAiAssistant,
        ToggleAiSidebar,
        AiPolish,
        AiTranslate,
        AiSummarize,
        AiExplain,
        AiExpand,
        CursorHistoryBack,
        CursorHistoryForward,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        ToggleSidebar,
        ToggleFullscreen,
    ]
);

/// Selects a theme from the app-level theme registry.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, gpui::Action)]
#[action(namespace = velora)]
#[serde(deny_unknown_fields)]
pub struct SelectTheme {
    /// Stable theme id from the built-in theme catalog.
    pub theme_id: String,
}

/// Selects a UI language from the app-level language registry.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, gpui::Action)]
#[action(namespace = velora)]
#[serde(deny_unknown_fields)]
pub struct SelectLanguage {
    /// Stable language id from the built-in language catalog.
    pub language_id: String,
}

/// Switches to the Nth document tab (1-based; ⌘1-⌘9, roadmap E5). Not part
/// of the user-customizable shortcut table.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, gpui::Action)]
#[action(namespace = velora)]
#[serde(deny_unknown_fields)]
pub struct SelectTabIndex {
    /// 1-based tab position from the left.
    pub index: u8,
}

/// Opens a previously recorded Markdown file path.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, gpui::Action)]
#[action(namespace = velora)]
#[serde(deny_unknown_fields)]
pub struct OpenRecentFile {
    /// Path stored in the recent-file history.
    pub path: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum ShortcutCategory {
    File,
    Edit,
    Navigation,
    Formatting,
    Block,
    Other,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum ShortcutCommand {
    Newline,
    DeleteBack,
    Delete,
    WordDeleteBack,
    WordDeleteForward,
    FocusPrev,
    FocusNext,
    MoveLeft,
    MoveRight,
    WordMoveLeft,
    WordMoveRight,
    Home,
    End,
    BlockUp,
    BlockDown,
    PageUp,
    PageDown,
    JumpToTop,
    JumpToBottom,
    SelectLeft,
    SelectRight,
    SelectUp,
    SelectDown,
    WordSelectLeft,
    WordSelectRight,
    SelectHome,
    SelectEnd,
    SelectAll,
    SelectDocument,
    Copy,
    Cut,
    Paste,
    PasteAsPlainText,
    CopyAsMarkdown,
    CopyAsPlainText,
    Undo,
    Redo,
    BoldSelection,
    ItalicSelection,
    UnderlineSelection,
    CodeSelection,
    StrikethroughSelection,
    SuperscriptSelection,
    SubscriptSelection,
    HighlightSelection,
    ClearFormatSelection,
    LinkSelection,
    InsertImage,
    Heading1,
    Heading2,
    Heading3,
    Heading4,
    Heading5,
    Heading6,
    ParagraphText,
    QuoteBlock,
    BulletListBlock,
    NumberedListBlock,
    CodeFenceBlock,
    InsertMathBlock,
    InsertTable,
    IndentBlock,
    OutdentBlock,
    ExitCodeBlock,
    SaveDocument,
    SaveDocumentAs,
    FormatDocument,
    FileHistory,
    PrintDocument,
    NewDocument,
    NewWindow,
    OpenFile,
    QuitApplication,
    CloseTab,
    SplitEditorLeft,
    SplitEditorRight,
    SplitEditorUp,
    SplitEditorDown,
    CloseWindow,
    DismissTransientUi,
    ToggleViewMode,
    ToggleReadingMode,
    FindInDocument,
    FindNextMatch,
    FindPreviousMatch,
    OpenAiAssistant,
    ToggleAiSidebar,
    AiPolish,
    AiTranslate,
    AiSummarize,
    AiExplain,
    AiExpand,
    ToggleSidebar,
    ToggleFullscreen,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ShortcutDefinition {
    pub(crate) command: ShortcutCommand,
    pub(crate) id: &'static str,
    pub(crate) category: ShortcutCategory,
    pub(crate) default_keys: &'static [&'static str],
    pub(crate) context: Option<&'static str>,
}

const BLOCK_CONTEXT: Option<&str> = Some("BlockEditor");
const SELECT_ALL_ID: &str = "select_all";
const SELECT_DOCUMENT_ID: &str = "select_document";
const LEGACY_SELECT_ALL_IDS: &[&str] = &[
    "select_all_source_text",
    "select_focused_block_text_rendered",
];

// On macOS cmd-q is the system quit shortcut; Windows/Linux use Alt+F4 (OS-handled).
#[cfg(target_os = "macos")]
const QUIT_APPLICATION_DEFAULT_KEYS: &[&str] = &["cmd-q"];
#[cfg(not(target_os = "macos"))]
const QUIT_APPLICATION_DEFAULT_KEYS: &[&str] = &[];

// cmd-w 让给「关闭标签页」；macOS 关窗退到 cmd-shift-w（与 VS Code 一致），
// 非 macOS 关窗照旧吃 OS 的 Ctrl+Q。
#[cfg(target_os = "macos")]
const CLOSE_WINDOW_DEFAULT_KEYS: &[&str] = &["cmd-shift-w"];
#[cfg(not(target_os = "macos"))]
const CLOSE_WINDOW_DEFAULT_KEYS: &[&str] = &["ctrl-q"];

/// 关闭当前标签页。浏览器/编辑器里 Ctrl+W 的肌肉记忆，各平台一致。
#[cfg(target_os = "macos")]
const CLOSE_TAB_DEFAULT_KEYS: &[&str] = &["cmd-w"];
#[cfg(not(target_os = "macos"))]
const CLOSE_TAB_DEFAULT_KEYS: &[&str] = &["ctrl-w"];

const SHORTCUT_DEFINITIONS: &[ShortcutDefinition] = &[
    ShortcutDefinition {
        command: ShortcutCommand::Newline,
        id: "newline",
        category: ShortcutCategory::Block,
        default_keys: &["enter"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::DeleteBack,
        id: "delete_back",
        category: ShortcutCategory::Edit,
        default_keys: &["backspace"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::Delete,
        id: "delete",
        category: ShortcutCategory::Edit,
        default_keys: &["delete"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::WordDeleteBack,
        id: "word_delete_back",
        category: ShortcutCategory::Edit,
        default_keys: &["ctrl-backspace", "alt-backspace"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::WordDeleteForward,
        id: "word_delete_forward",
        category: ShortcutCategory::Edit,
        default_keys: &["ctrl-delete", "alt-delete"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::FocusPrev,
        id: "focus_prev",
        category: ShortcutCategory::Navigation,
        default_keys: &["up"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::FocusNext,
        id: "focus_next",
        category: ShortcutCategory::Navigation,
        default_keys: &["down"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::MoveLeft,
        id: "move_left",
        category: ShortcutCategory::Navigation,
        default_keys: &["left"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::MoveRight,
        id: "move_right",
        category: ShortcutCategory::Navigation,
        default_keys: &["right"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::WordMoveLeft,
        id: "word_move_left",
        category: ShortcutCategory::Navigation,
        default_keys: &["ctrl-left", "alt-left"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::WordMoveRight,
        id: "word_move_right",
        category: ShortcutCategory::Navigation,
        default_keys: &["ctrl-right", "alt-right"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::Home,
        id: "home",
        category: ShortcutCategory::Navigation,
        default_keys: &["home"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::End,
        id: "end",
        category: ShortcutCategory::Navigation,
        default_keys: &["end"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::BlockUp,
        id: "block_up",
        category: ShortcutCategory::Navigation,
        default_keys: &["ctrl-up", "alt-up"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::BlockDown,
        id: "block_down",
        category: ShortcutCategory::Navigation,
        default_keys: &["ctrl-down", "alt-down"],
        context: BLOCK_CONTEXT,
    },
    // Page scroll and document jumps operate on the editor viewport rather than
    // a single block, so they use global bindings (no context) and stay active
    // in both Rendered and Source mode.
    ShortcutDefinition {
        command: ShortcutCommand::PageUp,
        id: "page_up",
        category: ShortcutCategory::Navigation,
        default_keys: &["pageup"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::PageDown,
        id: "page_down",
        category: ShortcutCategory::Navigation,
        default_keys: &["pagedown"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::JumpToTop,
        id: "jump_to_top",
        category: ShortcutCategory::Navigation,
        default_keys: &["ctrl-home", "cmd-up"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::JumpToBottom,
        id: "jump_to_bottom",
        category: ShortcutCategory::Navigation,
        default_keys: &["ctrl-end", "cmd-down"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::SelectLeft,
        id: "select_left",
        category: ShortcutCategory::Navigation,
        default_keys: &["shift-left"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::SelectRight,
        id: "select_right",
        category: ShortcutCategory::Navigation,
        default_keys: &["shift-right"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::SelectUp,
        id: "select_up",
        category: ShortcutCategory::Navigation,
        default_keys: &["shift-up"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::SelectDown,
        id: "select_down",
        category: ShortcutCategory::Navigation,
        default_keys: &["shift-down"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::WordSelectLeft,
        id: "word_select_left",
        category: ShortcutCategory::Navigation,
        default_keys: &["ctrl-shift-left", "alt-shift-left"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::WordSelectRight,
        id: "word_select_right",
        category: ShortcutCategory::Navigation,
        default_keys: &["ctrl-shift-right", "alt-shift-right"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::SelectHome,
        id: "select_home",
        category: ShortcutCategory::Navigation,
        default_keys: &["shift-home"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::SelectEnd,
        id: "select_end",
        category: ShortcutCategory::Navigation,
        default_keys: &["shift-end"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::SelectAll,
        id: SELECT_ALL_ID,
        category: ShortcutCategory::Edit,
        default_keys: &["cmd-a", "ctrl-a"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        // 「选择全文」一步就选整篇，不吃 `SelectAll` 那条 750ms 的按压计时。
        //
        // 档位留空（全局）而不是 `BlockEditor`：用户把「全选」那颗 ⌘A 改到 `ctrl-shift-a`
        // 是受支持的写法（见 `select_all_shortcut_can_be_customized`），两条命令挤在同一
        // 档位里就会撞车，撞车的结果是**用户的自定义被退回默认键**。留全局档位：块焦点
        // 上那颗键仍归「全选」的改法，焦点不在块上（刚切完标签、焦点在侧栏）也按得动。
        command: ShortcutCommand::SelectDocument,
        id: SELECT_DOCUMENT_ID,
        category: ShortcutCategory::Edit,
        default_keys: &["cmd-shift-a", "ctrl-shift-a"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::Copy,
        id: "copy",
        category: ShortcutCategory::Edit,
        default_keys: &["cmd-c", "ctrl-c"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::Cut,
        id: "cut",
        category: ShortcutCategory::Edit,
        default_keys: &["cmd-x", "ctrl-x"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::Paste,
        id: "paste",
        category: ShortcutCategory::Edit,
        default_keys: &["cmd-v", "ctrl-v"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::PasteAsPlainText,
        id: "paste_as_plain_text",
        category: ShortcutCategory::Edit,
        default_keys: &["cmd-shift-v", "ctrl-shift-v"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::CopyAsMarkdown,
        id: "copy_as_markdown",
        category: ShortcutCategory::Edit,
        default_keys: &["cmd-shift-m", "ctrl-shift-m"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::CopyAsPlainText,
        id: "copy_as_plain_text",
        category: ShortcutCategory::Edit,
        default_keys: &[],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::Undo,
        id: "undo",
        category: ShortcutCategory::Edit,
        default_keys: &["cmd-z", "ctrl-z"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::Redo,
        id: "redo",
        category: ShortcutCategory::Edit,
        default_keys: &["cmd-shift-z", "ctrl-y"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::BoldSelection,
        id: "bold_selection",
        category: ShortcutCategory::Formatting,
        default_keys: &["cmd-b", "ctrl-b"],
        // 不设上下文（与 cmd-p 这些全局键同档）：这颗键在空选区时兼作侧栏开关
        // （`Editor::on_bold_capture`），焦点不在任何块上时也得匹配得到。
        // 有选区时仍是加粗，块有焦点的那条路径不变。
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::ItalicSelection,
        id: "italic_selection",
        category: ShortcutCategory::Formatting,
        default_keys: &["cmd-i", "ctrl-i"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::UnderlineSelection,
        id: "underline_selection",
        category: ShortcutCategory::Formatting,
        default_keys: &["cmd-u", "ctrl-u"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::CodeSelection,
        id: "code_selection",
        category: ShortcutCategory::Formatting,
        default_keys: &["cmd-`", "ctrl-`"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::StrikethroughSelection,
        id: "strikethrough_selection",
        category: ShortcutCategory::Formatting,
        default_keys: &["cmd-shift-x", "ctrl-shift-x"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::SuperscriptSelection,
        id: "superscript_selection",
        category: ShortcutCategory::Formatting,
        default_keys: &["cmd-shift-=", "ctrl-shift-="],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::SubscriptSelection,
        id: "subscript_selection",
        category: ShortcutCategory::Formatting,
        default_keys: &["cmd-shift--", "ctrl-shift--"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::HighlightSelection,
        id: "highlight_selection",
        category: ShortcutCategory::Formatting,
        default_keys: &["cmd-shift-h", "ctrl-shift-h"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::ClearFormatSelection,
        id: "clear_format_selection",
        category: ShortcutCategory::Formatting,
        default_keys: &["cmd-alt-\\", "ctrl-alt-\\"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::LinkSelection,
        id: "link_selection",
        category: ShortcutCategory::Formatting,
        default_keys: &["cmd-k", "ctrl-k"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::InsertImage,
        id: "insert_image",
        category: ShortcutCategory::Formatting,
        default_keys: &["cmd-shift-i", "ctrl-shift-i"],
        context: BLOCK_CONTEXT,
    },
    // 段落族对齐 Typora（issue #15）：mac 列 ⌘ 系、Windows 列 Ctrl 系，
    // 两列差异大的命令把两种形式都列进同一份键位（引用/列表/代码块/表格/数学）。
    // 标题的 ⌘1-6 让切标签让位到 ⌘⌥1-9（固定绑定），⌘0 让缩放重置让位到 ⌘⌥0。
    ShortcutDefinition {
        command: ShortcutCommand::Heading1,
        id: "heading_1",
        category: ShortcutCategory::Block,
        default_keys: &["cmd-1", "ctrl-1"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::Heading2,
        id: "heading_2",
        category: ShortcutCategory::Block,
        default_keys: &["cmd-2", "ctrl-2"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::Heading3,
        id: "heading_3",
        category: ShortcutCategory::Block,
        default_keys: &["cmd-3", "ctrl-3"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::Heading4,
        id: "heading_4",
        category: ShortcutCategory::Block,
        default_keys: &["cmd-4", "ctrl-4"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::Heading5,
        id: "heading_5",
        category: ShortcutCategory::Block,
        default_keys: &["cmd-5", "ctrl-5"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::Heading6,
        id: "heading_6",
        category: ShortcutCategory::Block,
        default_keys: &["cmd-6", "ctrl-6"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::ParagraphText,
        id: "normal_text",
        category: ShortcutCategory::Block,
        default_keys: &["cmd-0", "ctrl-0"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::QuoteBlock,
        id: "quote_block",
        category: ShortcutCategory::Block,
        default_keys: &["cmd-alt-q", "ctrl-shift-q"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::BulletListBlock,
        id: "bullet_list_block",
        category: ShortcutCategory::Block,
        default_keys: &["cmd-alt-u", "ctrl-shift-]"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::NumberedListBlock,
        id: "numbered_list_block",
        category: ShortcutCategory::Block,
        default_keys: &["cmd-alt-o", "ctrl-shift-["],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::CodeFenceBlock,
        id: "code_fence_block",
        category: ShortcutCategory::Block,
        default_keys: &["cmd-alt-c", "ctrl-shift-k"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::InsertTable,
        id: "insert_table",
        category: ShortcutCategory::Block,
        default_keys: &["cmd-alt-t", "ctrl-t"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::InsertMathBlock,
        id: "insert_math_block",
        category: ShortcutCategory::Block,
        default_keys: &["cmd-alt-b", "ctrl-shift-m"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::IndentBlock,
        id: "indent_block",
        category: ShortcutCategory::Block,
        default_keys: &["tab"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::OutdentBlock,
        id: "outdent_block",
        category: ShortcutCategory::Block,
        default_keys: &["shift-tab"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::ExitCodeBlock,
        id: "exit_code_block",
        category: ShortcutCategory::Block,
        default_keys: &["cmd-enter", "ctrl-enter"],
        context: BLOCK_CONTEXT,
    },
    ShortcutDefinition {
        command: ShortcutCommand::SaveDocument,
        id: "save_document",
        category: ShortcutCategory::File,
        default_keys: &["cmd-s", "ctrl-s"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::FileHistory,
        id: "file_history",
        category: ShortcutCategory::File,
        default_keys: &["cmd-alt-h", "ctrl-alt-h"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::SaveDocumentAs,
        id: "save_document_as",
        category: ShortcutCategory::File,
        default_keys: &["cmd-shift-s", "ctrl-shift-s"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::FormatDocument,
        id: "format_document",
        category: ShortcutCategory::File,
        default_keys: &["cmd-shift-l", "ctrl-shift-l"],
        context: None,
    },
    ShortcutDefinition {
        // ⌘P 已用于快速打开（QuickOpen），打印使用 ⌥⌘P。
        command: ShortcutCommand::PrintDocument,
        id: "print_document",
        category: ShortcutCategory::File,
        default_keys: &["alt-cmd-p", "ctrl-alt-p"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::NewDocument,
        id: "new_document",
        category: ShortcutCategory::File,
        default_keys: &["cmd-n", "ctrl-n"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::NewWindow,
        id: "new_window",
        category: ShortcutCategory::File,
        default_keys: &["cmd-shift-n", "ctrl-shift-n"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::OpenFile,
        id: "open_file",
        category: ShortcutCategory::File,
        default_keys: &["cmd-o", "ctrl-o"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::QuitApplication,
        id: "quit_application",
        category: ShortcutCategory::File,
        default_keys: QUIT_APPLICATION_DEFAULT_KEYS,
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::SplitEditorLeft,
        id: "split_editor_left",
        category: ShortcutCategory::Other,
        default_keys: &[],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::SplitEditorRight,
        id: "split_editor_right",
        category: ShortcutCategory::Other,
        default_keys: &["cmd-\\", "ctrl-\\"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::SplitEditorUp,
        id: "split_editor_up",
        category: ShortcutCategory::Other,
        default_keys: &[],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::SplitEditorDown,
        id: "split_editor_down",
        category: ShortcutCategory::Other,
        default_keys: &["cmd-alt-shift-\\", "ctrl-alt-shift-\\"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::CloseTab,
        id: "close_tab",
        category: ShortcutCategory::File,
        default_keys: CLOSE_TAB_DEFAULT_KEYS,
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::CloseWindow,
        id: "close_window",
        category: ShortcutCategory::File,
        default_keys: CLOSE_WINDOW_DEFAULT_KEYS,
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::DismissTransientUi,
        id: "dismiss_transient_ui",
        category: ShortcutCategory::Other,
        default_keys: &["escape"],
        // 无上下文绑定与最深层同级，会覆盖 Kit 菜单自己的取消动作。
        context: Some("VeloraEditor"),
    },
    ShortcutDefinition {
        command: ShortcutCommand::ToggleViewMode,
        id: "toggle_view_mode",
        category: ShortcutCategory::Navigation,
        default_keys: &["ctrl-tab", "cmd-tab"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::ToggleReadingMode,
        id: "toggle_reading_mode",
        category: ShortcutCategory::Navigation,
        default_keys: &["cmd-shift-r", "ctrl-shift-r"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::FindInDocument,
        id: "find_in_document",
        category: ShortcutCategory::Navigation,
        default_keys: &["cmd-f", "ctrl-f"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::AiPolish,
        id: "ai_polish",
        category: ShortcutCategory::Edit,
        default_keys: &[],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::AiTranslate,
        id: "ai_translate",
        category: ShortcutCategory::Edit,
        default_keys: &[],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::AiSummarize,
        id: "ai_summarize",
        category: ShortcutCategory::Edit,
        default_keys: &[],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::AiExplain,
        id: "ai_explain",
        category: ShortcutCategory::Edit,
        default_keys: &[],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::AiExpand,
        id: "ai_expand",
        category: ShortcutCategory::Edit,
        default_keys: &[],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::ToggleAiSidebar,
        id: "ai_sidebar",
        category: ShortcutCategory::Navigation,
        default_keys: &[],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::OpenAiAssistant,
        id: "open_ai_assistant",
        category: ShortcutCategory::Edit,
        default_keys: &["cmd-j", "ctrl-j"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::FindNextMatch,
        id: "find_next_match",
        category: ShortcutCategory::Navigation,
        default_keys: &["cmd-g", "ctrl-g", "f3"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::FindPreviousMatch,
        id: "find_previous_match",
        category: ShortcutCategory::Navigation,
        default_keys: &["cmd-shift-g", "ctrl-shift-g", "shift-f3"],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::ToggleSidebar,
        id: "toggle_sidebar",
        category: ShortcutCategory::Navigation,
        // 不设默认键位：`ctrl-w` 在 Unix/Emacs 里是「删除前一个词」、在浏览器里是
        // 「关标签」，误按就把侧边栏收起来。现在的入口是「视图 → 切换侧边栏」
        // 与空选区时的 cmd/ctrl-b（见 `Editor::on_bold_capture`）。
        default_keys: &[],
        context: None,
    },
    ShortcutDefinition {
        command: ShortcutCommand::ToggleFullscreen,
        id: "toggle_fullscreen",
        category: ShortcutCategory::Navigation,
        default_keys: &["ctrl-cmd-f", "f11"],
        context: None,
    },
];

pub(crate) fn shortcut_definitions() -> &'static [ShortcutDefinition] {
    SHORTCUT_DEFINITIONS
}

pub(crate) fn normalize_shortcut_keys(keys: &[String]) -> Option<Vec<String>> {
    let mut seen = BTreeSet::new();
    let mut normalized = Vec::new();
    for key in keys {
        let parsed = Keystroke::parse(key.trim()).ok()?;
        if parsed.is_ime_in_progress() {
            return None;
        }
        let key = parsed.unparse();
        if seen.insert(key.clone()) {
            normalized.push(key);
        }
    }
    (!normalized.is_empty()).then_some(normalized)
}

fn default_keys(definition: ShortcutDefinition) -> Vec<String> {
    definition
        .default_keys
        .iter()
        .map(|key| key.to_string())
        .collect()
}

/// Legacy preference keys that should feed a modern shortcut definition.
///
/// Select-all used to be represented by separate source/rendered commands. The
/// editor now cycles those behaviors through one action, so old preferences map
/// forward to `select_all` instead of being silently discarded on load.
fn legacy_shortcut_ids(definition: ShortcutDefinition) -> &'static [&'static str] {
    match definition.command {
        ShortcutCommand::SelectAll => LEGACY_SELECT_ALL_IDS,
        _ => &[],
    }
}

/// Reads a user shortcut override, preferring the current id before aliases.
fn configured_shortcut_keys(
    definition: ShortcutDefinition,
    config: &BTreeMap<String, Vec<String>>,
) -> Option<Vec<String>> {
    config
        .get(definition.id)
        .and_then(|keys| normalize_shortcut_keys(keys))
        .or_else(|| {
            legacy_shortcut_ids(definition).iter().find_map(|id| {
                config
                    .get(*id)
                    .and_then(|keys| normalize_shortcut_keys(keys))
            })
        })
}

fn shortcuts_conflict(
    left: ShortcutDefinition,
    left_keys: &[String],
    right: ShortcutDefinition,
    right_keys: &[String],
) -> bool {
    left.context == right.context && left_keys.iter().any(|key| right_keys.contains(key))
}

pub(crate) fn normalize_shortcut_config(
    config: &BTreeMap<String, Vec<String>>,
) -> BTreeMap<String, Vec<String>> {
    let mut effective: BTreeMap<&'static str, (bool, Vec<String>)> = BTreeMap::new();
    for definition in SHORTCUT_DEFINITIONS {
        let custom = configured_shortcut_keys(*definition, config);
        effective.insert(
            definition.id,
            match custom {
                Some(keys) if keys != default_keys(*definition) => (true, keys),
                _ => (false, default_keys(*definition)),
            },
        );
    }

    loop {
        let mut conflicted = BTreeSet::new();
        for (index, left) in SHORTCUT_DEFINITIONS.iter().enumerate() {
            let (left_custom, left_keys) = effective.get(left.id).expect("known shortcut");
            for right in SHORTCUT_DEFINITIONS.iter().skip(index + 1) {
                let (right_custom, right_keys) = effective.get(right.id).expect("known shortcut");
                if shortcuts_conflict(*left, left_keys, *right, right_keys) {
                    if *left_custom {
                        conflicted.insert(left.id);
                    }
                    if *right_custom {
                        conflicted.insert(right.id);
                    }
                }
            }
        }

        if conflicted.is_empty() {
            break;
        }

        for id in conflicted {
            if let Some(definition) = SHORTCUT_DEFINITIONS
                .iter()
                .find(|definition| definition.id == id)
            {
                effective.insert(definition.id, (false, default_keys(*definition)));
            }
        }
    }

    effective
        .into_iter()
        .filter_map(|(id, (custom, keys))| custom.then_some((id.to_string(), keys)))
        .collect()
}

pub(crate) fn resolved_shortcut_keys(
    config: &BTreeMap<String, Vec<String>>,
    command: ShortcutCommand,
) -> Vec<String> {
    let normalized = normalize_shortcut_config(config);
    let definition = SHORTCUT_DEFINITIONS
        .iter()
        .find(|definition| definition.command == command)
        .expect("known shortcut command");
    normalized
        .get(definition.id)
        .cloned()
        .unwrap_or_else(|| default_keys(*definition))
}

pub(crate) fn shortcut_conflict_for(
    command: ShortcutCommand,
    proposed_keys: &[String],
    config: &BTreeMap<String, Vec<String>>,
) -> Option<ShortcutDefinition> {
    let definition = SHORTCUT_DEFINITIONS
        .iter()
        .find(|definition| definition.command == command)?;
    let proposed_keys = normalize_shortcut_keys(proposed_keys)?;
    for other in SHORTCUT_DEFINITIONS
        .iter()
        .filter(|other| other.command != command)
    {
        let other_keys = resolved_shortcut_keys(config, other.command);
        if shortcuts_conflict(*definition, &proposed_keys, *other, &other_keys) {
            return Some(*other);
        }
    }
    None
}

fn key_binding_for(
    command: ShortcutCommand,
    key: &str,
    context: Option<&'static str>,
) -> KeyBinding {
    match command {
        ShortcutCommand::Newline => KeyBinding::new(key, Newline, context),
        ShortcutCommand::DeleteBack => KeyBinding::new(key, DeleteBack, context),
        ShortcutCommand::Delete => KeyBinding::new(key, Delete, context),
        ShortcutCommand::WordDeleteBack => KeyBinding::new(key, WordDeleteBack, context),
        ShortcutCommand::WordDeleteForward => KeyBinding::new(key, WordDeleteForward, context),
        ShortcutCommand::FocusPrev => KeyBinding::new(key, FocusPrev, context),
        ShortcutCommand::FocusNext => KeyBinding::new(key, FocusNext, context),
        ShortcutCommand::MoveLeft => KeyBinding::new(key, MoveLeft, context),
        ShortcutCommand::MoveRight => KeyBinding::new(key, MoveRight, context),
        ShortcutCommand::WordMoveLeft => KeyBinding::new(key, WordMoveLeft, context),
        ShortcutCommand::WordMoveRight => KeyBinding::new(key, WordMoveRight, context),
        ShortcutCommand::Home => KeyBinding::new(key, Home, context),
        ShortcutCommand::End => KeyBinding::new(key, End, context),
        ShortcutCommand::BlockUp => KeyBinding::new(key, BlockUp, context),
        ShortcutCommand::BlockDown => KeyBinding::new(key, BlockDown, context),
        ShortcutCommand::PageUp => KeyBinding::new(key, PageUp, context),
        ShortcutCommand::PageDown => KeyBinding::new(key, PageDown, context),
        ShortcutCommand::JumpToTop => KeyBinding::new(key, JumpToTop, context),
        ShortcutCommand::JumpToBottom => KeyBinding::new(key, JumpToBottom, context),
        ShortcutCommand::SelectLeft => KeyBinding::new(key, SelectLeft, context),
        ShortcutCommand::SelectRight => KeyBinding::new(key, SelectRight, context),
        ShortcutCommand::SelectUp => KeyBinding::new(key, SelectUp, context),
        ShortcutCommand::SelectDown => KeyBinding::new(key, SelectDown, context),
        ShortcutCommand::WordSelectLeft => KeyBinding::new(key, WordSelectLeft, context),
        ShortcutCommand::WordSelectRight => KeyBinding::new(key, WordSelectRight, context),
        ShortcutCommand::SelectHome => KeyBinding::new(key, SelectHome, context),
        ShortcutCommand::SelectEnd => KeyBinding::new(key, SelectEnd, context),
        ShortcutCommand::SelectAll => KeyBinding::new(key, SelectAll, context),
        ShortcutCommand::SelectDocument => KeyBinding::new(key, SelectDocument, context),
        ShortcutCommand::Copy => KeyBinding::new(key, Copy, context),
        ShortcutCommand::Cut => KeyBinding::new(key, Cut, context),
        ShortcutCommand::Paste => KeyBinding::new(key, Paste, context),
        ShortcutCommand::PasteAsPlainText => KeyBinding::new(key, PasteAsPlainText, context),
        ShortcutCommand::CopyAsMarkdown => KeyBinding::new(key, CopyAsMarkdown, context),
        ShortcutCommand::CopyAsPlainText => KeyBinding::new(key, CopyAsPlainText, context),
        ShortcutCommand::Undo => KeyBinding::new(key, Undo, context),
        ShortcutCommand::Redo => KeyBinding::new(key, Redo, context),
        ShortcutCommand::BoldSelection => KeyBinding::new(key, BoldSelection, context),
        ShortcutCommand::ItalicSelection => KeyBinding::new(key, ItalicSelection, context),
        ShortcutCommand::UnderlineSelection => KeyBinding::new(key, UnderlineSelection, context),
        ShortcutCommand::CodeSelection => KeyBinding::new(key, CodeSelection, context),
        ShortcutCommand::StrikethroughSelection => {
            KeyBinding::new(key, StrikethroughSelection, context)
        }
        ShortcutCommand::SuperscriptSelection => {
            KeyBinding::new(key, SuperscriptSelection, context)
        }
        ShortcutCommand::SubscriptSelection => KeyBinding::new(key, SubscriptSelection, context),
        ShortcutCommand::HighlightSelection => KeyBinding::new(key, HighlightSelection, context),
        ShortcutCommand::ClearFormatSelection => {
            KeyBinding::new(key, ClearFormatSelection, context)
        }
        ShortcutCommand::LinkSelection => KeyBinding::new(key, LinkSelection, context),
        ShortcutCommand::InsertImage => KeyBinding::new(key, InsertImage, context),
        ShortcutCommand::Heading1 => KeyBinding::new(key, Heading1, context),
        ShortcutCommand::Heading2 => KeyBinding::new(key, Heading2, context),
        ShortcutCommand::Heading3 => KeyBinding::new(key, Heading3, context),
        ShortcutCommand::Heading4 => KeyBinding::new(key, Heading4, context),
        ShortcutCommand::Heading5 => KeyBinding::new(key, Heading5, context),
        ShortcutCommand::Heading6 => KeyBinding::new(key, Heading6, context),
        ShortcutCommand::ParagraphText => KeyBinding::new(key, ParagraphText, context),
        ShortcutCommand::QuoteBlock => KeyBinding::new(key, QuoteBlock, context),
        ShortcutCommand::BulletListBlock => KeyBinding::new(key, BulletListBlock, context),
        ShortcutCommand::NumberedListBlock => KeyBinding::new(key, NumberedListBlock, context),
        ShortcutCommand::CodeFenceBlock => KeyBinding::new(key, CodeFenceBlock, context),
        ShortcutCommand::InsertTable => KeyBinding::new(key, InsertTable, context),
        ShortcutCommand::InsertMathBlock => KeyBinding::new(key, InsertMathBlock, context),
        ShortcutCommand::IndentBlock => KeyBinding::new(key, IndentBlock, context),
        ShortcutCommand::OutdentBlock => KeyBinding::new(key, OutdentBlock, context),
        ShortcutCommand::ExitCodeBlock => KeyBinding::new(key, ExitCodeBlock, context),
        ShortcutCommand::SaveDocument => KeyBinding::new(key, SaveDocument, context),
        ShortcutCommand::SaveDocumentAs => KeyBinding::new(key, SaveDocumentAs, context),
        ShortcutCommand::FormatDocument => KeyBinding::new(key, FormatDocument, context),
        ShortcutCommand::FileHistory => KeyBinding::new(key, FileHistory, context),
        ShortcutCommand::PrintDocument => KeyBinding::new(key, PrintDocument, context),
        ShortcutCommand::NewDocument => KeyBinding::new(key, NewDocument, context),
        ShortcutCommand::NewWindow => KeyBinding::new(key, NewWindow, context),
        ShortcutCommand::OpenFile => KeyBinding::new(key, OpenFile, context),
        ShortcutCommand::QuitApplication => KeyBinding::new(key, QuitApplication, context),
        ShortcutCommand::SplitEditorLeft => KeyBinding::new(key, SplitEditorLeft, context),
        ShortcutCommand::SplitEditorRight => KeyBinding::new(key, SplitEditorRight, context),
        ShortcutCommand::SplitEditorUp => KeyBinding::new(key, SplitEditorUp, context),
        ShortcutCommand::SplitEditorDown => KeyBinding::new(key, SplitEditorDown, context),
        ShortcutCommand::CloseTab => KeyBinding::new(key, CloseTab, context),
        ShortcutCommand::CloseWindow => KeyBinding::new(key, CloseWindow, context),
        ShortcutCommand::DismissTransientUi => KeyBinding::new(key, DismissTransientUi, context),
        ShortcutCommand::ToggleViewMode => KeyBinding::new(key, ToggleViewMode, context),
        ShortcutCommand::ToggleReadingMode => KeyBinding::new(key, ToggleReadingMode, context),
        ShortcutCommand::FindInDocument => KeyBinding::new(key, FindInDocument, context),
        ShortcutCommand::OpenAiAssistant => KeyBinding::new(key, OpenAiAssistant, context),
        ShortcutCommand::ToggleAiSidebar => KeyBinding::new(key, ToggleAiSidebar, context),
        ShortcutCommand::AiPolish => KeyBinding::new(key, AiPolish, context),
        ShortcutCommand::AiTranslate => KeyBinding::new(key, AiTranslate, context),
        ShortcutCommand::AiSummarize => KeyBinding::new(key, AiSummarize, context),
        ShortcutCommand::AiExplain => KeyBinding::new(key, AiExplain, context),
        ShortcutCommand::AiExpand => KeyBinding::new(key, AiExpand, context),
        ShortcutCommand::FindNextMatch => KeyBinding::new(key, FindNextMatch, context),
        ShortcutCommand::FindPreviousMatch => KeyBinding::new(key, FindPreviousMatch, context),
        ShortcutCommand::ToggleSidebar => KeyBinding::new(key, ToggleSidebar, context),
        ShortcutCommand::ToggleFullscreen => KeyBinding::new(key, ToggleFullscreen, context),
    }
}

/// 命令当前生效的主按键，给菜单的快捷键列与工具栏的悬停说明读。
///
/// 表在 [`install_keybindings`] 绑键位的那一步一起写下：读到的就是实际按得动的那颗键，
/// 用户在偏好页改过绑定后，菜单那一列跟着改，不会停在默认键上。
pub(crate) struct EffectiveShortcuts {
    primary: BTreeMap<ShortcutCommand, String>,
    action_types: BTreeSet<TypeId>,
}

impl Global for EffectiveShortcuts {}

impl EffectiveShortcuts {
    fn build(config: &BTreeMap<String, Vec<String>>, bindings: &[KeyBinding]) -> Self {
        let normalized = normalize_shortcut_config(config);
        let mut primary = BTreeMap::new();
        for definition in SHORTCUT_DEFINITIONS {
            let keys = normalized
                .get(definition.id)
                .cloned()
                .unwrap_or_else(|| default_keys(*definition));
            if let Some(key) = keys.first() {
                primary.insert(definition.command, key.clone());
            }
        }
        Self {
            primary,
            action_types: bindings.iter()
                .map(|binding| binding.action().as_any().type_id())
                .collect(),
        }
    }

    fn key(&self, command: ShortcutCommand) -> Option<&str> {
        self.primary.get(&command).map(String::as_str)
    }
}

/// 某条命令当前生效的主按键（`cmd-shift-x` 这一类写法）；不在键位表里的命令返回 None。
pub(crate) fn effective_shortcut_key(command: ShortcutCommand, cx: &App) -> Option<String> {
    let shortcuts = cx.try_global::<EffectiveShortcuts>()?;
    shortcuts.key(command).map(str::to_owned)
}

pub(crate) fn resolved_keybindings(config: &BTreeMap<String, Vec<String>>) -> Vec<KeyBinding> {
    let normalized = normalize_shortcut_config(config);
    let mut bindings = Vec::new();
    for definition in SHORTCUT_DEFINITIONS {
        let keys = normalized
            .get(definition.id)
            .cloned()
            .unwrap_or_else(|| default_keys(*definition));
        bindings.extend(
            keys.iter()
                .map(|key| key_binding_for(definition.command, key, definition.context)),
        );
        if definition.context == BLOCK_CONTEXT {
            // 子控件持有焦点时，正文可自定义的删除、移动与格式动作均不能落到父块。
            bindings.extend(
                keys.iter()
                    .map(|key| KeyBinding::new(key, gpui::NoAction {}, Some("BlockControl"))),
            );
        }
    }
    bindings.push(KeyBinding::new(
        "f2",
        crate::editor::workspace::RenameWorkspaceEntry,
        Some("WorkspaceTree"),
    ));
    // 正文子控件自己处理激活和焦点移动，父级的换行与缩进动作不能先消费按键。
    for key in ["enter", "space", "tab", "shift-tab", "escape"] {
        bindings.push(KeyBinding::new(key, gpui::NoAction {}, Some("BlockControl")));
    }
    bindings.push(KeyBinding::new("cmd-p", QuickOpen, None));
    bindings.push(KeyBinding::new("ctrl-p", QuickOpen, None));
    bindings.push(KeyBinding::new("cmd-shift-p", OpenCommandPalette, None));
    bindings.push(KeyBinding::new("ctrl-shift-p", OpenCommandPalette, None));
    bindings.push(KeyBinding::new("alt-cmd-left", CursorHistoryBack, None));
    bindings.push(KeyBinding::new("ctrl-alt-left", CursorHistoryBack, None));
    bindings.push(KeyBinding::new("alt-cmd-right", CursorHistoryForward, None));
    bindings.push(KeyBinding::new("ctrl-alt-right", CursorHistoryForward, None));
    bindings.push(KeyBinding::new("cmd-=", ZoomIn, None));
    bindings.push(KeyBinding::new("cmd-+", ZoomIn, None));
    bindings.push(KeyBinding::new("cmd--", ZoomOut, None));
    // 缩放重置让位给 Typora 的正文段落键 ⌘0（issue #15），平移到 ⌘⌥0。
    bindings.push(KeyBinding::new("cmd-alt-0", ZoomReset, None));
    // Windows 上 cmd 规范化为 win（且 Win+= 被 OS 抢占为放大镜）：Ctrl 系
    // 必须成对给出，否则缩放在 Windows 键盘不可达。
    bindings.push(KeyBinding::new("ctrl-=", ZoomIn, None));
    bindings.push(KeyBinding::new("ctrl-+", ZoomIn, None));
    bindings.push(KeyBinding::new("ctrl--", ZoomOut, None));
    bindings.push(KeyBinding::new("ctrl-alt-0", ZoomReset, None));
    // Fixed tab-switch bindings (⌘⌥1-⌘⌥9 / ⌃⌥1-⌃⌥9); intentionally outside the
    // customizable shortcut table. ⌘1-9 让位给 Typora 的标题级别键（issue #15）。
    for index in 1u8..=9 {
        for prefix in ["cmd-alt", "ctrl-alt"] {
            bindings.push(KeyBinding::new(
                &format!("{prefix}-{index}"),
                SelectTabIndex { index },
                None,
            ));
        }
    }
    bindings
}

pub(crate) fn install_keybindings(cx: &mut App, config: &BTreeMap<String, Vec<String>>) {
    let retained = cx.try_global::<EffectiveShortcuts>().map(|previous| {
        cx.key_bindings()
            .borrow()
            .bindings()
            .filter(|binding| {
                !previous
                    .action_types
                    .contains(&binding.action().as_any().type_id())
            })
            .cloned()
            .collect::<Vec<_>>()
    });
    let bindings = resolved_keybindings(config);
    let shortcuts = EffectiveShortcuts::build(config, &bindings);
    if let Some(retained) = retained {
        // 只替换由应用注册的动作，Kit 及其他组件的键位必须保留。
        cx.clear_key_bindings();
        cx.bind_keys(retained);
    }
    cx.bind_keys(bindings);
    cx.set_global(shortcuts);
}

/// Register key bindings for the block editor.
#[allow(dead_code)]
pub fn init(cx: &mut App) {
    crate::ui::init(cx);
    install_keybindings(cx, &BTreeMap::new());
}

pub(crate) fn init_with_keybindings(cx: &mut App, config: &BTreeMap<String, Vec<String>>) {
    crate::ui::init(cx);
    install_keybindings(cx, config);
}


#[cfg(test)]
mod tests;
