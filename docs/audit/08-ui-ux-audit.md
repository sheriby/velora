# 桌面界面与交互审计

审计基线为 `c4d541a6`。依据是当前实现、仓库预览、无窗口 GPUI 交互回归和 macOS ARM64 真窗口枚举。以下把能从当前实现推出的缺陷、现有设计取舍、待实机检查的体验分开记录。

## 正文与辅助技术

### UI-01 · 自定义正文缺少 AccessKit 文本语义 · P1 · 框架入口已复现

`src/components/block/element/text_element.rs:BlockTextElement::id` 返回 `None`，其 `Element` 实现也未提供角色、文本值、合成文本子节点或辅助技术动作。周边 `src/components/block/render/shell.rs:Block::render_shell` 有稳定块 ID 与焦点句柄，但未提供结构或文本节点的 role。固定 GPUI 在 `Element::a11y_role` 要求同时存在 ID 和 role，`Interactivity::prepaint` 登记焦点时还要求该 ID 已生成辅助技术节点。`BlockTextElement::paint` 注册的 `ElementInputHandler` 处理平台文字输入。AccessKit 的节点构建走另外一条框架路径。

默认所见即所得和原始文本编辑均使用这套自定义元素，受影响的是依赖读屏用户的核心编辑流程。在隔离副本应用补丁后运行 `cargo test --bin velora audit_plain_body_registers_an_accessibility_element`，标准 `gpui::text!` 的阳性对照通过，生产正文元素在目标断言失败，实际为 `id = None, role = None`。该测试覆盖框架节点入口契约。原生复查可打开一篇含普通段落与标题的文档，进入正文焦点，通过 VoiceOver 或 Narrator 查找正文句子、读选择范围、移动并继续编辑。当前环境未获原生 AX 访问权限。[`BlockTextElement`](../../src/components/block/element/text_element.rs) · [`Block::render_shell`](../../src/components/block/render/shell.rs) · [AccessKit 节点入口](../../vendor/gpui/crates/gpui/src/element.rs) · [隔离复现补丁](../../scripts/audit/patches/ui-body-accessibility.patch)

先为可见普通正文和源码编辑语义实现带稳定 ID 的可读文本节点、实际焦点、可读值及只读状态。完整文本交互需要在窗口的语义树里处理选区、文字移动及文字范围，Kit `Input` 的 AccessKit 实现可作为接入参考。预计中到高成本，主要风险集中在 UTF-16、跨块选择、折叠、预编辑与虚拟化。验收应在真实 AX 与 UIA 查询中先读出普通段落和标题，再用辅助技术选区和编辑 Unicode 混合文本，验证 Tab、模态和视图切换保持同一工作流。大文档无辅助技术订阅时要求零额外文字树构建，有订阅时分别记录节点数量和构建时间。

### UI-02 · 标题折叠与任务框的可操作语义缺失 · P2 · 源码确认

`src/components/block/render/shell.rs:Block::heading_fold_row` 只为自绘 chevron 接左键按下事件，直接发 `BlockEvent::RequestToggleFold`。`src/components/block/render/paint_parts.rs:Block::render` 把任务标记绘成带颜色和符号的 `div`，只接鼠标按下与抬起。后者经 `Block::on_task_checkbox_mouse_up` 进入现有只读与写回处理。两者均缺少独立焦点、键盘激活动作及可访问角色。现有折叠测试验证鼠标路径。可直接写 Markdown 的快捷方式涉及文本修改，用户在渲染模式下操作这两个呈现出的控件还需要标准控件语义。

建议保留现有标记尺寸和外观，通过 Kit Button 或 Checkbox 的语义面接到既有事件。可用正文导航动作作补充入口，并统一可用性与选择状态。成本低到中。验收键盘焦点可见、Enter／Space 按一次触发一次，任务带选中／未选中状态及有语义的名称，折叠状态可读，只读仍可浏览折叠且保护任务文本，写回和 Undo 保持现有合同。[`heading_fold_row`](../../src/components/block/render/shell.rs) · [任务框渲染](../../src/components/block/render/paint_parts.rs) · [任务框事件](../../src/components/block/interactions/keys.rs)

## 视觉层级、排版与状态

- 仓库正文图中，少量工具栏元素和状态栏让出主阅读面积。标题字号、引用缩进、表格边界、选中标签和代码面板传达了各自的层级。分屏示例的分界线及组内标签能指示并列工作区。六主题拼图本身标注为静态设计预览。有效字号、字体回退和光标状态以运行画面为准。[`editor.png`](../../assets/screenshots/editor.png) · [`workspace-split.png`](../../assets/screenshots/workspace-split.png) · [`themes.png`](../../assets/screenshots/themes.png)
- `src/ui.rs:sync_theme` 将产品的表面、文本、分隔、焦点和状态色桥接给 Kit。窗口文本以配置的 UI 字体为基准，正文与代码字号独立，标题使用主题层级。常用留白、圆角与阴影已有产品主题参数。真实图像、Mermaid 和正文排版按阅读需求保持自己的比例。[`sync_theme`](../../src/ui.rs) · [主题 token](../theme-tokens.md)
- 界面仍混用 rem 与固定像素。以标签的关闭键和标签文字为例，它们按 Kit 大小或 rem 定义，标签类型图标的 `12px` 和脏标记的 `7px` 则固定。在当前代码中，这会在大字号下改变图标与标签的相对比例。建议先区分系统命中区域、边框和产品几何，再在相关控件变更时合并重复的尺寸口径。60%、100%、200% 缩放和 1×／2× DPI 的同位置对齐仍待像素验证。[`render_document_tab_items`](../../src/editor/workspace/render_tabs.rs) · [`render_custom_titlebar`](../../src/window_chrome.rs)
- 工作区开窗和折叠滚动由应用决定，历史、搜索及标签可用键盘。Kit 对话框承担焦点范围，业务层保留取消目标、破坏性默认项保护与替换焦点记录。正文 Markdown 的特殊指针控件是 UI-02 的例外。自绘的光标有约 33ms 计时的淡入淡出，它会根据活动窗口和焦点停止；还需在系统减少动态效果时检查用户可用的静态反馈。[`EditorModal`](../../src/editor/modal.rs) · [`Block::start_cursor_blink`](../../src/components/block/runtime/text_ops.rs) · [标签键盘路径](../../src/editor/workspace/render_tabs.rs)

