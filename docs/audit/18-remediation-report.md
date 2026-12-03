# 逐项修复报告

本表保留原清单 53 项和新增的 FS-09 至 FS-11。表中每个状态与[统一问题清单](14-issue-registry.md)一致。目前 48 项 Fixed、1 项 Deferred、7 项 Blocked，其中本轮有 11 项从 Deferred 转为 Fixed。各次完整采样、操作边界和未完成的平台验证分别见[性能对照](19-performance-comparison.md)与[回归报告](20-regression-report.md)。

| 编号 | 状态 | 提交 | 根因、影响与验证 | 回归用例 |
| --- | --- | --- | --- | --- |
| FS-01 | Fixed | `31043a58` | 会话标签原先接受无基线的快照。现在仅在基线相同且标签干净时合并，其余草稿独立开窗。两份旧 JSON 对应同一路径，自动保存后原文件与两份草稿逐字可取。 | `audit_recovery_preserves_external_file_and_each_legacy_draft` |
| FS-02 | Fixed | `ec14e208` | 已经识别端序的解码器再次嗅探正文。固定端序后，LE、BE 各自保住以 U+FEFF 或 U+FFFE 开头的正文及编辑后的 CRLF 字节。 | `audit_utf16_first_character_survives_edit_and_save` |
| FS-04 | Fixed | `f6b2daea` | 暂存结束后旧正文仍可提交并关页。提交前校验身份和正文，关闭前复核身份、脏标与共享视图。确认后继续输入的标签保留新稿。97b177c9 将同一身份校验延伸到分屏。另验丢弃后同路径重开、部分写入成功时磁盘字节及每页脏标。 | `audit_persist_cached_tab_close_keeps_edits_made_after_confirmation` |
| FS-08 | Fixed | `f6b2daea` | 手动保存曾丢弃整个窗口的自动保存任务。保留既有任务，轮到后台页时校验其最新草稿。测试时钟推进三秒后，检查后台文件、快照清理和脏标。 | `audit_persist_manual_save_does_not_stop_other_tabs_autosave` |
| FS-05 | Fixed | `1c66f0e8` | 解析失败的历史元数据曾阻断普通保存。隔离坏条目、保留旧字节，若历史与当前磁盘不符则另存当前版本。恢复旧版仍要求备份可靠，遇损会中止。追加提交 deb890eb、23a7f5c6。 | `audit_persist_history_corruption_does_not_block_document_save` |
| FS-06 | Fixed | `1c66f0e8` | 剪枝将增量转为同序号的完整快照。旧路径现在在历史锁内解析，可读取被保留版本的原字节。 | `audit_persist_retained_history_keeps_a_stable_reference_after_pruning` |
| FS-07 | Fixed | `525a948d` | 后台读盘按文件身份命中，前台却按路径拼写替换。回调按当前打开的展示路径应用重载。真实符号链接的目标路径事件和别名事件均更新正文。 | `audit_persist_clean_tab_reloads_events_for_a_symlink_target` |
| SEARCH-01 | Fixed | `ee13dd54` | 相交模糊命中被重复删除。确认、缓冲区和磁盘路径共用按序取不相交区间的规则，保留命中外字节。 | `audit_replace_overlapping_fuzzy_replace_preserves_suffix` |
| SEARCH-02 | Fixed | `ee13dd54` | 纯跨段替换缺少记脏。现在正文写入、投影、记脏与撤销捕获一同结算，关闭时可保存。 | `audit_replace_cross_block_replace_then_close` |
| SEARCH-03 | Fixed | `ee13dd54` | 异步实体事件落在已被重投影换出的块上。一次文档快照生成字节编辑，混合命中的两种排列均得到完整结果。 | `audit_replace_mixed_hit_order_keeps_all_writes` |
| SEARCH-04 | Fixed | `ee13dd54` | 把替换交给键盘处理器曾触发选区配对。程序化替换直接写缓冲区，左括号只写一个字节。43181a7c 恢复单条替换后的锚点，侧栏继续高亮下一处。 | `audit_replace_pair_delimiter_is_literal` |
| EDIT-01 | Fixed | `afcc5a08` | 原地合并假定后一次改动在右侧。现在先按时序推进 span，再排序合并根区间，重做后的首尾投影与缓冲区一致。 | `audit_projection_redo_of_two_accepted_hunks_refreshes_both_roots` |
| FS-03 | Fixed | `5d916288` | 在临时文件写完并同步后，通过进程内钩子让另一个写者更新真实文件。原先全部替换和同路径另存都会盖掉这次写入。现在暂存后校验目标身份和版本，冲突保留外部文件。切根保存复用相同路径。校验到 rename 本身仍有两个系统调用之间的间隔。 | `audit_disk_replace_detects_external_write_after_staging`、`audit_save_as_same_file_detects_external_write_after_staging` |
| EDIT-02 | Fixed | `f63cbc83` | 查找期间强制排空曾跳过续建的根区间安装。编辑器复用正常批次的安装流程，未等待后台的末段查找选中真实尾段。 | `audit_projection_find_during_rendered_import_reaches_the_tail` |
| PERF-02 | Fixed | `ed701340`、`6876027b`、`15714c67`、`e36ea5a0`、`13393f2b` | 新 Markdown 标签首批 128 根，其后每批 250 根。追加普通尾部时复用已建行计划、实测高度和滚动前缀。标题折叠、目录及提示块边界走完整过滤。无语法标记的普通段只构建文本树。首键先写入的内容在自然排空后保留。续建逐批安装新表格及单元格，普通尾段省去全文引用重建。图片和表格的动态行高在树快照更新，行计划无需重读正文识别图片。缓存现场按旧选区、挂载区间和折叠／表格现场同步构建所需前缀，后续追加时保留已恢复的挂载起点。 | `audit_open_workspace_first_draw_can_edit_before_tail_is_ready`、`audit_perf02_ordinary_tail_plans_each_new_row_once`；[基准](measurements/perf02-row-plan-ab.json) |
| PERF-03 | Fixed | `ee13dd54` | 命中共用原文坐标，密集区域组合为连续写入，稀疏命中分开记增量；改动结束后刷新投影。与日常输入分开计时。 | 搜索字节回归及 `perf_bench_dense_replace` |
| PERF-05 | Fixed | `9f35e64c`、`aad58b94`、`dd35dde9` | 纯文本块重排所有硬行并逐行提交绘制。现在复用样式与宽度相同的未改行，按内容遮罩裁掉离屏行，完整几何仍供定位。本次将大表格的实测行高用于二分挂载与离屏焦点行，弱引用识别未修改表格，稳定帧不遍历全表算指纹。均匀文字按可见软折行取原字形；命中测试、选区和 IME 保留原布局。已加 Release 开页和重绘实验。 | 表格按实测行高挂载视口与焦点行，均匀长行按可见字形绘制。4,000×8 表格稳定 CPU 帧 P50 473.14 → 3.22 ms，首次建窗及绘制仍需 1124 ms。[四档原始数据](measurements/perf05-large-block-ab.json) |
| PERF-08 | Fixed | `cf55b62a` | 每批复制尚未消费的全部源码。改为推进 UTF-8 字节游标，剩余内容在整次续建使用同一分配，末批释放。追加 15cfc3ca 后，按最后一个块的现有区间接续；首块刚插入汉字也只访问每批的四个新块，逐块核对全文字节和行号。 | `audit_source_tail_keeps_one_allocation_across_batches` |
| PERF-09 | Fixed | `5d1b8c20` | 源码状态栏从尚未建全的块推算行数。改用缓冲区已有行索引，首帧也计入末尾空行。 | `audit_code_status_counts_unbuilt_tail_and_final_newline` |
| PERF-10 | Fixed | `f2e16f11` | 在注册表查询前返回纯文本空高亮。TXT 查询数从一降为零，随后打开 Rust 仍有语法高亮。 | `audit_plain_text_skips_registry_before_opening_rust` |
| PERF-11 | Fixed | `45ee2ff6`、`8003efb8` | 用窗口焦点弱句柄及树行元数据版本复用定位结果。焦点转移或文档结构变化触发访问，稳定帧和滚动帧归零。另对表格单元格缓存命中和未命中；重建运行时时失效，侧栏获得焦点后持续绘制也省去全表遍历。 | `audit_render_focus_follows_window_and_current_document_membership`、`daily_render_focus_lookup_benchmark`、`audit_perf11_table_and_sidebar_focus_never_rescan_steady_frames` |
| PERF-13 | Fixed | `79f64d1e` | 普通段首输入误触发全篇脚注编号重建。局部写回成功且该段引用顺序、定义语义不变时沿用原编号；定义和引用变更仍触发重建。 | `audit_daily_footnote_registry_controls` |
| PERF-14 | Fixed | `dd637a27` | 解码留下原字节却丢弃无损文件形状，接入缓冲区时再次解码。窗口、拖入、工作区和分屏重载共用首次形状。 | `audit_open_uses_the_decoded_shape_once`、编码字节回归 |
| MD-01 | Fixed | `ec3751f6` | 分隔线与列表共享块开头时按分隔线优先解析。 | `audit_md_01_thematic_break_beats_a_list_marker` |
| MD-02 | Fixed | `ec3751f6` | 把新列表允许的非一序号误用到段落中断。分别判断起始及中断。 | `audit_md_02_non_one_ordered_marker_cannot_interrupt_a_paragraph` |
| MD-03 | Fixed | `ec3751f6` | 表格正文收集曾要求每行都有竖线。对合法表头按块中断规则接纳短行。 | `audit_md_03_gfm_table_accepts_a_body_row_without_any_pipe` |
| RES-02 | Fixed | `952553a2` | 缓存覆盖留旧索引，空文件绕过字节配额。现在每个活路径保留一个驱逐序号，外加 4,096 条上限。 | `audit_search_cache_bounds_versions_and_empty_files` |
| REL-01 | Fixed | `952553a2` | 默认测试墙钟比例易受调度影响。对容量 300 的缓存插入 1,200 次，直接断言只访问 900 个驱逐候选。 | `eviction_does_not_walk_the_whole_table_on_every_insert` |
| RES-03 | Fixed | `5e15f3ff` | 宿主订阅未随分组删除。按实体 ID 持有，移除布局即释放。三次拆合后观察订阅均等于活组数。 | `audit_split_observers_follow_live_groups` |
| FS-09 | Fixed | 9fcbaa6b | 拖入文件的另存面板漏检待保存稿修订。复用常规另存回调，面板等待期间输入会保留，过期稿不会写进所选路径。 | `audit_drop_save_keeps_typing_during_the_path_prompt` |
| IME-01 | Blocked | ed5f619d | 组合期间的空隐式替换进入取消分支，回滚本次预编辑，清理标记和临时重做，恢复选中的原文。平台取消信号仍待实机验收。 | `audit_ime_01_cancel_replacement_preserves_the_original_selection` |
| ARCH-01 | Fixed | `f26e90a9` | 启动和保存设置去掉进程级环境写入。每次调用固定 HTTP 客户端，三个协议沿用同一客户端完成后续工具轮次。空设置交给系统启动环境。 | `audit_arch01_each_protocol_uses_the_saved_proxy_for_its_request`、`audit_arch01_switching_proxy_keeps_inflight_turns_on_the_original_connection`、`audit_arch01_clearing_preferences_inherits_the_launch_proxy` |
| DEP-01 | Blocked | `14c47899`、`5534f5e6` | 锁定 rustls 0.23.46、rustls-webpki 0.103.16 与 h2 0.4.16；三者在 ARM64 的正常依赖树中。用同一 Reqwest 构件走本机 TLS 直连及 CONNECT，服务端均实际协商 h2。错误主机名及未信任根在发送 HTTP 前失败。 | [本地握手与构件摘要](measurements/dep01-local-tls.json) |
| PERF-01 | Fixed | `c75e78c5`、`ee6685be` | 查询与正文输入共用防抖；文档保留完整命中表，显示层只增量投影挂载行。模糊长行用单字符位置索引定位后继，连续同字符合并查找，保留重叠命中。 | 24 轮随机用例覆盖列表、高亮、跳转、替换；[模糊匹配 A/B](measurements/perf01-dense-fuzzy.json) |
| RES-01 | Fixed | cd93ed13 | 已挂载的两个窗口按资源共享一次解码，仅可见元素持有强引用。最后使用者关闭后弱指针失效，并调用 GPUI 释放图集；外部改图后几何更新。单张可见大动画的峰值和 GPU 物理驻留另算。 | `audit_closed_document_releases_its_body_image_from_the_app_cache`、`embedded_images_refresh_after_external_changes` |
| MER-01 | Fixed | `fc811611` | 正文和放大预览以前直接在窗口回调生成 SVG。现在相同请求共享后台任务，不同显示尺寸共用基础布局。切页和主题变更后按当前文档身份取结果，关闭预览仍按既有入口交还焦点。 | `audit_mer01_opening_a_cold_preview_yields_before_diagram_layout`、`audit_mer01_two_cold_consumers_share_the_base_layout` |
| UI-01 | Blocked | `c3b3da1d` | 缺少 ID 与角色的自绘正文现提供稳定多行文本输入节点和按硬行拆分的 TextRun。双向选区保留字簇与字节偏移；过期修订和预编辑期间拒绝改写。 | 元素 ID/角色及多行 Unicode 端点回归通过。读屏端跨块与系统动作仍待实机。 |
| PERF-04 | Deferred | `769e77f2`、`80d73eb4`、`99565d85` | 自动保存及无需关闭的普通保存将历史正文交给有序文件线程。读历史、恢复及退出会等待已派发的写入，显式关闭与恢复前备份保留同步完成语义。首次检查只认原字节，提交前流式校验 SHA-256 并立即改名。两次校验均省去解码。直接复用依赖树中启用 ARM SHA 指令的 sha2 0.11.0；既有恢复、差量历史、更新与会话目录仍用相同的 32 字节或小写十六进制。 | 普通历史排队、原字节免解码及硬件 SHA 已落地。1 MiB 历史注入 30 ms 时，前台 P50 50.09 → 0.08 ms。32 MiB 主文件最终校验与提交 P50 72.06 → 17.95 ms，仍在前台。[分段对照](19-performance-comparison.md) |
| PERF-06 | Fixed | a506ce78 | 从整个选区逐块克隆改为比较两端差集；扩一块只访问端点附近，选中实体集合不变。 | `audit_selection_extends_one_block_without_visiting_its_interior` |
| PERF-07 | Fixed | c75e78c5 | 换词、切根和关闭时撤销旧代，后台在文件边界检查所有者。已启动的单文件操作可读完。 | `audit_retired_workspace_search_skips_its_files` |
| GPUI-02 | Fixed | 177c77b8 | 图像正常、加载、失败和行内路径共用 Arc 主题及语言表。构造回调只增加共享引用。 | `audit_image_placeholders_share_theme_and_translations` |
| RES-04 | Fixed | `610d11f6`、`71ea06e4` | 分屏共享同修订的不可变正文；未测量且同高的连续单块行压缩为区间。实测行、分组边界和焦点岛独立保留。关闭最后一个窗口后正文弱引用不可升级。 | [快照、测量与进程峰值](measurements/res04-retention.json)，六项阅读位置回归 |
| MER-02 | Fixed | `42aa1dcd` | 基础图和显示图两个目录各有 256 个文件、32 MiB 配额。写入合并触发后台维护，首次访问也清理存量。两窗口共享解码，同一 SVG 从磁盘驱逐后仍可使用。 | `audit_mer02_continuous_writes_bound_both_svg_directories` |
| MER-03 | Fixed | `696beeda` | 旧预览把受 4,096 px 限制的正文缩略图尺寸用于 100%。现按 SVG 固有大小布局画布，用原始 viewBox 偏移和缩放生成当前视口的矢量切片。128 px 对齐让小幅平移复用同一片。 | `audit_mer03_original_size_of_a_wide_diagram_keeps_native_coordinates`、`audit_mer03_rasterizes_the_selected_vector_region_at_zoom` |
| IME-02 | Blocked | — | Windows 组合结束、候选位置及焦点迁移依赖 IMM 消息顺序，本机为 macOS ARM64。 | [专项证据](14-issue-registry.md)；[验收条件](21-remaining-issues.md) |
| UI-02 | Fixed | `bae9d8d9`、`522bed4a` | 标题与任务框使用可聚焦的具名 Kit 控件，暴露展开与勾选状态，在子控件内隔离全部正文自定义绑定。鼠标和键盘操作进同一事务。 | 真实 KeyDown/KeyUp 回归，阅读模式 15、折叠 5、复选框 2、撤销差量 18 项通过；另验退格保留正文字节、Escape 归还原选区。系统朗读同 UI-01 尚待平台验收。 |
| UI-03 | Fixed | 6483f684、6d1be6ee | 三个浅色预设提深次要文字，源码行号和标签复用可读 token；主题编辑器导出同步更新。 | `audit_light_tab_and_line_number_contrast`、`theme_editor_tokens_file_is_up_to_date` |
| ARCH-02 | Fixed | 71ef2c50 | 锁只保证互斥，迟到的旧写入仍能覆盖新现场。采集时分配单调序号，拒收乱序旧任务。 | `audit_session_late_old_write_preserves_newest_snapshot` |
| PLATFORM-01 | Blocked | — | Windows 监听器溢出会丢事件，macOS 的 FSEvents 无法触发相同的系统完成状态。 | [专项证据](14-issue-registry.md)；[验收条件](21-remaining-issues.md) |
| DEP-02 | Blocked | 87775d8a、df7c6b40 | ARM64 上修正 Apple Blocks 的外部静态符号绑定，测试包使用一级优化，将展开表从 21,459,396 压至 14,612,996 字节。受控失败能回溯到导出函数和断言。两种架构的 Blocks 测试分别通过，x86_64 应用已交叉检查。 | [回溯与跨架构命令](20-regression-report.md)、[Intel 实机条件](21-remaining-issues.md) |
| DEP-03 | Blocked | `c8cadddd` | 安装包记录锁文件、工具链、SDK、构建输入、可执行文件和第三方归属，包外摘要可离线复算。发布工作流中的四个 action 固定到实际解析的提交。 | ARM64 的两次应用重编及打包已解包核验。五个载荷文件均逐字节一致，两份 pkg 容器摘要不同。缺 Intel 与 Windows MSVC 原生打包。[原始封签](measurements/dep03-package-rebuild.json) |
| REL-02 | Fixed | 1ab88e48 | 导出错误原来可在成功测试中提前返回。成功组使用 CI 指定的浏览器并核验格式、页或长图尺寸；用假浏览器会失败。 | `render_pdf_from_print_html_uses_chromium_print_pipeline`、`long_image_height_covers_content_beyond_the_viewport` |
| PERF-12 | Fixed | 9262702a | 当前根无需从头枚举，先查文档已有位置索引并核对实体，缺失时回退。512 段最后一根定位访问不超过两次。 | `audit_tail_mapping_uses_indexed_root_location` |
| RES-05 | Fixed | `42aa1dcd` | 公式缓存持续限制到 512 个文件和 64 MiB，以原子替换处理并发写。窗口持有 SVG 正文，最后一个使用者退出后释放解码图。 | `audit_res05_continuous_writes_enforce_the_disk_quota_in_one_session` |
| FS-10 | Fixed | 6535223d | 已绑定草稿无条件走 Markdown 打开入口。按既有文件模式、视图及编码恢复；切回缓存标签后复核实际磁盘版本。保存恢复稿得到带 BOM 的 UTF-16LE、CRLF 和原有井号。 | `audit_recovery_merge_keeps_txt_mode_and_file_bytes` |
| FS-11 | Fixed | `0ba9d819`、`e7addce3`、`34fe2fd5`、`bfb5def6` | 保存以打开或上次成功写出的原始字节为依据。另存同路径、工作区后台及分屏共享文档校验同一 SHA-256；字节相同才允许替换。重启快照用独立字段保存字节身份，旧数字哈希随独立草稿恢复。 | `audit_fs11_` 的后台、分屏、会话各自覆盖仅改 BOM 和仅改换行，共 6 项；[独立原生进程](measurements/fs11-final-native.json) |
