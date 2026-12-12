//! Native table runtime installation and table-editing operations.

use std::ops::Range;

use super::*;

/// 缺少外层管道符的首尾格一旦清空，原来的列分隔符就会被当成外框，下一次写入会串列。
#[derive(Clone, Copy, Default)]
pub(super) struct TableCellEdges {
    needs_left_pipe: bool,
    needs_right_pipe: bool,
}

impl TableCellEdges {
    pub(super) fn from_slot(line: &str, slot: &Range<usize>) -> Self {
        Self {
            needs_left_pipe: slot.start == 0,
            needs_right_pipe: slot.end == line.len(),
        }
    }

    /// 返回内容起点相对替换区间的偏移，让光标留在新增管道符内侧。
    pub(super) fn protect_empty_cell(self, text: &mut String) -> usize {
        if !text.trim().is_empty() {
            return 0;
        }
        if self.needs_left_pipe {
            text.insert(0, '|');
        }
        if self.needs_right_pipe {
            text.push('|');
        }
        usize::from(self.needs_left_pipe)
    }
}

impl Editor {
    pub(super) fn paste_table_cells(
        &mut self,
        table: &Entity<Block>,
        start: TableCellPosition,
        rows: Vec<Vec<String>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let table_id = table.entity_id();
        let Some(span) = self.document.source_span_of(table_id)
            .filter(|span| self.buffer.span_is_trustworthy(span))
        else {
            return false;
        };
        let Some(runtime) = table.read(cx).table_runtime.as_ref() else {
            return false;
        };
        let Some(end_row) = start.row.checked_add(rows.len()) else { return false; };
        if end_row > runtime.rows.len() + 1 {
            return false;
        }
        let columns = runtime.header.len();
        let first_line = self.buffer.line_of(span.start);
        let mut replacements = Vec::new();
        let mut caret = None;
        for (visual_row, row) in (start.row..end_row).zip(rows) {
            let Some(end_column) = start.column.checked_add(row.len()) else { return false; };
            if end_column > columns {
                return false;
            }
            let line_number = first_line + visual_row + usize::from(visual_row > 0);
            let line = self.buffer.line_range(line_number);
            let line_span = line.start.max(span.start)..line.end.min(span.end);
            if !self.buffer.span_is_trustworthy(&line_span) {
                return false;
            }
            let source = self.buffer.slice(line_span.clone());
            let slots = table_row_slots(&source);
            let Some(slots) = slots.get(start.column..end_column) else { return false; };
            for (slot, value) in slots.iter().cloned().zip(row) {
                let edges = TableCellEdges::from_slot(&source, &slot);
                let Some(range) = cell_content_range_in_slot(&source, line_span.start, slot) else {
                    return false;
                };
                let plain = crate::components::flatten_table_cell_input(&value);
                let mut serialized = serialize_table_cell_markdown(&InlineTextTree::plain(plain));
                let content_len = serialized.len();
                let prefix = edges.protect_empty_cell(&mut serialized);
                caret.get_or_insert(range.start + prefix + content_len);
                replacements.push((range, serialized));
            }
        }
        let Some(caret) = caret else {
            return false;
        };
        replacements.retain(|(range, text)| self.buffer.slice(range.clone()) != *text);
        if replacements.is_empty() {
            return true;
        }
        let table_index = self.document.root_blocks().iter().position(|root| root.entity_id() == table_id);
        self.prepare_undo_capture(UndoCaptureKind::NonCoalescible, cx);
        self.clear_table_text_selection(cx);
        let mut delta = 0i64;
        for (range, text) in replacements.into_iter().rev() {
            delta += text.len() as i64 - range.len() as i64;
            let edit = self.buffer.edit(range, &text);
            self.record_buffer_edit(edit);
        }
        // 已验证所有格子才落笔。表外区间只平移一次，表内按一次撤销结算。
        self.grow_root_span_after_edit(table, delta, span.end);
        if table_index.is_some_and(|index| self.reproject_root_range(index, index, false, cx).is_some()) {
            self.rebuild_table_runtimes(cx);
            self.sync_vim_block_carets(cx);
        } else {
            self.rebuild_document_from_buffer(cx);
        }
        self.apply_selection_snapshot_in_current_mode(&UndoSelectionSnapshot {
            range: caret..caret, reversed: false,
        }, cx);
        self.mark_dirty_written_back(cx);
        self.finalize_pending_undo_capture(cx);
        self.request_active_block_scroll_into_view(cx);
        cx.notify();
        true
    }

    /// 这一格在缓冲区原文里占的字节区间：按「第几行第几列」从管道符之间量出来。
    ///
    /// 不能拿格子的文本去原文里找——用户刚打的字还没进文件，按新文本搜必然搜不到。
    /// 返回的是内容区间（两侧的空格填充不算），所以写回去只动这一格的内容，
    /// 同一行别的列的列宽填充一个字节都不动。
    fn table_cell_source_range(
        &self,
        binding: &TableCellBinding,
    ) -> Option<(Range<usize>, TableCellEdges)> {
        let span = self.document.source_span_of(binding.table_block.entity_id())?;
        let raw = self.buffer.slice(span.clone());
        // 视觉行 0 是表头（源码第 0 行），1 起是数据行：中间那条分隔行没有格子。
        let line_index = if binding.position.row == 0 {
            0
        } else {
            binding.position.row + 1
        };
        let mut line_start = span.start;
        for (index, line) in raw.split('\n').enumerate() {
            if index == line_index {
                let slot = table_row_slots(line).into_iter().nth(binding.position.column)?;
                let edges = TableCellEdges::from_slot(line, &slot);
                let range = cell_content_range_in_slot(line, line_start, slot)?;
                return Some((range, edges));
            }
            line_start += line.len() + 1;
        }
        None
    }

    /// 打字打进单元格：只把这一格的内容写回它自己的字节区间。
    ///
    /// 整张表重新序列化会把列宽填充重排（`| 甲   |` 变 `| 甲 |`），整篇重同步更会
    /// 把表外的块一起洗。这一格之外的字节——包括同一行的其它列——原样保留。
    pub(crate) fn write_back_table_cell_source(
        &mut self,
        binding: &TableCellBinding,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((old_span, edges)) = self.table_cell_source_range(binding) else {
            return false;
        };
        // 与 write_back_block_source 同一道守卫：区间可能已经过期（表格刚被结构
        // 操作重写过、区间还没跟上），拿过期区间去 edit 会撞字符边界断言。
        if old_span.end > self.buffer.byte_len()
            || !self.buffer.is_char_boundary(old_span.start)
            || !self.buffer.is_char_boundary(old_span.end)
        {
            return false;
        }
        let mut new_source = serialize_table_cell_markdown(&binding.cell.read(cx).record.title);
        edges.protect_empty_cell(&mut new_source);
        if self.buffer.slice(old_span.clone()) == new_source {
            return true;
        }

        let old_len = old_span.end - old_span.start;
        let applied = self.buffer.edit(old_span.clone(), &new_source);
        self.record_buffer_edit(applied.clone());
        let delta = new_source.len() as i64 - old_len as i64;
        if delta == 0 {
            return true;
        }
        // 表根块的区间要跟着涨：这一格就在它里面。它后面的根块整体平移。
        if let Some(table_span) = self.document.source_span_of(binding.table_block.entity_id()) {
            self.document.set_source_span(
                binding.table_block.entity_id(),
                table_span.start..(table_span.end as i64 + delta) as usize,
            );
        }
        // 平移起点必须是**编辑前**坐标（old_span.end，格子在表内的右邻）：契约是
        // 「等于被替换字节段的终点」。传编辑后的 new_range.end 会把「格子增长量
        // 超过格子起点到表尾的距离」的后续根块整批漏移——过期区间仍在界内，
        // 下一次写回就落错字节。
        self.shift_root_spans_after(old_span.end, delta);
        true
    }

    /// 这张表在缓冲区里占的源码行：行号 + 行内容，从本块区间第一行往后走，
    /// 走到不再是表格行为止。分隔行也算一行，所以第 `n` 个数据行是第 `n + 2` 行。
    ///
    /// 只在表自己的区间里走，行数对不上（单元格里有换行、表挂在容器里没有区间）时
    /// 调用方拿到的结果就不该用来落笔。
    fn table_source_lines(&self, span: &Range<usize>) -> Vec<(usize, String)> {
        let mut lines = Vec::new();
        let mut line = self.buffer.line_of(span.start);
        let final_line = self.buffer.line_of(span.end);
        while line <= final_line {
            let text = self.buffer.slice(self.buffer.line_range(line));
            if !text.trim_start().starts_with('|')
                && !crate::components::markdown::table::is_table_row_candidate(&text)
            {
                break;
            }
            lines.push((line, text));
            line += 1;
        }
        lines
    }

