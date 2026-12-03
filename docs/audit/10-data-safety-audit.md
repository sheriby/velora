# 文档数据安全与异常恢复

## FS-01 · 恢复合并会用旧草稿覆盖退出期间产生的外部新版本 · P0

**macOS ARM64 原生进程已复现。** 在临时配置和临时文档下启动三个独立应用进程。恢复快照并入会话标签且启动自动保存时，外部新版本被替换为恢复草稿，快照随即删除。关闭自动保存、无对应会话标签两个对照组都保留外部版本和快照。见 [原始结果](measurements/macos-recovery.json) 与 [复现说明](evidence/text-audit-repro.md)。

`src/config/recovery.rs:RecoverySnapshot` 只有 UUID、源路径与草稿正文，无法区分草稿基线与重启时磁盘内容。`src/main.rs:restore_recovery_windows` 如果发现快照正文与磁盘相同会清理快照。如果不同且启动时同一文件已在会话中，它调用 `merge_snapshot_into_open_session`。会话打开 `src/editor/workspace/tabs.rs:open_workspace_file_in_mode` 已经把**重启时磁盘内容**哈希写入 `WorkspaceDocumentTab::file_version`。

`src/editor/workspace/tree_ops.rs:merge_recovery_snapshot` 用恢复正文覆盖编辑缓冲区和标签正文，标记为脏并排自动保存，保留标签上新盘面对应的 `file_version`。`src/editor/workspace/documents.rs:dirty_workspace_documents` 取标签版本交给 `src/editor/persistence.rs:spawn_autosave_round`，准备和 `StagedDocumentWrite::commit_checked` 两次都拿相同的新盘面版本校验。因此，只要外部新版在此次启动后保持稳定，两次校验都会放行，快照内容自动替换盘上新版本。P0 的依据是无确认的覆盖，以及被覆盖的版本可能没有其他副本。文件历史只支持不超过 1 MiB 的 Markdown，并且 `src/config/file_history.rs:capture_baseline_with` 仅在没有历史记录时抓基线。已存在历史的用户文件或大型文档少这项缓解。

最小场景是在临时目录保存一份基线，为同路径生成一份带未保存改动的恢复快照，安排其在启动会话里打开，模拟崩溃后另一编辑器写新版。保持自动落盘开启（默认），恢复并等待防抖到期，检查磁盘、冲突入口和草稿。未能合入会话的快照走 `src/editor/mod.rs:from_recovery`，保留 `recovery_source_path`、令文档无原路径绑定，可作为低风险复用点。审计用例用真实 `merge_recovery_snapshot` 和 GPUI 测试时钟覆盖合并之后的实际写入，启动派发由上述源码闭链。见 [审计复现](evidence/text-audit-repro.md)。

优先方案是让无可验证基线或基线不匹配的快照以独立草稿恢复，保留盘上文件与所有草稿。给新快照增加可选基线版本，可用明确版本规则安全恢复同一基线上的草稿；没有字段的旧 JSON 也应能打开。绑定后仍使用原来的提交二次校验。替代方案是始终启动独立的恢复草稿，成本低，原会话标签与草稿分离。验收应覆盖安全自动恢复、退出期间外部修改、旧快照、源文件被删或不可读、多窗口同路径多份草稿。一条关联风险是 `read_recovery_snapshots_from_dir` 按最新优先排序，`restore_recovery_windows` 没有按路径限制合并次数，多份同路径快照会反复替换同一标签，最后呈现较旧的一份。验收应在一次启动能取得全部独立草稿，并保留原盘字节或明确选定的合并结果。

Release 隔离进程复跑得到相同三组结果。 [Release 实测](measurements/macos-recovery-release.json)

## FS-02 · UTF-16 正文起首被重复嗅探 · P1

**已复现。** `src/editor/buffer/file_shape.rs:sniff` 根据文件首 BOM 确认字节序并手动剥掉它，随后调用 `encoding_rs 0.8.35` 的 `Encoding::decode`。该方法会再次调用 `Encoding::for_bom`，必要时改用另一种解码器，返回实际选择的编码。调用方丢掉这一返回值。头部相邻的正文 U+FEFF 被再剥除。正文 U+FFFE 可被解作对端序 BOM，后面的正常中文和 emoji 随之乱码。两种现象在 UTF-16 LE / BE 均观察到，均被应用标为可无损解码。`src/editor/encoding.rs:load_document` 据此接受已受损正文。`src/editor/buffer.rs:TextBuffer::file_bytes` 在未编辑时写原始字节，首次内容修改后用该形状重新编码。独立探针在末尾追加一个字符，四组都无法生成预期字节。见 [独立 Rust 探针](evidence/encoding-probe.rs)。

