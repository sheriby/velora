# 回归验证

基线 `c4d541a6`，macOS ARM64。执行 `cargo test --bin velora audit_ -- --test-threads=1`。第一轮 15 项中 14 项在目标断言处失败，当前跨段单项替换的对照通过。

| 场景 | 红测观测 | 修复后的断言 |
| --- | --- | --- |
| 两份旧草稿 | 自动保存后原文件变成其中一份草稿 | 磁盘仍为原文，两个未绑定恢复窗口各有一份草稿 |
| 关闭后台标签 | 磁盘仍是确认时的草稿，标签消失 | 新输入已落盘或仍可在标签内取回 |
| 另页保存 | 后台文件仍为初稿，标签脏且没有快照 | 后台落盘、脏标消失、已完成快照清除 |
| UTF-16 | 首个正文码元丢失 | 四组 LE／BE 首字符全部按原端序及 CRLF 写回 |
| 全部替换 | 模糊删除后无后缀、混合次序漏一处、跨段关闭丢字、标点配对 | 五项替换对照通过；详见[逐项说明](18-remediation-report.md) |

## 扩展定向验证

- `cargo test --bin velora audit_ -- --test-threads=1`。第二组修复后 22 项通过。新增 TXT、解码、续建及内存探针后先有 5 项在目标断言处失败，其后同命令 27 项通过、4 项手工基准忽略。
- TXT 单字触发的排版行数与一屏实际绘制的硬行数，修复前均为 513。修复后前者在 1 至 3 行范围，后者大于零小于 100；这些工作量在 GPUI 测试窗口中验证。
- 文件写入新增同步注入点。暂存完成后覆写目的文件，旧版两条路径最终字节分别为替换结果和初稿；修复后两条都留下「外部新版」，调用方返回冲突。
- `python3 -B scripts/audit/macos_recovery.py target/release/velora --output docs/audit/measurements/remediation-recovery.json`。三种真实进程场景的最终磁盘正文都与外部新版一致，恢复快照全部保留。[原始输出](measurements/remediation-recovery.json)
- 中间生产实现的五项 Release 手工窗口测量全部运行成功。测试平台使用真实 CoreText 和 GPUI CPU 绘制；操作边界与最终对照见[性能报告](19-performance-comparison.md)。

## 修复前失败与修复后行为

| 编号 | 触发及失败 | 修复后经过的入口和断言 |
| --- | --- | --- |
| FS-03、FS-11 | 用进程内同步钩子在暂存完成后改写真实文件。只加 BOM 并改用 CRLF 时，磁盘最后读出的是草稿的 UTF-8 LF 字节。 | 工作区替换、同文件另存和暂存提交都进入最后校验。两次写入之间若磁盘变化，则返回冲突，磁盘逐字节等于外部版本。首次校验前只变格式的后续修复见本报告「FS-11 的首次校验与重启」。 |
| FS-04、FS-08 | 后台关闭确认或共用计时器取消，分别会移除新草稿或漏掉另一脏页。丢弃后同路径重开、保留相同文字也能重现身份混淆。 | 核对标签身份、每页脏标与落盘字节；批量关闭部分成功时只移除已保存页。分屏提交也校验恢复身份。 |
| FS-05、FS-06 | 历史元数据损坏阻断普通保存；剪枝后旧路径不能读取仍保留的逻辑版本。 | 坏元数据隔离后普通编辑可存，历史保留刚被替换的磁盘原件；若要恢复旧版且备份不能完成，则中止覆盖。剪枝前后的引用读到相同字节。 |
| FS-09、FS-10 | 拖入另存面板等待时输入会消失。重启把带 BOM、CRLF 的可信 UTF-16 TXT 草稿当作 Markdown，源码模式断言失败。 | 新输入仍可编辑；恢复 TXT 后再保存，编码、换行和以井号开头的原文均逐字节一致。 |
| EDIT-02、PERF-02、PERF-08 | 首幅之外的查找不能定位末段，源码续建重扫先前的根；修改已建前缀后旧的行数估计失效。 | 强制排空后命中真正末段并选中字节。自然续建中每批只为新根装区间；在首幅后用窗口发送第一个汉字，核对全文与选区。 |
| PERF-05、PERF-11、PERF-13 | 输入一个字重排 513 条硬行，滚动每帧遍历 16,384 段找文末焦点，短段普通字触发整篇脚注重建。 | 排版只触及 1 至 3 条硬行；稳定帧访问焦点块为零。更换焦点、移除活动块后结果更新。已有窗口用例 `normal_mode_x_edits_the_focused_table_cell_and_undoes`、`ctrl_enter_exits_focused_table_cell`、`switching_tabs_restores_the_first_frame_without_followup_scrolling` 均通过。脚注引用不变的输入全文重建为零。 |
| PERF-01、PERF-07 | 搜索打开时连续输入会同步扫描旧修订；长行重复字符从每个失败起点重试。 | 三次输入合并成一次最新修订扫描，退役工作区搜索跳过后续文件；4,097 字符的中间缺字用例只允许单次有界遍历。 |
| RES-01、RES-02、RES-03 | 最后一个窗口关闭仍可升级图片弱引用，缓存反复覆盖留下旧驱逐序号，移除分屏留下订阅。 | 两个窗口共享解码图，保留一个时仍可用，关闭最后使用者后弱引用失效。另测外部改图后几何、缓存条目及驱逐次数、三轮拆合后的活订阅数。 |
| REL-02 | 指定无效浏览器后旧长图用例仍可成功返回。 | 指定无效浏览器时长图断言失败；指定真实 Chrome 时 PDF、PNG 和长图高度均通过，产物检查在成功分支执行。 |