    /// 表格插一行 = 在 `insert_after_line` 之后插一行，别的字节一个都不动。
    ///
    /// 把整张表按模型重拼一遍会顺手洗掉用户写的列宽填充：`| 名称   | 数量 |` 变成
    /// `| 名称 | 数量 |`、`|:-------|-----:|` 变成 `| :--- | ---: |`，而用户只是
    /// 在中间加了一行。文件里表格的一行就是文本的一行，所以按 `skeleton_line`
    /// 那一行的骨架补一行（把每格内容换成等长空白），列宽与对齐写法原样留着。
    ///
    /// 返回 `false` 表示表没有自己的区间，或源码槽位与列数不一致。
    fn write_back_table_row_insertion_at(
        &mut self,
        table_block: &Entity<Block>,
        insert_after_line: usize,
        skeleton_line: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(span) = self.document.source_span_of(table_block.entity_id()) else {
            return false;
        };
        let Some(columns) = table_block
            .read(cx)
            .record
            .table
            .as_ref()
            .map(|table| table.column_count())
        else {
            return false;
        };
        let lines = self.table_source_lines(&span);
        if !lines.iter().any(|(line, _)| *line == insert_after_line) {
            return false;
        }
        let Some((_, skeleton)) = lines.iter().find(|(line, _)| *line == skeleton_line) else {
            return false;
        };
        let slots = table_row_slots(skeleton);
        if slots.len() != columns {
            return false;
        }
        let mut new_row = skeleton.clone();
        for slot in slots.into_iter().rev() {
            let Some(content) = skeleton.get(slot.clone()) else {
                return false;
            };
            if !content.chars().all(char::is_whitespace) {
                let mut blank = " ".repeat(content.chars().count());
                TableCellEdges::from_slot(skeleton, &slot).protect_empty_cell(&mut blank);
                new_row.replace_range(slot, &blank);
            }
        }

        let inserted = format!("\n{new_row}");
        let offset = self.buffer.line_range(insert_after_line).end;
        let applied = self.buffer.edit(offset..offset, &inserted);
        self.record_buffer_edit(applied);
        let delta = inserted.len() as i64;
        self.grow_root_span_after_edit(table_block, delta as i64, offset);
        true
    }

    /// 把「在 `visual_row` 上方/下方插一行」换算成源码行号；表头是 visual 0，
    /// 分隔行永远紧跟在表头之后。
    fn write_back_table_row_insertion(
        &mut self,
        table_block: &Entity<Block>,
        visual_row: usize,
        below: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(span) = self.document.source_span_of(table_block.entity_id()) else {
            return false;
        };
        let lines = self.table_source_lines(&span);
        let new_visual_row = if below { visual_row + 1 } else { visual_row };
        if new_visual_row == 0 {
            return false;
        }
        let insert_after_index = if new_visual_row == 1 { 1 } else { new_visual_row };
        let skeleton_index = if visual_row == 0 { 0 } else { visual_row + 1 };
        let Some((insert_after_line, _)) = lines.get(insert_after_index) else {
            return false;
        };
        let Some((skeleton_line, _)) = lines.get(skeleton_index) else {
            return false;
        };
        self.write_back_table_row_insertion_at(
            table_block,
            *insert_after_line,
            *skeleton_line,
            cx,
        )
    }

    /// 表格删一行 = 把那一行连着它前面的换行剪掉，别的字节一个都不动。
    ///
    /// 数据行在源码里就是文本的一行：删行不需要重拼这张表，重拼会把表头对齐、分隔行
    /// 的 `:` 和其余各行的填充一起洗掉。剪掉的是 `前一行行尾` 到 `本行行尾`，所以删
    /// 的永远是行本身而不是它后面的换行——删最后一行时文档末行的换行才不会跟着没了。
    ///
    /// 返回 `false` 表示删不出来：模型和源码行数已经对不上（单元格里有换行）、这一行
    /// 不是数据行、竖线数跟列数不符。那种情况交回整块写。
    fn write_back_table_row_deletion(
        &mut self,
        table_block: &Entity<Block>,
        row_index: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let (Some(span), Some((columns, rows_left))) = (
            self.document.source_span_of(table_block.entity_id()),
            table_block
                .read(cx)
                .record
                .table
                .as_ref()
                .map(|table| (table.column_count(), table.rows.len())),
        ) else {
            return false;
        };
        // 模型里那一行已经删掉了，源码里该还剩「表头 + 分隔行 + 剩下的数据行」。
        let lines = self.table_source_lines(&span);
        if lines.len() != rows_left + 3 {
            return false;
        }
        let target_line = match lines.get(row_index + 2) {
            Some((line, text))
                if table_row_slots(text).len() == columns =>
            {
                *line
            }
            _ => return false,
        };
        if target_line == 0 {
            return false;
        }

        let from = self.buffer.line_range(target_line - 1).end;
        let to = self.buffer.line_range(target_line).end;
        let applied = self.buffer.edit(from..to, "");
        self.record_buffer_edit(applied);
        let delta = from as i64 - to as i64;
        self.grow_root_span_after_edit(table_block, delta as i64, to);
        true
    }

    /// 调一列的对齐 = 只改写分隔行里那一格，同一行的别的格都不动。
    ///
    /// 对齐写法就写在分隔行那一格的 `:` 上，整张表按模型重拼却会顺手把用户手写的
    /// 列宽填充重排掉。所以只重写那一格：按原来的 `-` 个数排，多出来的冒号从这一格
    /// 自己的填充里腾，腾不下才让这一格变长。
    ///
    /// 返回 `false` 表示这一格改不出来：那一行不是干净的对齐写法（夹了别的字符）、
    /// 行数与模型对不上、表没有自己的区间。那种情况交回整块写。
    fn write_back_table_column_alignment(
        &mut self,
        table_block: &Entity<Block>,
        column: usize,
        alignment: TableColumnAlignment,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(span) = self.document.source_span_of(table_block.entity_id()) else {
            return false;
        };
        let Some((columns, rows)) = table_block
            .read(cx)
            .record
            .table
            .as_ref()
            .map(|table| (table.column_count(), table.rows.len()))
        else {
            return false;
        };
        let lines = self.table_source_lines(&span);
        if lines.len() != rows + 2 || column >= columns {
            return false;
        }
        let Some((delimiter_line, delimiter_text)) = lines.get(1).cloned() else {
            return false;
        };
        let slots = table_row_slots(&delimiter_text);
        if slots.len() != columns {
            return false;
        }
        let Some(slot) = slots.get(column).cloned() else {
            return false;
        };
        let Some(cell) = delimiter_text.get(slot.clone()) else {
            return false;
        };
        let Some(new_cell) = realigned_delimiter_cell(cell, alignment) else {
            return false;
        };
        if new_cell == cell {
            return true;
        }
        let mut new_line = delimiter_text;
        new_line.replace_range(slot, &new_cell);

        let old_line_range = self.buffer.line_range(delimiter_line);
        let applied = self.buffer.edit(old_line_range.clone(), &new_line);
        self.record_buffer_edit(applied);
        let delta = new_line.len() as i64 - (old_line_range.end - old_line_range.start) as i64;
        if delta != 0 {
            self.grow_root_span_after_edit(table_block, delta as i64, old_line_range.end);
        }
        true
    }

