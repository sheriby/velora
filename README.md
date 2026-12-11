# Velora

**English** · [简体中文](README_CN.md)

---

> **Project status:** This project is at an early stage, with features and implementation evolving rapidly. AI agents handle nearly all coding, testing, and release work, while the human developer defines requirements, discusses design, and guides the project's direction. Stability and compatibility remain under ongoing validation. If you encounter an issue, please report it through [Issues](https://github.com/sheriby/velora/issues). We will investigate and work to resolve it as soon as possible.

Velora is a native Markdown editor built on Rust and GPUI: no Electron, no WebView, with the interface rendered directly on the GPU — faster startup, lower overhead, steadier response. WYSIWYG by default, switchable to Markdown source at any time. Beyond raw performance, the interface stays modern, clean and readable — light and fluid.

## 🖼️ Screenshots

![Live WYSIWYG Markdown editing: inline styles, tables, code highlighting and LaTeX](assets/screenshots/editor.png)

More screenshots: [Workspace and tabs](assets/screenshots/workspace.png) · [Split panes](assets/screenshots/workspace-split.png) · [Formula editor](assets/screenshots/formula-editor.png) · [Six built-in themes](assets/screenshots/themes.png)

## ✨ Features

### Writing & editing

- **WYSIWYG + source modes** — Markdown renders as you type; switch to raw source at any time, and undo history survives mode switches.
- **Reading mode** — a window-wide read-only toggle that stays active across tabs and split panes. Browse, select, copy and search while document edits are blocked; toggle it from the status bar, View menu or `⌘⇧R` / `Ctrl+Shift+R`.
- **A full block set** — headings, ordered/bulleted/task lists, tables, code blocks, quotes, footnotes, callouts, horizontal rules and images; inline bold/italic, inline code, links and strikethrough.
- **Math & diagrams in place** — LaTeX formulas and Mermaid diagrams render directly inside the document.
- **Images** — paste or drag one in and it is copied into the document's assets folder with a relative link; 100% maps to 95% of the visible text column by default and images never overflow it; right-click offers 25% / 50% / 75% / 100% scaling that keeps the aspect ratio, and the chosen ratio is written back to the source as `{width=NN%}`.
- **Editing conveniences** — lists continue on `Enter`; typing a paired character wraps the selection; pasting a URL over a selection creates a link; HTML copied from a browser or Word is converted to Markdown on paste; copying keeps the Markdown source, with a separate Copy as Plain Text entry.
- **Smart punctuation** (off by default, one switch in Settings) — context-aware curly quotes and `--` → em dash.
- **Vim mode** (off by default, one switch in Settings) — modal editing modeled on Zed: Normal, Insert, Replace and character/line/block Visual modes with operators and text objects, registers, macros, marks, search, the `:` command line and dot-repeat; map sequences such as `jj` to Esc in `config.toml`. See the [Vim mode guide](docs/vim.md).
- **VS Code–style find & replace** — powered by ripgrep's engine, in-process: case, whole-word, regex (multi-line patterns included) and fuzzy matching; every match is highlighted while the panel is open, and the result list, highlighting, jumping and replace-all read the same match table.
- **Syntax highlighting** — Rust, JavaScript/TypeScript, C/C++, C#, Go, Java, PHP, Python, Ruby, HTML/CSS, JSON, YAML, TOML and Bash; other text files open and edit as plain text.

### Workspace & knowledge

- **Folder = workspace** — the file tree creates and renames files and folders with inline input, duplicates, copies / pastes and deletes (to the system Trash); sort order (name, modification time or type) is set in Settings; right-click reveals a file in the system file manager or copies its absolute / relative path; hover shows its size and modification time.
- **Read-only Git review** — with Git available on your `PATH`, open a repository folder and select the Git icon in the sidebar. Browse commit history and staged or unstaged changes. Text files support source diffs, and Markdown also supports rendered diffs. Both views offer unified and side-by-side layouts. The file tree highlights changed files and their parent folders.
- **Split panes & editor groups** — combine side-by-side and stacked panes in nested layouts; drag a tab or a file from the tree to create a split. Each group scrolls independently, and multiple views of the same file stay in sync.
- **Global search** matches file names *and* contents, with workspace-wide replace; file bodies are decoded the same way documents are (UTF-8 first, GB18030 fallback).
- **Image preview** — JPG, PNG, WebP, ICO and other images open from the file tree, Open File, quick switcher, recent files or a startup argument as read-only previews that scale to fit the window, with dimensions in the status bar; images never enter the text buffer or save path.
- **Outline pane** — click to jump, follows scrolling to highlight the current section, double-click a heading to rename it in the body.
- **Knowledge links** — `[[wikilinks]]` open or create the note; `[TOC]` renders as a clickable table of contents.
- **Frontmatter & structure** — YAML frontmatter is preserved verbatim; headings fold; links and footnote references show hover previews.
- **Links that behave** — `Cmd/Ctrl+click` goes straight to the target: external URLs to the browser, local files in-app, `#anchors` within the document.
- **External changes** — a clean tab reloads automatically when its file changes on disk; edited tabs get a conflict prompt instead of a silent overwrite.