全量回归在第一轮暴露了单条替换后的活动高亮丢失和静态主题编辑器 token 过期。对应修复为 `43181a7c`、`6d1be6ee`。完整测试名与各项证据见[逐项修复报告](18-remediation-report.md)。

## 架构与平台验证

- 在补丁前以 `rustc --deny uninhabited-static` 编译 Apple Blocks 源码，错误落在系统静态符号的未居留类型。补丁使用符号地址和显式 C ABI。分别为 `aarch64-apple-darwin`、`x86_64-apple-darwin` 运行独立 crate 测试，各通过 6 项 C 互操作和 2 项文档测试。x86_64 进程通过 Rosetta 运行。
- `CARGO_TARGET_DIR="$PWD/target/remediation-intel" cargo check --locked --bin velora --target x86_64-apple-darwin -j 2` 通过。ARM64 的正文窗口与 CoreText 另经 Release 探针实际运行。物理 Intel Mac 和 Windows MSVC 尚待原生验证。Parallels 当前将本机登记的 Windows 11 标为 invalid。
- Apple 链接器的展开表编码上限为 16 MiB。以 `xcrun size -m` 读取同一版测试二进制，未优化展开表 21,459,396 字节，一级优化为 14,612,996 字节。实验从编译到完成用时 5 分 42 秒，包含等待构建锁。`CHROME=/usr/bin/false RUST_BACKTRACE=1` 运行被忽略的 PDF 成功用例，按预期失败，回溯包含导出路径、测试名及断言位置。开发与 Release 构建配置维持原值。

## Release 复跑

先构建生产程序与测试，再以单线程依次运行计时探针。原生运行器独占创建结果文件，复跑时使用新的输出目录。基线位置矩阵只在临时目录向原始提交加入相同的两个测试入口；它会校验 GPUI 子模块的提交。其余基线使用原审计的原始记录。

```sh
measurements_dir=$(mktemp -d)
cargo build --release --locked
cargo test --release --locked --bin velora --no-run
python3 -B scripts/audit/remediation_baseline.py --output "$measurements_dir/remediation-baseline-matrix.txt"
cargo test --release --locked --bin velora perf_bench::daily:: -- --ignored --nocapture --test-threads=1
cargo test --release --locked --bin velora perf_bench_dense_replace -- --ignored --nocapture --test-threads=1
python3 -B docs/audit/evidence/daily-open-macos.py target/release/velora --route file --repeat 5 --rss-limit-mib 768 --output "$measurements_dir/remediation-final-native-file.json"
python3 -B docs/audit/evidence/daily-open-macos.py target/release/velora --route workspace-session --repeat 5 --rss-limit-mib 768 --output "$measurements_dir/remediation-final-native-session.json"
```