使用外层已经选定的编码调用 `decode_without_bom_handling`，确保只剥一个签名并按声明的字节序处理正文。临时副本的单行试验让四组解码和重编码全部符合预期。正式验收还需覆盖孤立代理项、截断字节、CRLF 与外部版本冲突。初次打开仍保存着原始字节，所以特别要断言首次编辑后文件未丢字符。见 [实验补丁](evidence/utf16-no-second-bom.patch)。

## FS-03 · 部分写盘入口的最终版本检查较早 · P2

**源码确认差异，具体竞争待验证。** `src/editor/persistence.rs:StagedDocumentWrite::commit_checked` 在临时文件已准备后再次读取目标、校对路径与版本，再 rename。`src/editor/workspace/session_watcher.rs:prune_workspace_tabs_outside_root` 与 `src/editor/workspace/find_replace.rs:replace_all_workspace_matches`／`replace_workspace_file_on_disk` 先在 `tab_write_bytes` 验证，后调用普通 `write_atomic`。两者之间有基线历史判断、取权限、创建临时文件、写全量内容和 `sync_all`，外部写入可在较大的实际窗口内发生。相同路径的另存为有打开标签保护，由 `complete_save_request` 继续调用 `write_atomic`。

建议让已知版本的写入入口统一使用 `prepare_with_baseline` → `commit_checked`，让明确确认过覆盖的另存为以独立目标写入语义进入共用提交核心。验收使用隔离目录与可控的提交钩子，在 staging 完成、commit 之前插入外部写，断言冲突提示可用、最新磁盘内容和未保存草稿皆在、同批其他文档策略明确。已有保存事务测试里的同类钩子可复用。非协作外部进程仍可能在最后校验与 rename 之间写入，跨进程合作锁只对同意加锁的写者有效。主要收益是缩短已知竞态窗口及统一失败分流，幅度待测。

## 存储路径、权限和实测边界

| 范围 | 路径与证据 | 仍需验证 |
| --- | --- | --- |
| 文件打开、编码与保存 | `encoding.rs:load_document` 读取原字节与解码文本，`TextBuffer` 统一 LF 并保存 `FileShape`。未修改时保留原字节，首次修改后重编码。混合行尾有明确的 LF 退化口径 | 编码或行尾独变时，`file_content_version` 有意忽略这些差异。活动缓冲区按打开时形状保存，后台标签按现盘形状编码，应明确外部形状变化后两入口的一致契约 |
| 原子性与权限 | `StagedDocumentWrite::prepare_with_baseline` 创建同目录独占临时文件。Unix 创建权限先收紧，复制源权限后写入和同步，然后 rename，Unix 父目录再同步。`Drop` 清理未完成临时文件。已有码测试覆盖临时写失败、原始权限及穿透软链 | 模式位与新 inode 之外的元数据未见共用保存逻辑复制。ACL、xattr、文件所有权和硬链接语义需要产品取舍及跨平台测试。父目录同步失败仅记录日志，Windows 无父目录同步调用，断电结果需故障注入 |
| 冲突与删除／移动 | watcher 通过 `workspace/tabs.rs:reload_externally_changed_document_with_recheck` 异步重读，`apply_externally_loaded_document` 检查当前标签状态。提交复读失败或目标消失走 `ExternalChange`，冲突可以重载或另存 | 在临时目录注入 Windows 独占打开、外部 rename、权限丢失、磁盘满和路径指向变化；检查未保存草稿与错误入口。删除／移动不会被所有监听后端报告成同一组事件 |
| 会话、关窗与异常退出 | 有未保存模态、关窗的一组暂存和逐篇提交、原子恢复 JSON。无法读的条目可隔离，`restore_recovery_windows` 会清扫配置目录中过期临时文件 | 关窗一组逐篇提交具有每篇原子性，建议注入第二篇提交失败检查第一篇保存状态与剩余恢复。真实崩溃可能在文档同目录保留未提交临时文件，已有稳定清扫的范围是配置及恢复目录 |
| 多窗口与分屏 | 分屏用共享缓冲区；独立窗口各自持有版本，主保存路径已有双校验和快照身份校验 | 测同路径独立窗口先后保存、并发新建、关闭窗口时 backend 仍运行、恢复两份草稿。跨卷、UNC、大小写、非 ASCII 名称与同目标软链别名均需到相应卷实测 |

