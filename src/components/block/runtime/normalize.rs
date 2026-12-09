use super::*;

impl Block {
    /// 取走并清空最近一次标题编辑的可见变化形状。
    pub(crate) fn take_last_visible_edit(&mut self) -> Option<VisibleTextEdit> {
        self.last_visible_edit.take()
    }

    /// Detect Markdown shortcut prefixes in the edited title and convert the
    /// block's kind accordingly (e.g. `"- " -> BulletedListItem`).
    ///
    /// Only triggers when the current kind is [`BlockKind::Paragraph`].
    /// Returns the potentially updated kind, the title with prefix stripped,
    /// the new cursor offset, and the number of prefix characters removed.
    fn normalize_after_title_edit(
        &self,
        mut next_title: InlineTextTree,
        cursor: usize,
    ) -> (
        BlockKind,
        InlineTextTree,
        usize,
        usize,
        crate::components::ListMarkerStyle,
    ) {
        if self.is_table_cell() {
            return (self.kind(), next_title, cursor, 0, self.record.list_marker);
        }

        if !self.uses_raw_text_editing() && self.kind() == BlockKind::Paragraph {
            let visible_text = next_title.visible_text();
            if let Some((kind, prefix_len)) = BlockKind::detect_markdown_shortcut(&visible_text) {
                // 快捷语法把 `+ ` 变成无序项时，用户写的记号字符是丢掉的那半个信息。
                let style = BlockKind::detect_list_marker_style(&visible_text)
                    .unwrap_or(self.record.list_marker);
                next_title.remove_visible_prefix(prefix_len);
                return (
                    kind,
                    next_title,
                    cursor.saturating_sub(prefix_len),
                    prefix_len,
                    style,
                );
            }
        }

        if !self.uses_raw_text_editing() && self.kind() == BlockKind::BulletedListItem {
            let visible_text = next_title.visible_text();
            if let Some((box_char, prefix_len)) =
                BlockKind::parse_task_list_item_prefix(&visible_text)
            {
                next_title.remove_visible_prefix(prefix_len);
                // 勾选框写法跟记号一样从原文里记：`[X]` 不许在写回时变 `[x]`。
                let style = crate::components::ListMarkerStyle {
                    task_box: (box_char != ' ').then_some(box_char),
                    ..self.record.list_marker
                };
                return (
                    BlockKind::TaskListItem {
                        checked: box_char != ' ',
                    },
                    next_title,
                    cursor.saturating_sub(prefix_len),
                    prefix_len,
                    style,
                );
            }
        }

        (
            self.kind(),
            next_title,
            cursor,
            0,
            self.record.list_marker,
        )
    }

    /// 引用内某行是否自己开启块语法的**唯一**判据（editor/events/quotes.rs
    /// 的那份抄本改调这里）。读侧 strip_fence_indent 认 1~3 空格缩进的围栏，
    /// 判定前剥掉同量缩进——否则引用内敲 ` ```js ` 不 reparse，块结构在
    /// 光标底下重构。
    pub(crate) fn quote_line_starts_block_syntax(line: &str) -> bool {
        let trimmed_end = line.trim_end();
        if trimmed_end.is_empty() {
            return false;
        }

        let leading_spaces = trimmed_end.bytes().take_while(|b| *b == b' ').count();
        if leading_spaces >= 4 {
            return true;
        }
        // 走到这里时缩进必 ≤3（ASCII 空格，按字节切安全）。
        let dedented = &trimmed_end[leading_spaces..];

        BlockKind::detect_markdown_shortcut(&format!("{dedented} "))
            .is_some_and(|(kind, _)| kind != BlockKind::Paragraph)
            || BlockKind::parse_code_fence_opening(dedented).is_some()
            || BlockKind::parse_separator_line(dedented)
            || BlockKind::parse_atx_heading_line(dedented).is_some()
    }

    pub(crate) fn multiline_quote_edit_requires_reparse(text: &str) -> bool {
        text.split('\n')
            .skip(1)
            .any(Self::quote_line_starts_block_syntax)
    }