实测直接执行 Cargo 生成的测试二进制，并使用以上过滤器与参数。模糊搜索组件沿用 `tools/audit/benchmark.py --profile release --mode fuzzy --repeats 11` 的源函数提取和计时边界。修复版的探针构建器在临时源码中将模块定位字符串从 `mod file_shape;` 扩为 `pub(super) mod file_shape;`，以匹配当前缓冲区模块可见性。每轮结果、平台、提交和失败数见[性能对照](19-performance-comparison.md)。

原生 Release 启动的 45 次文件入口和 35 次会话入口均成功，均有首窗时间和 RSS 记录。

## 收尾门禁

生产实现固定于 `87775d8a`，测试配置为 `df7c6b40`，最后一次测试入口校正为 `61504832`。FFI 补丁和一级优化共同应用后，ARM64 测试展开表实测 14,612,860 字节。构建、测试及 Intel 交叉检查均未发出编译或链接告警。[日志摘录及受控失败](measurements/remediation-validation.txt)

| 实际命令或入口 | 结果 | 覆盖边界 |
| --- | --- | --- |
| `cargo build` | 成功，0 告警 | macOS ARM64 开发构建 |
| `cargo test --bin velora` | 3,342 通过，0 失败，61 忽略，执行 18.35 秒 | 默认 bin 全量回归 |
| `node scripts/generate-fixtures.mjs fixtures/perf` 后按 CI 过滤运行慢用例 | 35 通过，0 失败，3,368 被过滤，执行 28.37 秒 | 含 1 MiB／10 MiB 夹具与真实 Chrome 导出 |
| `cargo test --bin velora audit_ -- --test-threads=1` | 45 通过，0 失败，4 忽略，3,354 被过滤 | 按测试名筛选，与默认测试有交集 |
| `cargo test --bin velora author_report -- --test-threads=1` | 29 通过，0 失败 | 整篇作者报告语料、真实本地图像与导出 |
| 基线 Release 的 TXT 开页及位置矩阵 | 2 通过，0 失败，执行 15.50 秒 | 同一份输入和计时函数移植到原提交 |
| 修复版 Release 的日常操作及全部替换 | 日常 6 通过、0 失败，24.31 秒；全部替换 1 通过、0 失败，0.30 秒 | 保留逐轮、逐键与工作量数据；未穷跑所有历史墙钟闸门 |

慢用例实际使用以下环境与过滤器。其余 26 个忽略项包含手工测量和墙钟预算，选跑的 Release 实验在上表单列。

```sh
export CHROME='/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
cargo test --bin velora -- --ignored \
  --skip perf_budgets --skip perf_bench --skip search_bench \
  --skip 'loading_chunks::manual' \
  --skip an_edit_on_an_eight_mib_buffer_costs_nothing_proportional_to_the_text \
  --skip searching_a_ten_mib_document_stays_within_budget
```

## Release 下的功能测试边界

以优化后的测试程序额外运行 `audit_`。初轮 44 通过、1 失败、4 忽略，失败在正文图片的 `debug_bounds("image-content")`。GPUI 的 `InteractiveElement:debug_selector` 在 Release 依赖构建中是空操作。用例现直接检查解码像素、两窗口共享的 Arc 及最后窗口关闭后的弱引用，沿用相同的挂载、关页与重绘步骤。修正后同一 Release 过滤器 45 通过、0 失败、4 忽略。

另将 `author_report` 在两版 Release 程序上同样单线程运行。原提交 23 通过、3 失败；修复版 26 通过、3 失败。相同的三项是 `item05_empty_quote_container_does_not_add_a_blank_row`、`item05_math_preview_keeps_the_quote_guides` 和 `item12_all_image_spellings_load_the_actual_local_files`，均断言 Debug 独有的选择器几何。这三项在仓库规定的默认构建中通过。性能探针检查真实正文几何、像素或缓冲区字节，不依赖这些选择器。

## FS-11 的首次校验与重启

`cargo test --bin velora audit_fs11 -- --test-threads=1` 在原实现的三个真实文件字节断言处失败。后台保存关闭写回带外部 BOM 的草稿，分屏保存把外部 CRLF 换回 LF，重启自动保存把草稿覆盖到外部版本。修正后 3 项通过，同时断言后台标签仍在且为脏、分屏保留相同草稿、重启的草稿独立可编辑。

