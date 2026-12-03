# 打开、编辑与渲染性能基准

打开文件、连续输入和正文绘制使用不同的计时边界。表内倍率为同一场景下的基线耗时除以候选耗时。配对节省取各对时间差的中位数，因此可能与两列 P50 直接相减略有差异。[原生首窗](#日常打开与首窗) · [工作区打开](#在已打开的工作区打开正文) · [逐键输入](#关闭搜索后连续输入) · [重绘与滚动](#正文重绘与滚动)

## 环境与测量方法

审计基线为 `c4d541a6ab890036f8b9ede221b20c9876965cad`。宿主为 Apple M4、10 逻辑核、16 GiB 内存，macOS 26.5（25F71），Rust 1.99.0，Python 3.12.13，Node 24.2.0。2026-12-02 至 03 执行。极限核心基准的部分样本与构建重叠，统计用于定位趋势，不用作墙钟门禁。

`tools/audit/benchmark.py` 从同一 Cargo profile 的实际应用构建解析已链接依赖，复用工作树中的生产核心方法。核心 Debug 为本仓库的 app O0 和原有重依赖优化，Release 为 O3、单 codegen unit、全 LTO、panic abort。计时包括操作和构造其返回值；测量分为三条路径：

| 路径 | 测量边界 |
| --- | --- |
| 核心进程 | 真实 `encoding::load_document`、规范化、`TextBuffer` 建表／局部编辑／快照、导出选项下的 pulldown-cmark 事件消费、`CompiledQuery::find_all`。等长字面替换度量按命中拼接字符串，应用整页替换另用工作区探针 |
| 编辑器测试窗口 | 现有 `manual_markdown_load_probe` 经实际 `Editor` 构造、物化、模拟绘制和一次编辑，采用 GPUI Noop 文本与测试平台；`construct_ms` 会排空物化任务，`editor_constructor_ms` 是构造器内段。原字段 `steady_p95_ms` 实际取四帧中的最大值 |
| 原生应用 | Debug／Release 进程启动到 `main.rs:log_startup_phase` 输出 `first window opened`。首轮为新临时 bundle 第一次运行，后续 11 次使用同一 bundle 并逐次新建配置。OS 页缓存未清空，首轮仅作冷启动近似 |

混合材料精确为 10 KiB、100 KiB、1 MiB、10 MiB、50 MiB、100 MiB，包含普通文本、标题、列表、代码、混合文字与 emoji。100 KiB 单形状矩阵另外覆盖超长单行、三至四层嵌套、约 120 行一张的表格、大量图片引用、大量 Mermaid 围栏和未闭合输入。图片引用指向测试用的缺失路径，SVG 生成另用图表语料并隔离缓存，两个步骤避免远程请求。每个核心常用规模 21 次，大规模 7 次，独立形状 11 次。均值和 nearest-rank P50／P95／P99 存在 JSON 中，7 或 11 次采样的高分位接近最大值。每个子进程设超时和采样 RSS 上限，默认 30 秒、1536 MiB。内存值用 `wait4` 的峰值 RSS，本机监测每约 100 ms 采样，触限时允许出现少量越界。CPU 为子进程用户态和系统态时间除以进程外壁钟时间，短样本受进程启动和轮询间隔影响。

## 日常打开与首窗

macOS 26.5 ARM64，`c4d541a6` 的生产 Release 二进制。每组五个新进程，各组每轮乱序交错。配置、会话、最近文件及数据集中在各进程自己的临时目录，关闭更新与自动保存。样本是固定前缀、逐级加长的混合中英文段落、标题、列表、引用及行内样式；同字节生成 `.md` 和 `.txt`。复用 OS 文件页缓存，没有清缓存或重启宿主机。CLI 路线 45/45 成功，会话路线 35/35 成功。会话路线单篇不超过 1 MiB，3 秒超时，约 50 ms 轮询 RSS，768 MiB 终止线，观测最高约 326 MiB。

| 输入 | CLI 首窗 P50（ms） | CLI `editor installed` 后 P50（ms） | 会话首窗 P50（ms） | 会话 `editor installed` 后 P50（ms） |
| --- | ---: | ---: | ---: | ---: |
| 空窗 | 365.4 | 85.8 | 350.6 | 82.5 |
| Markdown 10 KiB | 369.1 | 93.7 | 353.4 | 86.5 |
| Markdown 100 KiB | 378.0 | 102.8 | 361.9 | 95.0 |
| Markdown 1 MiB | 378.2 | 107.8 | 473.7 | 201.7 |
| Markdown 10 MiB | 494.6 | 181.6 | — | — |
| TXT 10 KiB | 497.1 | 220.4 | 463.5 | 200.8 |
| TXT 100 KiB | 498.0 | 218.5 | 466.0 | 204.7 |
| TXT 1 MiB | 508.3 | 227.0 | 476.1 | 209.5 |
| TXT 10 MiB | 583.5 | 296.0 | — | — |

`src/main.rs:main` 先调用 `src/editor/encoding.rs:load_document`，整个文件同步读取、编码嗅探和解码完成后才调用 `src/app_menu.rs:open_editor_window_from_document`。构造器还会归一行尾、构建全文索引及首批块。GPUI Kit `open_window` 调到当前 vendored `app.rs:App::open_window`，内部同步执行 `Window::draw`，所以 CLI 的日志已经包含页面初次 CPU layout/prepaint/paint 和 scene 构建。`draw` 仅置 `needs_present`，`Window::present` 由帧调度另行提交给平台绘制。CLI 日志也包含最近项写入/菜单安装/恢复检查等固定工作，时间不能直接归因为单一模块，也不能作为 GPU 可见、搜索/输入可用、所有尾部块完成的时间。空窗没有经过带参数分支的显式菜单安装，空窗对照也不宜直接相减当算法开销。

工作区文件树 `src/editor/workspace/render_tree.rs` 的点击处理、标签激活和会话活动页复用 `src/editor/workspace/tabs.rs:open_workspace_file_in_mode`。会话启动先构建窗口和空工作区，随后在同一启动回调同步调用这一打开入口，其首窗日志已越过打开函数，未证明含正文的首帧已经显示。普通渲染态 Markdown 打开会同步读取、解码、算版本、捕获标签状态，再经 `src/editor/file_drop.rs:replace_document_content` 与 `src/editor/document/import.rs:rebuild_root_blocks_from_buffer` 物化所有根块，还会重新构建前瞻和派生状态。已有结构红测在同一更新内发现 2,501 根，待处理尾部为空。CLI 的新 Markdown 窗口首批限制在 2,000 根，整文件读/解码、切行与前瞻仍同步；余下块由前台任务分批推进。1 MiB 的不同入口阶段中位数 107.8 对 201.7 ms 与这一差异方向相符，两个原生批次没有相同的窗口构造顺序，因果主要由结构探针支撑。查看 [CLI 原始记录](measurements/daily-open-macos-release.json)、[会话原始记录](measurements/daily-open-macos-workspace-release.json) 与 [复现脚本](evidence/daily-open-macos.py)。

### 小 TXT 的固定启动费用

10 KiB TXT 在初次编辑器安装以后比同字节 Markdown 多约 127 ms；100 KiB、1 MiB 分别多约 116 ms、119 ms。根因之一已隔离验证。`file_drop.rs:build_source_document_roots` 按 `CodeBlock` 建 `.txt` 首块，`components/block/runtime/code.rs:sync_code_highlight` 调 `components/markdown/code_highlight.rs:highlight_code_block`。`txt` 解析出 `PlainText`，首块未超长度阈值时第一次访问 `CODE_HIGHLIGHT_REGISTRY`，会在前台构建默认配置的 20 个 Tree-sitter 查询，随后才发现 PlainText 没有注册项。依赖用 Release fingerprint 精确匹配，隔离 rustc 构建只移除不参与测量的主题颜色映射。每个样本新进程，基线第一次 TXT 高亮 P50 113.434 ms，若在访问注册表前对 PlainText 返回相同的空 spans，则为 2.125 μs（各 9 次）。Rust 正对照两版都返回逐项相同的非空 spans，依旧支付整表构造。这个对照说明有约 113 ms 的冷组件成本；整窗实测见本节配对结果。短期添加 PlainText 早返回，长期按实际语言延迟构建并缓存失败结果；验收覆盖纯文本首次打开、Rust/Markdown 围栏高亮、冷暖两轮、错误/不支持语言和大源码行。见 [高亮对照](measurements/daily-open-cold-highlight.json) 与 [脚本](evidence/daily-open-cold-highlight.py)。

### 原生窗口的配对实验

在独立副本应用 [实验补丁](evidence/daily-open-native.patch)，按进程选择纯文本早返回或 Markdown 首批 128 根。测试对同一输入把原口径与新口径配成一对，每对随机先后，空窗开关切换作为对照。5 对/组、共 90 个进程均取得首窗标记，50 ms RSS 采样最高 251.7 MiB，终止线 768 MiB、单次超时 5 秒。100 KiB TXT 的候选组保留一条 1189.2 ms 的首窗异常值，其余四条为 372.1–387.9 ms。用每对差的 P50 表达收益，表中正值为缩短。见 [原始配对记录](measurements/daily-open-macos-native-ab.json)。

| 输入与开关 | 首窗 P50 原→实验（ms） | 首窗配对缩短 P50（ms） | 安装后阶段配对缩短 P50（ms） |
| --- | ---: | ---: | ---: |
| 空窗对照 | 356.9→359.9 | -3.5 | -0.7 |
| Markdown 10 KiB，2000→128 根 | 362.9→362.6 | 2.8 | 0.4 |
| Markdown 100 KiB，2000→128 根 | 377.8→364.6 | 14.5 | 9.0 |
| Markdown 1 MiB，2000→128 根 | 387.4→384.0 | 1.9 | 6.6 |
| Markdown 10 MiB，2000→128 根 | 447.2→434.0 | 14.0 | 13.1 |
| TXT 10 KiB，跳过无用注册表 | 501.6→376.8 | 118.2 | 120.4 |
| TXT 100 KiB，跳过无用注册表 | 493.0→379.6 | 113.9 | 116.9 |
| TXT 1 MiB，跳过无用注册表 | 496.4→383.3 | 114.4 | 118.8 |
| TXT 10 MiB，跳过无用注册表 | 573.3→456.1 | 116.2 | 118.2 |

纯文本的固定收益与高亮组件的 113 ms 冷耗时相符。10 KiB TXT 从 main 到首窗耗时降至原来的 75%，对应 1.33×，已经完成编辑器安装之后的阶段从 220.6 ms 到 100.2 ms，对应 2.20×。其余路径大体保留启动固定支出。Markdown 仅调整 CLI 初始根预算，改善幅度较小且不均匀，还需要验证首屏覆盖、后续帧和立即操作尾部的正确性。已有工作区打开仍同步构建整棵投影，应单独按首屏预算改造入口并复测。

隔离 Release 从同一提交的归档建立，复用锁定的 GPUI 子模块与 APFS 克隆缓存，原生产二进制 SHA256 保持 `62e0c6dd54754073d01812e9fc2462432d6e71f38957c319a1bcd3e49b543c78`。应用补丁并编译独立 Release 后，用 `python3 docs/audit/evidence/daily-open-macos.py <实验二进制> --ab --repeat 5 --timeout 5 --rss-limit-mib 768 --output <新JSON路径>` 重跑。A/B 探针不使用 GPU 首次展示信号，其产物持续时间限于源代码所示首窗日志边界。

### 重用首次解码的文件形状

`encoding.rs:decode_loaded_document` 首次解码得到 `FileShape` 后只将 `raw`/`text` 交给 `LoadedDocument`，`editor/mod.rs:attach_file_origin` 又对原字节调用 `FileShape::detect`，其实现再次进入 `detect_and_decode`。隔离 UTF-8 文件实验直接使用产品 `FileShape`，读盘、解码、二次探测，与读盘、解码、重用返回形状交错运行，验证文本、原始字节与最终形状都相同，21 样本/组。读盘组件 P50 在 10/100 KiB、1/10 MiB 分别为 0.069→0.048、0.352→0.213、1.906→0.987、15.587→8.120 ms，10 MiB 节约 7.467 ms。该路径的局部优化对小文件低于毫秒，优先度在 TXT 冷查询和工作区同步物化之后。实现可把形状随同一次读取返回，不再重新解码；验收须对 BOM、CRLF、UTF-16/GB18030、未编辑原字节返回、非法文件拒绝、重载及旧起始来源逐条核对。复现用 `rustc --edition=2024 -C opt-level=3 -C lto=fat -C panic=abort -L dependency=target/release/deps --extern encoding_rs=target/release/deps/libencoding_rs-ed59e77f01f6688b.rlib docs/audit/evidence/daily-open-file-shape.rs -o "$probe_dir/probe"`，再运行 `"$probe_dir/probe" "$probe_dir"`，目录此前只含探针程序。见 [原始 CSV](measurements/daily-open-file-shape.csv) 与 [探针](evidence/daily-open-file-shape.rs)。

## 在已打开的工作区打开正文

每档创建 5 个已经绘制完毕的空编辑窗口，走文件树共用的 `src/editor/workspace/tabs.rs:open_workspace_file`。从调用前开始计时，分别记录返回和紧随其后的第一遍显式 `Window::draw`。计时后检查首段几何、缓冲区全文及实际挂载行。使用 macOS Apple CoreText、GPUI 测试窗口、Release、同一进程。普通中英文段落的数量随文件增长。5 次的 P95 等于最慢样本，10 KiB 档包含本进程首次打开，五次区间为 6.22–26.03 ms。

| Markdown 大小 | 实际段落 | 打开调用返回 P50 | 到第一遍正文绘制 P50 | 到绘制 P95 |
| --- | ---: | ---: | ---: | ---: |
| 10 KiB | 106 | 5.74 ms | 6.56 ms | 26.03 ms |
| 100 KiB | 1,046 | 12.60 ms | 13.43 ms | 14.09 ms |
| 1 MiB | 10,597 | 95.57 ms | 96.47 ms | 100.04 ms |

1 MiB 场景的大部分时间已经花在打开函数返回之前。现有结构探针同时确认工作区首个更新就构建整篇根块。该入口、CLI 新进程打开、会话恢复首窗三者的起止事件不同。[工作区逐次采样](measurements/daily-workspace-open.csv) · [输入与打开探针](evidence/daily-text-session.rs)

### 新标签只建首批根的对照

工作区已经打开一份文件。从同一 `open_workspace_file` 入口打开全新的渲染态 Markdown 标签，隔离开关只改变这类新标签的物化方式。当前路径一次建完所有根，候选先建 128 根，之后复用正常的每批 250 根前台续建。两者共用同一 Release 测试二进制、同一输入和真实 CoreText。每种规模每条路径交错做 7 次。首个正文场景前显式调用绘制，然后让测试执行器自然排空。表中每项均从打开调用前起算。

| 新标签 | 调用返回 P50，当前→分批 | 首次正文绘制 P50，当前→分批 | 首次绘制比值 | 全文自然排空 P50，当前→分批 |
| --- | ---: | ---: | ---: | ---: |
| 100 KiB，1,047 根 | 12.22 → 5.87 ms | 13.18 → 6.73 ms | 1.96× | 20.44 → 24.16 ms |
| 1 MiB，10,598 根 | 91.18 → 12.58 ms | **92.24 → 13.63 ms** | **6.77×** | **99.63 → 171.48 ms** |

1 MiB 首次绘制的 7 次区间分别为 90.00–94.42 和 13.17–14.15 ms。首场景早约 79 ms，全部物化晚约 72 ms。总根数包含空尾块。28 次开页逐份检查首帧几何、全文字节和自然续建后所有根的源码区间，尾段选区定位正确。另有 4 次在尾部仍待建时编辑首段并验证最终全文。该原型未计时续建期间的首键，也没有证明原生窗口一定先画一帧再调度下一批。先修 EDIT-02，再验首屏后各前台批的最大用时、首键、立即访问尾部和切页取消，才能决定可用的批量。命令行新开窗口的测量是另一条入口。[逐次记录](measurements/daily-workspace-open-ab.csv) · [环境、统计与断言](measurements/daily-workspace-open-ab.json) · [隔离补丁](evidence/daily-workspace-open-ab.patch)

## 关闭搜索后连续输入

五个窗口分别在已经打开且完全物化的首段连续输入 32 个中英文字，每个档位 160 键。通过 `VisualTestContext::simulate_input` 派发已提交字符并等待 GPUI 执行器停放，随后从同一起点记录到一次显式 CPU 绘制完成的累计耗时。逐键核对已插入字节、文档长度、焦点和可用布局，窗口关闭前再比完整正文。这里测到 CPU 场景，物理键盘、输入法组字、GPU 提交和屏幕刷新在计时边界之外。

| Markdown 大小 | 输入处理 P50／P95 | 输入到绘制 P50 | P95 | P99 |
| --- | ---: | ---: | ---: | ---: |
| 10 KiB | 0.90／1.25 ms | 1.64 ms | 2.15 ms | 3.21 ms |
| 100 KiB | 0.96／1.17 ms | 1.70 ms | 1.97 ms | 2.52 ms |
| 1 MiB | 1.92／2.50 ms | 2.68 ms | 3.30 ms | 3.97 ms |

[480 次 Markdown 输入](measurements/daily-workspace-input.csv) · [运行配置与进程资源](measurements/daily-text-release-run.json)

### 纯文本 TXT 的连续输入

将相同的中英文段落保存为 TXT，经工作区打开并完全物化，确认进入源码模式后，在首块连续输入 32 字。每档五个窗口，逐键断言内容、长度、真实输入焦点和首块已绘制。使用 Release 与 Apple CoreText，计时边界与上面的 Markdown 连续输入相同。

| TXT 大小 | 输入处理 P50／P95 | 输入到绘制 P50 | P95 | P99 |
| --- | ---: | ---: | ---: | ---: |
| 10 KiB | 2.65／3.42 ms | 3.13 ms | 4.03 ms | 7.17 ms |
| 100 KiB | 5.36／5.79 ms | 5.85 ms | 6.32 ms | 6.79 ms |
| 1 MiB | 5.57／6.09 ms | 6.06 ms | 6.70 ms | 7.01 ms |

三档均取首次打开已完成后的连续输入。第一个纯文本块的高亮注册表初始化只会影响冷打开。[480 个逐键样本](measurements/daily-txt-input.csv) · [运行配置](measurements/daily-txt-input-run.json)

另用 macOS `sample` 对相同构建单独运行 TXT 会话取样 2 秒。一条 `CTLineCreateWithAttributedString` 调用分支出现在测试线程 1,387 个栈样本中的 624 个，其下包含排版器初始化与字形编码。取样窗口包含输入、绘制及该会话内的其他工作，应用的 Release 符号已裁剪。结合 `src/components/block/element/text_element.rs:BlockTextElement::request_layout` 以整个块版本判断 shape memo，优先验证单字输入时本块未变硬行的复用。正式对照应统计重新排版行数、保持宽度与字体失效语义，再另量逐键收益。[采样分支与构建标识](measurements/daily-txt-coretext-sample.txt)

### 编辑位置与源码映射的 A/B

在同一个 Release 进程、同一版本的文档和同一目标块，对当前线性寻根与复用已有根索引交替计时。四档普通文档、三档脚注文档，每档各取首、中、尾三个目标，基线与候选每组各 13 次，共 546 个有效样本。每次插入 `x` 后通过真实退格动作还原，并核对文本、脚注序号、元素焦点、挂载及源码映射。普通样本每次落笔构建 3 次局部映射、共映射 3 根；脚注样本分别为 2 次、2 根。这一计数不包括寻找这几根以前的前缀扫描。

| 普通段落位置 | 输入到绘制 P50，当前→根索引 | P95，当前→根索引 |
| --- | ---: | ---: |
| 205 根，文末 | 1.205 → 1.216 ms | 1.308 → 1.381 ms |
| 8,705 根，文末 | 2.610 → 2.524 ms | 3.139 → 3.002 ms |
| 34,817 根，文末 | 10.002 → 9.453 ms | 10.648 → 11.767 ms |

34,817 根时，文末定位映射的 P50 从 119.29 降到 20.04 µs，约 5.95×。同一键从派发到绘制只减少约 0.55 ms（1.06×），13 次里的最大时延反而上升。该原型对小文档几乎没有影响。修复优先级低于去掉整篇引用重建，每组 13 个样本的 P95 与 P99 均为最大值。[逐次输入、映射耗时与重建次数](measurements/daily-edit-root-index.csv) · [根索引隔离补丁](evidence/daily-edit-index-experiment.patch)

### 段落含脚注时的逐键成本

在约 582 KB 的样本末段，输入位置远离已有 `[^audit]`。普通段的输入到绘制 P50／P95 是 2.61／3.14 ms，含脚注的段是 9.17／10.72 ms。脚注组 234 次普通字输入，每次重建一次全文引用注册表，普通组 312 次均为零。单独改根索引后，脚注组在相同规模和位置仍为 9.33／11.89 ms。这组对照同时改变了段落内容与全文的脚注定义，可用于定位回归路径。[输入实测](measurements/daily-edit-root-index.csv) · [引用刷新调用链](01-performance-audit.md#连续输入普通文字)

在**同一份含脚注的文档**上做局部更新的独立 A/B。8,192 段正文、581,763 字节，共 8,705 根，只有三段引用同一个定义。每种位置和模式各 13 次，每次在短段段首通过标准输入入口插入同一个普通字母，随后退格还原。候选在既有源码区间可信、行长受限、段首恰好多一个字母、唯一尾部脚注及绑定都匹配时，复用既有注册表并更新当前块可见编号。未知情形仍全量刷新。

| 所在段落 | 输入处理 P50，当前→局部 | 输入到绘制 P50，当前→局部 | 输入到绘制 P95，当前→局部 | P50 比值 |
| --- | ---: | ---: | ---: | ---: |
| 文档中部 | 7.86 → 1.69 ms | **8.74 → 2.47 ms** | 9.74 → 3.10 ms | **3.54×** |
| 文档尾部 | 8.02 → 1.72 ms | **8.93 → 2.58 ms** | 9.75 → 3.37 ms | **3.46×** |

52 键均验证缓冲区全文、上标、光标、退格还原。每个基线样本重建全文一次，候选均为零。另验证了中文段首输入可以保留编号，脚注 ID 或定义变更重新绑定，中文标点触发回退。生产实现需将复用条件绑定到明确成功的局部写回，扩展到任意光标位置、复合行内语法和输入法组合时须分别回归。表中倍率仅对应受控的已有脚注段首输入。[逐键结果](measurements/daily-edit-footnote-ab.csv) · [运行记录](measurements/daily-edit-footnote-release-run.json) · [隔离补丁与语义回归](evidence/daily-edit-footnote-experiment.patch)

### TXT 点编辑的对照

仓库既有的 `src/editor/tests/loading_chunks.rs:manual_code_load_probe` 直接在已打开的源码首块插入一个 ASCII 字符，再绘制。每档 5 个新测试进程，每次核对序列化后的字节数增长 1。10 KiB／100 KiB／1 MiB 的更新 P50 为 0.6／0.6／0.8 ms，随后一次显式绘制 P50 为 0.3／0.4／0.4 ms。此项使用 Noop 文本后端、直接块更新和 0.1 ms 日志精度，只用于源码路径的对照。[逐次记录](measurements/daily-txt-point-edit.csv)

## 正文重绘与滚动

先看文档首段有光标时的日常浏览。每档 5 个窗口，在每个窗口内把视口从顶部向下依次跳到总可滚距离的 1/40 至 32/40，每次显式绘制并读取实际挂载的首行。计时不含设置偏移，每档 160 帧，包含不同位置新行的布局与排版。

| 普通 Markdown | 跳到新位置绘制 P50 | P95 | P99 |
| --- | ---: | ---: | ---: |
| 10 KiB | 0.87 ms | 1.09 ms | 3.27 ms |
| 100 KiB | 0.88 ms | 0.98 ms | 1.05 ms |
| 1 MiB | 1.23 ms | 1.47 ms | 1.54 ms |

再把光标留在末段，向前滚至约四分之一处。每组按 A/B/B/A/A/B 顺序交错，各有三次独立文档，测 48 个稳定绘制帧，再测 48 个连续滚动帧（每帧 24 逻辑像素）。结果取**各轮分位数的中位数**，每种规模和模式各 144 帧，覆盖真实 CoreText 和 CPU 场景。滚动偏移前进 1,152 像素，连续视口挂载 47 行，两条路径的选区与滚动结果一致。每次旧路径查访 2,048 或 16,384 个块，焦点及树结构不变时新路径查访 0 个。

| 段落数与行为 | 帧 P50 当前→缓存 | 帧 P95 当前→缓存 | P50 比值 |
| --- | ---: | ---: | ---: |
| 2,048 · 固定视口重绘 | 0.770 → 0.729 ms | 0.845 → 0.778 ms | 1.06× |
| 2,048 · 连续滚动 | 0.778 → 0.739 ms | 0.882 → 0.796 ms | 1.05× |
| 16,384 · 固定视口重绘 | 1.176 → 0.756 ms | 1.435 → 0.871 ms | 1.56× |
| 16,384 · 连续滚动 | 1.209 → 0.762 ms | 1.462 → 0.859 ms | 1.59× |

16,384 段的连续滚动每帧约省 0.45 ms。候选与基线在三轮的 P50 范围为 0.762–0.764、1.170–1.231 ms。该比值描述强制执行一帧 CPU 绘制的耗时。实际窗口是否因该工作错过刷新时刻，还受其他同帧工作、GPU 和屏幕刷新率影响。[跳滚原始帧](measurements/daily-workspace-scroll.csv) · [焦点 A/B 各轮分位数和访问计数](measurements/daily-render-focus.csv) · [隔离补丁](evidence/daily-render-focus-ab.patch)

## 核心规模趋势

下表耗时为 P50 毫秒，RSS 为测试进程峰值 MiB。混合语料在 10 MiB 有 23,710 次字面命中，100 MiB 有 237,125 次。以下 RSS 汇总了该子进程所有阶段、分配器和常驻库内存。

| 大小 | Debug 读盘解码 | Release 读盘解码 | Debug 建缓冲 | Release 建缓冲 | Debug 搜索 | Release 搜索 | 峰值 RSS Debug／Release |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 10 KiB | 0.033 | 0.039 | 0.098 | 0.009 | 0.132 | 0.012 | 10.5／8.0 |
| 100 KiB | 0.241 | 0.208 | 0.923 | 0.103 | 1.414 | 0.078 | 11.2／8.6 |
| 1 MiB | 2.306 | 0.936 | 9.555 | 0.508 | 14.289 | 0.430 | 18.5／16.0 |
| 10 MiB | 22.619 | 8.819 | 95.320 | 4.800 | 143.085 | 3.912 | 410.5／407.8 |
| 50 MiB | 112.271 | 45.032 | 479.259 | 24.506 | 705.344 | 19.822 | 662.7／800.3 |
| 100 MiB | 225.646 | 89.164 | 962.649 | 50.642 | 1398.667 | 40.122 | 1350.1／1459.7 |

Release 100 MiB 消费导出解析事件 P50 116.93 ms，Debug 202.47 ms，两者约 408 万事件。Release 10 MiB 搜索 P95 4.00 ms，100 MiB P95 45.05 ms。原始核心进程在 10 MiB 以上采样到约一个逻辑核的 CPU 使用。含原始字节、解码文本、规范化文本、缓冲区与替换结果的组合度量在 10 MiB 附近出现 RSS 台阶，单凭该数据无法归因给一个分配点。下一步应用单独操作子进程和分配采样定位。

单形状的事件数与文件字节相关性很弱。100 KiB 的一行样本为 3 个导出事件，列表约 37,226、表格约 43,500。Debug 表格字面搜索 P50 12.49 ms，混合样本 1.41 ms。对照高命中、超长块与编辑器投影量至少三个输入维度才适合建立预警。 [Debug 混合](measurements/debug-mixed.json) · [Release 混合](measurements/release-mixed.json) · [Debug 形状](measurements/debug-shapes.json) · [Release 形状](measurements/release-shapes.json)

## 极限文档的启动与完整物化

| 原生启动 | 首轮 | 后续 n | 均值 | P50 | P95／P99 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Debug | 975.9 ms | 11 | 333.9 ms | 332.6 ms | 342.8 ms |
| Release | 580.7 ms | 11 | 320.4 ms | 318.6 ms | 344.8 ms |

单轮冷近似可能含首次启动缓存、签名验证及系统调度差异，不能归结为 Release profile 单个选项。脚本在日志出现后结束隔离进程，合成器首次 present 不在计时范围。 [Debug 启动](measurements/macos-startup-debug.ndjson) · [Release 启动](measurements/macos-startup-release.ndjson)

| Debug 无窗口 | 构造器 P50 | 含排空 P50 | 首次手动 draw P50 | 点编辑更新 P50 | 峰值 RSS 范围 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 10 KiB，5 次 | 131.1 ms | 136.5 ms | 1.2 ms | 1.4 ms | 87 MiB |
| 100 KiB，5 次 | 160.0 ms | 168.0 ms | 1.3 ms | 1.7 ms | 94 MiB |
| 1 MiB，5 次 | 303.0 ms | 558.1 ms | 5.9 ms | 5.8 ms | 177 MiB |
| 10 MiB，5 次 | 636.1 ms | 7578.3 ms | 43.0 ms | 51.3 ms | 861–1110 MiB |
| 50 MiB，1 次 | 2133.7 ms | 20 秒终止 | — | — | 1416 MiB |
| 100 MiB，1 次 | 4030.5 ms | RSS 限值终止 | — | — | 1553 MiB |

10 MiB 样本完全展开至 61,648 个可视块。构造后排空远高于首次构造，实际窗口路径可以先显示部分投影，仍需逐批统计并记录实际可交互时刻。测试点编辑也包含 GPUI 实体事务，平台键盘到合成器反馈仍待测。 [无窗口原始结果](measurements/debug-editor.json) · [性能调用链](01-performance-audit.md)

## 专项操作与多标签资源

用隔离测试副本的正常编辑器入口替换每个独立段落的一处文字，前台 update 到返回的 Debug 样本如下。每轮断言完整命中数和最终全文，对照核心字面替换可知耗时主要在编辑器路径。

| 命中与根段落数 | n | 平均 | P50 | P95／P99 |
| --- | ---: | ---: | ---: | ---: |
| 250 | 5 | 0.833 秒 | 0.833 秒 | 0.837 秒 |
| 500 | 5 | 2.677 秒 | 2.674 秒 | 2.707 秒 |
| 1000 | 5 | 9.503 秒 | 9.505 秒 | 9.541 秒 |

多标签样本为每页 159,300 字节、900 个标题和 900 段正文。8 次打开与 16 次切换 P50 为 77.4 和 76.9 ms，P95 为 78.2 和 78.4 ms。40 次按滚动偏移手动绘制 P50/P95/P99 为 3.58/4.06/4.49 ms，采用 Noop 文本系统，无真实滚轮、GPU 或 vsync。8 个标签保留正文合计 1,274,400 字节，关闭后计数归零。单一进程的阶段 RSS 为 43.7 MiB（空）、74.4 MiB（1 页）、99.4 MiB（4 页）、100.9 MiB（8 页）和 111.8 MiB（全关闭）；数字同时包含分配器高水位和框架缓存。 [工作区探针数据](measurements/debug-workspace.json) · [探针源码](evidence/workspace-performance-tests.rs)

## 模糊匹配隔离实验

Debug 单行无结尾字符的字面模糊查询在 512／1024／2048／4096 字符处 P50 为 2.99／10.66／45.72／180.32 ms，接近平方增长。Release 分别为 0.134／0.537／2.16／8.64 ms。在隔离副本先验证最后一个查询字符存在，等价地快速返回无命中，4096 字符样本 P50 约 0.13 ms。该实验只说明缺失字符分布下的改进，尾字存在时仍可重复遍历，算法验收需包括正样本、连续重复字符与复杂 Unicode，且与后台命中发布分开计量。 [Debug 模糊](measurements/debug-fuzzy.json) · [隔离补丁](evidence/fuzzy-suffix-prefilter.patch) · [实验数据](measurements/debug-fuzzy-prefilter-experiment.json)

## 复跑

从仓库根目录执行：

```sh
cargo build --locked
cargo build --locked --release
python3 tools/audit/benchmark.py --repeats 21 --large-repeats 7 --output target/audit-debug.json
python3 tools/audit/benchmark.py --profile release --repeats 21 --large-repeats 7 --output target/audit-release.json
python3 tools/audit/benchmark.py --mode mermaid --output target/audit-mermaid.json
python3 tools/audit/benchmark.py --mode editor --editor-test-binary <测试可执行文件> --repeats 5 --large-repeats 1 --timeout 20 --output target/audit-editor.json
python3 scripts/audit/macos_gui.py target/release/velora --welcome --repeat 12 --timing-only --output target/audit-startup-new
```

测试二进制可由 `cargo test --locked --bin velora --no-run` 输出定位。本脚本的编辑器模式在触限或采样失败时返回非零，JSON 保留已完成与未完成的子进程。持续回归宜先在独立固定机器记录趋势，再用已有计数器锁定构建次数、字节和挂载范围。完整 GPU 帧时间、真实输入延迟、跨平台和长时间使用预算见 [验证报告](16-validation-report.md)。

## 批量替换的 Release 对照（PERF-03）

用同一 Release 测试二进制，在 GPUI 测试窗口对比现有编辑器和两条实验路径。三者共用已建立的文档命中表，计时自执行“全部替换”开始，含缓冲区写回、GPUI 派发和执行器运行至空闲。打开窗口、输入查询、用户确认、尚未到期的定时器、GPU 呈现及磁盘写入均在计时之外。三次独立进程，每个单元在每个进程内做五次，轮换三种实现的顺序，表列 **15 个样本的 P50**。逐笔校验替换计数、整篇缓冲区结果和脏状态。两个实验另验一次撤销和一次重做后的全文字节。普通段落、相同长度 ASCII 替换词，1,000 处密集样本总共只有 **21,000 字节**。

| 段落数 | 命中数 | 当前块事件路径 | 首尾合为一次区间编辑 | 逐命中记录增量、一次重建 | 现状耗时／逐增量耗时 |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 250 | 250 | 98.58 ms | 2.19 ms | 2.19 ms | 45.01× |
| 500 | 500 | 342.54 ms | 3.49 ms | 3.95 ms | 86.65× |
| 1,000 | 1,000 | 1,255.91 ms | 7.12 ms | 7.21 ms | 174.30× |
| 1,000 | 2 | 4.05 ms | 5.88 ms | 6.03 ms | 0.67× |

密集的 1,000 处在当前路径触发 1,000 次全文匹配，两个实验都只触发 1 次。实验一只写首尾之间的一段，再重投影和标脏一次。实验二直接复用仓库已有的 `src/editor/ai_assistant/apply.rs:apply_ai_source_edits`，按每条命中的原始字节范围倒序编辑，共用一组撤销和一次重建。原现象用“映射查找为线性”只能解释一部分；全文匹配计数证实每处编辑结算也重复工作。实验同时改变了事件、投影和匹配次数，无法用总耗时给各段分摊百分比。[实验源码](evidence/document-replace.rs) · [180 次原始记录](measurements/document-replace-release.csv)

**仅首尾两处命中时，现有路径最快。** 此时文档 23,994 字节。合并首尾实验在撤销栈留下 23,979 字节旧文，逐增量与现状均只留下 12 字节；计数器只加被移除文本的长度，不含对象开销。密集 1,000 处对应 20,985 与 6,000 字节。把全部命中合并为首尾一段会无谓保留大量未改正文。逐增量实验虽然解决了这项开销，稀疏情况下仍多付一次全树重建。

生产设计应先在同版缓冲区上生成不相交的字节编辑，分别维护逐处撤销记录、合并需要重投影的邻近根区间，一次结算脏标和搜索刷新。现有 AI 批编辑提供可测的参照；它的重做投影还有 EDIT-01，整树重建还涉及折叠状态和光标，不能原样接进替换命令。稀疏两处的结果也是验收项，跨行正则、部分相交的模糊匹配、配对标点、原始定界符及重做后的块投影都需另验。

## 源码续建与状态栏

基线为 `c4d541a6ab890036f8b9ede221b20c9876965cad`，Apple M4、macOS 26.5 arm64、rustc 1.99.0。两个探针用 Release 同档 `opt-level=3` 编译各自的 Rust 小程序。测试输入是包含中文、emoji 和固定字段的 64 字节 UTF-8 日志行，LF 已规范化。测量隔离了本节算法，完整窗口的重绘、输入延迟、GPU 和外部 I/O 另计。

### 源码文档每批复制剩余尾部

`src/editor/file_drop.rs:replace_document_content` 先同步准备 512 行，剩余的源码字节进入 `PendingSourceTail`。随后 `src/editor/mod.rs:start_pending_materialization_task` 在前台按更新分批调用 `materialize_next_pending_source_chunk`，每批最多 4 块。它用 `tail.source.split_off(offset)` 创建新的 String 并复制尚未处理的后缀，越靠前的批次复制越多。等宽行输入的累计复制字节随批次数按三角和增长。同批次的 `reattach_source_document_spans` 还重走已物化前缀，`refresh_source_line_starts` 再收集起点和行号。

| 未物化尾部 | 批次 | 累计复制字节 | 旧前缀根遍历下界 | 当前后缀复制 P50 | 同一存储加游标 P50 | 样本 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 MiB | 8 | 3,670,016 | 152 | 0.882 ms | 0.688 ms | 7 |
| 10 MiB | 80 | 414,187,520 | 13,040 | 16.378 ms | 2.820 ms | 7 |
| 50 MiB | 400 | 10,459,545,600 | 321,200 | 278.870 ms | 13.083 ms | 5 |
| 100 MiB | 800 | 41,890,611,200 | 1,282,400 | 1,098.231 ms | 25.542 ms | 3 |

沿 baseline 和实验各用同一份从生产源码抽取的 `scan_chunk_end` 与分批常量，严格核对块范围、批次数、UTF-8 边界和源文覆盖。夹具含空输入、无换行输入、只含换行的内容、Unicode 与 511/512/513、2047/2048/2049 行边界，带或不带末换行都验证。计时包含切行、范围产物和后缀所有权更替。首次取得尾部资源和块实体构建在此测量范围之外。表中前缀遍历下界按当批已物化根数求和，表示现有每批重挂至少触碰的根数，未计入两列时间。

先把尾部改成不可变存储加游标，所有消费方统一取尚未处理的切片。该方案在续建结束前保留初始尾部分配，让首屏构造方式和尾部寿命保持可测。再以现有最后一根的结束偏移和缓冲区行索引增量挂新 span，使用整棵重挂兜底旧区间失效、插删换行或批次接缝不可信。验收要覆盖续建期间在已物化前缀编辑、跨分块换行、跳转触发同步 flush、切换文档取消和 UTF-8 字节保真。真实界面用最大批时延和输入事件间隔验收，内存用在途尾部与内容投影合计的驻留量验收。见 [复现脚本](evidence/source-tail-cursor.py) 和 [逐次样本](evidence/source-tail-cursor.csv)。

### 代码状态栏每个新修订扫描全文行数

`src/editor/window_state.rs:finish_dirty` 递增 `document_revision`。状态栏启用时，`src/editor/status_bar.rs:render_status_bar` 对代码/纯文本标签调用 `src/editor/workspace/sidebar.rs:active_code_line_count`，下一帧的新修订使缓存失效。它读所有已物化的源码块，遍历每个块的换行符，并扫尚未物化的尾部。同一事实源已有 `src/editor/buffer.rs:TextBuffer::line_count`，在分块前缀索引中取末项即可。

| 文档 | 已物化块 | 逐块扫描 P50 | 扫描 P95 | 16,384 次索引访问的单批 P50 | 样本 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 MiB | 32 | 0.117 ms | 0.117 ms | 16.67 µs | 11 |
| 10 MiB | 320 | 1.144 ms | 1.170 ms | 14.75 µs | 11 |
| 50 MiB | 1,600 | 5.931 ms | 5.975 ms | 16.71 µs | 11 |
| 100 MiB | 3,200 | 12.154 ms | 12.343 ms | 16.71 µs | 11 |

探针沿用生产源码分块函数、逐块 `split('\n').count()` 循环和实际 TextBuffer 行索引，以避免测量 UI 调度或猜测换行判据。完整物化时，新旧结果在空文档、中文和 emoji、尾换行及分块边界一致。实验另外确认既有尾部支路会少算一行。同步首块 512 行，尾部 `剩余\n汉字` 时现算法给出 513，完整文本为 514。尾部加一个末换行时现算法给出 514，完整文本为 515。批次完成只通知重绘，若状态栏在续建时缓存了偏差，缓存会保留至下次文档修订。

优先让代码状态栏行数直接读缓冲区索引，去掉独立计数缓存。应断言续建完成前后行数都跟文档一致，普通字节编辑不影响计数、插删换行即时反映，同步刷出的源码行号和总行数口径一致。此改动的可度量收益是状态栏分支停止每修订扫描全部正文，实际输入时延还包含行号栏、块内写回、投影与布局。见 [复现脚本](evidence/source-status-line-count.py) 和 [逐次样本](evidence/source-status-line-count.csv)。

### 后续前台计数

`src/editor/window_state.rs:refresh_source_line_starts` 在编辑提交后单独收集全部根起点，调用 `lines_and_line_starts`，并比较每根的行号及栏宽基础。无换行编辑通常写零实体，但读取、克隆句柄和分配依然随根数及索引规模增加。Markdown 源码模式还在 `src/editor/mod.rs:cascade_source_fence_states_after` 无条件克隆根 Vec，随后才发现接缝状态无需传播。下一步可对真正读取的实体数加守卫。整批确认改动未触及换行、块结构和行号显示策略时才跳过重算。换行在不同位置增删且互相抵消时，总行数相同，中间块的行号仍会改变。因此仅比较全文行数不足以做跳过判据。
