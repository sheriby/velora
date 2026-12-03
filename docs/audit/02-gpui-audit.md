# GPUI 框架专项审计

源码基线为 Velora `c4d541a6`，GPUI 子模块为 `2e75b3bab5c8663a718c89ccad5c3ad04d417547`。当前 macOS ARM64 的正常依赖图由 `gpui-kit`、`gpui-base`、`gpui-component` 0.7.3 指向本地 `gpui-pre` 0.3.9。锁文件也包含 `gpui-fast`，当前构建的正常依赖图中该包没有活动入口。复查命令为 `cargo tree --offline --locked -e normal -i gpui-pre` 和 `cargo tree --offline --locked -e normal -i gpui-fast`。

## 帧生命周期与开窗

1. `App::notify` 按当前帧追踪的实体筛选窗口，`WindowInvalidator::invalidate_view` 记录脏视图。绘制开始时 `Window::mark_view_dirty` 沿派发树上溯父视图。普通的 `Entity<T: Render>` 会重新执行 `Render::render`，显式 `cached` 视图才可能继续复用上一帧的 prepaint 与 paint 结果。缓存命中还受视图是否失效、几何、文字样式及裁剪边界影响。`Window::refresh` 请求窗口级重新绘制，窗口外观、布局等确实需要跨视图变动时适用。[^notify]
2. `Window::draw_roots` 从根视图构造元素树，走 Taffy 的布局请求和根约束计算，再 prepaint 注册几何、焦点路径与 hitbox，最后按顺序 paint 到 `Scene`。每帧的 hover 命中来自 prepaint 树。完成后安装当前帧输入处理器，轮换文本布局缓存和帧状态。指针与键盘处理读的是已完成的帧，所以测试必须先重绘再断言焦点或几何。[^draw]
3. Velora 先按结构版本复用行计划，再应用测得的行高与前缀索引。`rendered_window_with_row_floor` 按滚动偏移二分选窗，视口外行用 spacer 补高度。处于焦点的行保留独立挂载，防止滚走后键盘或 IME 失去焦点。普通行、callout 和脚注组共享这套行几何。稳定帧的现有测试断言全篇行高重扫量为零。[^rows]

框架提供 `uniform_list` 的等高开窗和带样式条件的显式视图缓存。编辑正文需要可变行高、跨块选区、分组块和离屏焦点。当前自有开窗具有这些约束的直接实现。可在明确了内容、主题、焦点、限制宽度和设备缩放等失效输入后，对独立区域做命中率与子树重绘实验。`AnyView::cached` 的存在本身无法证明正文块能透明复用。

## PERF-11 正文重绘和滚动重复扫描焦点块

`src/editor/render/paint.rs:Editor::render` 每帧先调用 `focused_edit_target_entity_id` 判断需要留下哪条焦点行。该方法先走 `src/editor/tree.rs:DocumentTree::focused_block_entity_id`，从第一块逐个读取实体，一直找到窗口焦点。只有焦点查找未命中、同时存在挂起的跳转滚动时，绘制入口才改用 `active_entity_id`。因此正常在末段编辑、随后向前滚动阅读时，视口只挂载有限行，定位同一个焦点仍会逐帧读取几乎所有块。焦点属于侧栏时，正文逐块查找也会扫描到尾。

候选补丁在文档树保留最近一次查找结果（包括未命中）。键使用窗口焦点的弱句柄和 `row_meta_version`。块焦点句柄在创建时固定，重建树和增量追加会推进该版本。首次出现新焦点或树变化会执行原查找，无焦点的窗口直接返回。表格单元格仍由调用方按现有分支查找。改动低成本，第一次找末段仍为 O(块数)。后续可独立权衡是否维护索引来消除首次查找。[*框架焦点口径*](../../vendor/gpui/crates/gpui/src/window.rs) · [隔离 A/B 补丁](evidence/daily-render-focus-ab.patch)

### 焦点用例与绘制计时

在当前提交的独立工作目录应用补丁，复用已有依赖缓存。测试构建默认走旧路径。指定测试以线程局部开关在同一优化二进制内切换旧路径和候选路径，开关只在每次查找的函数入口读取一次。扫描完成后用结果下标记录访问数量，循环本身没有计数器写操作。

```sh
cargo test --release --bin velora daily_render_focus_follows_window_and_current_document_membership
cargo test --release --bin velora daily_render_focus_lookup_benchmark -- --ignored --nocapture --test-threads=1
```

测试用 2,048 或 16,384 段中英文普通正文，焦点放在末段后滚至约四分之一位置。每种规模重建六份独立文档，按 A/B/B/A/A/B 顺序分别量 48 个稳定帧和 48 个滚动帧。滚动使用生产 `Editor::scroll_viewport_by` 相邻移动 24 逻辑像素。每次计时包住 `Window::draw` 和释放帧分配区，包括 Velora 构造元素、Taffy 布局、prepaint 与 paint CPU 路径。打印每帧查找与实体访问总量、均值和 P50／P95／P99（最近秩，单轮 48 个样本的 P99 等于最大值），以及视口偏移、挂载行区间和选区范围。

