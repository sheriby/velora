# Mermaid 渲染

## 实际渲染链

`src/editor/document/import.rs:build_blocks_from_lines_with_lookahead` 识别围栏，`src/components/mermaid/mod.rs:parse_mermaid_fence_source` 保留围栏原文并提取图表正文。`src/components/block/render/inline_visuals.rs:render_mermaid_content` 在图表块离开编辑状态后调用 `render_mermaid_svg_for_theme`，成功时以本地 SVG 路径交给 GPUI `img`，错误时展示诊断与源码。预览走 `src/editor/image_preview.rs:open_mermaid_preview`，HTML 导出走 `src/export/html.rs:rewrite_mermaid_block` 所在的导出上下文，通过 `render_mermaid_to_svg_for_theme` 取基础 SVG。

基线锁定 Merman 0.9.0。应用启用 23 个图表族特性，默认布局设为 Dagre，编译 Cytoscape 和公式支持，ELK 特性关闭。Flowchart 的节点、边与父子容器由 Merman 构建，`merman-render/src/flowchart/layout.rs:layout_flowchart_with_model` 把测得的节点和标签尺寸接入 Dugong，递归布局分组并处理环路和自环。`svg/parity/flowchart/edge_geom.rs:flowchart_compute_edge_path_geom` 处理路径和节点交点，`edge.rs` 决定箭头标记，`label.rs` 负责标签换行与 SVG 文本。应用的站点配置将流程图标签换行宽度设为 240，优先选择 PingFang SC、Microsoft YaHei。SVG 使用 `SvgPipeline::resvg_safe`，兼容 GPUI 的 resvg。浏览器官方实现的文本测量、HTML 标签和 ELK 布局有独立语义，兼容性应比较相同布局及配置下的结构、尺寸和可读性。 [Merman 0.9.0](https://docs.rs/crate/merman/0.9.0) · [Mermaid 流程图规范](https://mermaid.js.org/syntax/flowchart.html)

## 实测与问题

### MER-01 · P1 · 可见图表冷渲染占用前台

**验证状态**为核心实测加调用链确认。正文 `render_mermaid_content` 和预览 `open_mermaid_preview`、`sync_mermaid_preview_theme` 同步走到 `render_mermaid_display_cached`。冷路径依次查磁盘、创建 `Renderer` 与 `Engine`、运行解析与布局、写基础和显示 SVG。应用传入 `OperationControl::new()`，未设置本次工作的取消或时间预算。Merman 本身仍有默认资源策略。`merman-core/src/operation.rs:OperationControl::with_deadline`、`cancel` 与 `merman/src/render.rs:Renderer::with_resource_policy` 在固定版本中都存在，控制点为协作式。

在 740 px 下，32、128、512 节点的环形流程图各有两种主题冷样本，Debug 依次为 14.4 / 12.2、49.6 / 41.4、176.2 / 167.4 ms。Release 下 512 节点冷样本为 52.0／50.3 ms。Debug 的 512 节点内存热命中 P50 约 0.041 ms，单份显示 SVG 约 1.08 MB。样本覆盖可接受的输入、实际应用 SVG 路径与磁盘，但未包含 GPUI 的 SVG 栅格化、GPU 上传和合成器帧。在 60 Hz 下，176 ms 已超过十个帧间隔。 [Debug 采样](measurements/debug-mermaid.json) · [Release 采样](measurements/release-mermaid.json)

优先把首次渲染、主题变体及同键合并放进有并发上限的后台任务，按文档、块、正文内容和主题检查结果，关闭标签或再次编辑时取消旧任务。开始后可先保留上一个有效视图或固定高度占位，降低滚动锚跳。短期可加可解释的输入和操作预算，超过预算保留源文本与手动预览。迁移成本中等，主要回归风险是迟到结果覆盖新图、测量高度变化和错误重试。验收以缓存未命中时主线程无渲染与磁盘 I/O、同键任务只有一份、损坏或失效任务容易重试为准，并在真实 UI 重测掉帧。

### MER-02 · P2 · SVG 磁盘缓存随图表版本累积

**验证状态**为源码确认。`mermaid_cache_file_path` 为 base 和 display 创建目录，`write_svg_cache` 为每个正文、明暗版本及千分位缩放档写入文件。查阅当前应用源码未见对应清理或保留预算。内存 `remember_render` 按 256 条淘汰，`memory_cached_render` 在锁内克隆整份 SVG，且为确认磁盘文件存在仍会调用 `is_file`。全局 GPUI 位图保留另见 [RES-01](14-issue-registry.md)。推荐以目录字节与文件数配额在后台按批清理，保留正在引用的文件；没有文件的内存记录自动失效。先单独验证相同宽度档位、并发清理与读写、半截文件恢复，再处理热路径共享 SVG 引用。成本中等，收益取决于图大小和版本数。

### MER-03 · P2 · 极宽图的缩略图和预览共用尺寸钳制

**验证状态**为尺寸实测及预览源码确认。512 节点样本在 740 px 宽的正文里得到 1.489 px 高的 SVG。该图合法且能布局，文字显然无法在正文缩略尺寸内阅读。`mermaid_display_scale` 还把最长边限制在 4096 逻辑像素，避免 GPUI 双倍采样超过 8192 设备像素。`zoom_mermaid_preview` 只改变同一路径位图的显示尺寸，超过采样密度时放大会拉伸现有像素。短期可在低于可读阈值时留下可聚焦的预览入口和图表状态。需要可读的长图时按视口 SVG 或瓦片重新栅格化，同样受解码内存与 GPU 缓存预算约束。风险包括文字锐度、缩放锚点和额外 SVG 分片成本。用宽链、长竖图以及 1×／2× 显示逐项验收。

## 保真与测试范围

- 嵌套分组、反向边、自环、CJK／组合字符以及显式填充色样本成功生成两套可解析尺寸的完整 SVG；参与者、分支与循环的时序图及带复合状态的状态图亦通过。异常流程图稳定返回错误。
- `ensure_authored_fill_text_contrast` 查缺少文字色的 `style`／`classDef` 并按填充亮度补色。明暗两套缓存分离；显式主题的优先级由 `authored_mermaid_theme_remains_authoritative` 守卫。样本验证为生成、尺寸及命中一致性，箭头遮挡、跨子图边和字体回退的像素一致性尚待实机图像对照。
- 其余图表族先保留 `mermaid_renderer_preserves_labels_across_diagram_families` 等 Merman 接入回归。各族大图、所有拓扑和 Mermaid 官方浏览器端像素对照以源码和代表样本核对，逐族标注与尺寸验收可复用相同探针。

[语料与生成方式](03-benchmark-report.md) · [统一问题清单](14-issue-registry.md)