    fn adjust_range_for_shortcut(range: &Range<usize>, removed_prefix_len: usize) -> Range<usize> {
        range.start.saturating_sub(removed_prefix_len)..range.end.saturating_sub(removed_prefix_len)
    }

    fn projected_styles_touching_display_range(
        &self,
        display_range: &Range<usize>,
    ) -> Vec<(usize, StyleFlag)> {
        let mut targets = Vec::new();
        for segment in self.projection_segments() {
            let touches = display_range.start < segment.display_range.end
                && segment.display_range.start < display_range.end;
            if touches
                && matches!(
                    segment.kind,
                    ExpandedInlineSegmentKind::OpeningDelimiter(_)
                        | ExpandedInlineSegmentKind::ClosingDelimiter(_)
                )
            {
                let kind = match segment.kind {
                    ExpandedInlineSegmentKind::OpeningDelimiter(kind)
                    | ExpandedInlineSegmentKind::ClosingDelimiter(kind) => kind,
                    _ => continue,
                };
                if let Some(flag) = kind.style_flag() {
                    let target = (segment.fragment_index, flag);
                    if !targets.contains(&target) {
                        targets.push(target);
                    }
                }
            }
        }
        targets
    }

    fn clean_offset_before_fragment_index(fragments: &[InlineFragment], index: usize) -> usize {
        fragments
            .iter()
            .take(index)
            .map(|fragment| fragment.text.len())
            .sum()
    }

    fn replacement_is_pure_link_run(fragments: &[InlineFragment]) -> bool {
        let Some(first_link) = fragments
            .first()
            .and_then(|fragment| fragment.link.as_ref())
        else {
            return false;
        };

        fragments
            .iter()
            .all(|fragment| fragment.link.as_ref() == Some(first_link))
    }

