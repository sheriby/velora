# 跨平台兼容性审计

审计基线是 Velora `c4d541a6`、GPUI 子模块 `2e75b3bab5c8663a718c89ccad5c3ad04d417547`、GPUI Kit 0.7.3。应用发布范围是 macOS ARM64、macOS Intel x64 和 Windows x64 MSVC。仓库有 Linux 条件分支和 GPUI 后端依赖，但缺少应用原生 CI、打包和验收，当前产品范围没有 Linux。审计只使用了本机 macOS 26.5 ARM64，其他平台的判断基于锁定源码、配置和现有可移植测试。参见 [仓库架构](../architecture/overview.md) 与 [构建体系](../architecture/testing-and-build.md)。

| 平台 | CI／交付 | 审计证据 |
| --- | --- | --- |
| macOS ARM64 | `macos-15` 原生 Build、默认及确定性慢测试、发布 `aarch64-apple-darwin` `.pkg` | 本机为 macOS 26.5 ARM64，运行原生进程、窗口与保存／恢复验证；CI runner 的系统版本有差异 |
| macOS Intel x64 | `macos-15-intel` 原生 Build、测试、独立 `x86_64-apple-darwin` `.pkg` | 核对共同的 AppKit/Core Text/Metal 路径和打包目标。Intel GPU、字体度量和安装未实测 |
| Windows x64 | `windows-2025` 原生 Build、测试，发布 `x86_64-pc-windows-msvc` NSIS 安装器 | 核对 Windows 专用源码以及可移植的路径和 CF_HTML 测试。真实 Win32 IME、剪贴板和 GPU 仍需 Windows 硬件或桌面 VM |
| Linux | GPUI 有 Wayland／X11、portal 和 wgpu/cosmic-text 分支 | Linux 应用启动、中文 IME、窗口装饰、逐段字号和 HTML 剪贴板缺少产品级验收。Linux 应用功能状态未实测 |

## 路径、编码和文档生命周期

- **路径身份。** `src/file_url.rs:canonical_path` 先文件系统层 `canonicalize`，再由 `strip_verbatim_prefix` 归一 Windows 盘符或 UNC 前缀。`src/editor/workspace.rs:path_is_within_root` 用规范路径作组件级 `starts_with`，版本检查及写盘目标复用同一函数。大小写折叠取决于路径查找与卷配置。路径不存在、网络盘短时不可用或权限不足时，`canonicalize` 退回输入路径。因此应在 NTFS 每目录大小写开关、SMB／UNC、APFS 大小写敏感卷上验 `同一文件` 与 `同一标签` 的判据，涵盖仅大小写的重命名。
- **Unicode 路径与会话。** 使用临时 APFS 目录实测 `笔记 Café.md`、仅改变大小写的名字、NFD `Cafe\u{301}.md` 与软链别名均能读到相同字节，Rust `std::fs::canonicalize` 也给出同一结果。该实验覆盖一次宿主卷查找，不能推断其它卷或“不存在时”的规则。`src/editor/workspace/session_watcher.rs:persist_session` 把 `PathBuf` 转为字符串；无法按 UTF-8 无损表达的文件名会被替换字符改写，会话恢复 `src/app_menu.rs:restore_last_session` 随后以 `is_file` 过滤。正常 Unicode 路径和旧 Windows 前缀已具备纯测试。给非 UTF-8 外部卷、大小写敏感路径、NFC/NFD 两个可分离文件与 Windows Unicode 长路径补应用层用例。
- **行尾和编码。** `src/editor/encoding.rs:load_document` 统一解码；`FileShape` 记录 UTF-8／UTF-16 BOM／GB18030、BOM 与单一 LF 或 CRLF。未编辑返回原字节，混合行尾首次编辑后按既有规则统一到 LF。macOS 实测混合行尾及中英文编码回归，Windows 实机仍需确认系统剪贴板与外部编辑器生成的 CRLF、GB18030、UTF-16 及文件独占失败。UTF-16 正文误嗅探和版本校验边界沿用 FS-02、FS-03。参见 [文档数据安全](10-data-safety-audit.md)。
- **文件打开与移动。** macOS Finder 通过 GPUI `on_open_urls` 进入 `src/file_url.rs:parse_file_url`，CLI、文件树和拖放均经读盘漏斗。Windows 路径、剪贴板与系统关联要在真实 Explorer 以同名目录、Unicode、UNC 和软链／junction 覆盖。Windows `std::fs::rename` 能否替换取决于共享打开状态，Unix 模式位、临时文件和目录同步的现状参见文件安全报告。

## 字体、输入法、剪贴板与快捷键

| 范围 | macOS | Windows | 验收重点 |
| --- | --- | --- | --- |
| 字体 | GPUI `gpui_macos/src/platform.rs` 创建 AppleTextSystem，正文逐段字号走 Apple 后端；代码字体默认 Menlo | `gpui_windows/src/direct_write.rs` 负责 DirectWrite 与逐段字号，代码字体默认 Consolas | `src/editor/render.rs:editor_text_font` 提供藏文平台回退，两端独立核对 CJK、藏文、组合字与 emoji。等宽测试不评价字形、行高或候选几何 |
| IME | GPUI `gpui_macos/src/window.rs` 实现 NSTextInputClient，接 `insert_text`、`set_marked_text` 与 `unmark_text` | GPUI `gpui_windows/src/events.rs:handle_ime_composition_inner` 处理 IMM 控制消息，候选位置乘窗口比例 | 中文、日文、韩文输入、候选、空取消、反向选区、软折行、Undo／Redo。取消路径与候选消息差异见 [IME-01、IME-02](09-ime-and-unicode-audit.md) |
| 富文本剪贴板 | `src/components/markdown/html_paste.rs:read_pasteboard_html` 经 NSPasteboard 读 HTML，前后都比较 changeCount | 同文件 `clipboard_html` 读取 `HTML Format`，检验剪贴板序号，解码 CF_HTML 的字节偏移 | 针对 Word、浏览器表格和中文 HTML／纯文本组合，检查多字节偏移、连续复制和剪贴板锁定时的退化。共用转换大小上限 2 MiB。现有 CF_HTML 单测是解析样本，未调用 Windows 剪贴板 API |
| 快捷键及焦点 | `src/components/actions.rs` 区分 macOS bindings，`src/app_menu/build_menus.rs:install_menus` 提供系统菜单 | `src/editor/render.rs` 选择窗口标题栏的菜单入口，同一动作与命令表 | 原生菜单、Ctrl/Cmd、AltGr、IME 确认、菜单导航和 `Esc` 恢复焦点。与 [GPUI](02-gpui-audit.md) 和 [UI／UX](08-ui-ux-audit.md) 联动 |