### Navigation & windows

- **⌘P quick switcher** with IME-friendly input, **⇧⌘P command palette** covering every command.
- **Tabs merged into the title bar** — drag to reorder, `⌘1–9` to jump, middle-click to close, right-click for bulk close.
- **Cursor history** — `⌥⌘←` / `⌥⌘→` walk back and forward across files.
- **Session & windows** — welcome page for empty workspaces; previous session's tabs, window size and position restored on launch; sidebar visibility and the last used panel are remembered (the startup behavior is configurable in Settings); `⌘+` / `⌘−` / `⌘0` zoom; fullscreen toggle.
- **Status bar** — word and selection counts, estimated reading time, clickable breadcrumb path.

### Reliability & performance

- **Your text survives** — autosave with a configurable debounce, atomic writes (temp file + rename), and automatic recovery of unsaved content after a crash.
- **Big documents stay fast** — huge manuscripts build their first screen synchronously while the rest streams in through background chunks; typing and scrolling never stall.
- **Fast startup** — initialization is spread across frames, so the window appears without delay.
- **Built-in updates** — checks GitHub releases at startup (can be disabled or set to include prereleases in Settings; manual check from the menu or command palette); update notices download a SHA-256-verified installer; installing restarts the app.
- **Guarded by tests** — 1,900+ automated tests, golden snapshots of rendered block structure, and a per-block import budget that fails CI on regression.

### Export

- **Formats** — single-file HTML with images embedded as data URIs, PDF, full-height PNG capture, system printing.
- **Export theme** — pick *current*, *light* or *dark* for anything you export.
- **Chromium requirement** — PDF, printing and PNG rendering go through a headless Chromium. Have Chrome, Chromium or Edge installed, or point the `CHROME` environment variable at a browser binary.

### Look & feel

- **Six built-in themes** — Velora Light / Dark, Paper, Forest, Midnight and Ink — plus automatic switching with the system appearance; custom theme packs load from the user directory (see the [theme token reference](docs/theme-tokens.md)).
- **Focus & typewriter modes**; interface, body and code fonts and sizes set independently; a configurable writing measure.
- **Bilingual UI** — Simplified Chinese and English built in; external language packs load by dropping them into the user directory.
- **In-app preferences** — one window for files, themes, images, shortcuts, window and status-bar options.

## ⌨️ Keyboard shortcuts

macOS keys shown; Ctrl-based equivalents work on other platforms. Shortcuts are customizable in Settings → Shortcuts.

