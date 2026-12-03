# 13 测试覆盖与工程可靠性

基线为 `c4d541a6ab890036f8b9ede221b20c9876965cad`。macOS ARM64 默认 Rust 测试 3,297 条通过，54 条标记为 ignored。应用 CI 的慢组筛选条件在基线二进制列出其中 35 条，其余含本地性能和手动探针。主题编辑工具 21 条 Node 测试、夹具生成器 1 条 Node 测试均通过。运行环境与慢组执行结果见 [验证报告](16-validation-report.md)。仓库没有 CI 行覆盖率产物，本篇以行为和路径覆盖评估可靠性。

## 已有覆盖

| 层次 | 实际覆盖及证据 | 需要延伸的边界 |
| --- | --- | --- |
| 核心单元与保真回归 | Rust 单 bin 在 `#[cfg(test)]` 下组织。 `src/editor/buffer/tests.rs` 覆盖分块、行索引、字节形状与偏移。 `src/editor/tests/round_trip_fidelity.rs` 断言编辑、拆块与保存仅改预期字节。 `src/editor/tests/author_report.rs` 使用 `fixtures/regressions/` 的真实报告样本。 | 用新审计语料覆盖启动恢复、正文首字符、列表/围栏接缝和复杂字素。测试应检查写回字节、显示、位置三层各自的契约。 |
| 属性与差分 | `src/editor/workspace/tests/search_random_consistency.rs:random_documents_keep_all_four_search_paths_on_one_hit_set` 用 24 个固定 seed 比较列表、高亮、跳转与全部替换。生成部分明确省略表格、隐藏标记和含正则元字符的查询。 `src/editor/tests/editing_misc.rs:structural_snapshot_matches_a_fresh_reparse` 将结构变更后的快照与整篇解析对照，区间字符边界另有 `root_spans_stay_on_char_boundaries_across_edits_and_undo`。 | 表格、零宽及跨块匹配有固定例，尚未做同一套随机编辑序列与不同编码、不同视图、表格或 Vim 层的交叉验证。 |
| GUI 集成 | `src/editor/tests/common.rs` 的脚手架用 `TestAppContext`、`add_window_view`、`redraw` 和 `debug_bounds`。 `src/editor/tests/selection_mouse.rs`、`ime_lifecycle.rs`、`src/editor/workspace/split/tests.rs` 驱动真实应用视图、派发输入、拖选、分屏、切换。 `src/components/block/element/tests.rs` 有直接使用 macOS `AppleTextSystem` 的专项用例。 | 主要测试窗口的文本排版使用模拟文本系统，不量平台候选窗、真实 GPU 帧时、系统剪贴板和辅助技术。再加稳定小规模真实窗口冒烟会扩大覆盖。 |
| 异步时序与多线程 | `src/editor/tests/save_transactions.rs` 用一次性 `save_commit_hook` 安排暂存与提交之间的变化。 `src/editor/tests/loading_chunks.rs` 用 `materialization_step_hook` 断言分批任务之间可处理其他工作。 `src/net/mod.rs` 使用本机端口与线程模拟网络边界。 | 场景可扩展到最后一个窗口关闭、旧代搜索退出、两个实例同时保存或更新。测试模式下 `ensure_workspace_watcher` 跳过 OS watcher，因此显示层回归不能代表 inotify、FSEvents 或 Windows 目录监听实际发送语义。 |
| 性能计数与墙钟 | `src/editor/tests/perf_budgets.rs` 有逐键全文扫描、引用表重建、行计划及选择访问等确定性计数器。 `perf_bench.rs` 和本机基线用于按时间定位核心成本，CI 按仓库规则跳过指定墙钟族。 | 应扩展到查找面板虽打开但每键前台无全文扫描、全替换映射访问增长、工作区正常入口首个更新物化范围、高亮与媒体随视口及预算增长。 |
| 依赖集成与发布 | `src/editor/tests/update_flow.rs` 用内存后端模拟菜单检查、下载、校验、保存确认和安装桩。 `src/export/pdf.rs`、`src/export/png.rs` 有 Chromium 输出与错误提示测试。CI 单独覆盖默认功能组合之外的编译，发布流程在三组原生 runner 上构建安装包。 | 更新组件试验能确定应用内流程。Chromium 成功产物、真实安装/签名检查和安装后启动还需固定环境的明确通过信号。 |

没有在主应用的 `Cargo.toml`、`.github/workflows/` 或 Git 跟踪文件找到注册的持续 fuzz 目标、`cargo-fuzz` 工程或输入最小化流水线。已有固定 seed 的生成、深嵌套边界和差分用例应当保留，并可作为定向 fuzz 的初始语料。vendored 依赖所带的自有测试目标不等同于主应用回归。

## CI 和运行口径

`.github/workflows/ci.yml` 为每次 push 和 PR 使用递归子模块，macOS ARM64、macOS Intel 与 Windows x64 分别使用原生 runner，执行 `cargo build --locked` 与 `cargo test --locked --bin velora`。默认测试扩展到主题工具 Node 测试。流水线生成 Git 忽略的 1 MiB/10 MiB 夹具，再用明确的 `--skip` 条件运行确定性慢组。功能组合在一台 macOS runner 编译 core-only、config-only 和 official-only。Linux 属于产品范围之外。