    fn apply_link_projection_edit(
        &mut self,
        link_run: &ExpandedLinkRun,
        visible_range: Range<usize>,
        new_text: &str,
        selected_range_relative: Option<Range<usize>>,
        mark_inserted_text: bool,
        cx: &mut Context<Self>,
    ) {
        let local_visible_range = visible_range.start - link_run.display_range.start
            ..visible_range.end - link_run.display_range.start;
        let local_display_text = self.display_text()[link_run.display_range.clone()].to_string();
        let local_tree = InlineTextTree::plain(local_display_text);
        let local_result = local_tree.replace_visible_range_with_link_references(
            local_visible_range.clone(),
            new_text,
            InlineInsertionAttributes::default(),
            &self.link_reference_definitions,
            self.critic_markup,
        );
        let replacement_fragments = local_result.tree.fragments.clone();

        let replacement_start = link_run.start_fragment_index;
        let replacement_clean_start = Self::clean_offset_before_fragment_index(
            &self.record.title.fragments,
            replacement_start,
        );
        let mut next_title = self.record.title.clone();
        next_title.replace_fragment_range(
            link_run.start_fragment_index..link_run.end_fragment_index,
            replacement_fragments.clone(),
        );

        if Self::replacement_is_pure_link_run(&replacement_fragments) {
            let old_kind = self.record.kind.clone();
            let old_title = self.record.title.clone();
            self.record.set_title(next_title.clone());
            self.sync_edit_mode_from_kind();
            self.sync_render_cache();

            let replacement_visible_len = replacement_fragments
                .iter()
                .map(|fragment| fragment.text.len())
                .sum::<usize>();
            let selected_clean =
                replacement_clean_start..replacement_clean_start + replacement_visible_len;
            self.rebuild_inline_projection(selected_clean.clone(), None);

            let local_selected = selected_range_relative.clone().unwrap_or_else(|| {
                let cursor = local_visible_range.start + new_text.len();
                cursor..cursor
            });
            if let Some(projected_link_run) = self.projection.as_ref().and_then(|projection| {
                projection
                    .link_runs
                    .iter()
                    .find(|run| run.clean_range == selected_clean)
            }) {
                let start = projected_link_run.display_range.start
                    + local_selected
                        .start
                        .min(projected_link_run.display_range.len());
                let end = projected_link_run.display_range.start
                    + local_selected
                        .end
                        .min(projected_link_run.display_range.len());
                self.selected_range = start..end;
                self.selection_reversed = false;
                // 提交（`mark_inserted_text == false`）会在这里把跨度清掉：标题没变的
                // 同字上屏只有这一条路径会碰 marked，必须从这里把「组合结束」发出去。
                let next_marked_range = if mark_inserted_text && !new_text.is_empty() {
                    Some(start..end)
                } else {
                    None
                };
                self.collapsed_caret_affinity = CollapsedCaretAffinity::Default;
                self.cursor_blink_epoch = Instant::now();
                self.clear_vertical_motion();
                if self.record.kind != old_kind || self.record.title != old_title {
                    cx.emit(BlockEvent::Changed);
                }
                self.set_marked_range(next_marked_range, cx);
                cx.notify();
                return;
            }
        }

        let local_selected = selected_range_relative.as_ref().map(|relative| {
            let absolute = local_visible_range.start + relative.start
                ..local_visible_range.start + relative.end;
            local_result.map_range(&absolute)
        });
        let cursor = local_selected
            .as_ref()
            .map(|range| range.end)
            .unwrap_or_else(|| local_result.map_offset(local_visible_range.start + new_text.len()));
        let prefix = replacement_clean_start;
        let selected_clean = local_selected.map(|range| prefix + range.start..prefix + range.end);
        let marked_clean = if mark_inserted_text && !new_text.is_empty() {
            let inserted_range =
                local_visible_range.start..local_visible_range.start + new_text.len();
            let mapped = local_result.map_range(&inserted_range);
            Some(prefix + mapped.start..prefix + mapped.end)
        } else {
            None
        };
        self.apply_title_edit(
            next_title,
            prefix + cursor,
            marked_clean,
            selected_clean.clone(),
            selected_clean
                .as_ref()
                .and_then(|range| (!range.is_empty()).then_some(false)),
            None,
            cx,
        );
    }

    /// 片段自己决定的插入属性。投影与 fragments 不同代（缓存复用后又改过树）
    /// 时返回 `None`，调用方继续找下一段，别拿过期下标直接切数组。
    fn fragment_insertion_attributes(
        &self,
        fragment_index: usize,
    ) -> Option<InlineInsertionAttributes> {
        let fragment = self.record.title.fragments.get(fragment_index)?;
        Some(InlineInsertionAttributes {
            style: fragment.style,
            html_style: fragment.html_style,
            link: fragment.link.clone(),
            footnote: fragment.footnote.clone(),
            math: None,
        })
    }

