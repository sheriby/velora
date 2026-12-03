# 统一问题清单

按优先级登记 53 项，其中 P0 有 1 项，P1 有 17 项，P2 有 30 项，P3 有 5 项。修复时沿用编号；实验条件和覆盖边界见对应专项。

本次执行增加两项 P1（FS-09、FS-10）与一项 P2（FS-11）。合计 56 项，其中 Fixed 47 项、In Progress 1 项、Deferred 1 项、Blocked 7 项。原审计建议及基线数据保留在表中；本轮实现与验收逐项见[修复报告](18-remediation-report.md)，暂缓和阻塞的重启条件见[剩余问题](21-remaining-issues.md)。

## P0

| 编号 | 状态 | 问题／证据 | 根因与触发 | 方案及验收 |
| --- | --- | --- | --- | --- |
| [FS-01](10-data-safety-audit.md) | Fixed | 启动恢复覆盖外部新版并删恢复快照。macOS 原生和 GPUI 隔离测试复现 | 同路径会话先读取磁盘新版，恢复合并把旧草稿绑定到新基线，默认自动保存通过两次校验 | 旧快照先独立或冲突恢复，新快照记录可靠基线。分别验证退出期间替换、删除、两份草稿、不变基线、关闭自动保存与未绑定文档 |

## P1