基线 Debug 测试二进制上 `editor::tests::save_transactions` 7 条通过，`recovery_snapshot_merges_into_open_session_tab` 1 条通过。原合并测试检查合并后立即读取磁盘仍为原书写内容，未推进自动保存防抖，也未表达崩溃后外部版本。额外故障注入建议使用临时卷或可控测试错误，覆盖写中途 `ENOSPC`、文件同步失败、rename 拒绝、Windows 文件被独占和崩溃后重启，逐个检查正文、草稿、临时文件和退出状态。

## 文件、标签和历史记录的生命周期

| 问题 | 可观察结果 | 根因和验收 |
| --- | --- | --- |
| FS-04 · P1 | 对后台脏标签选“保存并关闭”，暂存尚在进行时切回该标签并产生新修改。完成回调把确认时的草稿写盘并移除标签。实验看到磁盘是旧草稿、标签已关、活动文档也已切走。无晚期编辑的对照可正常保存并关闭。 | `src/editor/workspace/tabs.rs:stage_and_close_cached_tabs` 校验磁盘版本，却缺少与当前草稿的比较。提交前复用 `src/editor/workspace/documents.rs:workspace_save_snapshot_is_current`；真正移除前按文档身份及当前版本复核，过期时保留脏标签。回归须含改内容、关闭重开同路径、部分成功三种情形。 |
| FS-08 · P1 | 改 A，切到 B，在 A 的防抖到期前手动保存 B。B 保存成功；经过 3 秒虚拟时钟，A 的磁盘仍是初稿，标签仍脏，恢复目录也没有 A 的快照。省去 B 的手动保存，A 会正常写盘。此刻 A 尚在内存，异常退出才会失去这次修改。 | `src/editor/persistence.rs:apply_successful_save` 清掉窗口共用的 `autosave_task`，随后没有给其余脏标签补排。只完成本次文档的保存，按剩余脏文档重排任务。验证手动保存、另存及同时有 IME 组合输入时各文档独立结算。 |
| FS-05 · P2 | 一条历史元数据 JSON 损坏后，普通原子保存返回 JSON EOF，正文仍是旧版；同目录正常文件可以写入。 | `src/editor/persistence.rs:StagedDocumentWrite::prepare_with_baseline` 依赖 `src/config/file_history.rs:capture_baseline_with` 枚举旧历史。隔离损坏元数据、保留其余可恢复字节，仍为当前磁盘正文建立可靠基线，再允许保存。验收须保留“恢复历史前备份失败就中止”的现有契约。 |
| FS-06 · P2 | 历史面板持有的版本原先可读；剪枝将仍需保留的同一版本从 `.delta` 升为 `.md`，面板手里的旧路径返回 NotFound。按序号重新列出后，能读取完全相同的字节。 | `src/config/file_history.rs:load_and_prune` 与 `src/editor/file_history.rs:select_file_history_version` 应通过稳定的版本序号衔接，在历史锁内解析当前表示。分别验收版本已删除与版本已转换。 |
| FS-07 · P2 | 通过符号链接打开干净文件，外部修改目标后，把目标路径交给重载处理器，编辑器仍显示旧文。相同文件使用标签中的别名路径投递则成功。实测覆盖 macOS 符号链接及处理器，未采集各系统实际 watcher 发送两种路径的频率。 | `src/editor/workspace/tabs.rs:reload_externally_changed_document_with_recheck` 识别同一文件，`apply_disk_reload` 又按路径字面值筛选。保留展示路径，在两段使用同一身份。加覆盖脏标签不被后台覆盖的对照。 |
 
FS-04 通过同步修改块并调用记脏入口模拟确认后的新内容，暂存、提交、关闭以及读取磁盘都经过生产路径。FS-08 在另页手动保存后推进 3 秒测试时钟。两项分别观察了脏标、标签、磁盘和恢复快照。[用例](evidence/persistence-tests.rs) · [输出](evidence/persistence-results.txt)

FS-01 的三组原生 Release 场景也在独立临时配置中重现。[恢复与自动保存的三组对照](measurements/recovery-session-controls-release.json)
