# 输入法、Unicode 与文本交互

## 事件、坐标与历史

| 阶段 | 实际入口 | 已有保护与边界 |
| --- | --- | --- |
| 平台提交／预编辑 | macOS `vendor/gpui/crates/gpui_macos/src/window.rs:insert_text`、`set_marked_text`、`unmark_text`。Windows `vendor/gpui/crates/gpui_windows/src/events.rs:handle_ime_composition_inner` 处理 `GCS_RESULTSTR`、`GCS_COMPSTR` | 锁定 GPUI 快照 `2e75b3bab5c8663a718c89ccad5c3ad04d417547`。macOS 主动 dispatch 与 Windows IMM 原生消息有不同的时序和取消语义 |
| 坐标 | `src/components/block/input.rs:replace_and_mark_text_in_range` 把 UTF-16 转成当前显示坐标的 UTF-8；`runtime/normalize.rs:replace_text_in_visible_range` 再映射至干净文本；`src/editor/source_mapping.rs:source_mapping_for_entity` 锚在根 span | `runtime/cursor.rs:utf16_to_utf8_in` 为代理项中位数取后界，端点保持 Rust 标量边界。GPUI 平台处理器传来的任意 UTF-16 边界不等同于用户字素边界 |
| 光标与选区 | `interactions.rs:on_move_left`、`on_move_right` 优先跑 Markdown 投影亲和，其余调用 `runtime/text_ops.rs:previous_boundary`、`next_boundary` | 用 `GraphemeCursor` 处理一般移动与删除。鼠标、粘贴、查找、表格和 Vim 的入口还需独立验证 |
| 标记与存盘 | `runtime/text_ops.rs:set_marked_range` 发 `CompositionChanged`，`src/editor/events/block_event.rs:on_block_event` 用弱引用登记活跃组合，`src/editor/persistence.rs:has_marked_document_text` 守门 | 普通输入、代码语言输入、格子和跨块选区有不同入口。取消、同字提交、跨帧投影更新、关闭过程中须验证状态释放和恢复快照 |
| 撤销与重做 | `src/editor/history.rs:finalize_pending_undo_capture` 合并连续预编辑 delta，`finish_ime_composition` 检查整组是否为空变化 | 既有测试验证一次组合形成一步、下一次硬键输入独立、同字上屏也能清除组合。组合开始时被替换的旧文本仍记录在历史里，取消分支不会主动用该信息恢复 |
| 候选窗与几何 | `src/components/block/input.rs:bounds_for_range` / `character_index_for_point` 使用上一帧的 hard line 映射与 wrapped layout。Windows `retrieve_caret_position` 转到物理像素并设置候选窗 | 测试窗口能验 byte range 与处理器状态。CJK 真正字体回退、Retina／Windows DPI、跨屏、滚动、缩放及 RTL 的候选位置需要真实系统验证 |
| 剪贴板 | `src/editor/clipboard_ops.rs` 与 `selection.rs` 汇合源范围；富文本粘贴通过 HTML 转换并走块或跨块替换 | 已有源码坐标保真、原始 Markdown 和普通剪贴板断言。替换中的 RTL 文字与真正反向选区应分别覆盖 |

## IME-01 · 取消组合后原选区内容消失 · P1

**应用回调已在隔离窗口测试复现，Windows 调用链已核对，原生输入法行为待实机验证。** 选择 `甲😀乙` 的 `😀`，IME 发预编辑 `拼`，编辑器先将原选区替换成预编辑并写入 `TextBuffer`，正文为 `甲拼乙`。若 Windows IMM 给到 `WM_IME_COMPOSITION` 且 `lparam == 0`，`handle_ime_composition_inner` 调用 `replace_text_in_range(None, "")`。此时 `src/components/block/input.rs:replace_text_in_range` 优先取 `marked_range`，在 `runtime/normalize.rs:replace_text_in_visible_range` 删掉 `拼`，得到 `甲乙`，随即清除标记；原来的 `😀` 仅能从撤销历史找回。若时钟到点，保存守卫随后允许将删字内容写盘。基于相同调用顺序的窗口测试保存在 [审计用例](evidence/editor-text-audit-tests.rs)。参见 [Microsoft WM_IME_COMPOSITION](https://learn.microsoft.com/en-us/windows/win32/intl/wm-ime-composition)。

让平台明确区分取消与提交，将首次替换前的区间、原文字节和选区留在组合事务，取消时恢复原字节范围及光标或选区并清标记。也可把预编辑留在显示层，以虚拟 text range 与 OS 对话，施工较大，会触及命中、格式继承和格子分支。第一种方案先收口普通段落与模式无关的取消协议，再补表格、跨块和代码语言输入。验收包括原空选区、反向选区、CJK、含代理项 emoji、ESC 取消、组合后切标签/关窗，以及两种明确结束消息都恢复 autosave；真正确认要保留一次 Undo，取消不产生内容差异。

## IME-02 · 组合结束与候选位置依赖平台消息组合 · P2 待验证

当前 Windows `WndProc` 的分派处理 `WM_IME_STARTCOMPOSITION` 和 `WM_IME_COMPOSITION`，`WM_IME_ENDCOMPOSITION` 走 `DefWindowProcW`，没有进入块的 `unmark_text`。`GCS_CURSORPOS` 独立到达时也不会更新组合光标，它只在同条消息带 `GCS_COMPSTR` 的分支处理。现有结果串和空取消串能正常结束标记；仅当具体输入法发来不同序列，才会出现组合标记、撤销组或候选光标停留在旧状态。Windows 候选窗位置也要核对软折行、二屏 DPI、向前选区和反向选区。参见 [Microsoft WM_IME_ENDCOMPOSITION](https://learn.microsoft.com/en-us/windows/win32/intl/wm-ime-endcomposition)。

用合法系统 IME 操作记录消息类别、UTF-16 范围及标记是否仍活跃，不记录用户输入内容。建议覆盖微软拼音、日本语 IME 与韩语；将真实消息序列作为跨平台回归的输入，修复时防止重复提交。对 macOS 分别验系统拼音、简繁输入和日文的 `insertText`、`unmarkText` 回调顺序，明确和键盘快捷键、保存延迟及取消的关系。

## 双向文本和扩展字素验证

`vendor/gpui/crates/gpui/src/text_system/line.rs:ShapedLineCursor` 允许字形按视觉顺序重排。Velora 的正文 `on_move_left`／`on_move_right` 默认沿逻辑字节顺序上一个／下一个字素移动。现有名含 `right_to_left_selection` 的测试是反向拖选测试；阿拉伯语／希伯来语与数字混排的视觉箭头方向、两种 caret affinity、高亮矩形和候选窗归属尚需真实字体验证。优先用 `abc אבג 123 中`、`👩‍💻`、`🇨🇳`、分解态 `é` 及含组合记号的 RTL 样本覆盖源码视图、正文、表格和跨块选区。预期普通移标／删除以扩展字素为单位，IME API 的 UTF-16 端点及底层替换仍各自满足对应契约。参见 [Unicode UAX #29](https://www.unicode.org/reports/tr29/tr29-47.html)。

基线 Debug 测试二进制运行 `editor::tests::ime_lifecycle --test-threads=1`，12 条通过。该组通过应用回调模拟组合态、候选确认及读写守卫。原生候选浮层、特定 IME 的系统消息与复杂双向文字尚未实机验收。新增用例参见 [复现说明](evidence/text-audit-repro.md)。
