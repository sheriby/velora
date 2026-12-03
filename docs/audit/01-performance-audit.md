# 01 全仓库性能审计

基线为 `c4d541a6ab890036f8b9ede221b20c9876965cad`，GPUI 子模块为 `2e75b3bab5c8663a718c89ccad5c3ad04d417547`。本篇按正常入口追踪实际执行线程、工作量和失效条件。实测时间与环境见 [基准报告](03-benchmark-report.md)。源码确认的复杂度用于定位成本，帧时延还受平台、文档形状和构建档影响。

## 日常编辑器的三条热路径

### 打开正文

**PERF-10（P1）**。首次打开小 TXT 时，`src/components/markdown/code_highlight.rs:highlight_code_block` 已经知道语言是纯文本，仍先初始化 20 个没有用到的 Tree-sitter 查询。可在纯文本分支直接返回对应语言与空 spans。先对照同字节的 TXT／Markdown，再把相同 TXT 交给同一 Release 实验二进制的两种模式，分别启动独立进程。含实际字体和窗口的数字见[打开实测](03-benchmark-report.md#日常打开与首窗)。

**PERF-02（P1）**。命令行新开 Markdown 首批建 2,000 根；已开窗口从文件树或标签打开同一文件会在前台构建所有根。一个已打开工作区应该尽早显示当前阅读位置。推进顺序是先修显式物化安装根区间（EDIT-02），再分批挂载和恢复焦点／阅读锚。调小命令行首批的原型不改变工作区入口，也不减少全文读盘、解码和建前瞻的前置成本。验收分别记录首屏、首键和整篇完成。

**PERF-14（P3）**。`src/editor/encoding.rs:decode_loaded_document` 已获得的文件形状在传递时丢失，`src/editor/mod.rs:attach_file_origin` 又探测一次。复用第一次的形状，10 MiB 的 UTF-8 读盘与解码段 P50 可省 7.47 ms，10 KiB 只省约 0.02 ms。[解码对照](03-benchmark-report.md#重用首次解码的文件形状)

工作区首批 128 根的对照中，1 MiB 到首个显式正文 CPU 场景 P50 从 92.24 缩短至 13.63 ms，整篇自然排空却从 99.63 增至 171.48 ms。需让首帧绘制先获得调度机会，且把续建期间第一键与每个前台批的时间纳入验收。[工作区配对实验](03-benchmark-report.md#新标签只建首批根的对照)

### 连续输入普通文字

搜索关闭时，普通中英文在 10 KiB／100 KiB／1 MiB Markdown 首段连续输入，累计到 CPU 绘制的 P50 为 1.64／1.70／2.68 ms。优化重点随编辑位置与内容变化。[连续输入与逐键基准](03-benchmark-report.md#关闭搜索后连续输入)

同样的文档字节保存为纯文本后，首块连续输入的 P50 为 3.13／5.85／6.06 ms，对应 P95 为 4.03／6.32／6.70 ms。源码模式每块最多 512 行。相同正文里，0.1 至 1 MiB 的键入中位数仅相差 0.21 ms。独立取样在同一 CoreText 建行分支看到了 624／1,387 个测试线程栈样本。可先计数活动块失效后参与布局的硬行数、被移动的源区间和行号刷新读根数，再用相同源码区块／不同全文长度、相同全文／不同活动块大小的对照定位开销。[纯文本逐键数据](03-benchmark-report.md#纯文本-txt-的连续输入)

#### PERF-12 普通输入多次从首段找当前根（P3）

`src/components/block/runtime/normalize.rs:Block::replace_text_in_visible_range` 更新块的标题、投影与光标。`src/editor/events/block_event.rs:Editor::on_block_changed` 紧接着经 `write_back_visible_insertion` 计算原文插入点。`src/editor/source_mapping.rs:Editor::build_source_target_mappings_inner` 已把实际映射限制到目标根，但先调用 `DocumentTree::root_ancestor_of` 找到根，再对 `roots.iter().position(...)` 线性搜根下标，又调用一次 `root_ancestor_of` 得到停止条件。`src/editor/tree.rs:DocumentTree::root_ancestor_of` 对本身就是根的普通段落也会用 `roots.iter().find(...)` 从头找。写回还调用它取得根 span。段落位置越靠后，以上定位扫过越长前缀。既有 `source_mapping_roots_walked` 只统计后续映射循环，测不到这些前缀比较。

隔离候选使用已有的 `DocumentTree::find_block_location` 取得根下标。先用 `roots.get(index)` 检查对应实体，再使用它。测试开关只改变寻根和起始下标的途径，子块路径、位置映射、缓冲区和区间更新沿用当前实现。下标与实体不一致时走现有扫描。正式实现可把索引核对收口为一个函数，避免两处并存。同一测试进程轮换基线与候选，每次按键插入同一个 `x`，然后通过 Backspace 还原。每轮断言实际缓冲区字节位置、焦点、投影、脚注序号以及文档整篇未参与写回序列化。进入计时前还检查目标已经完成挂载并拥有焦点。每个文档和位置额外比对还原后全文。同一个时钟依次记录输入分派（连同测试执行器停放）和输入至下一次显式绘制完成的累计时间。见 [隔离补丁](evidence/daily-edit-index-experiment.patch)。

在 34,817 根文档末段，映射 P50 为 119.29 → 20.04 µs，而整键到绘制为 10.002 → 9.453 ms，P95 反而升至 11.767 ms。该改动不能单独消除大文档编辑的尾时延。

#### PERF-13 在已有脚注的段落输入普通字也重建全文引用（P2）

`src/editor/runtime_context.rs:Editor::changed_block_needs_runtime_context_refresh` 用 `runtime_context_sensitive_blocks` 和 `block_may_change_document_references` 判定是否需要刷新。一旦某个普通段落的源码含 `[^audit]`，在远离标记处插入一个普通字也仍会调用 `rebuild_image_runtimes`，从缓冲区复制全文、再解析图片和链接定义，并遍历各块重建脚注定义与发生顺序。无可信 span 的嵌套列表或引用子段还会在已有普通内联链接时因宽口径而触发。同一探针记录脚注组的引用重建次数和映射时间，区分两个热点。

可先对单一可信段落的点写入收窄。判定前后源码无定义变更，且解析后的脚注 ID 有序序列与当前注册表中本块记录相同，本文其余区块也未发生结构调整时，只为编辑块重贴现有排序和序号。否则沿用全量重建。`Block::sync_footnote_registry` 仍负责恢复刚解析成未解析状态的引用文本。验收需要覆盖插删、改名、重复引用顺序、定义变动、容器结构、撤销和投影保真。

在已绑定一个末尾脚注的可信单行短段开头插入普通字母，隔离原型把中部整键到绘制 P50 从 8.74 降至 2.47 ms，尾部从 8.93 降至 2.58 ms，跟踪的全文重建由每键一次归零。候选复用当前块显示的上标，遇到定义或标识变化走完整刷新。[同文档脚注输入对照](03-benchmark-report.md#段落含脚注时的逐键成本)

### 重绘和滚动正文

**PERF-11（P2）**。`src/editor/render/paint.rs:Editor::render` 每帧向文档树查询当前焦点。在文末编辑后向前滚动，视口只连续挂载 47 行，2,048／16,384 段的基线却逐帧访问 2,048／16,384 个块。用当前窗口的焦点弱句柄与行结构版本复用同一结果，稳定帧的焦点扫描为零。新焦点首次查询仍走原路径。验收应覆盖外部焦点、删块、切页、表格与离屏光标。[框架调用链与焦点回归](02-gpui-audit.md#perf-11-正文重绘和滚动重复扫描焦点块) · [帧时间](03-benchmark-report.md)

## 主干路径

| 场景 | 实际调用链及成本 | 保留或进一步验证 |
| --- | --- | --- |
| 启动 | `src/main.rs:main` 在开窗前同步初始化偏好、资源、主题、i18n、HTTP 客户端和命令。菜单初始化延后一个 16 ms 定时器。无文件参数时，`src/app_menu.rs:restore_last_session` 同步打开活动页，普通会话的其余页逐一调用工作区打开，每页之间等 16 ms。分屏会话走 `src/editor/workspace/split/session.rs:restore_group_node`，同组各页在一个前台调用内打开。 | 已有启动阶段日志可拆开进程引导与开窗调用。真实可见首帧需窗口观测，逐页延迟只能减少启动首段的累计工作。 |
| 读取与解码 | `src/editor/encoding.rs:load_document` 全量读入并无损解码，保留原始字节以支持原样写回。新窗口 Markdown 用 `src/editor/mod.rs:from_markdown_with_chunk_budget`，先建立 LF 缓冲区、完整行集合和前瞻索引，再同步建前 2,000 根块。剩余每 250 根由存储在编辑器内的任务在前台分批物化，批间让出调度。 | 保护解码与原文保真的统一入口。根数配额仍允许一个极长段落、列表或表格压在同一批，长度、根数和换行密度应分别量。工作区另见 PERF-02。 |
| 编辑与增量解析 | `src/editor/mod.rs:write_back_visible_insertion` 等按字节区间写回 `src/editor/buffer.rs:TextBuffer::edit`，必要时 `src/editor/history.rs:reproject_after_buffer_edit` 扩展至相邻根块后局部重投影。历史重放也先尝试 `reproject_after_history_replay` 的局部路径，失败再全量。相邻块未变化时可保留实体、折叠与缓存。 | 普通窄编辑已有场景级遍数断言。长度改变时 `src/editor/tree.rs:shift_source_spans_after` 仍遍历 HashMap 全部区间，`TextBuffer::edit` 的 splice 与 `ChunkStarts::rebuild_from` 仍移动或重算后缀。保持字符边界和接缝断言后才值得修改这两个索引。 |
| 渲染与滚动 | `src/editor/render/paint.rs:Editor::render` 按行元数据、折叠、目录版本、模式与字号复用行计划。行高前缀在 `src/editor/window_state.rs:rendered_window_with_row_floor` 支持二分找视口，屏外使用占位，焦点块可单独挂载。 | 用挂载行数、重建行计划次数及真实帧采样检查。大量行聚合到一块时仍有内部成本，见 PERF-05。 |
| 文字与高亮 | `src/components/block/element/text_element.rs:BlockTextElement::request_layout` 的 shape memo 命中时跳过 run 构建和 shaping。vendored `text_system/line_layout.rs:LineLayoutCache::finish_frame` 轮转当前帧与上一帧；两层缓存的所有者和失效周期不同。源码 Markdown 走 `src/components/markdown/source_highlight.rs:highlight_markdown_source`，代码语言走 `src/components/markdown/code_highlight.rs:highlight_code_block`，过长源码触发高亮跳过，分块之间保留源码围栏状态。 | 保留形状键上的字体、字号、宽度和投影版本。测中文、emoji、混合字号、超长单行和窗口缩放时需分别统计 memo 命中率。源码代码的折叠长行只在对应模式生效，渲染态长段落应单列。 |
| 光标与选区 | 块内普通光标依赖布局缓存及 UTF-8/UTF-16 换算，跨块指针命中经 `src/editor/selection/pointer.rs:cross_block_endpoint_for_point` 的挂载行二分。选区显示的范围派生由 `src/editor/selection.rs:sync_cross_block_selection_visuals` 管理。 | 几何断言须基于最近一帧。跨大量块拖选仍有按已选实体数增长的工作，见 PERF-06。 |
| 搜索与替换 | 文档搜索统一使用 `src/editor/workspace/document_matches.rs:document_matches` 的匹配表，按缓冲区身份、修订、词和选项复用。工作区列表扫描在后台分片，缓存正文使用 `Arc<str>`。跳转、正文高亮、替换共用命中口径。 | 保持结果列表、正则跨行、零宽边界、高亮和替换一致。前台路径与替换批量处理见 PERF-01、PERF-03，后台换词与关闭见 PERF-07。 |
| 图片与图表 | `src/components/block/render/inline_visuals.rs:render_image_content` 用 GPUI 资产加载器后台取字节、解码，布局继续使用占位。正文 Mermaid 由同文件的 `render_mermaid_content` 直接从帧构建调用 Merman/SVG 缓存，首次未命中包含解析、布局与本地 I/O。LaTeX SVG 缓存未命中也可含布局与写盘。 | 渲染态和独立预览分别测。普通位图后台解码的工作量不能用 SVG 命中率解释。详见 [资源审计](05-memory-and-resource-audit.md) 与 [Mermaid 专项](06-mermaid-audit.md)。 |
| 保存与自动保存 | `src/editor/persistence.rs:save_to_existing_path` 前台取文本及编码后字节，后台验盘、保存基线、准备并 fsync 临时文件，再前台验快照、提交与更新历史。`spawn_autosave_round` 先用定时器避开每键处理，并等待 IME 组合结束。 | 保留内容版本校验、临时文件和恢复快照的安全顺序。前台仍有完整读盘及历史锁，见 PERF-04。 |
| 多文档、分屏、窗口更新 | `src/editor/workspace/tabs.rs:open_workspace_file_in_mode` 在同一前台切换调用内取旧页现场、加载目标及建投影。分屏在 `src/editor/workspace/split/shared.rs:sync_shared_groups` 共享缓冲区并按增量同步其他投影，但每次组通知仍遍历所有共享文档和组。 | 对比分屏与单组的编辑事件数、参与同步的文档数及捕获字节。分屏的缓冲区共享与正文副本区别见 [资源审计](05-memory-and-resource-audit.md)。 |

## PERF-01 文档查找在输入事务中同步重扫

**P1 · 源码确认。** 文档查找面板开启、查询非空时，普通编辑到 `src/editor/window_state.rs:finish_dirty` 立即调用 `find_replace.rs:refresh_document_find_after_edit` 和 `schedule_workspace_search`。定时器前就调 `document_matches`，新修订总是取全文并执行 `search_engine.rs:CompiledQuery::find_all`。同一前台更新还执行 `tree_sync.rs:sync_document_search_highlights`，清空上一批高亮，复制全部命中区间，遍历当前根块并为和命中相交的根建立映射。120 ms 定时器只延迟结果投影。显示上限 200 条只约束结果列表，全量命中表和块内高亮仍随命中数增长。连续跳转复用命中表，但 `move_active_search_highlight` 仍扫描根块列表寻找交集。

普通高密度匹配的成本由全文、命中数、根数与字节映射大小共同决定。macOS ARM64 Debug 的引擎核心测量中，混合语料从 1 MiB 的 2,370 个命中增至 10 MiB 的 23,710 个命中，查全 P50 从 14.29 ms 增至 143.09 ms（各 21 次）。100 MiB 档有 237,125 个命中，查全 P50 为 1,398.67 ms（7 次）。这些时间只计引擎，前台还要做全文提取、选中项定位、高亮清理和映射。现有测试钉住稳定查询下的跳转遍数，未覆盖查询面板开启时逐键的全文费用。见 [核心混合语料测量](measurements/debug-mixed.json)。

模糊模式另有单行退化，`src/editor/workspace/search_backend.rs:fuzzy_subsequence_ranges` 在重复起始字符和缺少结尾字符时会多次重扫剩余字符。512、1,024、2,048、4,096 字符的失配 P50 分别为 2.99、10.66、45.72、180.32 ms（各 11 次），接近长度倍增、成本升四倍。该算法也用于工作区匹配。见 [失配测量](measurements/debug-fuzzy.json)。

复现用小档起步，在一篇重复短段落的文档中查找每段都有的词，保持查找面板展开，在首段连续插入普通字。记录每键的 `document_match_scans`、`source_mapping_builds` 和前台更新时间。再用一条仅含重复起始字符的长行验证模糊失败查询。

优先让查询失效和发布分开，后台以不可变缓冲区快照计算命中，用身份、修订和查询版本接收。前台为已挂载的分片按需派生高亮，在折叠与滚动后补算。跳转在最新表未到时异步等待，替换前重新校验修订。备选方案先对前台高亮投影做有预算的分批更新，能缓解显著抖动但全文扫描仍在前台。成本中等偏高，收益以每键全文扫描计数、后台过期查询次数与 P95/P99 输入时延衡量。验收须保留跨块高亮、零宽匹配、Vim `hlsearch` 和 200 条以上的准确计数。

## PERF-02 工作区打开与切换整篇同步物化

**P1 · GPUI 集成测试已复现。** 单击文件树、快速打开、恢复标签或切回干净 Markdown 标签，最终进 `src/editor/workspace/tabs.rs:open_workspace_file_in_mode`。它同步采集旧页，克隆目标标签，干净标签同步读盘、解码、哈希。随后 `src/editor/file_drop.rs:replace_document_content` 先对全文构建源码回退所需的前瞻数据，再由 `src/editor/document/import.rs:rebuild_root_blocks_from_buffer` 用 `ChunkCursor::WHOLE_DOCUMENT` 物化整棵树。表格运行时重建已刷新一次引用状态，这个入口再直接调用一次 `rebuild_image_runtimes`。函数末尾通过 `persist_session` 再采集一次当前页。切回源码视图时，若要恢复现场，会在同次更新中 `flush_pending_materialization`。

通过系统打开新窗口的 Markdown 构造器可分批建树，现有 `manual_markdown_load_probe` 测的是这条构造器路径。隔离 GPUI 测试 `audit_workspace_markdown_open_leaves_a_pending_tail` 用临时文件生成 2,500 个标题，调用工作区正常入口。在同一个更新闭包内断言还存在待物化尾部时，实际尾部为空，已同步建立 2,501 根块。此断言确认同步物化，真实界面切换时延需独立计量。见 [审计测试补丁](evidence/performance-probes.patch) 与 [验证报告](16-validation-report.md)。

推荐以同一导入状态机管理工作区和新窗口入口。将无损读盘、LF 行索引与预解析能够迁出的部分移到后台，前台按首屏和阅读锚点建实体，余下以可取消预算分帧。已经缓存且磁盘未变的标签可有界复用文本或投影，高频激活时先复用现场。备选方案先去掉重复引用刷新、同步双重哈希和持久化前的重复现场采集，风险低、收益范围较窄。保留外部修改检查、源文件形状、Undo 与折叠状态。验收覆盖 10 MiB 两标签轮切、文件树打开、窗口恢复和源模式恢复，记录首个更新根数、输入可响应时间与首帧，冷读和热读各自计量。

## PERF-03 全部替换多次搜索同一映射

**P1 · 源码确认。** 搜索面板按钮经 `src/editor/workspace/render_search.rs` 进入 `src/editor/workspace/find_replace.rs:request_replace_all_matches`。只读、空查询和非法正则会提前返回，确认框使用完整命中表的长度。点确认并通过范围、查询、替换文本、选项及路径现势检查后，前台立即逐项处理，入口没有字节或命中数上限。列表投影的 200 条上限不影响本操作。工作区范围包含当前打开文件时也调用这条文档入口。

`replace_all_document_matches` 为所有命中构建映射，随后逐项调用 `block_target_for_hit` 从 `mappings.iter().find` 线性定位。在每根都有一条独立命中时，单次查找找到该根即停，计划阶段合计仍约检查 `1 + 2 + … + 根数` 个映射。命中后还复制块的显示文本用于核对。跨块或不能核准映射的命中走缓冲区字节编辑，之后重建供剩余项使用的整份映射。工作区全部替换对未打开文件转后台，对已打开的非活动标签仍在前台同步读、验、写盘，代价按打开文件数和大小累积。混合语料的 10 MiB 字面字符串替换 P50 为 1.01 ms（21 次），只能为核心字符串操作建立基线。交互入口已在 Debug 隔离窗口量测，分散在 250／500／1000 根的对应命中前台 P50 为 0.833／2.674／9.505 秒，各 5 次。包含编辑器事务与块更新，不能将全部耗时归因于映射循环。两份有效调用栈还观察到批次块事件进入逐编辑查找刷新，无法用该极小样本估算占比。 [调用栈](evidence/replace-all-sample.md) [核心混合语料测量](measurements/debug-mixed.json) · [正常入口量测](measurements/debug-workspace.json)

用 1,000、2,000、4,000 个各含一处唯一匹配的段落统计 `block_target_for_hit` 比较次数，再加跨块正则、一个要切换语法形状的单块替换和多个非活动标签。推荐从同一有序命中表构建缓冲区批处理，提交前校验源修订，反向应用或单次重建边界安全的新区间，然后统一重投影和记录一个撤销组。备选方案给已排序区间做归并式定位，并借用显示文本进行校验，成本小，跨块回退仍需单独处理。验收包括命中数、字符和字节保真、整体撤销/重做、编码/行尾，以及比较次数近似随输入和命中增长。前台长事务需能展示进度和取消，文件写入复用保存侧的版本与冲突语义。

## PERF-04 保存提交仍有前台全量 I/O 与历史锁

**P2 · 源码确认。** `src/editor/persistence.rs:StagedDocumentWrite::commit_checked` 在主线程应用修订检查之后再次完整读盘、解码和哈希，再 rename 及同步父目录。最后一次校验用于缩窄外部写入竞争，验证窗口必须保存。成功后 `record_saved_history` 同步调用 `src/config/file_history.rs:record_snapshot_at`，受 1 MiB 历史正文上限过滤的文件可能经历进程 Mutex、文件锁、读取历史链、生成差量、写入、fsync 与修剪。自动保存还通过 `src/editor/workspace/documents.rs:dirty_workspace_documents` 先生成活动正文和编码字节，再复制给对应文档。分屏先逐组 `collect_split_tabs`，内部调用完整现场采集，抵消单组入口只采正文的优化。慢盘、UTF-16/GB18030、大文件和多脏页都会放大这一段。

先测手动保存/自动保存的独立段落指标：前台取快照、后台准备、前台验现势、历史登记，每步分别记录耗时与字节。可将成功后的历史登记放入按路径保持顺序的后台队列，并对关闭等待保持显式完成语义。主文件提交可探索将最终校验与 rename 作为单一后台操作，但须通过每路径协调、快照代号及安全回调来保持并发和外部冲突语义。较小补丁是先按脏文件和恢复策略构造快照并去掉重复编码，避免重做读盘闸。验收包含外部改写/取消/并发保存的原有回归，和写入历史失败能上报。

## PERF-05 单个巨型块突破视口裁剪粒度

**P2 · 源码确认。** 表格本身作为挂载行的一部分，经 `src/components/block/render/paint_parts.rs` 的 `BlockKind::Table` 分支展开 `body_rows` 并构建全部单元格，列宽 memo 只能省测量，不能省当帧的 row/cell 元素和每格状态比较。表格视觉上覆盖数屏时，滚到表中任何位置仍挂整表。表格实体在 `src/editor/table_edit.rs:rebuild_table_runtimes` 安装，大表造成导入、内存和帧成本叠加。大型引用/提示块在 `render/paint.rs:Editor::render` 的 group 部分也存在类似挂载粒度，实际费用依各分支和所含内容。Markdown 前瞻和块数预算也无法拆分一个巨型根段。

分别生成一张 100、1,000、4,000 行的 8 列表格和等量小表格，记录相同视口、同一焦点下构建的表格行、单元格与文本测量次数。首选保持逻辑表格坐标和行导航，以行高前缀加焦点岛虚拟化表格行。备选方案先从帧构建移出逐格圆角更新和字符串 ID 构造，成本较低。验收保留表头、跨格选区、复制/替换、Tab 导航与临时不可见单元格焦点，挂载成本随视口行数增长。

## PERF-06 跨大选区拖动仍复制整批实体 ID

**P2 · 源码确认。** 命中阶段已有行二分。两端仍处于同一对块时，`src/editor/selection.rs:sync_cross_block_selection_visuals` 仅重绘端点，但每次把 `cross_block_selection_painted` 全量收集成 HashSet，再转换为 Vec 并清旧项。仅在跨同一对块横向拖动的情况下，集合构造就随所有已选块增长。端点跨一块时也会重新走整段。现有 `extending_within_the_last_block_repaints_only_the_endpoints` 可限制实体 repaint 次数，避开了集合分配本身。

通过选中长范围后在尾块内连续来回拖动，比较 10、1,000、10,000 块的 ID 枚举和分配次数。优先原位维护端点状态，范围变化时只更新进出范围的块。若改成挂载时派生，可与搜索高亮共用策略并保留暂不可见选区。实施成本中等，验证含反向拖选、折叠节、表格和只渲染图片的块。

## PERF-07 旧工作区搜索在后台继续占用资源

**P2 · 源码确认。** `src/editor/workspace/find_replace.rs:schedule_workspace_search` 用 generation 阻止旧结果落地，定时器之后已经启动的扫描没有停止条件。`search_backend.rs:search_workspace_files` 每个后台分片在一次 future poll 内同步循环，会在多个输入、快速换词或关窗后继续读取文件。分片数受 CPU 逻辑核限制，每文件读盘当前是完整读取。多个并发代际下后台阻塞 I/O、解码和搜索队列都可能堆叠。AI 文档搜索的 `search_files_parallel` 已有逐文件的 `should_stop`，可复用同类合作取消原则。

以隔离目录中少量大文本和许多小文本，稳定让第一代进入扫描，再换词或关窗，记录旧代启动及结束时的文件数与字节。推荐单窗口保留可取消任务，并在分片、文件和较大输入分段处检查同一取消信号。备选方案限制同时运行的代数。成本中等，验收包含结果次序、无损解码、跨行匹配及达到总结果上限后的提前停止。

## 源码文档的续建与状态栏

| 问题 | 可观察结果 | 根因和验收 |
| --- | --- | --- |
| PERF-08 · P2 · 源码文档续建 | 100 MiB **未物化尾部**、64 字节一行、800 批。`src/editor/mod.rs:materialize_next_pending_source_chunk` 每批 `String::split_off` 复制余下尾部，累计约 **39.0 GiB**。保留原切行函数，用同一份字节加游标后，切行及尾部处理 P50 从 **1,098.23 ms 到 25.54 ms，约 43 倍**（3 次）。10 MiB 对应 16.38 → 2.82 ms（7 次）。 | 先消除重复复制。保留尾部直到续建结束会改变驻留曲线，应另量峰值；分批挂区间和刷新行号仍有前缀重复遍历，单独计数。按完整打开时间、最大前台单批时间和首屏后输入响应验收。 |
| PERF-09 · P2 · 代码状态栏 | 新文档修订使 `src/editor/workspace/sidebar.rs:active_code_line_count` 缓存失效。100 MiB 的已物化源码光是逐块数换行，P50 为 **12.15 ms**，10 MiB 为 **1.14 ms**（各 11 次）。`TextBuffer::line_count` 已有索引。当前算法还在 512 行首块加两行未物化尾部时把 514 行显示为 513。 | 代码／纯文本标签直接读缓冲区行数。验收普通字输入、换行、末行为空、首块与尾部接缝。整次按键还会触发源码行号栏的其他更新，12.15 ms 只对应计数这一步。 |

[源码续建与状态栏的规模曲线和边界对照](03-benchmark-report.md#源码续建与状态栏)