复现慢组可使用工作流中的命令，先生成夹具。生成器本身的 `scripts/generate-fixtures.test.mjs` 可与主题工具一起运行，现有 CI 的 Node 步骤直接指定了主题测试文件。读取平台配置的 GPUI 用例使用线程局部测试根和作用域守卫。编辑/布局测试补用上一帧几何后才断言结果。进度时序使用虚拟时钟或显式钩子，真墙钟主要用于专门的延迟和容量报告。

## REL-01 默认测试内仍有墙钟比例断言

**P3 · 源码确认。** `src/editor/workspace/search_backend.rs:tests::eviction_does_not_walk_the_whole_table_on_every_insert` 在默认测试中记录旧算法一次和新算法三次取最短值，断言 `new * 4 <= old`。夹具与实现行为确定，阈值仍依赖 CPU 调度和秒表。已读 CI 的慢组排除条件和默认试验列表，这项会随默认组运行。未观测到此次失败。

将对比计时迁到本机墙钟族，默认组用访问次数、逐出顺序、队列唯一性和预算计数断言。成本低。验收是在相同插入轨迹下能确定地捕获恢复全表遍历、队列重复与字节记账错误，同时保留可单独打印的 A/B 测量。

## REL-02 成功导出用例可因任意失败提前通过

**P2 · 源码确认。** `src/export/png.rs:tests::long_image_height_covers_content_beyond_the_viewport` 对两次渲染中的任一错误直接 return，省略 PNG 尺寸断言。 `render_png_from_browser_html_uses_chromium_screenshot_pipeline` 和 `src/export/pdf.rs:tests::render_pdf_from_print_html_uses_chromium_print_pipeline` 在成功时验证魔数，遇到带 Chromium 信息的错误时也可通过。CI 没有锁定浏览器成功测试环境，也没对实际产物设置单独通过指标。因此慢组全绿时，长图几何和 PDF 成功生成仍可能没得到验证。

拆出强制成功的浏览器组，明确安装或选定浏览器并记录版本。无浏览器的错误提示由独立用例保持。已有 CI 矩阵可优先只在一个原生 runner 增设成功组，后续扩到目标平台。使用临时文件验证 `%PDF`、多页/整图尺寸、CJK 字体和输出字节。成本中低，影响限于测试环境与诊断。

## 测试路线图

| 优先级 | 可独立交付的任务 | 验收 |
| --- | --- | --- |
| P0 | 补 FS-01 的重启恢复回归。复用隔离配置、临时文件、自动保存时钟和提交钩子。 | 模拟退出期间外部改写，启动恢复后确认磁盘、草稿和冲突交互；旧快照无基线和同路径多份快照也能访问。见 [数据安全](10-data-safety-audit.md)。 |
| P1 | 为编码与 IME 数据不变量补验收。用字节级测试覆盖 BOM 与正文边界，两套平台事件序列复用实际文本处理器。 | UTF-16 LE/BE、首字符和首次编辑后的精确落盘均检查；取消组合恢复原选区，提交一次可撤销，保存等待组合消失。窗口集成与真实平台采集分别记录。见 [IME 与 Unicode](09-ime-and-unicode-audit.md)。 |
| P1 | 为打开、搜索、替换和媒体建立机制计数。现有管线可从计数器和 GPUI 资产状态探针起步。 | 同一正常入口下比较 N/2N，首更新物化量受限、旧代搜索会停止、全量替换区间顺序稳定、媒体缓存按预算趋稳。另用固定硬件采集真实输入和帧的 P95/P99。见 [性能](01-performance-audit.md) 与 [资源](05-memory-and-resource-audit.md)。 |
| P2 | 扩展纯逻辑属性序列和差分语料，先从 TextBuffer+UTF-8 字节边界和 Markdown 局部重投影开始。 | 编辑/撤销/重做后检查缓冲区字节、根区间单调且无非法边界；投影和整篇重新导入差分一致。失败输出 seed、短操作序列和最小输入，归档进回归语料。 |
| P2 | 为文件和窗口的异常路径增设故障用例。以临时卷或显式注入检验 ENOSPC、权限变化、重命名失败、重复保存。 | 每种故障能精确断言原字节、草稿、临时文件、冲突或失败模态。Windows 同路径双窗口竞争、macOS 文件监听和系统关闭分别核验。 |
| P3 | 将有界 fuzz 与真实平台冒烟加入定期工程检查。可由核心薄 harness 复用真实解析和位置换算，保存并最小化失败输入。 | 单进程有字节、时钟、内存与输入深度限制，检查 panic、挂起和往返异常。每个有意义的症状进入小而确定的 Rust 回归。平台冒烟覆盖键盘、焦点、IME、DPI 与实际发布包启动。 |

## 编辑和保存的断言边界

命中数、撤销次数、快照和脏标各自只覆盖操作的一部分。跨段“全部替换”用例除了比较缓冲区，还应关闭标签并读取实际文件。混合命中要交换顺序，替换标点须验证命中外字节。多处重做同时检查各段显示与缓冲区，搜索需覆盖待建尾部。异步保存应在准备与提交之间产生新的文本，再检查该标签、磁盘、其他脏页和恢复文件。[编辑专项](04-markdown-correctness.md) · [保存专项](10-data-safety-audit.md)