    /// 表格插一列 = 每行在目标位置插一格，已有的格一个字节都不动。
    ///
    /// `new_column` 是插入后的列号，`reference_column` 是插入前被右击的那一列。
    /// 分隔行照抄 `reference_column` 那一格的写法，数据行按模型里新格的内容写；
    /// 每行只插入 `|` + 新格，其余列的宽度填充和对齐写法不重排。
    ///
    /// 返回 `false` 表示插不出来：某行的竖线数跟列数对不上（格子里有转义竖线或不是
    /// 管道写法）、行数与模型对不上、表没有自己的区间。那种情况交回整块写。
    fn write_back_table_column_insertion(
        &mut self,
        table_block: &Entity<Block>,
        new_column: usize,
        reference_column: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(span) = self.document.source_span_of(table_block.entity_id()) else {
            return false;
        };
        let Some(table) = table_block.read(cx).record.table.clone() else {
            return false;
        };
        let lines = self.table_source_lines(&span);
        if lines.len() != table.rows.len() + 2 {
            return false;
        }
        // 模型里已经有这一列了，所以源码里每行该有「新列数」根竖线（外层那两根算在内）。
        let columns = table.column_count();
        if new_column >= columns || reference_column + 1 >= columns {
            return false;
        }
        let mut inserts: Vec<(usize, usize, String)> = Vec::with_capacity(lines.len());
        for (index, (line, text)) in lines.iter().enumerate() {
            let pipes = unescaped_pipe_offsets(text);
            // 只认「外层两根竖线齐平」的管道写法：缩进的、结尾还有杂字的都算不出插点。
            if !line_wrapped_in_pipes(text, &pipes) || pipes.len() != columns {
                return false;
            }
            let cell = if index == 1 {
                // 分隔行：照抄被右击那一格的写法（插入前后的列号不同，取原列）。
                let start = pipes[reference_column] + 1;
                text[start..pipes[reference_column + 1]].to_string()
            } else {
                let new_cell = if index == 0 {
                    table.header.get(new_column)
                } else {
                    table.rows.get(index - 2).and_then(|row| row.get(new_column))
                };
                let Some(new_cell) = new_cell else { return false };
                format!(" {} ", serialize_table_cell_markdown(new_cell))
            };
            if new_column + 1 < columns {
                inserts.push((
                    *line,
                    pipes[new_column] + 1,
                    format!("{cell}|"),
                ));
            } else {
                inserts.push((*line, pipes[columns - 1], format!("|{cell}")));
            }
        }

        // 表后面的根块整体右移：以原本最后一行的行尾为界，插点都在它前面。
        let boundary = self.buffer.line_range(inserts[inserts.len() - 1].0).end;
        let mut moved = 0usize;
        for (line, offset_in_line, text) in inserts.into_iter().rev() {
            let offset = self.buffer.line_range(line).start + offset_in_line;
            let applied = self.buffer.edit(offset..offset, &text);
            self.record_buffer_edit(applied);
            moved += text.len();
        }
        self.grow_root_span_after_edit(table_block, moved as i64, boundary);
        true
    }

    /// 表格删一列 = 每行剪掉那一格连同它右边那根竖线，留下的格一个字节都不动。
    ///
    /// 整张表按模型重拼会把留下的那些列的填充与对齐写法一起重排。剪点全在表自己的
    /// 区间里，而且从最后一行往前剪——后面的行先动，前面那些行的偏移才不会被带歪。
    ///
    /// 返回 `false` 表示剪不出来：列号越界、某行的竖线数跟列数对不上（格子里有转义
    /// 竖线或不是管道写法）、行数与模型对不上、表没有自己的区间。那种情况交回整块写。
    fn write_back_table_column_deletion(
        &mut self,
        table_block: &Entity<Block>,
        column: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(span) = self.document.source_span_of(table_block.entity_id()) else {
            return false;
        };
        let Some((rows, columns)) = table_block
            .read(cx)
            .record
            .table
            .as_ref()
            .map(|table| (table.rows.len(), table.column_count()))
        else {
            return false;
        };
        let lines = self.table_source_lines(&span);
        if lines.len() != rows + 2 || column > columns {
            return false;
        }
        // 模型里那一列已经删了，所以源码里每行该比模型多一列、多一根竖线。
        // 末列的剪点见下面循环里的说明。
        let deleting_last_column = column == columns;
        let mut cuts: Vec<Range<usize>> = Vec::with_capacity(lines.len());
        for (line, text) in &lines {
            let pipes = unescaped_pipe_offsets(text);
            if !line_wrapped_in_pipes(text, &pipes) || pipes.len() != columns + 2 {
                return false;
            }
            let line_start = self.buffer.line_range(*line).start;
            if deleting_last_column {
                // 末列右边那根竖线就是收尾管道：照「格内容 + 右边竖线」剪会把
                // 收尾管道一起剪掉，此后这张表所有列级操作都认不出管道写法、
                // 静默退化成整根块重写。改剪「左边竖线 + 格内容」，行尾留下
                // 收尾管道；行尾空白不在剪口里，原样保留。
                cuts.push((line_start + pipes[column])..(line_start + pipes[column + 1]));
            } else {
                cuts.push((line_start + pipes[column] + 1)..(line_start + pipes[column + 1] + 1));
            }
        }

        let boundary = self.buffer.line_range(lines[lines.len() - 1].0).end;
        let mut moved = 0usize;
        for range in cuts.into_iter().rev() {
            moved += range.end - range.start;
            let applied = self.buffer.edit(range, "");
            self.record_buffer_edit(applied);
        }
        let delta = -(moved as i64);
        self.grow_root_span_after_edit(table_block, delta as i64, boundary);
        true
    }

    /// 表格里两行互换 = 把这两行的文本对调，别的字节留在原地。
    ///
    /// 长度一进一出，这张表占的总字节数不变，所以本块区间和后面每个根块的区间都不用
    /// 挪。落笔要先写后面那行：先写前面那行会把后面那行的偏移带歪。分隔行不在这次
    /// 交换里（模型把表头当第 0 行，源码里表头与数据行之间还隔着分隔行）。
    ///
    /// 返回 `false` 表示换不了：行数与模型对不上、行号越界、表没有自己的区间。
    /// 那种情况交回整块写。
    fn write_back_table_row_swap(
        &mut self,
        table_block: &Entity<Block>,
        visual_a: usize,
        visual_b: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(span) = self.document.source_span_of(table_block.entity_id()) else {
            return false;
        };
        let Some(rows) = table_block
            .read(cx)
            .record
            .table
            .as_ref()
            .map(|table| table.rows.len())
        else {
            return false;
        };
        let lines = self.table_source_lines(&span);
        if lines.len() != rows + 2 {
            return false;
        }
        // 视觉行 0 是表头，占源码第 0 行；视觉行 `v`（数据行）占源码第 `v + 1` 行，
        // 中间那条分隔行不跟着走。
        let source_index = |visual: usize| if visual == 0 { 0 } else { visual + 1 };
        let (a, b) = (source_index(visual_a), source_index(visual_b));
        if a == b || a >= lines.len() || b >= lines.len() {
            return false;
        }
        let (first, second) = (a.min(b), a.max(b));
        let (first_line, first_text) = (&lines[first].0, lines[first].1.clone());
        let (second_line, second_text) = (&lines[second].0, lines[second].1.clone());
        if first_text == second_text {
            return true;
        }

        let second_range = self.buffer.line_range(*second_line);
        let applied = self.buffer.edit(second_range, &first_text);
        self.record_buffer_edit(applied);
        let first_range = self.buffer.line_range(*first_line);
        let applied = self.buffer.edit(first_range, &second_text);
        self.record_buffer_edit(applied);
        true
    }

    /// 表格里两列互换 = 每行只把那两格的对调，别的格留在原地。
    ///
    /// 每格连自己的填充一起搬走，分隔行的对齐写法跟着换列。一格长一格短也不要紧：
    /// 同一行里对调的是一进一出，行长不变，所以后面的行、这张表的区间和表外的块都
    /// 不会被挪。每行先写靠后那一格，再写靠前那格，偏移才不会错位。
    ///
    /// 返回 `false` 表示换不了：列号越界、行数与模型对不上、某行的竖线数跟列数不符。
    /// 那种情况交回整块写。
    fn write_back_table_column_swap(
        &mut self,
        table_block: &Entity<Block>,
        column_a: usize,
        column_b: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(span) = self.document.source_span_of(table_block.entity_id()) else {
            return false;
        };
        let Some((rows, columns)) = table_block
            .read(cx)
            .record
            .table
            .as_ref()
            .map(|table| (table.rows.len(), table.column_count()))
        else {
            return false;
        };
        let lines = self.table_source_lines(&span);
        if lines.len() != rows + 2 || column_a == column_b {
            return false;
        }
        let (first, second) = (column_a.min(column_b), column_a.max(column_b));
        if second >= columns {
            return false;
        }

        // 先把每行那两格的文本量出来，再逐行对调：每行的净长度不变，所以后面的行、
        // 这张表的区间都不会被挪。
        let mut swaps: Vec<(usize, Range<usize>, Range<usize>, String, String)> = Vec::new();
        for (line, text) in &lines {
            let pipes = unescaped_pipe_offsets(text);
            if !line_wrapped_in_pipes(text, &pipes) || pipes.len() != columns + 1 {
                return false;
            }
            let first_cell = (pipes[first] + 1)..pipes[first + 1];
            let second_cell = (pipes[second] + 1)..pipes[second + 1];
            let first_text = text[first_cell.clone()].to_string();
            let second_text = text[second_cell.clone()].to_string();
            swaps.push((*line, first_cell, second_cell, first_text, second_text));
        }

        for (line, first_cell, second_cell, first_text, second_text) in swaps.into_iter().rev() {
            if first_text == second_text {
                continue;
            }
            let line_start = self.buffer.line_range(line).start;
            // 先写靠后那一格：它不动前面那格的偏移。
            let applied = self.buffer.edit(
                (line_start + second_cell.start)..(line_start + second_cell.end),
                &first_text,
            );
            self.record_buffer_edit(applied);
            let applied = self.buffer.edit(
                (line_start + first_cell.start)..(line_start + first_cell.end),
                &second_text,
            );
            self.record_buffer_edit(applied);
        }
        true
    }