| 编号 | 状态 | 问题／证据 | 根因与触发 | 方案及验收 |
| --- | --- | --- | --- | --- |
| [FS-09](18-remediation-report.md) | Fixed | 未命名稿选择「保存并打开拖入文件」期间继续输入，旧稿落盘后新输入消失。 | 自有面板回调直接写文件并替换缓冲区，漏校验文档修订。 | `audit_drop_save_keeps_typing_during_the_path_prompt` 将真实缓冲区、目标字节和面板返回一起验证。 |
| [FS-10](18-remediation-report.md) | Fixed | 同基线恢复 TXT 后被当作 Markdown，文件形状丢失。 | 合并路径固定重建 Markdown 缓冲区。 | 恢复 UTF-16LE、CRLF 的 TXT 并检查模式与保存后的完整字节。 |
| [FS-02](10-data-safety-audit.md) | Fixed | UTF-16 首个正文字符被丢弃或误解码。四组字节复现，隔离补丁全绿 | 手剥 BOM 后，`FileShape::detect_and_decode` 调用的 decoder 再嗅探开头正文 | 固定已识别端序，核对 LE／BE 与首个 U+FEFF／U+FFFE 编辑后的精确字节 |
| [IME-01](09-ime-and-unicode-audit.md) | Blocked | IME 取消会删除原选区。应用回调隔离复现，Windows 平台调用链确认 | 标记态中的空替换按提交清空，取消失去区别 | 明确取消与提交协议，组合内保留原内容，实机验证取消／提交／撤销及保存防抖 |
| [ARCH-01](07-architecture-audit.md) | Fixed | 修改偏好时写入进程环境，空设置清空启动代理。 | yoagent 的三个协议曾各自创建客户端。 | 每次请求创建并传入独立客户端。三协议均走自设代理，切换保留在途轮次，清空后继承启动环境。[回归](20-regression-report.md) |
| [DEP-01](12-dependency-and-build-audit.md) | Blocked | 当前网络栈有已知修复版本。OSV 和正常依赖树确认 | 通用网络路径启用锁定的 TLS 与 HTTP/2 依赖 | ARM64 上锁定传输栈的信任链、主机名、代理及 h2 已实测。尚缺两平台及真实上游端点。[记录](measurements/dep01-local-tls.json) |
| [PERF-10](01-performance-audit.md) | Fixed | 首个纯文本块为 TXT 初始化 20 个未使用的语法查询，原生打开路径与进程级组件对照确认 | 解析出 PlainText 后仍访问冷的全语言高亮注册表 | 在注册表前返回纯文本的空 spans；冷进程验证首窗、Rust 高亮正对照与二次打开 |
| [PERF-01](01-performance-audit.md) | Fixed | 文档查找逐编辑执行全量匹配和高亮。核心计时及前台链确认 | 修订变更使全篇命中表失效，防抖前先同步扫描，模糊长行有平方路径 | 后台更新并用文档和修订守卫、按挂载范围投影、单独优化模糊算法；验证连续键、跨行正则和全部命中一致 |
| [PERF-02](01-performance-audit.md) | In Progress | 工作区打开和切页同期全量构建。前台更新测试一次建 2501 根 | 工作区替换文档走全量投影，窗口新建已有分批机制 | 首批与按需恢复保住选区和滚动位置，续建复用表格实体，普通段免逐字符归一化。同机 1 MiB 新标签首屏 10.28 → 9.76 ms，全文就绪 147.57 → 120.19 ms。[14 次交错对照](measurements/perf02-prose-ab.json) |
| [PERF-03](01-performance-audit.md) | Fixed | 全部替换对每条命中线性查映射，跨块时重复整篇建表。正常入口源码确认和工作区探针 | 分散命中使查找近似平方增长，范围映射失配时全量回退 | 用按序的一次遍历找区间，批量套用字节编辑和区域重投影，验收正则／零宽／跨块与一次撤销 |
| [RES-01](05-memory-and-resource-audit.md) | Fixed | 最后使用者关闭后正文解码图仍在应用缓存。GPUI 隔离测试复现 | 未提供作用域图片缓存，默认 `App.loading_assets` 延长寿命 | 共享的、以解码字节约束的缓存，最后引用释放；基于缓存键、解码内存、Atlas 分开验收 |
| [MER-01](06-mermaid-audit.md) | Fixed | 可见图表首次生成阻塞前台。512 节点基线及调用链交叉确认 | 正文渲染和预览中的同步布局、读写和生成，两种主题冷缓存各重算 | 正文、预览和 AI 消息订阅后台布局，同键两请求仅执行一次基础布局。完成时按窗口当前源码和主题取图。[回归](20-regression-report.md) |
| [UI-01](08-ui-ux-audit.md) | Blocked | 正文缺少 AccessKit 文本语义。元素红测与供应商源码确认 | 自绘正文无稳定 ID／角色，外层聚焦不创建可访问内容 | 提供稳定 TextInput／TextRun、选择与编辑操作，实机验证 VoiceOver、Narrator 键盘与输入 |
| [FS-04](10-data-safety-audit.md) | Fixed | 后台标签保存关闭期间产生新输入，旧快照提交后标签被关 | `src/editor/workspace/tabs.rs:stage_and_close_cached_tabs` 校验磁盘版本，却缺少与当前草稿的比较 | 提交前复用 `src/editor/workspace/documents.rs:workspace_save_snapshot_is_current`；真正移除前按文档身份及当前版本复核，过期时保留脏标签。回归须含改内容、关闭重开同路径、部分成功三种情形。 |
| [FS-08](10-data-safety-audit.md) | Fixed | 保存当前页时取消后台脏页的自动保存和恢复快照 | `src/editor/persistence.rs:apply_successful_save` 清掉窗口共用的 `autosave_task`，随后没有给其余脏标签补排 | 只完成本次文档的保存，按剩余脏文档重排任务。验证手动保存、另存及同时有 IME 组合输入时各文档独立结算。 |
| [SEARCH-01](04-markdown-correctness.md) | Fixed | 相交模糊命中导致删除命中范围以外的字节 | `src/editor/workspace/search_engine.rs:CompiledQuery::fuzzy_hits` 过滤完全包含，保留部分相交；`src/editor/workspace/find_replace.rs:replace_all_document_matches` 把原版偏移逆序用到已经缩短的块 | 先在同一版本上确定不可相交的替换计划，计数、当前文档和跨文件写入共用。模糊、零宽、UTF-8 以及命中外首尾字节必须逐项断言。 |
| [SEARCH-02](04-markdown-correctness.md) | Fixed | 纯跨段全部替换漏记脏，关闭文档静默丢弃操作 | `src/editor/workspace/find_replace.rs:replace_all_document_matches` 的缓冲区回退支路调用 `write_back_cross_block_source_edit` 并收尾撤销，却遗漏 `mark_dirty_written_back` | 让同一事务负责记脏、刷新版本和安排保存。验收要经过关闭标签、读取磁盘及恢复状态；单验缓冲区文本会假绿。 |
| [SEARCH-03](04-markdown-correctness.md) | Fixed | 混合段内与跨段命中按特定次序漏替换，计数仍报成功 | `src/editor/workspace/find_replace.rs:replace_all_document_matches` 逆序处理，把段内修改交给实体事件，跨段修改立即写缓冲区并重投影 | 后者可在先前事件写回前换掉其目标块。建议同一版缓冲区只提交一份计划；两种排列都核对完整字节与成功计数。 |
| [EDIT-01](04-markdown-correctness.md) | Fixed | 多处提议重做后缓冲区与正文投影不一致 | `src/editor/history.rs:reproject_buffer_changes_regionally` 在推进各次编辑的区间时，假设新区域总在上个区域右边 | 逆序的前方区间被吞掉。保持修改的时间顺序以维护 span，再排序和合并得到的根下标区间。验收同时断言缓冲区、两端实体文本、选区和分屏。 |