    fn insertion_attributes_for_current_offset(
        &self,
        current_offset: usize,
    ) -> InlineInsertionAttributes {
        if self.uses_raw_text_editing() {
            return InlineInsertionAttributes::default();
        }

        if self.projection.is_none() {
            return self
                .record
                .title
                .attributes_for_insertion_at(current_offset);
        }

        for segment in self.projection_segments() {
            match segment.kind {
                ExpandedInlineSegmentKind::StyledText
                    if current_offset >= segment.display_range.start
                        && current_offset <= segment.display_range.end =>
                {
                    if let Some(attributes) =
                        self.fragment_insertion_attributes(segment.fragment_index)
                    {
                        return attributes;
                    }
                }
                ExpandedInlineSegmentKind::OpeningDelimiter(_)
                    if current_offset == segment.display_range.end =>
                {
                    if let Some(attributes) =
                        self.fragment_insertion_attributes(segment.fragment_index)
                    {
                        return attributes;
                    }
                }
                ExpandedInlineSegmentKind::ClosingDelimiter(_)
                    if current_offset == segment.display_range.start =>
                {
                    if let Some(attributes) =
                        self.fragment_insertion_attributes(segment.fragment_index)
                    {
                        return attributes;
                    }
                }
                // Caret just outside a span: after a closing delimiter or before
                // an opening one. Insert plain text so it isn't absorbed back into
                // the span, matching how code and strikethrough already behave.
                ExpandedInlineSegmentKind::ClosingDelimiter(_)
                    if current_offset == segment.display_range.end =>
                {
                    return InlineInsertionAttributes::default();
                }
                ExpandedInlineSegmentKind::OpeningDelimiter(_)
                    if current_offset == segment.display_range.start =>
                {
                    return InlineInsertionAttributes::default();
                }
                ExpandedInlineSegmentKind::LinkTargetText => {
                    if let Some(link_group) = segment.link_group
                        && let Some(link_run) = self
                            .projection
                            .as_ref()
                            .and_then(|projection| projection.link_runs.get(link_group))
                        && current_offset >= link_run.target_display_range.start
                        && current_offset <= link_run.target_display_range.end
                    {
                        return InlineInsertionAttributes::default();
                    }
                }
                _ => {}
            }
        }

        self.record
            .title
            .attributes_for_insertion_at(self.current_to_clean_offset(current_offset))
    }

    fn attributes_for_fragment(fragment: &InlineFragment) -> InlineInsertionAttributes {
        InlineInsertionAttributes {
            style: fragment.style,
            html_style: fragment.html_style,
            link: fragment.link.clone(),
            footnote: fragment.footnote.clone(),
            math: None,
        }
    }

    fn replacement_attributes_for_visible_range(
        &self,
        visible_range: &Range<usize>,
    ) -> InlineInsertionAttributes {
        if self.uses_raw_text_editing() {
            return InlineInsertionAttributes::default();
        }

        if visible_range.is_empty() {
            return self.insertion_attributes_for_current_offset(visible_range.start);
        }

        if self.projection.is_some() {
            return self
                .projected_replacement_attributes_for_visible_range(visible_range)
                .unwrap_or_default();
        }

        self.fragment_attributes_for_clean_range(self.current_to_clean_range(visible_range.clone()))
            .unwrap_or_default()
    }

    fn projected_replacement_attributes_for_visible_range(
        &self,
        visible_range: &Range<usize>,
    ) -> Option<InlineInsertionAttributes> {
        self.projection_segments().iter().find_map(|segment| {
            (segment.kind == ExpandedInlineSegmentKind::StyledText
                && segment.display_range.start <= visible_range.start
                && visible_range.end <= segment.display_range.end)
                .then(|| {
                    self.record
                        .title
                        .fragments
                        .get(segment.fragment_index)
                        .map(Self::attributes_for_fragment)
                })
                .flatten()
        })
    }

    fn fragment_attributes_for_clean_range(
        &self,
        clean_range: Range<usize>,
    ) -> Option<InlineInsertionAttributes> {
        if clean_range.is_empty() {
            return None;
        }

        let mut cursor = 0usize;
        for fragment in &self.record.title.fragments {
            let fragment_start = cursor;
            let fragment_end = fragment_start + fragment.text.len();
            if fragment_start <= clean_range.start && clean_range.end <= fragment_end {
                return Some(Self::attributes_for_fragment(fragment));
            }
            cursor = fragment_end;
        }

        None
    }

    pub(crate) fn collapsed_caret_inherits_inline_code_style(&self) -> bool {
        self.selected_range.is_empty()
            && !self.uses_raw_text_editing()
            && self
                .insertion_attributes_for_current_offset(self.cursor_offset())
                .style
                .code
    }

