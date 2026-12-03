# Velora 优化分支独立验收 · 2026-12-03

此处记录 f89021dd 的原始结论。后续修复与放行依据见 [v0.4.2 复验](v0.4.2复验.md)。

**原验收结论为暂缓合并到 main。** 在 Apple M4 上，标准构建和测试通过；额外的原生恢复、全新依赖缓存、GPUI 输入及文档结构探针暴露了保存身份、安装包生成、表格、续建和辅助功能写入的问题。已开工作区打开 1 MiB Markdown 的首屏从 91.58 ms 降到 8.80 ms，1 MiB TXT 的连续输入到绘制从 6.42 ms 降到 1.04 ms；两个数均为 P50。

比较本地 `main`（`c4d541a6`）与 `codex/audit-remediation`（`f89021dd`）。前者是后者的共同祖先，82 个提交、244 个文件，GPUI 子模块同为 `2e75b3ba`。日期和结果均为本轮独立运行。既有报告用于确定待检主张。

[重要修改逐项判定](验收矩阵.md) · [性能测量](性能复核.md) · [复跑说明与独立探针](evidence/复跑说明.md)

## 合并前修正

| 优先级与问题 | 入口与最短复现 | 观察、影响与修复建议 |
|---|---|---|
| P1　直接打开编码文本时恢复身份错误 | `src/editor/mod.rs:from_loaded_document`、`src/editor/workspace/documents.rs:write_current_document_tab`、`dirty_workspace_documents`。分别用普通 UTF-8、UTF-8 BOM、UTF-16LE＋CRLF 写相同 TXT，给恢复稿写入各自真实磁盘 SHA-256，以文件参数启动。 | main 三例均合并，BOM 和 UTF-16LE／CRLF 随写回保留。候选只有普通 UTF-8 合并；另外两份磁盘和草稿都保留，产生伪冲突。创建标签时先登记了解码文本摘要，随后安装的原字节摘要只更新 Editor，已有标签不换基线。应让读盘结果在初始化标签、编辑器和恢复身份时共用，并加 CLI、拖入、前后台自动保存的正向测试。 |
| P1　干净的发布缓存不能产出安装包 | `scripts/package-provenance.py:dependencies`。在独立 Cargo 缓存中只拿掉开发依赖 `usvg 0.45.1`，解析本机 Release 生产构建图后运行 `python3 scripts/package-provenance.py prepare <临时目录> target/release/velora`。 | 849 个生产构建单元可解析，仅使用 `usvg 0.46.0`。清单脚本却要求完整元数据且强制离线，缺 0.45.1 时退出 1。允许按锁文件取包，或在离线阶段前显式取齐目标依赖；用只执行发布流程的干净 runner 验收。 |
| P1　表格内取消 IME 仍留着预编辑 | `src/components/block/input.rs:replace_text_in_range`、`src/editor/events/block_event.rs:on_block_event`、`src/editor/events/table_nav.rs:on_table_cell_event`。选中表头“甲😀乙”内的 😀，用 UTF-16 范围 `1..3` 预编辑 `pin`，再提交无显式范围的空替换。 | 候选缓冲区仍是“甲pin乙”，marked 仍为真。main 会清除 marked，但丢掉原选区的 😀。候选的表格事件分流跳过通用取消处理。应按编辑事务还原原字节及选择，并在格内清除标记。正文的通过用例要继续保留。 |
| P1　可访问性节点赋值可能改错段落 | `src/components/block/element/accessible_text.rs:AccessibleText::register`、`src/components/block/input.rs:replace_text_in_range`。选中前两段的一部分，向第三段发送 SetValue；单独将“old”赋值为单字符左括号。 | 第一例缓冲区得到 `fchangedecond\n\nthird`，第三段原封不动；第二例得到 `(old)`。探针执行生产闭包同文及实际 GPUI 输入事务，系统读屏派发尚未覆盖。应引入按指定实体和显式范围执行的字面赋值，保留一次撤销，补跨块选区与配对标点回归。 |
| P1　标签仍在分批加载时插入段落破坏尾部行基址 | `src/editor/file_drop.rs:replace_document_content`、`src/editor/events/block_event.rs:on_block_event`、`src/editor/mod.rs:materialize_pending_chunk`。在已有工作区打开 700 段 Markdown，首批可编辑时派发表达拆段的 RequestNewline，随后继续物化。 | 同一探针在 main 通过，候选测试配置在 `1403 != 1401` 处 panic。Release 源码在该分支会整篇重建；Release 焦点是否丢失未由此探针证实。结构修改前先物化或调整待建行基址。回归应一直运行到队列排空，核对正文、末段、焦点和撤销。 |
| P2　带外竖线的表格吞掉随后的块 | `src/components/markdown/table.rs:collect_table_candidate_region`、`valid_table_end`、`pipeless_table_stops_at`。令三行管道表后无空行接 `## 正文`、`###### 标题`、`<div>正文</div>` 或 `_ _ _`。 | 候选均收 4 行；main 与锁定的导出解析器均收 3 行。GPUI 得到 1 个根、2 行表体，期望 2 个根、1 行表体。普通无管道正文确应留在表内。统一块起点判断，同时覆盖可打断和不可打断的两类。 |
| P2　合法 JSON 的坏历史仍阻断普通保存 | `src/config/file_history.rs:load_and_prune`、`capture_baseline_with`。正常保存生成真实历史，将一条元数据的 `timestamp_nanos` 改为 `2^128−1`；准备正确基线的恢复稿再启动。 | 历史能反序列化，但转系统时间失败，下一次保存前的基线采集被中止。磁盘仍是旧正文，草稿留存。这是旧缺陷尚未修齐。应让非法时间进入普通保存的损坏元数据降级路径；恢复旧版本前的备份继续严格校验。 |
| P2　临时 I/O 错误污染 Mermaid 缓存 | `src/components/mermaid/display.rs:request_diagram`。在某图的基础 SVG 文件位置创建同名目录，触发一次失败，解除占用，再以相同图、宽度和主题请求。 | 底层同步渲染已能成功，全局 ready 却继续返回旧错误。区分永久语法错误与临时 I/O 错误，对后者允许重新请求并限制重试频率。 |
| P2　干净检出缺少报告链接的证据与入口 | `docs/audit/README.md`。将相对链接按路径归一化，逐个与 `git ls-tree -r HEAD` 的文件及目录比对。 | 21 个不同目标缺失，包括 01/03 专项报告、基准运行器及 Mermaid 语料。工作区现有未跟踪材料会掩盖这个问题。将必要材料纳入提交，或把索引与复跑命令改为候选实际交付的路径。 |