    /// 删掉表头 = 表头那行换成第一条数据行的文本，再把那条数据行连着它的换行剪掉。
    ///
    /// 模型里表头就是「第一条数据行升上来的」，源码里也只做这两件事：改第一行、删第三
    /// 行。分隔行与其余数据行的字节留在原地。剪线在改表头之前做（剪的是后面的行，不会
    /// 挪动第一行的偏移）。
    ///
    /// 返回 `false` 表示做不出来：行数与模型对不上、表头行或那条数据行的竖线跟列数不
    /// 符、表没有自己的区间。那种情况交回整块写。
    fn write_back_table_header_promotion(
        &mut self,
        table_block: &Entity<Block>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(span) = self.document.source_span_of(table_block.entity_id()) else {
            return false;
        };
        let Some((rows, columns)) = table_block
            .read(cx)
            .record
            .table
            .as_ref()
            .map(|table| (table.rows.len(), table.column_count()))
        else {
            return false;
        };
        let lines = self.table_source_lines(&span);
        // 升上表头的那一行在源码里还没删，所以行数该比模型多一行。
        if lines.len() != rows + 3 {
            return false;
        }
        let header_line = lines[0].0;
        let header_text = lines[0].1.clone();
        let promoted_line = lines[2].0;
        let promoted_text = lines[2].1.clone();
        for text in [&header_text, &promoted_text] {
            if table_row_slots(text).len() != columns {
                return false;
            }
        }

        let boundary = self.buffer.line_range(lines[lines.len() - 1].0).end;
        // 先剪掉升上表头的那条数据行（连着它前面的换行，所以不动表头那行的偏移）。
        let cut_from = self.buffer.line_range(promoted_line - 1).end;
        let cut_to = self.buffer.line_range(promoted_line).end;
        let applied = self.buffer.edit(cut_from..cut_to, "");
        self.record_buffer_edit(applied);
        let header_range = self.buffer.line_range(header_line);
        let applied = self.buffer.edit(header_range.clone(), &promoted_text);
        self.record_buffer_edit(applied);

        let delta = cut_from as i64 - cut_to as i64 + promoted_text.len() as i64
            - (header_range.end - header_range.start) as i64;
        self.grow_root_span_after_edit(table_block, delta as i64, boundary);
        true
    }

    /// 表格结构命令只重写这张表自己的源码区间，表外的块一个字节都不动。
    ///
    /// `mark_dirty` 的整篇重同步会从块树把全文重新序列化：给一张表加一行，会把
    /// 别处的 `__强调__` 写法、Setext、CRLF 与末行换行一起洗掉。表这一级的改动
    /// 优先走按行落笔的路（[`Self::write_back_table_row_insertion`]、
    /// [`Self::write_back_table_row_deletion`]），只有算不出行形状时（转义竖线、
    /// 单元格里有换行、表挂在容器里没有自己的区间）才重拼这张表——那仍然只在它
    /// 自己的区间内。
    /// 表格结构命令只重写这张表所在的根块区间，表外的块一个字节都不动。
    /// 区间挂在根块上：容器里的表格（引用/列表内）没有自己的区间，直接拿表块
    /// 去写必然失败、退整篇重投影，把表外的 `__强调__` 一起洗掉。
    pub(super) fn write_back_table_structure_edit(
        &mut self,
        table_block: &Entity<Block>,
        cx: &mut Context<Self>,
    ) {
        let root = self
            .document
            .root_ancestor_of(table_block.entity_id())
            .unwrap_or_else(|| table_block.clone());
        if self.write_back_block_source(&root, cx) {
            self.mark_dirty_written_back(cx);
        } else {
            self.mark_dirty(cx);
        }
    }

    pub(crate) fn new_table_block(cx: &mut Context<Self>, table: TableData) -> Entity<Block> {
        Self::new_block(cx, BlockRecord::table(table))
    }

    /// 新单元格实体默认接受系统文本输入。表格运行时会在普通模式下被整批
    /// 重建（打开文档、撤销、改结构），新格子必须在创建时套用当前模式；
    /// 等下一次模式切换再广播，第一次点击进格子时字符就已经漏进去了。
    fn adopt_vim_caret_state(&self, cell: &Entity<Block>, cx: &mut Context<Self>) {
        let (block_caret, accepts_text, mouse_moves_caret) = self.vim_caret_state();
        cell.update(cx, |block, _cx| {
            block.vim_block_caret = block_caret;
            block.vim_accepts_text_input = accepts_text;
            block.vim_mouse_moves_caret = mouse_moves_caret;
        });
    }