    /// Apply a new title to the block, running shortcut detection and
    /// updating the render cache, cursor, and selection state.  Emits
    /// [`BlockEvent::Changed`] if the kind or title actually changed.
    pub(crate) fn apply_title_edit(
        &mut self,
        next_title: InlineTextTree,
        cursor_clean: usize,
        marked_range_clean: Option<Range<usize>>,
        selected_range_clean: Option<Range<usize>>,
        selected_range_reversed: Option<bool>,
        new_span_caret_affinity: Option<CollapsedCaretAffinity>,
        cx: &mut Context<Self>,
    ) {
        self.apply_title_edit_with_shortcuts(
            next_title,
            cursor_clean,
            marked_range_clean,
            selected_range_clean,
            selected_range_reversed,
            new_span_caret_affinity,
            true,
            cx,
        );
    }

    /// 行内格式/清除格式专用的入口：不做快捷语法检测。快捷键前缀只看可见
    /// 文本，转义写法（`\# …`）在解析期是段落，格式命令顺手换种类属于禁止
    /// 的「顺手规范化」。
    pub(crate) fn apply_title_edit_preserving_kind(
        &mut self,
        next_title: InlineTextTree,
        cursor_clean: usize,
        marked_range_clean: Option<Range<usize>>,
        selected_range_clean: Option<Range<usize>>,
        selected_range_reversed: Option<bool>,
        new_span_caret_affinity: Option<CollapsedCaretAffinity>,
        cx: &mut Context<Self>,
    ) {
        self.apply_title_edit_with_shortcuts(
            next_title,
            cursor_clean,
            marked_range_clean,
            selected_range_clean,
            selected_range_reversed,
            new_span_caret_affinity,
            false,
            cx,
        );
    }

    fn apply_title_edit_with_shortcuts(
        &mut self,
        next_title: InlineTextTree,
        cursor_clean: usize,
        marked_range_clean: Option<Range<usize>>,
        selected_range_clean: Option<Range<usize>>,
        selected_range_reversed: Option<bool>,
        new_span_caret_affinity: Option<CollapsedCaretAffinity>,
        allow_shortcuts: bool,
        cx: &mut Context<Self>,
    ) {
        let old_kind = self.record.kind.clone();
        let old_title = self.record.title.clone();
        let old_title_was_empty = old_title.visible_text().is_empty();
        let mut collapsed_affinity = self.current_collapsed_caret_affinity();
        let keep_projection =
            self.projection.is_some() && self.supports_inline_projection();

        let (next_kind, normalized_title, adjusted_cursor, shortcut_removed_len, next_list_marker) =
            if allow_shortcuts {
                self.normalize_after_title_edit(next_title, cursor_clean)
            } else {
                (self.kind(), next_title, cursor_clean, 0, self.record.list_marker)
            };
        let should_restart_numbered_list = old_kind == BlockKind::Paragraph
            && old_title_was_empty
            && self.list_group_separator_candidate
            && next_kind == BlockKind::NumberedListItem;

        let next_marked_clean = marked_range_clean
            .as_ref()
            .map(|range| Self::adjust_range_for_shortcut(range, shortcut_removed_len));
        let next_selected_clean = selected_range_clean
            .as_ref()
            .map(|range| Self::adjust_range_for_shortcut(range, shortcut_removed_len))
            .unwrap_or_else(|| adjusted_cursor..adjusted_cursor);

        if self.record.kind != next_kind || self.record.list_marker != next_list_marker {
            // 重解析换了种类，或记号写法变了（`- `→`* `、勾选框增删、`1)`→`1.`）：
            // 旧那一行的记号前缀原文与新记号对不上，作废，序列化按新记号落笔。
            self.record.list_marker_prefix = None;
        }
        self.record.kind = next_kind;
        self.record.list_marker = next_list_marker;
        let old_visible_text = old_title.visible_text();
        self.record.set_title(normalized_title);
        let next_visible_text = self.record.title.visible_text();
        self.last_visible_edit = visible_text_edit(&old_visible_text, &next_visible_text);
        // 这两族的每一行就是文件里的那一行，行数改了那份账也得跟着改（见其定义）。
        if self.record.kind.is_code_block() || self.record.kind == BlockKind::Quote {
            let next_visible_text = self.record.title.visible_text();
            self.adjust_line_prefixes_for_text_edit(&old_visible_text, &next_visible_text);
        }
        self.numbered_list_restart_requested = should_restart_numbered_list;
        self.sync_edit_mode_from_kind();
        self.sync_render_cache();
        // 新解析出样式时也要展开记号，光标仍需区分填入正文与刚输入结束记号。
        if self.supports_inline_projection()
            && (keep_projection || new_span_caret_affinity.is_some())
        {
            self.rebuild_inline_projection(next_selected_clean.clone(), next_marked_clean.clone());
        }

        if let Some(affinity) = new_span_caret_affinity
            && next_selected_clean.is_empty()
            && self.projection.as_ref().is_some_and(|projection| {
                projection.caret_closes_span_at_clean(next_selected_clean.start)
            })
        {
            collapsed_affinity = affinity;
        }

        let next_marked_range = next_marked_clean
            .clone()
            .map(|range| self.clean_to_current_range(range));
        if next_selected_clean.is_empty() {
            let offset = self.clean_to_current_cursor_offset_with_affinity(
                next_selected_clean.start,
                collapsed_affinity,
            );
            self.assign_collapsed_selection_offset(offset, collapsed_affinity, None);
        } else {
            self.selected_range = self.clean_to_current_range(next_selected_clean);
            self.selection_reversed = selected_range_reversed.unwrap_or(self.selection_reversed);
            self.collapsed_caret_affinity = CollapsedCaretAffinity::Default;
        }
        self.cursor_blink_epoch = Instant::now();
        self.clear_vertical_motion();

        if self.record.kind != old_kind || self.record.title != old_title {
            cx.emit(BlockEvent::Changed);
        }
        if self.marked_range != next_marked_range {
            // 跨度要等投影定稿后再落：它按当前投影换算，上面那几行会动选区的亲和性。
            self.set_marked_range(next_marked_range, cx);
        }
        cx.notify();
    }