**大表命中需要进一步验证。** 在 `src/editor/table_edit.rs:table_cell_at_point`，384 行表滚至中段后，把首行上次绘制的矩形置成当前可见单元格矩形，命中从应有的第 197 行变成了第 1 行。普通滚动探针通过；初次窗口扩大探针没有满足滚动前置条件。另用无注入的滚动与窗口调整流程核对 102 个屏内单元格、最远至第 314 行，全部正确。可把命中限定在当帧挂载行，并追加真实拖选回归。当前证据支持防御性加固，尚未独立复现正常操作点错行。

模糊搜索的近邻退化及原报告中不稳定的性能指标列在性能复核中。合并前应按正常输入分布设定可接受范围，或修正算法并双向复测。

## 架构与平台边界

- 文档内容仍以 TextBuffer 为准。行游标、同修订弱快照和搜索窗口投影有明确的版本或所有者；本次反例集中在把状态移交给另一个消费者的时刻，包括存储版本到标签、预编辑事务到表格分流。
- `vendor/yoagent` 占新增约 5.25 万行。我们按 main 锁文件 SHA-256 验证本机上游包，再逐文件比对。四个 provider 源文件及 Cargo.toml 不同，上游 src 文件均在；这是交付体积核对。Apple Blocks 同法核对，源码差异集中在 `src/lib.rs`，另有 C 互操作测试与归属材料。
- 仅在 macOS 26.5 ARM64 运行。Intel macOS 与 Windows 原生 IME、读屏、系统证书、安装／卸载和文件监听溢出仍需进一步验证。CPU 绘制时间、应用内语义和工作量计数分别有测量边界。
- 一个旧恢复边界也在本轮复现。已写回磁盘、恢复 JSON 尚未清理时，磁盘为 LF 的对照能删除等价草稿，磁盘为 CRLF 时多保留一份；两者的磁盘字节均正确。可在 `src/main.rs:restore_recovery_windows` 用一致的文本规范化判定“内容已保存”，冲突校验继续使用原字节。

## 本轮运行范围

| 验证 | main | 候选 |
|---|---:|---:|
| 默认 bin 测试 | 3,297 通过、54 忽略 | 3,379 通过、65 忽略 |
| CI 慢组，生成确定性夹具并指定 Chrome | 35 通过 | 36 通过 |
| 可跨版本的独立断言（拆段、表界、格内 IME） | 2 通过、1 失败 | 3 失败 |
| 生产构建与主题编辑器 | 本轮仅对候选运行此门禁 | `cargo build --locked` 零警告；Node 21 通过 |

候选标准门禁使用正式工作区。main 的默认组在 `git archive main` 导出的独立源码上编译，另附五项探针，跑默认组时显式排除了它们。main 测试链接器提示展开表超过 16 MiB，也报旧 block 的未来兼容性提示；候选标准构建与标准测试未见相同提示。没有以两次全套测试的总时间推算提速。

额外用 Release 测试二进制执行作者语料和表格交互子集，两版都在相同七个界面定位断言失败。GPUI 的 `div.rs:debug_selector` 只在启用测试支持的调试配置记录几何。这七项在默认门禁通过，不能据 Release 结果单独归为分支回归。原生恢复脚本对 Debug 的两次标准运行都没在固定六秒内读到第一例的首窗标记；保留启动日志、扩大等待窗口后四例通过，Release 标准六秒脚本四例也通过。

本轮只新增这个验收目录。复现探针在隔离导出的源码或独立临时配置中运行。按最终范围，Vim 和 AI Beta 均不参与验收和合并判断。提交树与本机未跟踪的旧审计文件分别核对，未修改生产代码、创建提交或合并分支。