用例验证滚动实际前进至少 100 逻辑像素，窗口确实调用正文焦点查找，缓冲区和选择保持一致，虚拟化仍只挂载有限行。独立正确性用例切换至外部焦点、换回正文和在同一焦点下删除相应块，以覆盖命中、未命中和树结构失效。macOS 计时使用 Apple CoreText 排版与 GPUI 测试窗口，保留真实字体处理和排版，呈现间隔与 GPU 提交耗时需要额外采集。

16,384 段时，基线每帧读 16,384 个块，复用命中后为零。连续滚动帧 P50 为 1.209 → 0.762 ms，P95 为 1.462 → 0.859 ms。2,048 段时同项 P50 为 0.778 → 0.739 ms。测量范围是 CPU 完成场景，实际掉帧率须观测窗口呈现间隔。[逐轮结果与计数](measurements/daily-render-focus.csv)

## 文本排版与场景提交

`BlockTextElement::request_layout` 以显示、行内格式、高亮、主题、长行设置、字体和有效换行宽度为输入做 shape 备忘。值是 `Arc<Vec<WrappedLine>>`，命中可跳过构建 runs 与 shaping。miss 才经本地补丁 `WindowTextSystem::shape_text_with_font_sizes` 进入 `LineLayoutCache` 和平台排版器。框架缓存区分文本、字号、font runs 与宽度，优先用当前帧，上一帧命中时把条目移回当前帧。帧结束轮换并清空上一轮未复用的条目，字体代数变化也会使框架缓存失效。应用额外持有的布局随其块对象或备忘键失效，可能比框架帧缓存存留更久。[^text]

`Window::present` 提交已生成的 Scene。macOS 由 `MacWindow::draw` 交给 `MetalRenderer::draw`，写入批次实例数据，再提交 command buffer。Windows 由 `WindowsWindow::draw` 交给 `DirectXRenderer::draw`，上传场景缓冲、绘制批次并 present。字形、图片和 SVG 可复用各窗口的 atlas tile。裁剪可以避免某些 raster 与 GPU 提交，CPU 仍须走到能判断裁剪的位置。高 DPI 会进入实际像素和字形栅格化键，首次切换缩放或显示器的时间要独立采样。[^gpu]

### PERF-05 子案例 · 大块挂载后仍逐字形遍历绘制 · P2 · 源码确认

`src/components/block/element/text_element.rs:BlockTextElement::paint` 对当前块无条件生成全部硬行顶点表，随后遍历所有 `WrappedLine`。固定依赖在 `text_system/line.rs:paint_line` 的内部 glyph 循环里才读 `content_mask`。框架的 `Window::paint_layer` 即使裁剪边界为空，仍调用绘制闭包。因此一个高代码围栏、软换行很长的聚焦段落，或离屏的焦点行，都能让单帧 CPU 成本随挂载块内容增长。离屏 glyph 的 clip 检查会减少提交和 atlas 查询。单凭这条调用链无法推出 GPU 利用率或具体卡顿毫秒数。[^clip]

用内容相同、分别拆成短段与单一长围栏的合成文档，固定视口后采集稳定重绘、光标闪烁、滚动、切换焦点四种成本。在 `paint_line` 的 glyph 检查前后分别计数，同时记录 `BlockTextElement::paint` 的硬行位置分配次数。优先让整条硬行在与可见区域无交集时跳过绘制，并延迟生成行号位置表。单个长软行若仍占主导，再评估按 wrap 索引定位起始 glyph。预期减少屏外 CPU 遍历与临时分配，成本中等。验收要守住跨行下划线、选区、字形上下溢出、行号、IME 候选定位及焦点岛重新入视的几何。另见 [性能审计](01-performance-audit.md)。