## 窗口、DPI、GPU 与发布

`src/window_chrome.rs:velora_window_options_for_target_os` 把已恢复的目标 `display_id` 连同逻辑坐标交给平台；以显式拖动配合 AppKit，以自绘标题栏配合 Win32。Windows manifest 设 `PerMonitorV2`，GPUI `gpui_windows/src/events.rs:handle_dpi_changed_msg` 更新 scale factor、窗口边框和手势参数。macOS `gpui_macos/src/window.rs:update_window_scale_factor` 重设 Metal layer 的 backing scale 和 drawable size。验收应在主副屏分别用 100%／150% 或 Retina／非 Retina 移动窗口，再测试候选位置、表格点击、窗口按钮、弹层和恢复窗口尺寸。应用缩放跟随主题及全局字号，窗口 DPI 还会改变物理坐标与字形光栅，二者需要分开测。

macOS 走 `gpui_apple/src/metal_renderer.rs:MetalRenderer` 与 CAMetalLayer；Windows 走 `gpui_windows/src/directx_renderer.rs:DirectXRenderer` 的 D3D11／DXGI 路径，`gpui_windows/src/platform.rs:handle_gpu_device_lost` 参与设备重建。真实渲染验证的范围是 macOS ARM64，Intel GPU、Windows 休眠唤醒、GPU 驱动复位、远程桌面／VM 启动和缩放切换仍需在对应硬件验证。旧的 Windows 着色器调试编译和字体补丁报错可在 [子模块补丁索引](../../vendor/gpui/docs/patches.md) 定位。

CI 在三种原生 runner 跑锁定依赖构建及测试。`scripts/package-macos.sh` 以 `pkgbuild`／`productbuild` 输出 `.app` 与 `.pkg` 并展开检查 Info.plist，当前包未签名和公证。`scripts/package-windows.ps1` 检查 x64 MSVC、Windows SDK `fxc`、PE32+ 与 Common-Controls manifest 后交给 NSIS。发布工作流的目标与日常 CI 对齐，当前审计没有执行正式安装或卸载。项目未来若增加 Linux，原生 CI、字体混排、IME、文件选择与剪贴板、打包和安全更新属于独立交付验收。

## PLATFORM-01 · Windows 监听丢事件后未触发工作区重扫 · P2

**锁定源码确认，Windows 实机影响待测。** `Cargo.lock` 的 notify 6.1.1 默认推荐 Windows `ReadDirectoryChangesWatcher` 与 macOS `FsEventWatcher`。该版本 `src/windows.rs:handle_event` 忽略异步完成的 `_bytes_written`，只单独处理 `ERROR_OPERATION_ABORTED`，没有将零有效字节或 `ERROR_NOTIFY_ENUM_DIR` 转成 `Flag::Rescan`。微软 API 规定这一类完成需要枚举目录补齐状态。macOS `src/fsevent.rs:translate_flags` 则将 `MUST_SCAN_SUBDIRS` 翻译为 `Flag::Rescan`。应用 `src/editor/watcher.rs:start_watching` 收到 Rescan 会经 `workspace/session_watcher.rs:on_workspace_watch_rescan` 扫树及重验干净标签。该入口同时直接丢弃运行期的 `Err`，启动时的错误另有可见提示。因此 Windows 丢失最后一次事件时，干净标签或文件树可停在旧状态，直至收到后续有效事件或手动重载。脏标签写盘仍走相应的版本校验。参见 [微软 ReadDirectoryChangesW 文档](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-readdirectorychangesw)。

优先查找已补足该完成语义的可兼容 notify 版本并以 Windows 适配测试比对，再决定升级或向该后端贡献小补丁。锁文件中另一份传递依赖 notify 8.2.0 也忽略了 `_bytes_written`，单纯并到这一份无法覆盖该场景。可同时在外部变更层将可恢复的适配器错误折叠成一次重扫，持续故障进入已有侧栏错误入口。验收可用合成后端完成事件和隔离目录验证一次合并重扫、干净标签恢复外部内容、脏标签保有内存版本和错误可见性。成本中等，依赖升级同时需要验证 FSEvents、UNC 和常规重命名时不会重复重扫。

## 本机验证记录

通过现有 Debug 测试二进制跑了 Windows verbatim 前缀 2 条、CF_HTML 4 条、字体 fallback 优先级 1 条、监听事件合并 1 条、自绘标题栏 15 条及混合行尾保真 1 条，共 24 条。原生 macOS 启动恢复另用中文文件名和临时配置完成三组，结果在 [macOS 恢复探针](measurements/macos-recovery.json)。Windows、Intel 和 Linux 的运行状态依据上述证据边界，分别在对应系统验收。
