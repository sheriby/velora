# 05 内存、资源与生命周期

基线为 `c4d541a6ab890036f8b9ede221b20c9876965cad`，实际 GPUI 快照为 `2e75b3bab5c8663a718c89ccad5c3ad04d417547`。本篇以持有者、回收触发条件与边界判断可达性。峰值、关闭后平台内存和 GPU 纹理占用需分别采样，进程 RSS 不能单独证明泄漏。

## 所有权与回收

| 资源 | 创建、保留与关闭路径 | 结论 |
| --- | --- | --- |
| 文本、原始字节和块树 | `src/editor/mod.rs:Editor` 所有活动缓冲区与树。未编辑时，`src/editor/buffer.rs:TextBuffer::set_file_origin` 记住原始字节。有效 edit 清理 pristine 原字节，另一份原样写回保留仅用于不可重编码来源。块树根和可见索引保留块实体，表格绑定另外保存格子实体。换文档整体换树。 | 原字节和规范文本同时存在有保真用途。未物化尾部另保留行和前瞻索引，完成或替换后应释放。 |
| 标签现场 | `WorkspaceDocumentTab` 保存 `String`、文件形状与版本和 `DocumentView`。后者的行测量与编辑状态用 Arc 共享，状态含撤销/重做与折叠数据。`src/editor/workspace/tabs.rs:finish_close_workspace_tabs` 从标签向量删除并切换活动内容，保持其他共享视图的历史。 | 关闭会释放该页持有的缓冲和现场。打开并访问多个大文件的保留量仍有改进空间，见 RES-04。 |
| 分屏及多窗口 | `src/editor/workspace/split.rs:SplitWorkspace` 持有组树和路径索引，组通过 `split_parent: WeakEntity<Editor>` 回到宿主，`SharedDocument.owner` 同样是弱句柄。多个缓冲代理通过 `Rc<RefCell<TextBuffer>>` 共享字节，各组保有独立投影。同步时 `sync_shared_groups` 只保留仍有标签引用的路径。独立窗口的缓冲区、投影和文件监听可以各自存在。 | 分屏主链未发现强引用环。分屏关闭时有小量观察句柄保留，见 RES-03。 |
| 订阅与实体 | GPUI `app/context.rs:Context::observe` 对观察者捕获弱句柄，`app.rs:App::release_dropped_entities` 清该实体监听器、窗口失效记录和 release 回调。`subscription.rs:Subscription::drop` 注销。通过 `TextBuffer::shared_views` 挂的弱引用也会在编辑时清理失效项。 | 可用 WeakEntity 升级结果和回调次数检查释放。订阅数量与主体数量需要分别观测。 |
| 文档物化、自动保存、独立图片预览 | `Editor::pending_materialization_task` 与 `autosave_task` 持有可取消的 GPUI Task。`src/editor/file_drop.rs:replace_document_content` 取消物化并丢弃独立图片预览，预览持有自己的加载任务且回写要求同路径。自动保存回写以版本、修订号和打开状态校对，`StagedDocumentWrite::drop` 清临时文件。 | 关闭文档可能让已经进入同步读盘/解码的 poll 短暂运行完。最后弱句柄回写失败或任务被取消的行为应分别测。 |
| 文件监听及恢复 | `src/editor/watcher.rs:start_watching` 以窗口编辑器拥有 `RecommendedWatcher`，替换时先 drop 旧 watcher。事件泵只捕获弱编辑器和接收端，所有发送端销毁后退出或在弱句柄失效时退出。合并窗口 250 ms，通道为 unbounded，`collapse_event_batch` 逐项用 Vec 判重。 | 正常关闭可释放 watcher。海量批量修改的队列峰值与多窗口重复监听是待测风险，可先记录批大小、句柄数和去重耗时。GPUI 无头测试有意跳过 OS watcher。 |
| 核心文本与字体缓存 | `BlockTextElement` 备忘保有各块的 shaping 成果。`vendor/gpui/crates/gpui/src/text_system/line_layout.rs:LineLayoutCache::finish_frame` 管理当前和上一帧共享的行缓存。窗口保有文本缓存与图集接口，主题变更可使块级 memo 失效。 | 文档块实例与图形上下文的生命周期不同。用大量滚动、重复主题切换和实际已释放句柄计数观察，不凭 RSS 趋势判定。 |
| 应用级资产与 GPU 图集 | `ImageSource::use_data` 无调用方缓存时委托 `App.loading_assets`。`App::remove_asset` 删除缓存条目，与 `App::drop_image → Window::drop_image` 的纹理处理是两个方法。 `CachedLoad` 存成功、失败及进行中任务，通知用实体 ID 去重。 | 正文图片及生成 SVG 命中独立的保留缺口，见 RES-01。GPU 纹理占用须在真实窗口上测。 |
| 工作区搜索缓存 | `src/editor/workspace/search_backend.rs:cached_file_source` 命中用共享文本，正常正文预算 128 MiB、单文件入缓存阈值 20,000,000 B。超限文件读全量、即时消费并可被每个后台任务短暂保留。 | 预算覆盖有效正文载荷，驱逐队列和其他元数据另有问题，见 RES-02。旧代扫描延续见 [PERF-07](01-performance-audit.md#perf-07-旧工作区搜索在后台继续占用资源)。 |
| 生成 SVG 与资源垃圾 | Mermaid 内存保留最多 256 个显示结果和一张固有尺寸表，LaTeX 内存也按项限制。两者使用按内容与主题等分键的磁盘目录，并在应用缓存目录清理时重新渲染。 | 进程内按项上限不等于字节上限。磁盘上 Mermaid 的 base/display 缓存见 [Mermaid 专项](06-mermaid-audit.md)，LaTeX 见 RES-05。 |
| AI 会话和进程级网络 | 远程图片 HTTP 传输在 `src/net/mod.rs:ReqwestTransportHttpClient` 使用 50 MiB 响应上限、连接及总超时和有限执行器。`ImageRequestCancellation` drop 向 Tokio 任务请求 abort。AI 会话销毁后后台落盘，应用退出经 `src/main.rs:main` 的 on_app_quit 等候 flush。 | 传输上限针对压缩后的响应字节，渲染图像各帧的内存还要另计。阻塞请求已开始时由请求超时约束。AI 会话管理有独立的持久化生命周期。 |

## RES-01 正文位图在最后一页关闭后继续占用应用级缓存

**P1 · GPUI 集成测试已复现。** 证据为正文 `src/components/block/render/inline_visuals.rs:render_image_content` 构造 `img(path/uri)`，并由当前 GPUI 子模块 `src/elements/img.rs:ImageSource::use_data` 走默认分支。 `src/window.rs:Window::use_asset` 经 `src/app.rs:App::asset_entry` 生成资产缓存条目，`src/asset_cache.rs:CachedLoad::new` 强持有完成后的 `Result<Arc<RenderImage>, _>`。条目寿命为删除或 App 结束。关闭标签、切工作区或关窗口通常不会删除这份缓存。应用内现存正文的明确失效调用在 `src/editor/workspace/tabs.rs:reload_externally_changed_document`，用于磁盘变更。独立文件预览用 `ImageAssetLoader::load` 加一个受页面所有的任务，寿命与正文默认资产分支不同。

滚过图片的有效渲染页会留下该图片键。查看很多不同图片、连续编辑图表或反复切主题时，正文所用的 SVG 路径也会产生新键。GIF/WebP 的 `ImageAssetLoader::load` 将动画逐帧解码保留。本发现确定了后台任务和 CPU 位图的可达性，GPU 图集的累计字节、动画峰值和窗口释放效果尚待真实平台量化。

隔离 GPUI 测试 `audit_closed_document_releases_its_body_image_from_the_app_cache` 用临时 PNG 和 Markdown 标签，先通过真实正文渲染断言图片已挂载，关闭唯一文档并重绘后，`ImageSource::is_asset_cached` 仍为真。测试确认缓存条目仍被持有，平台 RSS、解码字节和 GPU 图集占用尚待真实窗口实测。见 [审计测试补丁](evidence/performance-probes.patch) 与 [验证报告](16-validation-report.md)。优先建立窗口或工作区归属、可按总解码字节和未使用期限驱逐的媒体缓存。移除项时处理仍运行任务和对应图集，参考当前子模块 `elements/image_cache.rs:RetainAllImageCache` 的 release 回调。多个窗口显示同一资源时，最后一个使用者离开后才释放共享项。备选方案是先给全局资源存储增加预算及排队上限，保留少量热资产。成本中高，成功标准是连续浏览和关闭过多张不同图片后，缓存实时字节进入受控平台，仍可在活动窗口正常显示共享、重载与动画资源。

## RES-02 工作区搜索驱逐队列随同一文件版本数增长

**P2 · 已复现。** `src/editor/workspace/search_backend.rs:SearchContentCache::insert` 对同一路径再次缓存时，先做预算判断，再替换有效条目并 `order.push_back`，未清理同一路径的旧队列项。正文占用远低于预算时，队列没有 pop 契机。旧位置与新条目用内容长度关联，等长旧项可能把新条目错误当作最早插入。零字节文件也不消耗正文预算，单靠正文计数无法限制地图中的有效条目数。

在本地临时目录从基线源码抽取体直接用 Rust stable 编译，向同一路径写入 10,000 个相同长度的合成版本，得到 `versions=10000 entries=1 body_bytes=32 eviction_queue=10000`。[探针](../../scripts/audit/probe_search_cache.py) 的验收断言在基线以退出码 101 失败，只对内存结构操作。优先使用能按路径唯一定位队列节点的实现，或带唯一代号的队列并在达到条目比例上限时压缩。给空文件计入最小成本或增加条目上限。改动成本低到中，验收应覆盖同长覆写、混合大小、空条目、并发命中和保持按插入序驱逐。

## RES-03 关闭分屏后遗留观察句柄

**P3 · 源码确认。** `src/editor/workspace/split.rs:observe_editor_group` 把组的观察句柄追加进宿主 `SplitWorkspace.subscriptions`。`remove_empty_split_groups` 把组从树里移除，未清理对应句柄。GPUI 在组实体释放时删掉该组的观察回调，宿主 Vec 仍保留取消闭包及其小量引用，直到整个分屏工作区销毁或恢复会话重置该 Vec。用户反复拆分并关闭分组会增加这些句柄，已确认的存留限于取消闭包与少量引用。

用同一宿主执行成对的分屏与关闭，等待弱组句柄失效，再比较活组与订阅数。最小修正是按组实体 ID 保存句柄并在 `without` 成功时移除，或令组节点一并拥有与其同寿命的观察资源。保持跨组切换、恢复会话和共享 Undo 通知。验收可断言分屏往返若干次后活组与观察句柄数量一致。

## RES-04 干净标签和分屏保留多份正文及行测量

**P2 · 源码确认。** `src/editor/workspace/tabs.rs:open_workspace_file_in_mode` 打开时复制文本到标签缓存，即使日后激活干净标签仍重新读磁盘。 `src/editor/workspace/documents.rs:capture_document_editing_state` 克隆历史和块级现场，`src/editor/window_state.rs:capture_document_row_layout` 对行计划的每行保存测量记录，其中包括未实测的行。分屏共享字节只发生在 TextBuffer 层，`src/editor/workspace/split.rs:collect_split_tabs` 另将各组标签聚合到宿主 Vec，再用共享缓冲区重新生成部分文本。缓存干净标签和同时维护组与宿主的文本副本，令打开数量越大保留越多且采集成本随之增加。8 个同形状文件各 159,300 字节，标签正文合计 1,274,400 字节；关闭全部后该计数归零，RSS 样本仍高于初始值。此差异包含分配器与框架缓存，不能单凭 RSS 判定泄漏。 [标签探针结果](measurements/debug-workspace.json)

撤销栈有 200 组边界，每组的 `AppliedEdit` 文本载荷可因大粘贴、删除和连续输入增长。保留未保存文本、撤销和已测量现场符合用户需求。推荐先把干净标签正文降级成文件版本标识和有界共享快照，并在宿主聚合时只合并元数据。可用稀疏已测量行和按视口附近补齐，减少从未挂载行的缓存。比较 1、2、4、8 标签与两分屏下的正文、历史和行测量字节，并测试焦点、折叠、重复激活、草稿恢复与外部磁盘改写。撤销如需预算，在分阶段确认长期工程目标后再决定保留策略。

## RES-05 LaTeX 磁盘清理只在缓存目录首次初始化执行

**P3 · 源码确认。** `src/components/latex/mod.rs:render_latex_svg_to_cache` 用进程级缓存记住 `directory`。只有首次进入 `latex_cache_dir` 时清理最老多余文件和临时残留，清理的文件上限 512。之后的新键（例如不断编辑公式、改字号或配色）在同一进程写入新的 SVG，不重新执行这一预算。进程级 256 条内存上限不会约束盘上的新增文件。

通过临时目录和受控合成公式测文件总数、字节及过期 tmp。优先让缓存写入带批量低频清理，保留正在使用的键，按总字节和年龄约束。备选方案沿用文件数上限并安排后台触发。验收包含长会话、两实例各写一次、清理后可重建，以及丢弃未完成输出。

## 生命周期验证矩阵

| 操作 | 可直接验证的本地证据 | 当前缺口 |
| --- | --- | --- |
| 反复开关同一或不同文档 | 缓冲和块引用在关闭路径解除，隔离关闭探针已证实正文图片缓存条目存活；避免仅用关闭瞬时 RSS。 | 数小时真实会话的 malloc live bytes 和图集峰值。 |
| 高频换标签与打开关闭分屏 | 现有分屏测试覆盖共享编辑/Undo、关一组后另一组继续存在；基线标签和宿主快照的源代码路径已核实。 | 按活组、标签数与缓存字节长期采样，及同页/不同页对照。 |
| 打开关闭窗口 | GPUI 实体释放回调和取消路径可检查；独立应用进程退出应销毁进程缓存。 | 最后一个含资源窗口关闭、应用保留时的 CPU/GPU 分层测量，macOS 与 Windows 分开。 |
| 改主题并反复编辑 Mermaid | 缓存键、主题分支与缩放版本已核对，已有测试断言主题键分开。 | 独立临时资产目录中多轮主题与图表编辑的持有字节、文件数和前台长帧。 |
| 长时间编辑以及等待任务时关闭 | 已有代码文档切换丢弃未物化尾部和自动保存身份守卫。搜索旧代、图片加载和 watcher 有不同约束。 | 使用可控制的后台阻塞点，记录关闭后弱实体、活任务、句柄和写临时文件状态，真实 OS watcher 另测。 |