`python3 -B scripts/audit/recovery_byte_versions.py target/release/velora --output docs/audit/measurements/fs11-native-recovery.json` 分别启动四个使用隔离配置的 macOS Release 进程，每次启用自动保存。原字节相同时草稿正常保存并清除快照；只增 BOM、只改 CRLF 或旧数字基线时，磁盘原字节与草稿均保留。[完整磁盘字节与程序 SHA-256](measurements/fs11-native-recovery.json)

## PERF-02 续建期间的表格

`cargo test --bin velora audit_perf02 -- --test-threads=1` 在普通的 800 段尾部完成后，首屏单元格的实体从 4v1 变为 806v1。修复后同一用例通过，断言实体与编辑绑定保留、全文字节相等、普通尾部的注册表重建次数为零。Release 窗口探针新旧各 14 轮，首键写入并自然排空后，全文、段数和末段定位均通过。[逐次测量](measurements/perf02-runtime-ab.json)

## PERF-02 缓存标签的阅读位置

`cargo test --bin velora switching_tabs_restores_the_first_frame_without_followup_scrolling` 覆盖 400 段文档、滚动到 −3000 像素和连续三次切换。旧版在切回时已经物化全文。首版按需构建实现保持了首帧，但第 1 帧原段落从 12 移至 66 像素。续建现在保留既有前缀的挂载起点，回归确认尾部待建，随后连续 16 帧滚动量和原段顶部逐帧相等。

同一测试二进制按 `--test-threads=1` 运行 `tabs_sessions::` 36 条、`import_perf::` 9 条、`loading_chunks::` 15 条、`file_drop::` 4 条、`footnote_registry` 1 条均通过，忽略 4 条手动或慢探针。

## ARCH-01 代理切换与启动继承

旧测试二进制在 `audit_arch01_each_protocol_uses_the_saved_proxy_for_its_request` 上读出直达 1 个请求、指定代理 0 个。修复后三个协议各自均为直达 0、指定代理 1。另一起本地测试在代理 A 的首个工具响应之前保存代理 B，A 收到在途会话两轮，B 只收到下个会话一轮。通过单独启动的子进程用受控启动代理验证清空偏好后能再次继承。三个用例全过，原协议组 15 条通过。本组只测本地 HTTP 及 SSE，没有使用在线模型密钥。

`cargo test --locked --bin velora audit_arch01 -- --test-threads=1` 可复跑三条，子进程会额外显示一次通过。库维持 yoagent 0.25.7 及原有依赖版本，本地补丁来源见[第三方库记录](../../vendor/README.md)。

## PERF-02 普通段的解析与排队首键

`cargo test --locked --bin velora audit_perf02_import_plain_prose` 的旧实现 token 化次数为 1，修复后为 0，并逐项对照完整解析树和序列化原文。含格式、脚注、链接、换行及转义的输入也逐项对照。Release 窗口测试 `audit_daily_new_workspace_open_ab --ignored --nocapture --test-threads=1` 的 4 个进程全部通过。每次核对初建 128 根、首键的最终字节、全部源码区间和尾段选区。候选在缓存切回首段、末段后，还在排空前读取选区逐字节比较。[Release 原始记录](measurements/perf02-prose-ab.json)

## MER-02 与 RES-05 的持续磁盘配额

旧版在单进程连续生成 520 个公式、并行写 264 对基础图和显示图后，即使等待两秒，三个目录仍分别有 520、264、264 项。修复后回落到 512、256、256。另用八字节预算验证按旧到新驱逐，保留新暂存文件与无关文件。两个 GPUI 测试窗口在文件删除后首次挂载同一个 SVG，仍能解码并共享，关闭最后一个窗口释放解码缓存。

运行 `cargo test --bin velora continuous_writes`、`byte_budget_evicts`、`audit_generated_svg`、`latex_svg_disk_cache`、`mermaid`、`formula_editor_preview`、`audit_closed_document_releases` 的对应 bin 测试过滤器，分别通过 2、1、1、2、50、1、1 项。使用 UUID 临时目录，覆盖文件与字节限额及两窗口持有期。

## RES-04 分屏的正文快照