## P2

| 编号 | 状态 | 问题／证据 | 方案及验收 |
| --- | --- | --- | --- |
| [FS-11](18-remediation-report.md) | Fixed | 外部在首次校验前或暂存后只变 BOM、换行仍可能被覆盖。 | 打开时以原始字节建立 SHA-256，后台标签、共享缓冲区、保存完成和重启快照沿用。旧数字版本独立恢复。三条窗口回归与[四组原生进程验证](measurements/fs11-native-recovery.json)均通过。 |
| [FS-03](10-data-safety-audit.md) | Fixed | 跨文件替换等最终校验到 rename 间隔较长，源码确认 | 接入已有 staging 和 checked commit，用同步钩子造无损冲突，覆盖剪切工作区及同路径另存 |
| [PERF-11](02-gpui-audit.md) | Fixed | 光标在文末时正文每帧扫描至文末，读块数随文档增长，正文视口大小固定 | 缓存正文焦点及表格单元格命中／未命中。384×2 表格、焦点在侧栏，三次稳定定位的单元格访问从 2,310 降到 0；获得尾格焦点和重建后重新验证。[回归](20-regression-report.md) |
| [PERF-13](01-performance-audit.md) | Fixed | 在已有脚注的段首输入普通字也重建整份注册表。同文档局部对照，中部每键到绘制 8.74 → 2.47 ms | 对有可信区间且引用 ID／顺序未变的段落更新本块；验证普通字及定义、重复脚注、全局顺序、撤销 |
| [PERF-04](01-performance-audit.md) | Deferred | 主线程仍验整盘文件、提交并登记历史，源码确认 | 普通历史排队、原字节免解码及硬件 SHA 已落地。1 MiB 历史注入 30 ms 时，前台 P50 50.09 → 0.08 ms。32 MiB 主文件最终校验与提交 P50 72.06 → 17.95 ms，仍在前台。[分段对照](19-performance-comparison.md) |
| [PERF-05](01-performance-audit.md) | Fixed | 巨型单块突破外层开窗预算，包含 [GPUI 长文本绘制](02-gpui-audit.md) | 表格按实测行高挂载视口与焦点行，均匀长行按可见字形绘制。4,000×8 表格稳定 CPU 帧 P50 473.14 → 3.22 ms，首次建窗及绘制仍需 1124 ms。[四档原始数据](measurements/perf05-large-block-ab.json) |
| [PERF-06](01-performance-audit.md) | Fixed | 拖动大选区每次复制全部高亮实体 ID，源码确认 | 端点变更只处理差分，加入分配次数与选中结果守卫 |
| [PERF-07](01-performance-audit.md) | Fixed | 旧工作区扫描在后台继续读盘，源码确认 | 在每文件和分片间检查取消，复测迅速换词、切根和关窗 |
| [GPUI-02](02-gpui-audit.md) | Fixed | 正文图片每帧复制完整主题与语言表，源码确认 | 占位闭包只携带必要 token 和字符串，保持失败提示、缩放和重试 |
| [RES-02](05-memory-and-resource-audit.md) | Fixed | 搜索驱逐元数据随文件版本无界增长，独立复现 | 清理旧槽，按版本或稳定键更新，限制条数及正文许可；10,000 次同路径更新后与有效条目数同阶 |
| [RES-04](05-memory-and-resource-audit.md) | Fixed | 干净标签与分屏存多份正文及测量数据，源码确认 | 优先共享只读正文和现场，按预算保留；不牺牲未保存稿与撤销，测打开／切换／关闭 |
| [MER-02](06-mermaid-audit.md) | Fixed | 图表磁盘缓存随版本积累，源码确认 | 基础图和显示图两个目录各有 256 个文件、32 MiB 配额。写入合并触发后台维护，首次访问也清理存量。两窗口共享解码，同一 SVG 从磁盘驱逐后仍可使用。 |
| [MER-03](06-mermaid-audit.md) | Fixed | 极宽图缩至约 1.5 px 高，预览放大使用同位图。尺寸实测 | 预览按 SVG 固有坐标处理缩放，按当前视口生成矢量切片。512 节点原宽 73,978.16；原尺寸和 200% 都用实际像素对照验证。[回归](20-regression-report.md) |
| [MD-01](04-markdown-correctness.md) | Fixed | 带空格分隔线被列表吞掉，隔离复现 | 共用块优先级判据，保持原文和容器范围 |
| [MD-02](04-markdown-correctness.md) | Fixed | 从 2 起步的有序项误打断段落，隔离复现 | 区分列表起始和段落中断，覆盖顶层、容器与独立 2 起步列表 |
| [MD-03](04-markdown-correctness.md) | Fixed | GFM 短表格正文行落到段落，隔离复现 | 统一正文行收集判据，保持格映射、分隔与 HTML 结构 |
| [IME-02](09-ime-and-unicode-audit.md) | Blocked | Windows 组合收尾和候选光标依赖消息组合，待实机 | 采集实际 IMM 消息，覆盖焦点转移、候选移动与缩放 |
| [UI-02](08-ui-ux-audit.md) | Fixed | 折叠和任务框缺键盘及可操作语义，源码确认 | Kit 公布折叠和勾选状态。子控件隔离所有正文自定义键位，退格保留原选区，Escape 返回原块。[回归](20-regression-report.md) |
| [UI-03](08-ui-ux-audit.md) | Fixed | 部分浅色文字对比偏低，基于主题计算 | 微调语义 token，验证明暗和各种状态对比与辨识 |
| [ARCH-02](07-architecture-audit.md) | Fixed | 会话写锁未约束修订顺序，源码确认 | 单写者或单调修订，模拟保存逆序，重启恢复最近状态 |
| [PLATFORM-01](11-cross-platform-audit.md) | Blocked | Windows 监听溢出后缺重扫语义，源码确认 | 处理系统丢事件完成状态，验证回退重扫与脏文档一致 |
| [DEP-02](12-dependency-and-build-audit.md) | Blocked | macOS FFI 未来兼容及测试链接告警，构建复现 | 绑定与测试展开表已修正。ARM64 及 Rosetta 各通过 8 项 Blocks 测试，Intel 应用交叉检查通过，待物理 Intel Mac 原生验证 |
| [DEP-03](12-dependency-and-build-audit.md) | Blocked | 工具链和发布输入随时间漂移，源码确认 | ARM64 的两次应用重编及打包已解包核验。五个载荷文件均逐字节一致，两份 pkg 容器摘要不同。缺 Intel 与 Windows MSVC 原生打包。[原始封签](measurements/dep03-package-rebuild.json) |
| [REL-02](13-testing-and-reliability.md) | Fixed | 成功导出用例能因失败提前通过，源码确认 | 固定 Chromium 路径的至少一组实际产物冒烟断言，保留缺浏览器的专门用例 |
| [FS-05](10-data-safety-audit.md) | Fixed | 一项损坏的历史元数据阻断普通保存 | `src/editor/persistence.rs:StagedDocumentWrite::prepare_with_baseline` 依赖 `src/config/file_history.rs:capture_baseline_with` 枚举旧历史。隔离损坏元数据、保留其余可恢复字节，仍为当前磁盘正文建立可靠基线，再允许保存。验收须保留“恢复历史前备份失败就中止”的现有契约。 |
| [FS-06](10-data-safety-audit.md) | Fixed | 剪枝使尚保留的历史版本引用失效 | `src/config/file_history.rs:load_and_prune` 与 `src/editor/file_history.rs:select_file_history_version` 应通过稳定的版本序号衔接，在历史锁内解析当前表示。分别验收版本已删除与版本已转换。 |
| [FS-07](10-data-safety-audit.md) | Fixed | 目标路径事件无法刷新用别名打开的干净文档 | `src/editor/workspace/tabs.rs:reload_externally_changed_document_with_recheck` 识别同一文件，`apply_disk_reload` 又按路径字面值筛选。保留展示路径，在两段使用同一身份。加覆盖脏标签不被后台覆盖的对照。 |
| [SEARCH-04](04-markdown-correctness.md) | Fixed | 程序化替换误触发选区配对标点 | `src/editor/workspace/find_replace.rs:replace_all_document_matches` 调用 `src/components/block/input.rs:Block::replace_text_in_range`，触发选中文字后键入配对标点的包装规则。给程序化替换定义字节范围和字面替换规则，在活动、非活动和未打开文档间对齐，键盘输入仍须保留配对行为。 |
| [EDIT-02](04-markdown-correctness.md) | Fixed | 强制续建丢失根区间，查找末段跳回首批末尾 | `src/editor/tree.rs:DocumentTree::flush_pending_tail` 丢弃导入器返回的根区间。让强制续建与普通续建共用区间安装与运行时收尾，再验证查找、选区及随后在尾部编辑。[定序探针](evidence/projection-find-rendered-tail.patch) |
| [PERF-08](01-performance-audit.md) | Fixed | 源码每批续建反复复制剩余尾部 | 源码续建复用一份尾部原文，探针确认地址稳定；修改已建前缀后每批访问的根数等于新增根数，逐根核对源区间与行号。完整工作区 TXT 打开见[修复版采样](19-performance-comparison.md)，单批 CPU 峰值与长期驻留未单独测量。 |
| [PERF-09](01-performance-audit.md) | Fixed | 代码状态栏每次修订扫描全文，续建期间还会少计一行 | 代码／纯文本标签直接读缓冲区行数。验收普通字输入、换行、末行为空、首块与尾部接缝。整次按键还会触发源码行号栏的其他更新，12.15 ms 只对应计数这一步。 |