    pub(super) fn install_table_runtime_for_block(
        &mut self,
        table_block: &Entity<Block>,
        table: &TableData,
        cx: &mut Context<Self>,
    ) {
        // 注册新单元格后，先前缓存的外部焦点未命中需要重新判定。
        self.table_focus_lookup.get_mut().take();
        let reading_mode = table_block.read(cx).reading_mode.clone();
        let header = table
            .header
            .iter()
            .cloned()
            .enumerate()
            .map(|(column, title)| {
                let alignment = table
                    .alignments
                    .get(column)
                    .copied()
                    .unwrap_or(TableColumnAlignment::Default);
                let position = TableCellPosition { row: 0, column };
                let cell = Self::new_table_cell_block(cx, title, position, alignment, reading_mode.clone());
                self.adopt_vim_caret_state(&cell, cx);
                self.table_cells.insert(
                    cell.entity_id(),
                    TableCellBinding {
                        table_block: table_block.clone(),
                        cell: cell.clone(),
                        position,
                    },
                );
                cell
            })
            .collect::<Vec<_>>();

        let rows = table
            .rows
            .iter()
            .cloned()
            .enumerate()
            .map(|(body_row_index, row)| {
                row.into_iter()
                    .enumerate()
                    .map(|(column, title)| {
                        let alignment = table
                            .alignments
                            .get(column)
                            .copied()
                            .unwrap_or(TableColumnAlignment::Default);
                        let position = TableCellPosition {
                            row: body_row_index + 1,
                            column,
                        };
                        let cell = Self::new_table_cell_block(cx, title, position, alignment, reading_mode.clone());
                        self.adopt_vim_caret_state(&cell, cx);
                        self.table_cells.insert(
                            cell.entity_id(),
                            TableCellBinding {
                                table_block: table_block.clone(),
                                cell: cell.clone(),
                                position,
                            },
                        );
                        cell
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();

        table_block.update(cx, {
            let runtime = TableRuntime::new(header, rows);
            move |block, _cx| block.set_table_runtime(runtime.clone())
        });
    }

    pub(super) fn rebuild_table_runtimes(&mut self, cx: &mut Context<Self>) {
        self.table_cells.clear();
        self.table_axis_preview = None;
        let visible = self.document.visible_blocks().to_vec();
        // 表格重建会替换全部单元格实体：滚动/焦点锚点若指向旧 cell，重建后
        // 就成了文档树里查不到的悬空 id，跳转滚动永无坐标。在旧 runtime 销毁前
        // 确认悬空锚点确是某表的单元格并记下宿主，重建后把锚点迁到宿主表格块。
        let mut stale_cell_host: Option<Entity<Block>> = None;
        if let Some(anchor) = self.active_entity_id.or(self.pending_focus)
            && self.document.block_entity_by_id(anchor).is_none()
            && let Some(host) = visible.iter().find_map(|visible| {
                let is_host = visible.entity.read(cx).table_runtime.as_ref().is_some_and(
                    |runtime| {
                        runtime
                            .rows
                            .iter()
                            .flatten()
                            .any(|cell| cell.entity_id() == anchor)
                    },
                );
                is_host.then_some(visible.entity.clone())
            })
        {
            stale_cell_host = Some(host);
        }
        for block in &visible {
            let has_table_state = block.entity.read_with(cx, |block, _cx| {
                block.kind() == BlockKind::Table || block.table_runtime.is_some()
            });
            if !has_table_state {
                continue;
            }
            block
                .entity
                .update(cx, |block, _cx| block.clear_table_runtime());
        }
        for visible in visible {
            let Some(table) = visible.entity.read(cx).record.table.clone() else {
                continue;
            };
            if visible.entity.read(cx).kind() == BlockKind::Table {
                self.install_table_runtime_for_block(&visible.entity, &table, cx);
            }
        }
        if let Some(host) = stale_cell_host {
            if self.active_entity_id.is_some_and(|id| {
                self.document.block_entity_by_id(id).is_none()
            }) {
                self.active_entity_id = Some(host.entity_id());
            }
            if self.pending_focus.is_some_and(|id| {
                self.document.block_entity_by_id(id).is_none()
            }) {
                self.pending_focus = Some(host.entity_id());
            }
        }
        // 收尾这一步是 `rebuild_document_from_buffer` 依赖的：它不再自己重复调一遍
        // （见那里的注释）。挪掉这一行，整篇重建后的引用注册表就没人刷新了。
        self.rebuild_image_runtimes(cx);
        self.sync_table_axis_visuals(cx);
    }

    pub(super) fn sync_table_record_from_runtime(
        &mut self,
        table_block: &Entity<Block>,
        cx: &mut Context<Self>,
    ) {
        self.table_record_full_syncs
            .set(self.table_record_full_syncs.get() + 1);
        let Some(runtime) = table_block.read(cx).table_runtime.clone() else {
            return;
        };
        let alignments = table_block
            .read(cx)
            .record
            .table
            .as_ref()
            .map(|table| table.alignments.clone())
            .unwrap_or_default();
        let header = runtime
            .header
            .iter()
            .map(|cell| cell.read(cx).record.title.clone())
            .collect::<Vec<_>>();
        let rows = runtime
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|cell| cell.read(cx).record.title.clone())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        table_block.update(cx, move |block, _cx| {
            block.record.table = Some(TableData {
                header,
                rows,
                alignments,
            }.into());
        });
    }

    /// 打字路径的增量同步：只把活动格的行内树写回 `TableData` 对应槽位。
    ///
    /// 整表同步要读全部格子实体并重建整份 `TableData`，百行百列表上单格打字
    /// 付的是整表的克隆钱。格子内打字只改一格，整表一致靠两条不变式维持：
    /// 每次格子编辑各自同步自己那格，结构操作前后整表同步兜底。槽位或形状
    /// 对不上（刚做完结构操作、格子绑定还没跟上）就退回整表同步。
    pub(super) fn sync_table_cell_record_from_runtime(
        &mut self,
        binding: &TableCellBinding,
        cx: &mut Context<Self>,
    ) {
        let position = binding.position;
        let slot_exists = binding.table_block.read_with(cx, |block, _cx| {
            let Some(table) = block.record.table.as_ref() else {
                return false;
            };
            if position.row == 0 {
                position.column < table.header.len()
            } else {
                table
                    .rows
                    .get(position.row - 1)
                    .is_some_and(|row| position.column < row.len())
            }
        });
        let runtime_has_cell = binding.table_block.read_with(cx, |block, _cx| {
            block
                .table_runtime
                .as_ref()
                .and_then(|runtime| runtime.cell(position))
                .is_some()
        });
        if !slot_exists || !runtime_has_cell {
            self.sync_table_record_from_runtime(&binding.table_block, cx);
            return;
        }
        let cell_title = binding.cell.read(cx).record.title.clone();
        binding.table_block.update(cx, move |block, _cx| {
            let Some(table) = block.record.table.as_mut().map(std::sync::Arc::make_mut) else {
                return;
            };
            if position.row == 0 {
                if let Some(slot) = table.header.get_mut(position.column) {
                    *slot = cell_title;
                }
            } else if let Some(row) = table.rows.get_mut(position.row - 1)
                && let Some(slot) = row.get_mut(position.column)
            {
                *slot = cell_title;
            }
        });
    }

    #[cfg(test)]
    pub(super) fn append_table_column(
        &mut self,
        table_block: &Entity<Block>,
        cx: &mut Context<Self>,
    ) {
        let Some(columns) = table_block
            .read(cx)
            .record
            .table
            .as_ref()
            .map(|table| table.column_count())
        else {
            return;
        };
        if columns == 0 {
            return;
        }
        self.insert_table_column(table_block, columns - 1, true, None, cx);
    }

    #[cfg(test)]
    pub(super) fn append_table_row(&mut self, table_block: &Entity<Block>, cx: &mut Context<Self>) {
        let Some(body_rows) = table_block
            .read(cx)
            .record
            .table
            .as_ref()
            .map(|table| table.rows.len())
        else {
            return;
        };
        // 表头是 visual 0；最后一行正文的 visual 行号就是 body 行数。
        self.insert_table_row(table_block, body_rows, true, None, cx);
    }

    /// 在 `visual_row` 的上方或下方插入一行。表头之上没有行，`visual_row == 0`
    /// 且 `below == false` 时什么都不做。
    ///
    /// `anchor` 是触发插入的那一格（单元格菜单入口才有）：新行的焦点落在
    /// 「新行 × 锚点列」，用户的心智位置不丢；轴柄入口传 `None`，焦点照旧
    /// 落在新行首列。
    pub(super) fn insert_table_row(
        &mut self,
        table_block: &Entity<Block>,
        visual_row: usize,
        below: bool,
        anchor: Option<TableCellPosition>,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only() {
            return;
        }

        self.sync_table_record_from_runtime(table_block, cx);

        let Some(mut table) = table_block.read(cx).record.table.as_deref().cloned() else {
            return;
        };
        if visual_row > table.rows.len() {
            return;
        }
        let new_visual_row = if below { visual_row + 1 } else { visual_row };
        if new_visual_row == 0 {
            return;
        }
        let started_local_capture = if self.pending_undo_capture.is_none() {
            self.prepare_undo_capture(UndoCaptureKind::NonCoalescible, cx);
            true
        } else {
            false
        };
        table.insert_body_row(new_visual_row - 1);

        table_block.update(cx, move |block, _cx| {
            block.record.table = Some(table.into());
        });
        self.rebuild_table_runtimes(cx);
        let anchor_column = anchor.map(|cell| cell.column);
        if let Some(cell) = table_block
            .read(cx)
            .table_runtime
            .as_ref()
            .and_then(|runtime| runtime.rows.get(new_visual_row - 1))
            .and_then(|row| match anchor_column {
                // 锚点列越界（并发重建把行剪短了）就收进本行，焦点不许丢。
                Some(column) => row.get(column.min(row.len().saturating_sub(1))),
                None => row.first(),
            })
        {
            self.focus_block(cell.entity_id());
        }
        if self.write_back_table_row_insertion(table_block, visual_row, below, cx) {
            self.mark_dirty_written_back(cx);
        } else {
            self.write_back_table_structure_edit(table_block, cx);
        }
        self.request_active_block_scroll_into_view(cx);
        if started_local_capture {
            self.finalize_pending_undo_capture(cx);
        }
        cx.notify();
    }

    /// 在 `column` 的左侧或右侧插入一列，对齐方式照抄这一列。
    ///
    /// `anchor` 是触发插入的那一格（单元格菜单入口才有）：新列的焦点落在
    /// 「锚点行 × 新列」，第一下输入不会污染表头；轴柄入口传 `None`，焦点
    /// 照旧落在表头的新列格。
    pub(super) fn insert_table_column(
        &mut self,
        table_block: &Entity<Block>,
        column: usize,
        right: bool,
        anchor: Option<TableCellPosition>,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only() {
            return;
        }

        self.sync_table_record_from_runtime(table_block, cx);

        let Some(mut table) = table_block.read(cx).record.table.as_deref().cloned() else {
            return;
        };
        if column >= table.column_count() {
            return;
        }
        let new_column = if right { column + 1 } else { column };
        let alignment = table
            .alignments
            .get(column)
            .copied()
            .unwrap_or(TableColumnAlignment::Default);
        let started_local_capture = if self.pending_undo_capture.is_none() {
            self.prepare_undo_capture(UndoCaptureKind::NonCoalescible, cx);
            true
        } else {
            false
        };
        table.insert_column(new_column, alignment);

        table_block.update(cx, move |block, _cx| {
            block.record.table = Some(table.into());
        });
        self.rebuild_table_runtimes(cx);
        let anchor_row = anchor.map(|cell| cell.row);
        if let Some(cell) = table_block.read(cx).table_runtime.as_ref().and_then(|runtime| {
            match anchor_row {
                // 锚点行是数据行才落数据行；那一行不存在（仅剩表头的表、
                // 并发重建）就退回表头的新列格。
                Some(row) if row > 0 => runtime
                    .rows
                    .get(row - 1)
                    .and_then(|cells| cells.get(new_column))
                    .or_else(|| runtime.header.get(new_column)),
                _ => runtime.header.get(new_column),
            }
        }) {
            self.focus_block(cell.entity_id());
        }
        if self.write_back_table_column_insertion(table_block, new_column, column, cx) {
            self.mark_dirty_written_back(cx);
        } else {
            self.write_back_table_structure_edit(table_block, cx);
        }
        self.request_active_block_scroll_into_view(cx);
        if started_local_capture {
            self.finalize_pending_undo_capture(cx);
        }
        cx.notify();
    }

    pub(super) fn preview_table_axis(
        &mut self,
        table_block_id: EntityId,
        kind: TableAxisKind,
        index: usize,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        let marker = TableAxisSelection {
            table_block_id,
            kind,
            index,
        };
        if hovered {
            self.set_table_axis_preview(Some(marker), cx);
        } else if self.table_axis_preview == Some(marker) {
            // Only clear on a leave that still owns the preview. Adjacent
            // handles share one preview slot, and a leave can arrive after
            // the next handle's enter; clearing unconditionally would erase
            // the highlight the pointer just moved onto.
            self.set_table_axis_preview(None, cx);
        }
    }

    pub(super) fn select_table_axis(
        &mut self,
        table_block_id: EntityId,
        kind: TableAxisKind,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let selection = TableAxisSelection {
            table_block_id,
            kind,
            index,
        };
        self.set_table_axis_preview(Some(selection), cx);
        self.set_table_axis_selection(Some(selection), cx);
    }

    pub(super) fn open_table_axis_menu(
        &mut self,
        table_block_id: EntityId,
        kind: TableAxisKind,
        index: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.select_table_axis(table_block_id, kind, index, cx);
        if let Some(selection) = self.table_axis_selection {
            self.open_table_axis_context_menu(position, selection, cx);
        }
    }

    pub(super) fn set_table_column_alignment(
        &mut self,
        table_block: &Entity<Block>,
        column: usize,
        alignment: TableColumnAlignment,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only() {
            return;
        }

        self.sync_table_record_from_runtime(table_block, cx);
        let Some(mut table) = table_block.read(cx).record.table.as_deref().cloned() else {
            return;
        };
        let started_local_capture = if self.pending_undo_capture.is_none() {
            self.prepare_undo_capture(UndoCaptureKind::NonCoalescible, cx);
            true
        } else {
            false
        };
        table.set_column_alignment(column, alignment);
        table_block.update(cx, move |block, _cx| {
            block.record.table = Some(table.into());
        });
        self.rebuild_table_runtimes(cx);
        let selection = TableAxisSelection {
            table_block_id: table_block.entity_id(),
            kind: TableAxisKind::Column,
            index: column,
        };
        self.set_table_axis_selection(Some(selection), cx);
        self.focus_table_cell_position(table_block, TableCellPosition { row: 0, column }, cx);
        if self.write_back_table_column_alignment(table_block, column, alignment, cx) {
            self.mark_dirty_written_back(cx);
        } else {
            self.write_back_table_structure_edit(table_block, cx);
        }
        self.request_active_block_scroll_into_view(cx);
        if started_local_capture {
            self.finalize_pending_undo_capture(cx);
        }
        cx.notify();
    }

    pub(super) fn move_table_row(
        &mut self,
        table_block: &Entity<Block>,
        visual_row: usize,
        delta: i32,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only() {
            return;
        }

        self.sync_table_record_from_runtime(table_block, cx);
        let Some(mut table) = table_block.read(cx).record.table.as_deref().cloned() else {
            return;
        };
        let next_row = if delta < 0 {
            visual_row.checked_sub(delta.unsigned_abs() as usize)
        } else {
            visual_row.checked_add(delta as usize)
        };
        let Some(next_row) = next_row else {
            return;
        };
        // Visual rows are the header (0) plus every body row, so the last valid
        // index is `rows.len()`.
        if next_row > table.rows.len() {
            return;
        }
        let started_local_capture = if self.pending_undo_capture.is_none() {
            self.prepare_undo_capture(UndoCaptureKind::NonCoalescible, cx);
            true
        } else {
            false
        };
        table.swap_visual_rows(visual_row, next_row);
        table_block.update(cx, move |block, _cx| {
            block.record.table = Some(table.into());
        });
        self.rebuild_table_runtimes(cx);
        let selection = TableAxisSelection {
            table_block_id: table_block.entity_id(),
            kind: TableAxisKind::Row,
            index: next_row,
        };
        self.set_table_axis_selection(Some(selection), cx);
        self.focus_table_cell_position(
            table_block,
            TableCellPosition {
                row: next_row,
                column: 0,
            },
            cx,
        );
        if self.write_back_table_row_swap(table_block, visual_row, next_row, cx) {
            self.mark_dirty_written_back(cx);
        } else {
            self.write_back_table_structure_edit(table_block, cx);
        }
        self.request_active_block_scroll_into_view(cx);
        if started_local_capture {
            self.finalize_pending_undo_capture(cx);
        }
        cx.notify();
    }

    pub(super) fn move_table_column(
        &mut self,
        table_block: &Entity<Block>,
        column: usize,
        delta: i32,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only() {
            return;
        }

        self.sync_table_record_from_runtime(table_block, cx);
        let Some(mut table) = table_block.read(cx).record.table.as_deref().cloned() else {
            return;
        };
        let next_column = if delta < 0 {
            column.checked_sub(delta.unsigned_abs() as usize)
        } else {
            column.checked_add(delta as usize)
        };
        let Some(next_column) = next_column else {
            return;
        };
        if next_column >= table.column_count() {
            return;
        }
        let started_local_capture = if self.pending_undo_capture.is_none() {
            self.prepare_undo_capture(UndoCaptureKind::NonCoalescible, cx);
            true
        } else {
            false
        };
        table.swap_columns(column, next_column);
        table_block.update(cx, move |block, _cx| {
            block.record.table = Some(table.into());
        });
        self.rebuild_table_runtimes(cx);
        let selection = TableAxisSelection {
            table_block_id: table_block.entity_id(),
            kind: TableAxisKind::Column,
            index: next_column,
        };
        self.set_table_axis_selection(Some(selection), cx);
        self.focus_table_cell_position(
            table_block,
            TableCellPosition {
                row: 0,
                column: next_column,
            },
            cx,
        );
        if self.write_back_table_column_swap(table_block, column, next_column, cx) {
            self.mark_dirty_written_back(cx);
        } else {
            self.write_back_table_structure_edit(table_block, cx);
        }
        self.request_active_block_scroll_into_view(cx);
        if started_local_capture {
            self.finalize_pending_undo_capture(cx);
        }
        cx.notify();
    }

    pub(super) fn delete_table_row(
        &mut self,
        table_block: &Entity<Block>,
        row_index: usize,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only() {
            return;
        }

        self.sync_table_record_from_runtime(table_block, cx);
        let Some(mut table) = table_block.read(cx).record.table.as_deref().cloned() else {
            return;
        };
        if row_index >= table.rows.len() {
            return;
        }
        let started_local_capture = if self.pending_undo_capture.is_none() {
            self.prepare_undo_capture(UndoCaptureKind::NonCoalescible, cx);
            true
        } else {
            false
        };
        table.remove_body_row(row_index);
        let remaining_body_rows = table.rows.len();
        table_block.update(cx, move |block, _cx| {
            block.record.table = Some(table.into());
        });
        self.rebuild_table_runtimes(cx);
        // Row selections are addressed by visual index, where the first body row
        // is `1` (the header is `0`). With no body rows left, fall back to the
        // header so focus lands on a cell that still exists.
        let focus_visual_row = if remaining_body_rows == 0 {
            0
        } else {
            row_index.min(remaining_body_rows - 1) + 1
        };
        if remaining_body_rows == 0 {
            self.clear_table_axis_selection(cx);
        } else {
            self.set_table_axis_selection(
                Some(TableAxisSelection {
                    table_block_id: table_block.entity_id(),
                    kind: TableAxisKind::Row,
                    index: focus_visual_row,
                }),
                cx,
            );
        }
        self.focus_table_cell_position(
            table_block,
            TableCellPosition {
                row: focus_visual_row,
                column: 0,
            },
            cx,
        );
        if self.write_back_table_row_deletion(table_block, row_index, cx) {
            self.mark_dirty_written_back(cx);
        } else {
            self.write_back_table_structure_edit(table_block, cx);
        }
        self.request_active_block_scroll_into_view(cx);
        if started_local_capture {
            self.finalize_pending_undo_capture(cx);
        }
        cx.notify();
    }

    pub(super) fn delete_table_header_row(
        &mut self,
        table_block: &Entity<Block>,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only() {
            return;
        }

        self.sync_table_record_from_runtime(table_block, cx);
        let Some(mut table) = table_block.read(cx).record.table.as_deref().cloned() else {
            return;
        };
        // The first body row is promoted into the header, so there must be at
        // least one body row to delete the header.
        if table.rows.is_empty() {
            return;
        }
        let started_local_capture = if self.pending_undo_capture.is_none() {
            self.prepare_undo_capture(UndoCaptureKind::NonCoalescible, cx);
            true
        } else {
            false
        };
        table.remove_header_row();
        table_block.update(cx, move |block, _cx| {
            block.record.table = Some(table.into());
        });
        self.rebuild_table_runtimes(cx);
        self.clear_table_axis_selection(cx);
        self.focus_table_cell_position(table_block, TableCellPosition { row: 0, column: 0 }, cx);
        if self.write_back_table_header_promotion(table_block, cx) {
            self.mark_dirty_written_back(cx);
        } else {
            self.write_back_table_structure_edit(table_block, cx);
        }
        self.request_active_block_scroll_into_view(cx);
        if started_local_capture {
            self.finalize_pending_undo_capture(cx);
        }
        cx.notify();
    }

    pub(super) fn delete_table_column(
        &mut self,
        table_block: &Entity<Block>,
        column: usize,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only() {
            return;
        }

        self.sync_table_record_from_runtime(table_block, cx);
        let Some(mut table) = table_block.read(cx).record.table.as_deref().cloned() else {
            return;
        };
        if table.column_count() <= 1 || column >= table.column_count() {
            return;
        }
        let started_local_capture = if self.pending_undo_capture.is_none() {
            self.prepare_undo_capture(UndoCaptureKind::NonCoalescible, cx);
            true
        } else {
            false
        };
        table.remove_column(column);
        let focus_column = column.min(table.column_count().saturating_sub(1));
        table_block.update(cx, move |block, _cx| {
            block.record.table = Some(table.into());
        });
        self.rebuild_table_runtimes(cx);
        let selection = TableAxisSelection {
            table_block_id: table_block.entity_id(),
            kind: TableAxisKind::Column,
            index: focus_column,
        };
        self.set_table_axis_selection(Some(selection), cx);
        self.focus_table_cell_position(
            table_block,
            TableCellPosition {
                row: 0,
                column: focus_column,
            },
            cx,
        );
        if self.write_back_table_column_deletion(table_block, column, cx) {
            self.mark_dirty_written_back(cx);
        } else {
            self.write_back_table_structure_edit(table_block, cx);
        }
        self.request_active_block_scroll_into_view(cx);
        if started_local_capture {
            self.finalize_pending_undo_capture(cx);
        }
        cx.notify();
    }

    /// Removes the table block entirely, leaving an empty paragraph in its place
    /// so the caret has somewhere to land. Used when deleting the last remaining
    /// row or column, which empties the table.
    pub(super) fn remove_table_block(
        &mut self,
        table_block: &Entity<Block>,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only() {
            return;
        }

        let Some(location) = self.document.find_block_location(table_block.entity_id()) else {
            return;
        };
        let started_local_capture = if self.pending_undo_capture.is_none() {
            self.prepare_undo_capture(UndoCaptureKind::NonCoalescible, cx);
            true
        } else {
            false
        };
        // Insert the replacement paragraph after the table first, then remove the
        // table, so the document is never momentarily empty.
        let roots_before = self.document.root_layout();
        let paragraph = Self::new_block(cx, BlockRecord::paragraph(String::new()));
        self.document.insert_blocks_at(
            location.parent.clone(),
            location.index + 1,
            vec![paragraph.clone()],
            cx,
        );
        let table_id = table_block.entity_id();
        self.document
            .with_structure_mutation_from(table_id, cx, |document, cx| {
                let _ = document.remove_block_by_id_raw(table_id, cx);
            });
        self.rebuild_table_runtimes(cx);
        self.clear_table_axis_selection(cx);
        self.focus_block(paragraph.entity_id());
        // 整根块没了要改的是「一段连续根块」的区间：把表那几行连它们自己的换行
        // 一起收掉，剩下的那一行空行就是原位那个空段落。算不出来才退回整篇重投影。
        if self.write_back_root_region(table_block, &roots_before, cx) {
            self.mark_dirty_written_back(cx);
        } else {
            self.mark_dirty(cx);
        }
        self.request_active_block_scroll_into_view(cx);
        if started_local_capture {
            self.finalize_pending_undo_capture(cx);
        }
        cx.notify();
    }

    pub(super) fn table_axis_marker(selection: TableAxisSelection) -> TableAxisMarker {
        TableAxisMarker {
            kind: selection.kind,
            index: selection.index,
        }
    }

    pub(super) fn clear_table_axis_preview(&mut self, cx: &mut Context<Self>) {
        if self.table_axis_preview.take().is_some() {
            self.sync_table_axis_visuals(cx);
        }
    }

    pub(super) fn clear_table_axis_selection(&mut self, cx: &mut Context<Self>) {
        if self.table_axis_selection.take().is_some() {
            self.sync_table_axis_visuals(cx);
        }
    }

    pub(super) fn set_table_axis_preview(
        &mut self,
        preview: Option<TableAxisSelection>,
        cx: &mut Context<Self>,
    ) {
        if self.table_axis_preview != preview {
            self.table_axis_preview = preview;
            self.sync_table_axis_visuals(cx);
        }
    }

    pub(super) fn set_table_axis_selection(
        &mut self,
        selection: Option<TableAxisSelection>,
        cx: &mut Context<Self>,
    ) {
        if self.table_axis_selection != selection {
            self.table_axis_selection = selection;
            self.sync_table_axis_visuals(cx);
        }
    }

    pub(super) fn table_axis_selection_valid(
        &self,
        selection: TableAxisSelection,
        cx: &App,
    ) -> bool {
        let Some(table_block) = self.table_block_by_id(selection.table_block_id, cx) else {
            return false;
        };
        let Some(runtime) = table_block.read(cx).table_runtime.as_ref() else {
            return false;
        };
        match selection.kind {
            TableAxisKind::Column => selection.index < runtime.header.len(),
            // Visual row index: `0` is the header, `1..=rows.len()` the body.
            TableAxisKind::Row => selection.index <= runtime.rows.len(),
        }
    }

    pub(super) fn normalize_table_axis_state(&mut self, cx: &mut Context<Self>) {
        if let Some(selection) = self.table_axis_selection
            && !self.table_axis_selection_valid(selection, cx)
        {
            self.table_axis_selection = None;
        }
        if let Some(preview) = self.table_axis_preview
            && !self.table_axis_selection_valid(preview, cx)
        {
            self.table_axis_preview = None;
        }
    }

    pub(super) fn sync_table_axis_visuals(&mut self, cx: &mut Context<Self>) {
        self.normalize_table_axis_state(cx);

        let visible_tables = self
            .document
            .flatten_visible_blocks()
            .into_iter()
            .filter(|visible| visible.entity.read(cx).kind() == BlockKind::Table)
            .map(|visible| visible.entity)
            .collect::<Vec<_>>();

        for table_block in &visible_tables {
            let block_id = table_block.entity_id();
            let preview_marker = self
                .table_axis_preview
                .filter(|selection| selection.table_block_id == block_id)
                .map(Self::table_axis_marker);
            let selected_marker = self
                .table_axis_selection
                .filter(|selection| selection.table_block_id == block_id)
                .map(Self::table_axis_marker);

            // 非目标表短路：还挂着旧标记（高亮刚移走的表）才需要清一趟，
            // 从未沾过的表连同它的格子整体跳过——以前每趟把所有可见表 ×
            // 所有格都 update + notify 一遍。
            if preview_marker.is_none() && selected_marker.is_none() {
                let has_stale_markers = table_block.read_with(cx, |block, _| {
                    block.table_axis_preview.is_some() || block.table_axis_selection.is_some()
                });
                if !has_stale_markers {
                    continue;
                }
            }

            table_block.update(cx, move |block, cx| {
                if block.set_table_axis_visual_state(preview_marker, selected_marker) {
                    cx.notify();
                    #[cfg(test)]
                    probe::note_axis_write();
                }
            });

            let Some(runtime) = table_block.read(cx).table_runtime.clone() else {
                continue;
            };

            let selected = self
                .table_axis_selection
                .filter(|selection| selection.table_block_id == block_id);
            let preview = self
                .table_axis_preview
                .filter(|selection| selection.table_block_id == block_id);

            // `row` is the visual row index: `0` is the header and body rows
            // follow at `1..`, matching how row selections are addressed.
            let mut apply_highlight = |cell: &Entity<Block>, row: usize, column: usize| {
                let highlight = if selected.is_some_and(|selection| match selection.kind {
                    TableAxisKind::Column => selection.index == column,
                    TableAxisKind::Row => selection.index == row,
                }) {
                    TableAxisHighlight::Selected
                } else if preview.is_some_and(|selection| match selection.kind {
                    TableAxisKind::Column => selection.index == column,
                    TableAxisKind::Row => selection.index == row,
                }) {
                    TableAxisHighlight::Preview
                } else {
                    TableAxisHighlight::None
                };

                cell.update(cx, move |block, cx| {
                    let changed = block.set_table_axis_highlight(highlight);
                    if changed {
                        cx.notify();
                        #[cfg(test)]
                        probe::note_axis_write();
                    }
                });
            };

            for (column, cell) in runtime.header.iter().enumerate() {
                apply_highlight(cell, 0, column);
            }
            for (body_row_index, row) in runtime.rows.iter().enumerate() {
                for (column, cell) in row.iter().enumerate() {
                    apply_highlight(cell, body_row_index + 1, column);
                }
            }
        }
    }
    /// 屏幕上这一点落在哪个表格格子上。
    ///
    /// 表格与格子都不注册进块树，可见块遍历看不见它们，落点换算要到这一层来问。
    /// 返回的是「哪张表的第几格」而不是实体：拖动期间后台重建会换掉格子实体，
    /// 位置不会失效。
    pub(super) fn table_cell_at_point(
        &self,
        position: Point<Pixels>,
        cx: &App,
    ) -> Option<(EntityId, TableCellPosition)> {
        let run = self.prev_mounted_run.filter(|run| self.mounted_run_is_addressable(*run))?;
        let plan = self.rendered_row_plan.as_ref()?;
        for (row, _) in run.rows() {
            let Some(row) = plan.rows.get(row) else { continue; };
            for table in row.entities() {
                let block = table.read(cx);
                let Some(runtime) = block.table_runtime.as_ref() else { continue; };
                let mounted = runtime.mounted_body.borrow();
                let body = mounted.indices().filter_map(|index| runtime.rows.get(index).map(|cells| (index + 1, cells)));
                for (row, cells) in std::iter::once((0, &runtime.header)).chain(body) {
                    for (column, cell) in cells.iter().enumerate() {
                        if cell.read(cx).last_bounds.is_some_and(|bounds| bounds.contains(&position)) {
                            return Some((table.entity_id(), TableCellPosition { row, column }));
                        }
                    }
                }
            }
        }
        None
    }
}

/// 一行表格里「真正的列分隔符」的字节位置。反斜杠转义的 `|` 不算列分隔符。
/// 与解析/序列化同一把尺：`cell_separator_positions`（跳代码段、只认
/// CommonMark 可转义字符前的反斜杠）。旧实现只做反斜杠奇偶翻转、不跳代码段，
/// 格内行内代码带竖线的行会被量出多余的槽位，映射与格子写回按错位切片。
fn unescaped_pipe_offsets(line: &str) -> Vec<usize> {
    crate::components::markdown::table::cell_separator_positions(line)
}

/// 这一行是不是「外层两根竖线齐平」的管道写法：首根竖线顶在第 0 字节、末根
/// 竖线紧贴行尾。行尾的空白不算数——用户在某一行末尾多敲的空格不该让插列、
/// 删列、移列整个退回整根块重写，把表内外的原文写法一起洗掉。
///
/// 只在 `pipes` 非空且首根在第 0 字节时才碰行尾，`trim_end` 不会下溢。
fn line_wrapped_in_pipes(line: &str, pipes: &[usize]) -> bool {
    pipes.first() == Some(&0) && pipes.last() == Some(&(line.trim_end().len() - 1))
}

/// 分隔行里一格的新写法：换成 `alignment`，但这一格的宽度尽量不动。
///
/// GFM 在这一格里只认 `-` 和两端的 `:`，所以照原来的 `-` 个数重排；要多加的冒号
/// 从这一格自己的填充里腾（`-----:` 居中变 `:----:`），腾不出位置才让它变长
/// （`---` 居中变 `:-:`）。不是干净的对齐写法（夹了别的字符、一个 `-` 都没有）
/// 就返回 `None`，调用方交回整块写。
fn realigned_delimiter_cell(cell: &str, alignment: TableColumnAlignment) -> Option<String> {
    let core = cell.trim();
    let old_dashes = core.matches('-').count();
    if !super::source_mapping::is_table_delimiter_slots(cell, 1) {
        return None;
    }
    let (left, right) = match alignment {
        TableColumnAlignment::Default => (false, false),
        TableColumnAlignment::Left => (true, false),
        TableColumnAlignment::Center => (true, true),
        TableColumnAlignment::Right => (false, true),
    };
    let colons = usize::from(left) + usize::from(right);
    let target_width = cell.chars().count();
    let dashes = old_dashes.min(target_width.saturating_sub(colons).max(1));

    let mut cell = String::with_capacity(target_width + 2);
    if left {
        cell.push(':');
    }
    for _ in 0..dashes {
        cell.push('-');
    }
    if right {
        cell.push(':');
    }
    for _ in cell.chars().count()..target_width {
        cell.push(' ');
    }
    Some(cell)
}

/// 一行表格里每一格的**槽位**字节区间（含两侧的填充空格）。
///
/// 这是量格子位置唯一的一把尺：反斜杠转义的 `|` 不算列分隔符，首尾没有外层管道符的
/// 写法（`Name | Score`）也能量出来；外层管道符两侧那个空槽不算数据格。
pub(crate) fn table_row_slots(line: &str) -> Vec<Range<usize>> {
    let mut slots: Vec<Range<usize>> = Vec::new();
    let mut start = 0usize;
    for offset in unescaped_pipe_offsets(line) {
        slots.push(start..offset);
        start = offset + 1;
    }
    slots.push(start..line.len());
    // 外层管道符之外的缩进与填充不是单元格，字节区间仍以原行为基准。
    if slots.first().is_some_and(|slot| line.get(slot.clone()).is_some_and(|text| text.trim().is_empty())) {
        slots.remove(0);
    }
    if slots.last().is_some_and(|slot| line.get(slot.clone()).is_some_and(|text| text.trim().is_empty())) {
        slots.pop();
    }
    slots
}

/// 一行表格里第 `column` 个格子的**内容**字节区间（两侧的填充空格不算在内）。
///
/// 空格全占的空格，内容区间取零宽、插在第一个空格后面，写进去就是「往这格里加字」。
pub(crate) fn cell_content_range_in_line(
    line: &str,
    line_start: usize,
    column: usize,
) -> Option<Range<usize>> {
    let slot = table_row_slots(line).into_iter().nth(column)?;
    cell_content_range_in_slot(line, line_start, slot)
}

fn cell_content_range_in_slot(line: &str, line_start: usize, slot: Range<usize>) -> Option<Range<usize>> {
    let raw = line.get(slot.clone())?;
    let without_leading = raw.trim_start_matches([' ', '\t']);
    let content = without_leading.trim_end_matches([' ', '\t']);
    if content.is_empty() {
        let at = slot.start + usize::from(slot.len() > 1);
        return Some(line_start + at..line_start + at);
    }
    let start = line_start + slot.start + raw.len() - without_leading.len();
    Some(start..start + content.len())
}

/// 形状探针：表格轴高亮同步的实体写入次数（表块 + 格子）。thread-local，
/// 并行测试各数各的。
#[cfg(test)]
pub(crate) mod probe {
    use std::cell::Cell;
    thread_local! {
        static TABLE_AXIS_WRITES: Cell<u64> = const { Cell::new(0) };
    }
    pub(crate) fn note_axis_write() {
        TABLE_AXIS_WRITES.with(|counter| counter.set(counter.get() + 1));
    }
    pub(crate) fn axis_writes() -> u64 {
        TABLE_AXIS_WRITES.with(|counter| counter.get())
    }
}