两个组打开同一路径并分别从编辑器同步标签正文。旧版返回两个不同分配地址，每份 1,114,112 字节。修复版两者指针、长度及完整内容一致。运行 `audit_res04_clean_split_tabs_retain_one_copy_of_the_same_revision` 及 `workspace::split::tests`，通过 58 项，包含共享编辑、撤销、后台重载、关闭以及自动保存。节省的 1,114,112 字节仅指这对正文快照的有效数据，总进程驻留另计。

## MER-01 冷图布局与预览

用唯一源码请求冷图。旧版在打开预览的窗口回调中调用一次布局，两个同时请求同一基础图的线程也执行了两次布局。修复版回调返回前为零次，调度排空后预览图实际挂载，两读者基础布局次数为一。运行 bin 过滤器 `audit_mer01` 2 项、`mermaid` 51 项通过，含换主题保留缩放与 Escape 交还正文焦点。历史 512 节点的 50–52 ms 是布局正文本身的 Release 成本，后台调度并未消除此项工作。

## MER-03 图表预览的原尺寸与局部解码

512 个节点构成的宽链在旧版 100% 预览仅有 4,096 px，SVG 固有宽度实测 73,978.16 px。修复后预览逻辑画布宽度与原图误差小于 1 px。另用带非零 viewBox 原点的 60,000 px 双色图，在 100% 和 200% 分别取首、尾 200 px 宽的区域，通过 GPUI SVG 解码得到 400 设备像素宽的图，按 BGRA 字节区分图首红色、图尾蓝色，验证了位置和过采样尺寸。两条 `audit_mer03` 及 51 条 `mermaid` 用例均通过，覆盖缩放、平移、主题、键盘与焦点。采样到 CPU 解码，没有测物理面板的光学效果。

## PERF-01 搜索结果一致性

运行测试二进制的 `document_matches`、`document_find`、`jumping_between_matches_leaves --ignored --nocapture` 与 `search_random_consistency --ignored --nocapture`。前两组分别 8、25 项通过。4,096 个带命中段的投影降到 128 个以内；十次跳转的初版重复投影 151 块，保留相邻视口交集后为 97 块。24 轮随机用例无跳过，整段夹具全部挂载时结果、高亮、导航和替换数量逐轮相同。

## RES-04 关闭分屏与恢复阅读位置

运行 `audit_res04_clean_split --ignored --nocapture` 和 `audit_res04_cached_geometry --nocapture`。比较实际正文地址与关闭后的弱引用，测得 4,097 行保留 51 条几何记录。另跑 `scroll_window` 58 项与阅读位置 6 项均通过。

## UI-01 正文文本语义

运行 `audit_plain_body_registers_an_accessibility_element` 与 `accessibility_runs_round_trip_multiline_grapheme_selections`。原元素无 ID 与角色；修复后有稳定 MultilineTextInput，中文、组合字符、ZWJ、跨硬行正反向端点和超长字簇长度通过。macOS 的 `swift -e 'import ApplicationServices; print(AXIsProcessTrusted())'` 返回 false，读屏端动作派发未验收。

## UI-02 标题折叠与任务控件

`audit_ui02_heading_and_task_expose_named_controls` 原先找不到具名角色；换用控件后首轮键盘测试暴露 Enter 仍落入正文换行动作。分离子控件键位上下文后，遍历焦点、发送完整的按下和松开事件，Space 将缓冲改为已勾选，Enter 将标题标为折叠。另跑 `heading_fold`、`checkbox`、`reading_mode`、`undo_history_deltas`。

FS-11 原生探针现在自行创建隔离应用包及用户配置。以 `python3 -B scripts/audit/recovery_byte_versions.py target/release/velora --output target/fs11-self-contained.json` 独立复跑，四组最终字节与草稿保留断言均与既存原始记录吻合。

## PERF-05 大表格

`audit_perf05_stable_table_redraw_scales_with_visible_rows` 原先在一次通知和绘制中构造 768 行、计算 1,540 个单元格指纹。对同一个 384×2 表格，现在构造 50 行、指纹为零；跳至 384 行的第二列输入后，缓冲末行含新字，窗口缩窄后仍有 385 个有序的行边界。`table_` 共 209 项通过。

## PERF-05 长软折行

`audit_perf05_soft_wrapped_prose_submits_only_viewport_glyphs` 用中英文及 ZWJ 形成 158 条视觉行，原先绘制送入 26,624 个字形，首屏现在为 6,760。大段落未聚焦时仍有纯文本显示分支，`long_paragraph_renders_as_plain_source` 通过。混合装饰文本保留原绘制路径。

