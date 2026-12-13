//! Rendered standalone image runtime state.

use super::*;

impl Block {
    pub(crate) fn image_runtime(&self) -> Option<&ImageRuntime> {
        self.image_runtime.as_ref()
    }

    pub(super) fn can_present_as_image(&self) -> bool {
        self.is_table_cell()
            || matches!(
                self.kind(),
                BlockKind::Paragraph
                    | BlockKind::BulletedListItem
                    | BlockKind::NumberedListItem
                    | BlockKind::TaskListItem { .. }
            )
    }

    /// Whether this block's text is a lone image that renders as a
    /// self-contained image widget. Unlike `showing_rendered_image`, this is
    /// derived from the title text rather than the computed runtime, so it is
    /// valid before image runtimes are (re)built.
    pub(crate) fn renders_as_standalone_image(&self) -> bool {
        self.can_present_as_image() && self.standalone_image_markdown_for_runtime().is_some()
    }

    pub(super) fn compute_image_runtime(
        &self,
        base_dir: Option<&Path>,
        syntax: ImageSyntax,
    ) -> Option<ImageRuntime> {
        let resolved_target = syntax.resolve_target(&self.image_reference_definitions)?;
        self.can_present_as_image().then(|| ImageRuntime {
            alt: syntax.alt.clone(),
            src: resolved_target.src.clone(),
            title: resolved_target.title.clone(),
            resolved_source: resolve_image_source(&resolved_target.src, base_dir),
        })
    }

    pub(crate) fn image_runtime_for_syntax(&self, syntax: ImageSyntax) -> Option<ImageRuntime> {
        self.compute_image_runtime(self.image_base_dir.as_deref(), syntax)
    }

    pub(crate) fn image_base_dir(&self) -> Option<&Path> {
        self.image_base_dir.as_deref()
    }

    pub(super) fn sync_image_runtime(&mut self) {
        // 挡板：fragments 里没有 `![` 且当前也不是图片块，永远解不出独立图片，
        // 整体跳过——省掉每次结构变更对全文档每块的 visible_text() 拼接与两轮
        // 解析（评审报告维度四建议 4 前半）。图片片段的文本自带 `![`（与
        // has_mixed_inline_visuals 同一口径）；runtime 还挂着的块（编辑正把
        // `!` 删掉的那几键）必须放行，否则旧 runtime 残留。
        let may_be_image = self.image_runtime.is_some()
            || self
                .record
                .title
                .fragments
                .iter()
                .any(|fragment| fragment.text.contains("!["));
        let markdown = if may_be_image {
            self.can_present_as_image()
                .then(|| self.standalone_image_markdown_for_runtime())
                .flatten()
        } else {
            None
        };
        if may_be_image {
            #[cfg(test)]
            probe::note_scan();
        }
        let next_runtime = markdown
            .as_deref()
            .and_then(parse_standalone_image)
            .and_then(|syntax| {
                self.compute_image_runtime(self.image_base_dir.as_deref(), syntax)
            });

        if next_runtime.is_none() {
            self.image_edit_expanded = false;
            self.image_expand_requested = false;
        }
        if self.image_runtime.as_ref().map(|image| &image.resolved_source)
            != next_runtime.as_ref().map(|image| &image.resolved_source)
        {
            self.image_natural_size = None;
        }
        self.image_runtime = next_runtime;
        // 宽度因子以源码中的 `{width=NN%}` 为准（roadmap C10 v2）。
        self.image_width_factor = markdown
            .as_deref()
            .and_then(standalone_image_width_percent)
            .map(|percent| (percent as f32 / 100.0).clamp(0.2, 1.0))
            .unwrap_or(1.0);
    }

    fn standalone_image_markdown_for_runtime(&self) -> Option<String> {
        let visible = self.record.title.visible_text();
        // 独立图片恒为「以 `![` 开头的单行」：正文里恰好提到 `![` 的段落先在
        // 这里被挡掉，不必为一次注定失败的解析再补整份序列化重解析。
        let trimmed = visible.trim_start();
        if !trimmed.starts_with("![") || trimmed.contains('\n') {
            return None;
        }
        #[cfg(test)]
        probe::note_standalone_parse();
        if parse_standalone_image(&visible).is_some() {
            return Some(visible);
        }

        let serialized = self.record.title.serialize_markdown();
        #[cfg(test)]
        probe::note_standalone_parse();
        parse_standalone_image(&serialized)
            .is_some()
            .then_some(serialized)
    }

    pub(crate) fn request_image_edit_expansion(&mut self) {
        if self.is_read_only() {
            return;
        }

        if self.image_runtime.is_some() {
            self.image_expand_requested = true;
        }
    }

    pub(super) fn consume_requested_image_edit_expansion(&mut self) -> bool {
        if self.image_runtime.is_some() && self.image_expand_requested && !self.image_edit_expanded
        {
            self.image_expand_requested = false;
            self.image_edit_expanded = true;
            self.clear_inline_projection();
            self.assign_collapsed_selection_offset(
                self.visible_len(),
                CollapsedCaretAffinity::Default,
                None,
            );
            self.cursor_blink_epoch = Instant::now();
            self.clear_vertical_motion();
            return true;
        }

        false
    }

    pub(crate) fn sync_image_focus_state(&mut self, focused: bool) -> bool {
        if self.image_runtime.is_none() {
            if self.image_edit_expanded || self.image_expand_requested {
                self.image_edit_expanded = false;
                self.image_expand_requested = false;
                self.clear_inline_projection();
                return true;
            }
            return false;
        }

        if focused {
            return self.consume_requested_image_edit_expansion();
        }

        if self.image_edit_expanded {
            self.image_edit_expanded = false;
            self.clear_inline_projection();
            return true;
        }

        false
    }

    pub(crate) fn showing_rendered_image(&self) -> bool {
        self.image_runtime.is_some() && !self.is_source_raw_mode() && !self.image_edit_expanded
    }
}

/// 形状探针：进入图片解析路径（visible_text 拼接 + parse）的块数。
/// thread-local：并行测试各数各的，互不污染。
#[cfg(test)]
pub(crate) mod probe {
    use std::cell::Cell;
    thread_local! {
        static IMAGE_SYNC_SCANS: Cell<u64> = const { Cell::new(0) };
        static IMAGE_STANDALONE_PARSES: Cell<u64> = const { Cell::new(0) };
    }
    pub(crate) fn note_scan() {
        IMAGE_SYNC_SCANS.with(|counter| counter.set(counter.get() + 1));
    }
    pub(crate) fn scans() -> u64 {
        IMAGE_SYNC_SCANS.with(|counter| counter.get())
    }
    pub(crate) fn note_standalone_parse() {
        IMAGE_STANDALONE_PARSES.with(|counter| counter.set(counter.get() + 1));
    }
    pub(crate) fn standalone_parses() -> u64 {
        IMAGE_STANDALONE_PARSES.with(|counter| counter.get())
    }
}
