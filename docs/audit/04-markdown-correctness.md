# Markdown 解析、渲染与编辑保真

正文的事实源是 `TextBuffer`。所见即所得编辑使用手写块级扫描和 `InlineTextTree`，HTML 导出使用锁定的 pulldown-cmark 0.13。相同字节应在支持的 Markdown 范围内得到一致结构。界面结构、可见文本、回写字节、源位置与 HTML `<body>` 可以分别断言，避免在某一层的成功掩盖另一层的缺陷。此次以 CommonMark 0.31.2 和 GFM 表格及任务列表章节作为参考。产品的 CJK 强调规则、全角标题分隔符、公式、脚注、引用标注、双链和行内 HTML 白名单各有独立约定。参见 [Markdown 模型](../architecture/markdown-model.md)、[CommonMark](https://spec.commonmark.org/0.31.2/)、[GFM](https://github.github.com/gfm/)。

## MD-01 · 带空格的分隔线被导入成列表项 · P2

**隔离正文导入测试复现。** 最小输入 `* * *` 同时满足 `src/editor/document/parse.rs:parse_list_marker` 和 `src/components/block/state.rs:BlockKind::parse_separator_line`。`src/editor/document/import.rs:build_blocks_from_lines_with_lookahead` 先走列表分支，`src/editor/document/blocks.rs:collect_list_blocks` 把首个星号作为记号，其余作为列表正文。CommonMark 规定这种交叠优先采用分隔线，HTML 导出因此会与正文编辑投影分叉。`- - -` 同理。当前缓冲区仍保留原字节，问题首先出在块识别，随后影响光标和列表命令。参见 [CommonMark 分隔线](https://spec.commonmark.org/0.31.2/#thematic-breaks)。

验收应让独立、连续列表之间以及容器内的分隔线都复用同一判据，保住 Setext 标题的优先级。优先在列表上下文判定处复用 `BlockKind::parse_separator_line`。仅在根分派调序的改动较小，但连续列表收集器和嵌套路径仍可能吞线。补 `* * *`、`- - -`、内部 tab、前后列表及 Setext 对照。预期改善是界面与导出结构及键盘行为一致，性能收益未量化。见 [最小语料](evidence/fixtures/md-01-thematic-break.md)。

## MD-02 · 非 1 起始的有序项错误打断段落 · P2

**隔离正文导入测试复现。** `这是正文。\n2. 中文续行` 在 `src/editor/document/blocks.rs:collect_paragraph_block` 只豁免空列表项。随后 `src/editor/document/parse.rs:looks_like_root_block_start` 对任意有效列表记号返回真，根分派据此结束段落并创建序号从 2 开始的列表，序号也从可编辑正文中移进列表元数据。CommonMark 允许独立列表从 2 起步，但要求打断开放段落的有序列表从 1 起步。参见 [CommonMark 列表项](https://spec.commonmark.org/0.31.2/#list-items)。

将段落打断的上下文交给已有 `ListMarker::numbered_start`，保留独立 `2.`、带空行的 `2)` 和真正列表内部的连续项。同步核对引用与列表中的懒续行，避免把根段落的特例抄到每个容器。验收同时断言可见文本、缓冲区无关字节、对 `2.` 数字符号的编辑落点与导出块结构。见 [最小语料](evidence/fixtures/md-02-list-interruption.md)。

## MD-03 · GFM 表格的裸正文单格行掉出表格 · P2

**隔离正文导入测试复现。** 外管道表头匹配 `src/components/markdown/table.rs:is_table_candidate_line` 后，`collect_table_candidate_region` 只消费仍以 `|` 开头的连续行。`parse_table_region` 已能对缺列的正文行补空格，但没有机会收到不含任何管道的 `只有一格`。同一形状改成无外管道表头却会进入 `collect_pipeless_table_region`，后者会继续收集直到空行或它自己判断的块边界。输入内容保持在缓冲区，表格行数、单元格导航和按格复制与 HTML 结构不一致。参见 [GFM 表格正文与短行](https://github.github.com/gfm/#tables-extension-)。

把已识别表头之后的终止规则归到一处，复用当前块起点判据和单元格切分。先确认表头和分隔行同宽，再延伸正文，普通竖线段落仍按正常段落解析。验收覆盖外管道、无外管道、转义管道、行内代码、短行／长行、终止用空行或引用，并断言行列导航、修改该单元格后的源区间与 HTML `<tbody>`。移动边界规则会同时影响导入和粘贴，改动成本中等。见 [最小语料](evidence/fixtures/md-03-table-short-row.md)。

## 覆盖与后续语料

| 语法或交互 | 本次核对 | 长期验收 |
| --- | --- | --- |
| ATX、Setext、普通段落、空白与分隔线 | 检查根分派及 `collect_paragraph_block`，作者语料覆盖原始 BOM、Setext 和标题链接 | 给混合 CRLF、行尾空格、多行 Setext 和未闭合反引号分别断言结构、精确字节与插入偏移 |
| 无序、有序、嵌套列表与任务框 | `parse_list_marker` 记填充、符号、序号和任务框，`collect_list_blocks` 递归保存让位字节 | 表格驱动比较根/子层级、制表符、单空格和宽缩进，翻转勾选后验证仅勾选字符变化 |
| 引用、嵌套引用、标注 | `collect_quote_block` 保存每行 `>` 的来源宽度和懒续行，作者语料覆盖空引用与 `callout` | 给多层引用中的列表、表格和无记号续行测双向位置换算 |
| 行内代码、围栏、转义、行尾硬换行 | `inline/parse.rs:parse_until` 的行内优先级，`document/import.rs` 的围栏分派以及作者语料对应 09、10 号 | 对逐键形成／拆掉围栏的中间态测试重投影与撤销，验证原始逐行缩进和定界符 |
| 复杂表格 | 矩阵模型、管道切分及源格坐标；作者语料验证反斜杠、`<br>` 和真实单元格 | 补 MD-03 及容器中断、复合 Unicode、来源格范围和导出的一致性 |
| 链接、图片与 HTML | 作者语料验证本地图片全拼写，源映射回归覆盖行内链接／HTML 后粘贴和跨块边界。白名单外 HTML 以源码保留是产品边界 | 在同一语料验证原始引用链接、映射端点、图片范围、显示数据，并保留未支持 HTML 的原始字节 |
| Unicode、空白、中间输入、光标与选区 | 路径为 `source_mapping.rs:source_mapping_for_entity` → `selection.rs:mapping_source_offset` 或 `mapping_source_range_endpoint`，通过 10 条基线映射测试及 26 条作者语料 | 内容插入端点与整块复制端点各自验收，涵盖 CJK、ZWJ emoji、组合字及混排；使用真实字体另跑几何用例 |

新增较小语料与窗口级回归在 [复现说明](evidence/text-audit-repro.md)。运行基线使用现有 Debug 测试二进制 `target/debug/deps/velora-0f19b1864068d0e3`。两组结果分别为 `editor::tests::author_report` 26 通过、`editor::tests::source_mapping_fidelity` 10 通过。没有给整个规范语料打通过率。语料扩充时宜把规范例、产品扩展例和编辑会话例分别标注来源与预期，在导出断言时只检查 HTML `<body>`，在编辑断言时分别校验修改区间的字节及其左右未编辑原文。

## 文本投影、历史和命中区间

| 问题 | 可观察结果 | 根因和验收 |
| --- | --- | --- |
| EDIT-01 · P1 | 接受同一文档首尾两项修改，撤销一次再重做。缓冲区两处都是新文本，块树首段仍显示旧文本，尾段已显示新文本。三段测试不需要模型或网络。 | `src/editor/history.rs:reproject_buffer_changes_regionally` 在推进各次编辑的区间时，假设新区域总在上个区域右边。逆序的前方区间被吞掉。保持修改的时间顺序以维护 span，再排序和合并得到的根下标区间。验收同时断言缓冲区、两端实体文本、选区和分屏。 |
| EDIT-02 · P2 | 2,100 段 Markdown 在首批已显示、尾部待建时按查找。引擎命中末段 `32490..32514`，活动块却为 `paragraph 1999`，选区 `30888..30888`。测试固定了这个合法调度次序，真实键盘命中时窗的频率未经采样。 | `src/editor/tree.rs:DocumentTree::flush_pending_tail` 丢弃导入器返回的根区间。让强制续建与普通续建共用区间安装与运行时收尾，再验证查找、选区及随后在尾部编辑。[定序探针](evidence/projection-find-rendered-tail.patch) |
| SEARCH-01 · P1 | 在 `aaaZ` 中模糊查找 `aa`，把全部结果替换为空。两条命中为 `0..2` 和 `1..3`，确认后活动编辑器变成空串。末尾的 `Z` 不在任何命中中。同输入的磁盘文件替换函数保留 `aZ`。 | `src/editor/workspace/search_engine.rs:CompiledQuery::fuzzy_hits` 过滤完全包含，保留部分相交；`src/editor/workspace/find_replace.rs:replace_all_document_matches` 把原版偏移逆序用到已经缩短的块。先在同一版本上确定不可相交的替换计划，计数、当前文档和跨文件写入共用。模糊、零宽、UTF-8 以及命中外首尾字节必须逐项断言。 |
| SEARCH-02 · P1 | 对干净的已打开文件，把跨段的 `alpha\n\nmid` 全部替换为 `Z`。缓冲区确实变了，dirty 仍为 false；立即关闭标签成功，没有保存提示，重新读取磁盘仍是旧文。同一跨段模式的“替换当前”能得到正确正文。 | `src/editor/workspace/find_replace.rs:replace_all_document_matches` 的缓冲区回退支路调用 `write_back_cross_block_source_edit` 并收尾撤销，却遗漏 `mark_dirty_written_back`。让同一事务负责记脏、刷新版本和安排保存。验收要经过关闭标签、读取磁盘及恢复状态；单验缓冲区文本会假绿。 |
| SEARCH-03 · P1 | 同一正则匹配一处跨段、一处段内。跨段在前时，命令报告成功 2 次，实际保留了后一个 `omega here`；互换两处顺序则真的替掉两处。现有 `replace_all_mixes_block_and_cross_block_hits` 只测后一种排列。 | `src/editor/workspace/find_replace.rs:replace_all_document_matches` 逆序处理，把段内修改交给实体事件，跨段修改立即写缓冲区并重投影。后者可在先前事件写回前换掉其目标块。建议同一版缓冲区只提交一份计划；两种排列都核对完整字节与成功计数。 |
| SEARCH-04 · P2 | 用“全部替换”将 `key` 换成左括号，命令返回 1，正文变成 `(key)`。另测把粗体源码 `__key__` 中的 `key` 换成 Markdown 链接，当前块路径会连同两侧的强调记号一起去掉。 | `src/editor/workspace/find_replace.rs:replace_all_document_matches` 调用 `src/components/block/input.rs:Block::replace_text_in_range`，触发选中文字后键入配对标点的包装规则。给程序化替换定义字节范围和字面替换规则，在活动、非活动和未打开文档间对齐，键盘输入仍须保留配对行为。 |

跨段关闭用例经过确认、检查实际文件和标签退出。部分相交的模糊命中同时比较活动文档与磁盘替换函数。混合命中要交换两个命中的先后位置。重做要在保留缓冲区字节断言的同时读取可见块文本。[替换探针](evidence/document-replace.rs) · [实际输出](evidence/document-replace-results.txt) · [编辑与定位断言](evidence/projection-results.txt)

## 多处修改重做后块投影会漏更新

在隔离副本已复现。对同一文档的首、尾段各建立一条 AI 提议，接受全部，撤销，再重做。接受、撤销以及重做缓冲区的断言通过。重做之后两个已编辑段落的显示偏离，首段仍显示 `start old tail`，末段已正确显示 `end new text`。两个提议在内存中建立，整条验收无需模型或网络。见 [隔离补丁](evidence/projection-redo-regional.patch)。

`src/editor/ai_assistant/apply.rs:Editor::apply_ai_source_edits` 自尾至首应用已排序的修改。`src/editor/history.rs:Editor::replay_history_group` 按逆序重放，因此 Undo 的顺序为先首段再尾段，Redo 则先尾段再首段。`Editor::reproject_buffer_changes_regionally` 按实际时序计算根下标和更新对应源码区间，这部分有顺序要求。随后把每项范围尝试并入 `regions.last_mut()`，只判断本次 `first <= open_end + 1`，旧区间起点保持不动。尾段先进入，首段之后进入时满足同一个条件，首段被遗漏。更后的调用只处理已收集的区域。共享分屏也使用此重投影入口，具体分屏现象待单独执行。

建议分别保留时间顺序和文档顺序。按实际修改顺序推进 span，再排序根区间并合并，按文档下标逆序替换区域。验收覆盖相邻及非相邻根、正序和逆序变更、文本长度变化、两次 Undo／Redo、渲染与源码投影，以及分屏显示与缓冲区一致。进一步测试在漏更新的块上继续编辑时，视图内容是否会覆盖重做结果。

## 查找强制物化 Markdown 尾部后缺少区间

在隔离副本按定序场景已复现。用 2,100 个短段落和独特的末段文本，在前台续建任务执行前触发正文查找。命中表的缓冲区范围断言通过，正确命中为 `32490..32514`。执行查找下一处后，活动块是 `paragraph 1999`，实际选区是 `30888..30888`。预期的活动块是 `末尾匹配 needle 76dc`，选区完全覆盖命中。`TestAppContext::add_window` 在完成首轮绘制后交回窗口句柄，测试接着调用查找处理者。`add_window_view` 会额外等待执行器空闲，从而提前清空待建队列。[隔离补丁](evidence/projection-find-rendered-tail.patch)

`src/app_menu.rs:open_editor_window_from_document` 通过 `App::open_window` 完成首轮绘制并激活窗口。窗口已注册正文查找动作，续建的前台任务每 250 根主动让出一轮，存在用户动作先被处理的时序。用户能在真实系统触发该时序的频率尚待实测。查找入口 `src/editor/workspace/find_replace.rs:Editor::open_document_find` 调用 `src/editor/mod.rs:Editor::flush_pending_materialization`。`src/editor/tree.rs:DocumentTree::flush_pending_tail` 生成余下根块后丢弃 `root_spans`。普通分批追加会用 `Editor::attach_root_spans` 安装区间，再用 `install_table_runtime_for_block` 安装新增表格的运行时。强制路径清掉 pending 后，后续执行轮不会再处理这些根。搜索结果仍读完整缓冲区，跳转时 `src/editor/source_mapping.rs:Editor::source_mappings_in_range` 跳过没有区间的根。尾部表格运行时和折叠标题自动展开也依赖相应安装链，具体现象待单独验证。

建议让显式物化与自动续建复用区间安装口，并沿用缓冲区事实源不变量。验收先确保普通续建对照能查到尾部，再定序验证清空待建状态前后的一次命中、重复命中和继续编辑。覆盖渲染态 Markdown 与已有源码视图的尾部搜索守卫。若结构编辑需要一份仅用于准备的无区间投影，需明确调用入口和成对提交的生命周期。

同族的源码视图收尾也出现分歧。`src/editor/tree.rs:DocumentTree::flush_pending_source` 设置源码模式和行号，遗漏 `PendingSourceTail::language`。同一份尾部由普通前台续建时会得到语言，但 `Editor::materialize_next_pending_source_chunk` 没有串前一块的围栏状态，`Editor::finish_pending_materialization` 也未补串。`src/editor/file_drop.rs:Editor::replace_document_content` 的 `resync_source_fence_states` 在安装尾部队列之前执行。这两条为源码确认。验收可以让 Python 围栏跨过 512 行边界，在源码视图恢复后分别跑普通和显式物化，对比同步整篇构建所得的接缝与高亮类。