## PERF-04 历史提交顺序

增强 `one_autosave_round_verifies_the_target_file_twice`，修复前写历史和前台线程 ID 相同。修复后仍校验两次，真实历史字节与磁盘一致，写入线程与前台不同。投递三个快照并立即释放窗口接收者，读取历史依次还原 LF、BOM 和 CRLF。修复后运行 `save_autosave_ime`（35 通过）、`file_history`（65 通过）、有序写入专测（1 通过）。

## DEP-03 打包输入

原 macOS 安装包资源仅有图标。用 `python3 -B scripts/package-provenance.py prepare target/dep03-prepare-final target/release/velora` 从离线锁定依赖图生成 670 项依赖归属，其中 70 项上游分发件只有声明，另收录 20 份 KaTeX 字体散列、OFL 和 FONT_NOTICE。以四个官方仓库的 `git ls-remote` 核对 SHA，并从 Rust 安装 action 的源码确认默认工具链为 stable。`bash -n scripts/package-macos.sh` 通过。

UI-02 补充覆盖子控件持有焦点时的正文编辑动作。旧版在标题「章节」选中「章」后，切到折叠按钮按退格会把标题改为「节」。修复后正文逐字相同，Escape 回到原块且仍选中「章」。执行测试程序的 `audit_ui02` 通过 2 项，`reading_mode` 通过 15 项。

PERF-04 的 `audit_perf04_verified_save_never_decodes_the_opened_bytes_again` 用同一份 UTF-16 文件经过首次校验、暂存和最终校验，旧版计数 2 次，修复后为 0，最终字节等于待写原文。定向运行 `save_autosave_ime` 36 项、`staged` 2 项、`audit_fs11` 3 项均通过。

DEP-01 在回环地址签发临时叶证书，将测试根传给单个客户端。执行 `node scripts/audit/tls_transport.mjs target/giant-ab-build-messages.jsonl docs/audit/measurements/dep01-local-tls.json`。构件来自 `cargo test --release --locked --bin velora --no-run --message-format=json-render-diagnostics` 的 Cargo 消息。直接连接和 CONNECT 后均收到准确的响应正文，服务器记录两次 h2，另两次因主机名或信任链校验未到达 HTTP 层。此处计入 ARM64 传输栈覆盖；应用协议和 UI 由各自用例覆盖。[运行记录](measurements/dep01-local-tls.json)

FS-11 将两个字节变体分别走三条入口。运行测试程序 `audit_fs11 --test-threads=1`，6 项通过。每次都在首次校验前写入外部字节，再保存或重启。后台保留带脏标的原草稿，两个分屏均保持同一草稿，重启得到可编辑的独立恢复文档；每项另以磁盘原始字节核对外部版本。

PERF-11 的补充用例把焦点先交给外部句柄，再移到 384×2 表格的末格。旧实现在侧栏焦点下连续三次定位读取 2,310 个单元格，修复后两种焦点的三次重复查询各为零。重建表格后旧焦点不再命中。执行 `audit_perf11`，1 项通过。

PERF-02 的新对照先在两个断言失败。200 个可见块中有 100 个标题，旧行计划把动态行高检查计入实数后，回车触发的一次重建读实体 301 次。逐批续建的另一个夹具在初始 8 根之后追加 293 行，旧版行计划累计重新规划 3,181 行。表格快照的动态高度断言也在旧版失败，旧绘制路径曾逐行读实体来补偿该缺口。

同一组 PERF-02 断言修复后，追加 293 行只规划 293 行，回车后的块读取从 301 到 100，恰为标题数。折叠边界、提示容器、段落变图片再变回正文、表格权重、前缀和追加与截短均通过。运行 `audit_perf02_` 5 项、`loading_chunks` 17 项、`scroll_window` 59 项、`table_runtime` 42 项、`stride_prefix` 3 项。

PERF-04 更换 SHA 后端前后，独立生成的 80,003 字节 UTF-8 BOM／CRLF 样本通过同一个持久化摘要断言，流式读取跨过 64 KiB 缓冲边界。`audit_fs11` 7 项、`file_history` 65 项、`update_flow` 6 项、`verified_download` 1 项、`ai::session` 7 项通过。锁文件 963 个包的身份及校验和与前一提交相同。已检查 Intel 应用交叉构建，并在 Rosetta 运行同一 x86_64 两版本探针，三档 36 对摘要均相等。