| Keys | Action |
| --- | --- |
| `⌘P` | Quick file switcher |
| `⇧⌘P` | Command palette |
| `⌘F` | Find & replace (`⌘G` next match, `⇧⌘G` previous) |
| `⌃Tab` | Toggle WYSIWYG / source mode |
| `⌘B` / `⌘I` / `⌘U` / `` ⌘` `` | Bold / italic / underline / inline code |
| `⇧⌘A` | Select the entire document |
| `⌘S` / `⇧⌘S` | Save / save as |
| `⌥⌘P` | Print |
| `⌘1`–`⌘9` | Switch to tab N |
| `⌥⌘←` / `⌥⌘→` | Cursor history: back / forward |
| `⌘+` / `⌘−` / `⌘0` | Zoom in / out / reset |
| `⌃⌘F` / `F11` | Toggle fullscreen |
| `⌃W` | Toggle sidebar |
| `⌘N` / `⌘O` | New document / open file |

## 🚀 Building from source

Requires the **Rust stable toolchain**.

The repository's `.cargo/config.toml` wires `sccache` in as the compiler cache wrapper, so make sure it is installed first:

```bash
cargo install --locked sccache --version 0.17.0
```

Then:

```bash
git submodule update --init --recursive
cargo build
cargo run                       # launch with an empty window
cargo run /path/to/workspace    # open a folder as a workspace
cargo test
```

To build the experimental Linux version on Ubuntu 24.04 x86_64, install the system dependencies with `bash scripts/install-linux-build-deps.sh`.

## 📦 Release packages

- **macOS** — open the DMG for your chip and drag Velora to Applications. A PKG installer is also available. To build locally, run `scripts/package-macos.sh` to produce `dist/velora.app`, `dist/velora-<version>.dmg`, and `dist/velora-<version>.pkg`. The packages are unsigned and unnotarized.
- **Windows** — extract the portable ZIP and run `velora.exe` directly. To update the portable edition, extract the new ZIP. To build the ZIP and NSIS installer, run `./scripts/package-windows.ps1` in PowerShell 7 on Windows x64 with the Rust MSVC toolchain, Visual Studio C++ Build Tools, the Windows SDK, and NSIS installed.

- **Linux x86_64 (experimental)** — extract `velora-<version>-linux-x64-experimental.tar.gz` and run `./velora`. Packages are built on Ubuntu 24.04; try it on Ubuntu 24.04 or a newer compatible distribution with X11 or Wayland and a working Vulkan driver (Mesa software rendering also works). On Ubuntu, install `libfontconfig1 libfreetype6 libwayland-client0 libxcb1 libxkbcommon0 libxkbcommon-x11-0 libvulkan1 mesa-vulkan-drivers`. The file chooser requires an XDG portal for your desktop. Expect possible bugs. In-app updates and file association aren't supported on Linux yet; update by extracting a new package from Releases. Run `bash scripts/package-linux.sh` to package locally.

GitHub Releases displays the SHA-256 digest next to each package. Compare it with the output of `shasum -a 256 "filename"` on macOS or `Get-FileHash -LiteralPath "filename" -Algorithm SHA256` on Windows, or `sha256sum "filename"` on Linux.

After installation on macOS or Windows, you can set Velora as the default app for `.md` and `.markdown` files.

- **macOS** — select a file in Finder, open **Get Info**, and choose Velora under **Open with**. Click **Change All** to apply the choice to that file type. To add a desktop shortcut, choose **Velora → Create Desktop Shortcut**.
- **Windows** — open **Settings → Apps → Default apps**, search for Velora, and select the file extension. To add a desktop shortcut, check the optional box on the installer's component selection screen.

## ⚙️ Configuration

Configuration lives in the OS app-config directory (`~/Library/Application Support/velora/` on macOS):

| File / folder | Purpose |
| --- | --- |
| `config.toml` | Preferences — most entries are editable in the preferences window |
| `session.json` | Per-workspace open tabs, active tab and sidebar width |
| `languages/` | External language packs |
| `themes/` | External theme packs |

The main `config.toml` sections:

| Section | Keys | Controls |
| --- | --- | --- |
| `[window]` | `default_window_width`, `default_window_height`, `open_position`, `remember_bounds`, `zoom_percent` | Default size, centered vs. remembered opening position, window memory, UI zoom |
| `[editor]` | `tree_sort`, `autosave`, `autosave_debounce_ms`, `new_file_template`, `smart_punctuation`, `show_selection_toolbar`, `external_change_policy`, `delete_policy`, `workspace_sidebar_width`, `proxy_url` | File-tree sort, autosave on/off, autosave interval, new-file template (`{date}` expands), smart punctuation, selection toolbar on/off (default on), external-change handling, Trash vs. permanent delete, sidebar width, network proxy for update checks and remote images |
| `[export]` | `theme` | `current` / `light` / `dark` for exported HTML, PDF and PNG |
| `[updates]` | `check_on_startup`, `include_prereleases` | Check for updates at startup; include prerelease versions |
| `[vim]` | `enable`, `timeout_ms`, `use_system_clipboard`, `[[vim.keymap]]` | Vim mode toggle, multi-key mapping timeout, system clipboard sync and custom mappings; see the [Vim mode guide](docs/vim.md) |

`proxy_url` accepts `http://`, `https://` and `socks5://` addresses (for example `http://127.0.0.1:7890`). When set, update checks and remote image downloads go through it; when empty, Velora keeps the system settings and `HTTPS_PROXY` / `HTTP_PROXY` environment variables untouched. It is also editable in the File page in Preferences.

## 🙏 Acknowledgements

- [**Zed**](https://github.com/zed-industries/zed): The GPUI framework behind Velora's native, GPU-rendered interface.
- [**GPUI Kit**](https://crates.io/crates/gpui-kit): The application framework and component library (button, input, select, menu, form, dialog, list, tree) Velora's interface is assembled from.
- [**Velotype**](https://github.com/manyougz/velotype): Reference for the editor's early implementation.
- [**Merman**](https://github.com/Latias94/merman): Native Mermaid parsing, layout and SVG rendering.
- [**RaTeX**](https://github.com/erweixin/RaTeX): LaTeX math parsing, layout and SVG rendering.
- [**Tree-sitter**](https://github.com/tree-sitter/tree-sitter): Language parsers and syntax highlighting.
- [**ripgrep**](https://github.com/BurntSushi/ripgrep): In-process search and file traversal through its `grep-*` and `ignore` crates.
- [**pulldown-cmark**](https://github.com/pulldown-cmark/pulldown-cmark): Markdown parsing for HTML export.
- [**htmd**](https://github.com/letmutex/htmd): HTML-to-Markdown conversion for rich-text paste.
- [**resvg**](https://github.com/linebender/resvg): SVG rasterization in GPUI.
- [**chromiumoxide**](https://github.com/mattsse/chromiumoxide): Chromium automation for PDF and PNG export and printing.

## 📄 License

[Apache-2.0](LICENSE-APACHE)