## P3

| 编号 | 状态 | 问题／证据 | 方案及验收 |
| --- | --- | --- | --- |
| [PERF-12](01-performance-audit.md) | Fixed | 普通键入多次线性查找同一根。34,817 根的末段映射 P50 为 119.29 → 20.04 µs，整键 P95 未改善 | 复用现有块位置索引，核准索引实体并保留回退，验收首中末段输入延迟及原文字节 |
| [PERF-14](03-benchmark-report.md#重用首次解码的文件形状) | Fixed | 文件首次解码已取得形状，挂原字节时再次解码整篇。在 10 MiB UTF-8 样本上该组件可节省 7.47 ms | 把已校验的 FileShape 随文件带到编辑器，保留原始字节，验证 BOM、编码、换行、非法字节、重载和无修改写回 |
| [RES-03](05-memory-and-resource-audit.md) | Fixed | 关闭分屏后宿主保留少量订阅句柄，源码确认 | 按组生命周期持有，开关循环后句柄数回到基线 |
| [RES-05](05-memory-and-resource-audit.md) | Fixed | LaTeX 磁盘配额只在首次初始化施行，源码确认 | 公式缓存持续限制到 512 个文件和 64 MiB，以原子替换处理并发写。窗口持有 SVG 正文，最后一个使用者退出后释放解码图。 |
| [REL-01](13-testing-and-reliability.md) | Fixed | 默认测试包含墙钟比例断言，源码确认 | 改断言为比较／驱逐计数，墙钟数据继续在专用基准收集 |

基线的最后一个正文图片使用者关闭后，GPUI 仍保留解码图。修复版通过双窗口共享、关闭及失效重载回归，基线解释见 [资源专项](05-memory-and-resource-audit.md)。

本轮执行记录见[逐项修复报告](18-remediation-report.md)、[性能实测](19-performance-comparison.md)和[回归记录](20-regression-report.md)。