同一批普通正文作为 TXT 打开时，1 MiB 的连续输入到绘制 P50 为 6.06 ms。独立采样在 CoreText 建行的一条分支上观察到 624／1,387 个测试线程栈样本。块版本失效后，实际重新提交布局的硬行数值得直接计数。验收未修改行排版复用时，应同时核对光标、软换行和宽度／字体变化后的结果。[TXT 连续输入和采样](03-benchmark-report.md#纯文本-txt-的连续输入)

### GPUI-02 · 图片占位闭包每帧复制整个主题与语言表 · P2 · 源码确认

`src/components/block/render/inline_visuals.rs:Block::render_image_content` 收到 `&Theme`、`&I18nStrings` 后，各克隆两次以构造 `with_fallback` 与 `with_loading` 的闭包。表格、普通图片块、列表项图片及行内图片入口都会走这条路径。缓存命中的帧也会先构造闭包。帧上游已通过 `ThemeManager::derived_theme` 和 `I18nManager::strings_arc` 提供共享主题及语言表，图片组件内部又为每个闭包复制完整结构。

优先让闭包持有两份 `Arc` 的浅克隆，或提取占位实际消费的少量颜色、尺寸和共享文案。成本低。测量暖缓存、加载中、加载失败三种路径的帧分配次数，要求暖缓存上的完整主题／语言表克隆为零，并验证换肤、换语言后占位同步更新。相关媒体生命周期见 [内存与资源审计](05-memory-and-resource-audit.md)。

## 实体、事件与异步调度

- `src/ui.rs:WindowContents` 用窗口 ID 登记弱内容引用，窗口关闭订阅清记录。根视图由窗口／Kit Root 持有。GPUI 强引用计数归零后，`App::flush_effects` 清实体并触发释放回调。局部订阅保留 `Subscription`，drop 时注销。[*实体*](../../vendor/gpui/crates/gpui/src/app/entity_map.rs) · [*订阅*](../../vendor/gpui/crates/gpui/src/subscription.rs)
- `src/editor/render/paint.rs:Editor::render` 持有按键拦截订阅，回调只捕获弱编辑器和窗口句柄，并让位给 Kit 模态焦点范围。GPUI 先执行拦截，再按已完成帧上的焦点路径进行动作捕获与冒泡。块元素在 paint 注册 `ElementInputHandler`，还原和清空都受帧生命周期约束。[`dispatch_key_event`](../../vendor/gpui/crates/gpui/src/window.rs) · [*应用层输入路由*](../architecture/workspace-ui.md)
- `src/components/block/runtime/text_ops.rs:Block::start_cursor_blink` 通过 GPUI 前台任务等待后台定时器并定向通知块。渲染根据窗口活跃状态和焦点停止任务。已验证普通场景下切后台后停止。若一个离屏焦点岛恰在失焦时被移除、块仍在文档树中，渲染分支能否获得一次机会清理旧任务仍需计数验证。固定 GPUI 的通知会跳过当前帧未追踪的窗口，因此即使任务仍醒来，也不能据此断言窗口持续 redraw。[`Block::render`](../../src/components/block/render/paint_parts.rs) · [`App::notify`](../../vendor/gpui/crates/gpui/src/app.rs)
- `src/editor/render/sync.rs:Editor::schedule_followup_frame` 与 `schedule_cold_fill_retry` 保存任务句柄和弱实体，后台计时后在前台复核并通知。后台执行器适合纯 CPU 解析、解码和 I/O，实体安装及投影交付仍在前台。按文档身份、修订号和任务代数拒绝过期结果的检查应接近提交点。[`Context::spawn`](../../vendor/gpui/crates/gpui/src/app/context.rs) · [`App::spawn`](../../vendor/gpui/crates/gpui/src/app.rs)

## 验证记录

macOS ARM64 现有 Debug 二进制的定向验证中，`shape_memo_hits_skip_run_rebuilds_on_unchanged_frames`、`background_window_stops_the_cursor_blink_task`、`core_repair_stable_frames_do_not_rescan_all_row_heights` 和 `core_repair_cold_blank_rows_fill_the_viewport_without_cursor_repaints` 通过。它们覆盖结构与生命周期约束。真实应用窗口另经窗口枚举确认，GPU command buffer 时间、刷新率与显存占用需要单独录制，Windows DXGI 同样需要本机执行。固定框架的 `bench_platform` 支持平台字形系统与可选 headless GPU renderer。建议用 `Window::draw` 与 `present` 分开计时，报告每次工作量、平台后端和帧时间分位数。[`bench_platform`](../../vendor/gpui/crates/gpui/src/app/bench_context.rs) · [测量报告](03-benchmark-report.md)

[^notify]: [`App::notify`](../../vendor/gpui/crates/gpui/src/app.rs) · [`WindowInvalidator::invalidate_view` 与 `Window::refresh`](../../vendor/gpui/crates/gpui/src/window.rs) · [`ViewElement` 缓存](../../vendor/gpui/crates/gpui/src/view.rs)
[^draw]: [`Window::draw` 与 `Window::draw_roots`](../../vendor/gpui/crates/gpui/src/window.rs) · [`Element` 生命周期](../../vendor/gpui/crates/gpui/src/element.rs)
[^rows]: [`Editor::render`](../../src/editor/render/paint.rs) · [`rendered_window_with_row_floor`](../../src/editor/window_state.rs) · [行计划状态](../../src/editor/render.rs) · [稳定帧测试](../../src/editor/tests/scroll_window.rs)
[^text]: [`BlockTextElement::request_layout`](../../src/components/block/element/text_element.rs) · [`WindowTextSystem::shape_text_with_font_sizes`](../../vendor/gpui/crates/gpui/src/text_system.rs) · [`LineLayoutCache::finish_frame`](../../vendor/gpui/crates/gpui/src/text_system/line_layout.rs)
[^gpu]: [`Window::paint_glyph`、`paint_svg` 与 `paint_image`](../../vendor/gpui/crates/gpui/src/window.rs) · [`MetalRenderer::draw`](../../vendor/gpui/crates/gpui_apple/src/metal_renderer.rs) · [`DirectXRenderer::draw`](../../vendor/gpui/crates/gpui_windows/src/directx_renderer.rs)
[^clip]: [`BlockTextElement::paint`](../../src/components/block/element/text_element.rs) · [`paint_line`](../../vendor/gpui/crates/gpui/src/text_system/line.rs) · [`Window::paint_layer`](../../vendor/gpui/crates/gpui/src/window.rs)