### UI-03 · 部分内置浅色主题的可操作标签文字和行号对比度偏低 · P2 · 源码计算

标签文字路径为 `render_document_tab_items` 的 `dialog_muted` 对标题栏 `dialog_surface`，悬停用 `dialog_secondary_button_hover`。非当前标签仍能切换。源码行号由 `BlockTextElement::prepaint` 使用 `text_placeholder` 绘制，Velora Light 的源码正文底为白色。以 WCAG 2.2 的普通文字 4.5:1 作为检查参考，先将带 alpha 的颜色按 sRGB 前后景合成，再按 sRGB 相对亮度算比。表内值来自主题源码，原生字体抗锯齿与实际屏幕调色仍需观察。[`render_document_tab_items`](../../src/editor/workspace/render_tabs.rs) · [`BlockTextElement::prepaint`](../../src/components/block/element/text_element.rs) · [内置主题](../../src/theme/theme/presets.rs) · [W3C 对比度说明](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html)

| 组合 | 默认比值 | 悬停比值 |
| --- | ---: | ---: |
| Velora Light 标签 `#777d89`／`#ffffff`、`#f1f3f6` | 4.135 | 3.719 |
| Paper 标签 `#756e65`／`#fffdf8`、`#efe7db` | 4.948 | 4.102 |
| Forest 标签 `#657269`／`#fdfffc`、`#e8f0e3` | 5.016 | 4.324 |
| Velora Light 源码行号 `#8a8886cc`／`#ffffff` | 2.614 | — |

从可操作次要文字的 token 入手，保留现有色相和视觉层次。源码行号可拥有独立 token，从而避免把行号、占位和折叠图标绑在同一个色值上。成本低，回归风险主要是把次要文字提到正文同等视觉权重。将可操作小字号、行号以及 hover／focus 的前景与真实底色对加入现有内置主题对比度守卫。复算用公式 `(Ymax + 0.05) / (Ymin + 0.05)`，当前主题测试只把 `dialog_body` 与多个容器背景比对。[`builtin_interface_text_is_softer_than_document_text_and_keeps_contrast`](../../src/theme/theme/tests.rs)

## 平台与验证记录

macOS 使用系统菜单、原生红绿灯和自定义标签拖拽区，保留不可压缩的系统按钮空档。Windows 的一级菜单与窗口三键走自绘 Button，拖窗命中交给系统适配层。两端 AccessKit 适配分别接 macOS 和 Windows，正文缺少的节点属于共享应用层。Windows DPI、Narrator、标题栏双击、IME 与鼠标／触控板滚动仍需在原生系统重跑。Linux 分支仅作源码定位，发布范围核对见 [跨平台审计](11-cross-platform-audit.md)。[`titlebar_drag_strategy_for_target_os`](../../src/window_chrome.rs) · [macOS AccessKit 适配](../../vendor/gpui/crates/gpui_macos/src/window.rs) · [Windows AccessKit 适配](../../vendor/gpui/crates/gpui_windows/src/window.rs)

- 真实 macOS ARM64 Debug 运行使用临时 HOME、独立 bundle、显式关闭更新检查和自动保存、合成中英日及 emoji 文档。进程独有 PID 的正常层窗口被枚举为 782×599，应用内 `first window opened` 时间为 1114.1 ms。窗口枚举是在开窗日志后发起的检查，不能据此计量合成器首帧。当前进程的 Screen Recording 和 Accessibility 授权均为 false，截图、读屏与原生 AX 树仍待实机验证。[`macos-window-debug.ndjson`](evidence/macos-window-debug.ndjson) · [运行脚本](../../scripts/audit/macos_gui.py)
- 现有定向测试共 10 条通过，这组包含 `native_document_tabs_preserve_keyboard_selection_and_close`、`preferences_navigation_supports_tab_and_keyboard_activation`、`font_controls_fit_the_content_at_narrow_widths_and_large_ui_sizes`、`native_nested_splits_fit_a_narrow_window_and_restore_their_proportions`、`modal_enter_triggers_default_and_escape_cancels`、`heading_fold_chevron_renders_and_click_toggles_fold`。其中 `native` 用例名表示使用生产控件与事件派发路径，测试上下文仍是无窗口平台。主题样式、长翻译、字体回退、最小窗口、滚动条贴边、按下与禁用对比、缩放后的圆角和对齐，需要在真实画面分别检查。
- 后续像素验收可使用固定 GPUI 的 `VisualTestAppContext::capture_screenshot` 在 macOS GPUI 测试窗口直读 Metal 输出。正常桌面还需独立检查窗口装饰、显示器缩放与系统辅助技术。[`VisualTestAppContext`](../../vendor/gpui/crates/gpui/src/app/visual_test_context.rs)