## 当前分支的收尾门禁

在 `99565d85` 的生产与测试代码上，`cargo build` 零警告；`cargo test --bin velora` 通过 3,379 项、失败 0、默认忽略 65 项。重新生成 1,048,576 和 10,485,760 字节的两份夹具，设置 Chrome 后执行 CI 的确定性慢用例，36 项通过。主题编辑器 21 项通过，作者原文回归单跑 29 项通过。`audit_` 定向测试通过 79 项、手工基准忽略 7 项。Intel 目标交叉检查通过，Windows 11 本地虚拟机仍登记为 invalid，本进程的 `AXIsProcessTrusted()` 返回 false。命令、跳过条件和输出摘要见[本轮门禁记录](measurements/continuation-validation.txt)。

### 重跑本轮 Release 探针

用 `cargo test --release --locked --bin velora --no-run` 取得当前版本的测试可执行文件。以下筛选串均传给该程序，并加 `--ignored --nocapture --test-threads=1`。基准轮之间停下编译，原始纳秒与程序摘要在[性能对照](19-performance-comparison.md)各节链接中。

| 筛选串 | 输入与检查 |
| --- | --- |
| `audit_daily_new_workspace_open_ab` | 100 KiB 和 1 MiB 新标签。计首帧、续建排空、直接及排队首键，切回已有选区并检查首段和尾段。 |
| `daily_large_block_redraw` | 100、1,000、4,000 行的八列表格及中英文超长段。先打开，再独立触发稳定绘制。 |
| `audit_perf04_final_version_check_cost` | 1、8、32 MiB，分别计首次字节核对、暂存同步、最终校验与改名，并重读文件验字节。 |
| `audit_perf04_save_history_frontend_and_disk` | 同一程序交替执行同步与排队写历史，核验线程身份、版本字节、前台返回及实际完成。 |
| `perf_bench::daily::`、`perf_bench_dense_replace` | 日常窗口矩阵与单独的搜索替换基准。 |

保存分段和大块绘制的前版由 `git archive bae9d8d9` 导出，使用该提交锁定的 GPUI 子模块，分别将最终版的同名计时用例加在原测试模块。其它开页对照直接使用 19 报告中标明的各版测试程序。两个版本各运行两个独立进程，顺序为旧、新、新、旧。

## ARM64 安装包

`99565d85` 分别使用独立的 `VELORA_PACKAGE_OUTPUT_DIR` 运行两次 `bash scripts/package-macos.sh`，共用依赖构建目录。第二次先 `touch src/main.rs` 并设置 `SCCACHE_RECACHE=1`，实际重编 Velora 应用。`pkgutil --expand-full` 解包后逐一核对载荷、应用目录、内部构建输入和包外封签。五个载荷文件均逐字节一致，pkg 容器摘要不同。清单收录 669 个活跃构建依赖、515 个输入文件。xar 容器的目录创建时间、文件 inode 和修改时间，以及 Bom 和压缩 Payload 的摘要在两次构建间发生变化。[各文件摘要与工具链](measurements/dep03-package-rebuild.json)

### 最终版的原生恢复和启动

`python3 -B scripts/audit/recovery_byte_versions.py target/release/velora --output docs/audit/measurements/fs11-final-native.json` 在最终生产 Release 上运行四组独立 macOS 进程。只改 BOM 和只改换行的两组均留下外部原字节和完整草稿；相同字节的基线正常保存草稿；只有旧数字基线的会话保留独立草稿。[最终字节](measurements/fs11-final-native.json)

最终生产程序还用 `daily-open-macos.py` 按 `--route file` 和 `--route workspace-session` 分别运行 `--repeat 5 --rss-limit-mib 768`，45 次文件启动与 35 次工作区启动均成功。最终 Release 窗口矩阵通过 7 项，独立全部替换基准通过 1 项。两组开页交错对照中，每版每个大小 14 次，最终 1 MiB 组每次初始挂载 128 根、累计规划 10,598 行。排队首键的 P95 与 P50 分别记录。[完整样本与程序标识](19-performance-comparison.md)