    /// Replace text in visible coordinates: splice `new_text` into the title
    /// at `visible_range`, re-parse inline markers, and update cursor state.
    /// When `mark_inserted_text` is true the inserted text becomes the IME
    /// marked range.
    ///
    /// When the block is in editing-expansion mode (code spans show `` ` ``
    /// delimiters), the `visible_range` is first mapped back to the original
    /// tree's offset space.
    pub(crate) fn replace_text_in_visible_range(
        &mut self,
        visible_range: Range<usize>,
        new_text: &str,
        selected_range_relative: Option<Range<usize>>,
        mark_inserted_text: bool,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only() {
            return;
        }


        if self.kind().is_separator() && !self.uses_raw_text_editing() {
            return;
        }

        let inserted_attributes = self.replacement_attributes_for_visible_range(&visible_range);

        // Inline `[label](url)` links round-trip through their projected source,
        // so edit them via the link projection even when the block is otherwise
        // source-preserving (for example it also contains inline math). This keeps
        // a link's anchor text editable the same way in every block; reference and
        // autolink links stay on the markdown-space path below, which preserves
        // their original source spelling.
        if !self.uses_raw_text_editing()
            && let Some(link_run) = self
                .projected_link_run_fully_covering_range(&visible_range)
                .filter(|run| !run.link.is_source_preserving())
                .cloned()
        {
            self.apply_link_projection_edit(
                &link_run,
                visible_range,
                new_text,
                selected_range_relative,
                mark_inserted_text,
                cx,
            );
            return;
        }

        if self.should_use_markdown_space_link_edit() {
            self.apply_markdown_space_title_edit(
                visible_range,
                new_text,
                selected_range_relative,
                mark_inserted_text,
                cx,
            );
            return;
        }

        // Editing outside an inline link's run would otherwise re-derive the
        // inline tree from collapsed visible text, which no longer contains the
        // `[label](url)` markers and silently drops the link. Edit in markdown
        // space (as source-preserving links already do) so the link round-trips.
        if !self.uses_raw_text_editing() && self.record.title.has_inline_links() {
            self.apply_markdown_space_title_edit(
                visible_range,
                new_text,
                selected_range_relative,
                mark_inserted_text,
                cx,
            );
            return;
        }

        let clean_range = self.current_to_clean_range(visible_range.clone());
        let mut base_title = self.record.title.clone();
        let overlaps_delimiters = self.projection.is_some() && !self.uses_raw_text_editing();
        let mut styles_unwrapped = false;
        if overlaps_delimiters {
            let touched_styles = self.projected_styles_touching_display_range(&visible_range);
            if !touched_styles.is_empty() {
                base_title.unwrap_styles_on_fragments(&touched_styles);
                styles_unwrapped = true;
            }
        }

        let base_visible_len = base_title.visible_text().len();
        let replaced_text = self.display_text()[visible_range.clone()].to_string();
        let result = if self.uses_raw_text_editing() {
            base_title.replace_visible_range_raw(
                clean_range.clone(),
                new_text,
                InlineInsertionAttributes::default(),
            )
        } else {
            base_title.replace_visible_range_with_link_references(
                clean_range.clone(),
                new_text,
                inserted_attributes,
                &self.link_reference_definitions,
                self.critic_markup,
            )
        };

        // 记号被吸收时需要重建显示投影；填入成对记号的第一个字也会触发这一条件。
        let expected_visible_len =
            base_visible_len.saturating_sub(clean_range.len()) + new_text.len();
        let span_markers_absorbed = !self.uses_raw_text_editing()
            && !new_text.is_empty()
            && !mark_inserted_text
            && result.tree.visible_text().len() < expected_visible_len;
        let quote_structure_edit = !self.uses_raw_text_editing()
            && self.quote_depth > 0
            && (new_text.contains('\n')
                || replaced_text.contains('\n')
                || (self.kind() == BlockKind::Quote
                    && Self::multiline_quote_edit_requires_reparse(&result.tree.visible_text())));
        if quote_structure_edit {
            self.quote_reparse_requested = true;
        }
        let inserted_range = clean_range.start..clean_range.start + new_text.len();
        let marked_range = if mark_inserted_text && !new_text.is_empty() {
            Some(result.map_range(&inserted_range))
        } else {
            None
        };
        let selected_range = selected_range_relative.as_ref().map(|relative| {
            let absolute = clean_range.start + relative.start..clean_range.start + relative.end;
            result.map_range(&absolute)
        });
        let cursor = selected_range
            .as_ref()
            .map(|range| range.end)
            .unwrap_or_else(|| result.map_offset(clean_range.start + new_text.len()));

        let source_cursor = clean_range.start
            + selected_range_relative
                .as_ref()
                .map(|range| range.end)
                .unwrap_or(new_text.len());
        let new_span_caret_affinity = span_markers_absorbed.then(|| {
            // 光标之后还有被吸收的记号，说明是在既有括号内填字，而非刚敲完闭合记号。
            if result.visible_to_normalized.get(source_cursor + 1) == Some(&cursor) {
                CollapsedCaretAffinity::Default
            } else {
                CollapsedCaretAffinity::OuterEnd
            }
        });

        // 「在光标处插入一段文字」这种形状才交给编辑器做点写回：删除会挪动后面的
        // 文本、换行会改结构、拆掉样式或写进引用里都得由整块重新序列化来说明。
        self.pending_visible_insertion = if visible_range.is_empty()
            && !new_text.is_empty()
            && !new_text.contains('\n')
            && !span_markers_absorbed
            && !styles_unwrapped
            && !quote_structure_edit
        {
            Some((visible_range.start, new_text.to_string()))
        } else {
            None
        };

        self.apply_title_edit(
            result.tree,
            cursor,
            marked_range,
            selected_range.clone(),
            selected_range
                .as_ref()
                .and_then(|range| (!range.is_empty()).then_some(false)),
            new_span_caret_affinity,
            cx,
        );
    }
}
