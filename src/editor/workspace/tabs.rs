use crate::config::DiskVersion;
use super::*;

/// 「这一篇的外部改动读不出来」那条提示的开头。侧栏那条红字是全工作区共用的，
/// 只有以它开头的那一条由重载流程自己收回——别人写的（保存失败、打不开文件）
/// 不能被一次成功的重载顺手清掉。
const UNREADABLE_EXTERNAL_CHANGE: &str = "读不出外部改动";

/// 读不出来时补复查的间隔：写入方往往还在写（半截的 UTF-16、临时文件还没改名），
/// 太急第二次照样读坏；而很多平台这一次事件就是最后一次（notify 合并、FSEvents
/// 去抖），不补这一次界面就永远停在旧内容上。
const EXTERNAL_CHANGE_RECHECK_DELAY: std::time::Duration = std::time::Duration::from_millis(400);

impl Editor {
    pub(crate) fn on_new_document(
        &mut self,
        _: &crate::components::NewDocument,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        self.new_workspace_document(window, cx);
    }

    pub(crate) fn active_document_path(&self) -> Option<&PathBuf> {
        self.file_path.as_ref().or_else(|| {
            self.workspace
                .active_document
                .as_ref()
                .filter(|path| untitled_document_id(path).is_some())
        })
    }

    pub(crate) fn finish_pending_tab_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let pending = std::mem::take(&mut self.pending_tab_close_after_save);
        if pending.is_empty() {
            return false;
        }
        let closing = self
            .workspace
            .open_documents
            .iter()
            .filter(|tab| pending.contains(&tab.recovery_id))
            .cloned()
            .collect::<Vec<_>>();
        self.finish_close_workspace_tabs(&closing, true, window, cx);
        true
    }

    pub(crate) fn restore_untitled_tabs(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if !paths
            .iter()
            .any(|path| untitled_document_id(path).is_some())
        {
            return;
        }
        let snapshots = match crate::config::read_recovery_snapshots() {
            Ok(snapshots) => snapshots,
            Err(error) => {
                let title = cx
                    .global::<I18nManager>()
                    .strings()
                    .open_failed_title
                    .clone();
                self.show_message_modal(title, error.to_string(), cx);
                return;
            }
        };
        for path in paths {
            let Some(id) = untitled_document_id(path) else {
                continue;
            };
            if self
                .workspace
                .open_documents
                .iter()
                .any(|tab| tab.path == *path)
            {
                continue;
            }
            let snapshot = snapshots.iter().find(|snapshot| snapshot.id == id);
            self.workspace.open_documents.push(WorkspaceDocumentTab {
                path: path.clone(),
                kind: DocumentKind::Text,
                recovery_id: id,
                file_version: DiskVersion::default(),
                markdown: snapshot
                    .map(|snapshot| snapshot.markdown.clone())
                    .unwrap_or_default().into(),
                file_shape: None,
                dirty: snapshot.is_some(),
                preview: false,
                view: None,
            });
        }
    }

    pub(crate) fn restore_workspace_tab_order(
        &mut self,
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) {
        self.workspace.open_documents.sort_by_cached_key(|tab| {
            paths
                .iter()
                .position(|path| path == &tab.path)
                .unwrap_or(usize::MAX)
        });
        self.persist_session(cx);
        cx.notify();
    }

    pub(crate) fn has_recovery_document(&self, id: uuid::Uuid, cx: &App) -> bool {
        self.workspace
            .open_documents
            .iter()
            .any(|tab| tab.recovery_id == id)
            || self.split_groups().iter().any(|group| {
                group
                    .read(cx)
                    .workspace
                    .open_documents
                    .iter()
                    .any(|tab| tab.recovery_id == id)
            })
    }

    pub(crate) fn register_untitled_document(&mut self, cx: &mut Context<Self>) -> PathBuf {
        if let Some(path) = self
            .workspace
            .active_document
            .as_ref()
            .filter(|path| untitled_document_id(path).is_some())
        {
            return path.clone();
        }
        let number = self
            .workspace
            .open_documents
            .iter()
            .filter(|tab| untitled_document_id(&tab.path).is_some())
            .filter_map(|tab| {
                tab.path
                    .file_name()?
                    .to_str()?
                    .strip_prefix("Untitled-")?
                    .parse::<usize>()
                    .ok()
            })
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let path = untitled_document_path(self.recovery_id, number);
        let markdown = self.buffer.text();
        self.workspace.open_documents.push(WorkspaceDocumentTab {
            path: path.clone(),
            kind: DocumentKind::Text,
            recovery_id: self.recovery_id,
            file_version: DiskVersion::default(),
            markdown: markdown.clone().into(),
            file_shape: self.buffer.file_shape(),
            dirty: self.document_dirty,
            preview: false,
            view: Some(self.capture_document_view(&markdown, cx)),
        });
        self.workspace.active_document = Some(path.clone());
        path
    }

    pub(crate) fn new_workspace_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(group) = self.active_split_editor() {
            let handle = window.window_handle();
            cx.defer(move |cx| {
                if let Err(error) = handle.update(cx, |_, window, cx| {
                    group.update(cx, |editor, cx| editor.new_workspace_document(window, cx))
                }) {
                    eprintln!("在活动分组新建文档失败：{error}");
                }
            });
            return;
        }
        if self.file_path.is_none()
            && self.workspace.active_document.is_none()
            && self.document_dirty
        {
            self.register_untitled_document(cx);
        }
        self.finalize_pending_undo_capture(cx);
        self.snapshot_current_document(cx);
        self.workspace.active_document = None;
        self.replace_document_from_markdown(String::new(), None, cx);
        self.recovery_id = uuid::Uuid::new_v4();
        self.recovery_source_path = None;
        self.is_recovered_document = false;
        self.document_dirty = false;
        self.show_welcome = false;
        self.register_untitled_document(cx);
        self.schedule_autosave(cx);
        self.pending_focus = self
            .active_entity_id
            .or_else(|| self.first_focusable_entity_id(cx));
        self.persist_session(cx);
        cx.notify();
    }
    /// ⌘1-⌘9: focus the Nth document tab (roadmap E5).
    pub(crate) fn on_select_tab_index(
        &mut self,
        action: &crate::components::SelectTabIndex,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = usize::from(action.index).checked_sub(1);
        let Some(path) = index
            .and_then(|index| self.workspace.open_documents.get(index))
            .map(|tab| tab.path.clone())
        else {
            return;
        };
        self.open_workspace_file(path, window, cx);
    }

    /// 文件夹落点要由使用者选（当前窗口 / 新窗口）：只登记待选项，浮层负责渲染。
    pub(crate) fn request_folder_destination(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.pending_folder_choice = Some(folder);
        cx.notify();
    }

    pub(crate) fn open_recent_entry(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if path.is_dir() {
            self.request_folder_destination(path.to_path_buf(), cx);
        } else {
            self.open_workspace_file(path.to_path_buf(), window, cx);
        }
    }

    /// Reloads an externally modified open document when clean (roadmap D3).
    pub(crate) fn reload_externally_changed_document(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) {
        let opened_kind = self.workspace.open_documents.iter()
            .find(|tab| tab.path == path)
            .map(|tab| tab.kind);
        if opened_kind == Some(DocumentKind::Pdf) {
            if self.file_path.as_deref() == Some(path) {
                self.pdf_preview = None;
                cx.notify();
            }
            return;
        }
        if opened_kind == Some(DocumentKind::Image)
            || crate::components::Block::has_supported_image_extension(path)
        {
            // 正文 img(path) 与独立预览使用不同的加载器，缓存必须分别失效。
            crate::components::document_image::invalidate_document_image(&Resource::Path(path.into()), cx);
            gpui::ImageSource::from(path).remove_asset(cx);
            cx.remove_asset::<ImageAssetLoader>(&Resource::Path(path.to_path_buf().into()));
            if self
                .image_preview
                .as_ref()
                .is_some_and(|preview| preview.path == path)
            {
                self.load_image_file_preview(path.to_path_buf(), cx);
            }
            cx.notify();
            if opened_kind != Some(DocumentKind::Text) {
                return;
            }
        }
        self.reload_externally_changed_document_with_recheck(path, true, cx);
    }

    /// 重载这一篇；`may_recheck` 说这次要不要在读不出来时补一次复查。
    ///
    /// 复查只补一次（第二趟再失败就只留那条提示，不再排第三个计时），否则会跟着
    /// 监听事件滚成一串定时器。
    ///
    /// 读盘走后台 executor（评审 P175）：全量读+编码探测+解码+哈希对大文档可达
    /// 几十毫秒，主线程只留脏检查、版本比对与应用三件便宜事。
    fn reload_externally_changed_document_with_recheck(
        &mut self,
        path: &Path,
        may_recheck: bool,
        cx: &mut Context<Self>,
    ) {
        // 外部变更策略（roadmap H2）：manual 模式不自动重载，交由用户手动刷新。
        if crate::config::EditorSettings::external_change_policy(cx)
            == crate::config::ExternalChangePolicy::Manual
        {
            return;
        }
        let Some((path, recovery_id)) = self.clean_external_reload_target(path) else {
            return;
        };
        let load = cx.background_spawn({
            let path = path.clone();
            async move { crate::editor::encoding::load_document(&path) }
        });
        self.receive_external_document_load(path, recovery_id, load, may_recheck, cx);
    }

    pub(super) fn receive_external_document_load(
        &mut self,
        path: PathBuf,
        recovery_id: uuid::Uuid,
        load: Task<std::io::Result<crate::editor::encoding::LoadedDocument>>,
        may_recheck: bool,
        cx: &mut Context<Self>,
    ) {
        let task = cx.spawn(async move |this, cx| {
            let document = load.await;
            if let Err(error) = this.update(cx, |editor, cx| {
                editor.workspace.external_document_loads.remove(&recovery_id);
                if let Some((current_path, current_id)) = editor.clean_external_reload_target(&path)
                    && current_id == recovery_id
                {
                    editor.apply_externally_loaded_document(current_path, document, may_recheck, cx);
                }
            }) {
                eprintln!("应用外部变更重载失败：{error}");
            }
        });
        // 同一标签只接收最新事件，晚返回的旧读盘不能倒退当前正文。
        self.workspace.external_document_loads.insert(recovery_id, task);
    }

    /// 后台读盘完成后的落地：现场重新取这一篇的状态——读盘的几毫秒里标签可能
    /// 已关闭、用户可能已开始打字、另一条事件可能已重载过一版。
    fn apply_externally_loaded_document(
        &mut self,
        path: PathBuf,
        document: std::io::Result<crate::editor::encoding::LoadedDocument>,
        may_recheck: bool,
        cx: &mut Context<Self>,
    ) {
        // 外部变更策略（roadmap H2）：manual 模式不自动重载，交由用户手动刷新。
        if crate::config::EditorSettings::external_change_policy(cx)
            == crate::config::ExternalChangePolicy::Manual
        {
            return;
        }
        let document = match document {
            Ok(document) => document,
            Err(error) => {
                // 以前这里是 `let Ok(..) else { return }`：静默吞掉一次读盘失败。
                // 那是「文档在外部修改后没有刷新」的一条真路径——写入方还没写完
                // （半截的 UTF-16、读到 NUL 的字节流）、文件被同步盘换成占位符、
                // 句柄还被上一个写者独占，而很多平台这一次事件就是最后一次，
                // 于是界面永远停在旧内容上，用户连一句为什么都拿不到。
                // 现在：先说清这一趟为什么没刷，再补一次短延时的复查。
                // 删除和原子替换都可能暂时读不到文件；路径消失由文件树的增量刷新处理。
                if error.kind() != std::io::ErrorKind::NotFound {
                    self.note_unreadable_external_change(&path, &error, cx);
                }
                if may_recheck {
                    self.schedule_external_change_recheck(path, cx);
                }
                return;
            }
        };

        let disk_version = DiskVersion::of(&document.raw);
        let previous = if self.file_path.as_ref() == Some(&path) {
            self.file_version
        } else {
            self.workspace.open_documents.iter().find(|tab| tab.path == path).map(|tab| tab.file_version)
        };
        if previous == Some(disk_version) {
            self.clear_unreadable_external_change();
            return;
        }
        self.apply_disk_reload(&path, document, disk_version, cx);
        self.clear_unreadable_external_change();
        cx.notify();
    }

    /// 读不出外部改动的那条提示（应用内侧栏红字，不用系统原生弹窗）。
    fn note_unreadable_external_change(
        &mut self,
        path: &Path,
        error: &std::io::Error,
        cx: &mut Context<Self>,
    ) {
        self.workspace.file_error = Some(format!(
            "{UNREADABLE_EXTERNAL_CHANGE}「{}」：{error}，界面仍是上一版内容。",
            path.display()
        ));
        cx.notify();
    }

    /// 内容终于读出来了：收回那条提示。只认它自己写的那一句——别处失败
    /// （保存不了、打不开文件）的红字不该被一次成功的重载顺手清掉。
    fn clear_unreadable_external_change(&mut self) {
        if self
            .workspace
            .file_error
            .as_deref()
            .is_some_and(|error| error.starts_with(UNREADABLE_EXTERNAL_CHANGE))
        {
            self.workspace.file_error = None;
        }
    }

    /// 补一次复查：写入方往往还在写，那一瞬间的读失败多半是自己会好的；不补就只能
    /// 停在旧内容上（很多平台的监听事件会合并，之后不再有第二次机会）。
    ///
    /// 同一路径的复查在途时不再排新的：事件风暴里每条失败事件都排计时器的话，
    /// 定时器会跟着事件滚成一串长链。
    fn schedule_external_change_recheck(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self
            .workspace
            .pending_external_change_rechecks
            .insert(path.clone())
        {
            return;
        }
        let editor = cx.entity().downgrade();
        cx.spawn(async move |_this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor()
                .timer(EXTERNAL_CHANGE_RECHECK_DELAY)
                .await;
            // 更新失败只剩一种可能：这个 Editor 实体已随窗口销毁，没有界面要刷新了。
            if let Err(error) = editor.update(cx, |editor, cx| {
                editor
                    .workspace
                    .pending_external_change_rechecks
                    .remove(&path);
                editor.reload_externally_changed_document_with_recheck(&path, false, cx);
            }) {
                eprintln!("failed to recheck the external change: {error}");
            }
        })
        .detach();
    }

    /// 冲突框里按「重载」：放弃本地编辑、读回磁盘那一版。放弃之前先把当前内容
    /// 写成恢复快照——按下这个按钮不该丢字。
    pub(crate) fn reload_conflicted_document(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Err(error) = self.stash_local_content_for_recovery(path) {
            let strings = cx.global::<crate::i18n::I18nManager>().strings();
            let title = strings.save_failed_title.clone();
            let detail = format!("{}\n\n{error:#}", strings.external_change_backup_failed);
            self.show_message_modal(title, detail, cx);
            return;
        }
        let document = match crate::editor::encoding::load_document(path) {
            Ok(document) => document,
            Err(err) => {
                self.report_document_load_failure(&err, cx);
                return;
            }
        };
        let disk_version = DiskVersion::of(&document.raw);
        self.apply_disk_reload(path, document, disk_version, cx);
        // 内容与磁盘一致了：脏标记与版本号都要跟上记账，否则圆点继续亮着，
        // 而下一次自动保存又会拿旧的版本号去校验新内容。
        if let Some(tab) = self
            .workspace
            .open_documents
            .iter_mut()
            .find(|tab| tab.path == path)
        {
            tab.dirty = false;
        }
        if self.file_path.as_deref() == Some(path) {
            self.file_version = Some(disk_version);
            self.document_dirty = false;
            self.pending_window_edited = false;
            self.pending_window_unedited = true;
            self.pending_window_title_refresh = true;
        }
        self.clear_external_change_conflict_for(path);
        cx.notify();
    }

    /// 打开失败要让用户看得见：侧栏那条红字只在有工作区时才会出现，而拒绝打开
    /// 一个文件是「用户会问为什么」的事，所以编码类拒绝额外给一个应用内模态
    /// （禁系统原生弹窗）。普通 IO 错误照旧只记侧栏。
    fn report_document_load_failure(&mut self, error: &std::io::Error, cx: &mut Context<Self>) {
        let detail = error.to_string();
        self.workspace.file_error = Some(detail.clone());
        if error.kind() == std::io::ErrorKind::InvalidData {
            let title = cx
                .global::<crate::i18n::I18nManager>()
                .strings()
                .open_failed_title
                .clone();
            self.show_message_modal(title, detail, cx);
        }
        cx.notify();
    }

    /// 把刚读到的磁盘内容交还给这一篇：标签缓存、块树与原始字节一起换。
    /// 干净重载与「冲突后选重载」共用这一处，区别只在调用方要不要跳过脏检查。
    fn apply_disk_reload(
        &mut self,
        path: &Path,
        document: crate::editor::encoding::LoadedDocument,
        disk_version: DiskVersion,
        cx: &mut Context<Self>,
    ) {
        let is_active = self.file_path.as_deref() == Some(path);
        let disk = document.text;
        if let Some(tab) = self
            .workspace
            .open_documents
            .iter_mut()
            .find(|tab| tab.path == path)
        {
            tab.markdown = disk.clone().into();
            tab.file_version = disk_version;
        }
        if is_active {
            let path = path.to_path_buf();
            // 还是这一篇：现场当场记下再交回去，模式、视口、光标都不动。
            let view = self.capture_document_view(&self.buffer.text(), cx);
            if is_markdown_file(&path) {
                self.restore_document_from_markdown(disk, path, Some(view), cx);
            } else {
                self.restore_document_from_code_source(disk, path, Some(view), cx);
            }
            // 重载换掉了整个缓冲区：原始字节与文件形状必须跟着接上，否则重载之后
            // 的第一次保存就把 CRLF/GB18030 全文件洗成 LF/UTF-8。
            if let Some(shape) = document.shape {
                self.buffer.set_file_origin(document.raw, shape);
                self.file_version = Some(disk_version);
            }
        }
    }

    /// 这一篇当前的内容（活动文档或后台标签）先落一份恢复快照。
    fn stash_local_content_for_recovery(&self, path: &Path) -> anyhow::Result<()> {
        let (markdown, id) = if self.file_path.as_deref() == Some(path) {
            (self.document_text_for_save(), self.recovery_id)
        } else {
            let Some(tab) = self
                .workspace
                .open_documents
                .iter()
                .find(|tab| tab.path == path)
            else {
                anyhow::bail!("找不到待备份的文档「{}」", path.display());
            };
            (tab.markdown.to_string(), tab.recovery_id)
        };
        let snapshot = crate::config::RecoverySnapshot {
            base_version: None,
            id,
            source_path: Some(path.to_path_buf()),
            markdown,
        };
        crate::config::save_recovery_snapshot(&snapshot)
    }

    #[cfg(test)]
    pub(crate) fn cached_tab_content_for_path(
        &self,
        path: &Path,
        _cx: &App,
    ) -> Option<(String, bool)> {
        // 标签和当前文档的路径写法可能不同，按规范化路径比较。
        let target = crate::file_url::canonical_path(path);
        if self
            .file_path
            .as_deref()
            .is_some_and(|current| crate::file_url::canonical_path(current) == target)
        {
            return Some((self.document_text_for_save(), self.document_dirty));
        }
        self.workspace
            .open_documents
            .iter()
            .find(|tab| crate::file_url::canonical_path(&tab.path) == target)
            .map(|tab| (tab.markdown.to_string(), tab.dirty))
    }

    fn clean_external_reload_target(&self, path: &Path) -> Option<(PathBuf, uuid::Uuid)> {
        let target = crate::file_url::canonical_path(path);
        let matches = |open: &Path| open == path || crate::file_url::canonical_path(open) == target;
        let mut matching_tabs = self.workspace.open_documents.iter().filter(|tab| matches(&tab.path));
        let tab = matching_tabs.next();
        if tab.is_some_and(|tab| tab.dirty || tab.kind != DocumentKind::Text)
            || matching_tabs.any(|tab| tab.dirty)
        {
            return None;
        }
        if let Some(active) = self.file_path.as_ref().filter(|active| matches(active)) {
            return (!self.document_dirty && !self.is_non_text_preview())
                .then(|| (active.clone(), self.recovery_id));
        }
        tab.map(|tab| (tab.path.clone(), tab.recovery_id))
    }

    /// Current workspace root, if set.
    pub(crate) fn workspace_root_path(&self) -> Option<&Path> {
        self.workspace.root.as_deref()
    }

    /// 原生「打开文件」对话框的起始目录：优先工作区根，其次当前文件所在目录。
    /// 见 `PathPromptOptions::directory`——给了目录，Windows 上壳层就不会回到它记住的
    /// 上次位置（可能已不可达，显示前会卡在那里）。
    pub(crate) fn open_dialog_start_dir(&self) -> Option<PathBuf> {
        self.workspace_root_path()
            .map(Path::to_path_buf)
            .or_else(|| self.workspace_root_for_current_file())
    }

    /// 读的是全局功能首次使用后后台走盘填的名单（`spawn_workspace_files_walk`），不再从侧栏那棵
    /// 树收集：树只加载展开过的层，拿它当名单会让范围随展开状态漂移。
    pub(crate) fn workspace_text_files(&self) -> Vec<PathBuf> {
        self.text_files_on_disk().cloned().collect()
    }

    /// 快速切换用名单下标定位路径，并按原始名单顺序处理同分结果。
    pub(in crate::editor) fn workspace_openable_file_refs(&self) -> impl Iterator<Item = (usize, &PathBuf)> {
        self.workspace.files_on_disk.iter().enumerate().filter(|(_, path)| {
            is_markdown_file(path)
                || is_code_file(path)
                || crate::components::Block::has_supported_image_extension(path)
                || crate::editor::pdf_preview::is_pdf_path(path)
        })
    }

    pub(in crate::editor) fn workspace_file_at(&self, index: usize) -> Option<&PathBuf> {
        self.workspace.files_on_disk.get(index)
    }

    /// 工作区里可作替换目标 / 双链候选的文本文件（Markdown + 代码）。
    pub(in crate::editor) fn text_files_on_disk(&self) -> impl Iterator<Item = &PathBuf> {
        self.workspace
            .files_on_disk
            .iter()
            .filter(|path| is_markdown_file(path) || is_code_file(path))
    }

    pub(crate) fn set_workspace_tab(&mut self, tab: WorkspaceTab, cx: &mut Context<Self>) {
        if self.workspace.active_tab == tab {
            return;
        }
        self.workspace.search_focus_pending = false;
        self.workspace.search_select_all_pending = false;
        self.workspace.search_pending = false;
        self.workspace.retire_search();
        self.workspace.active_tab = tab;
        if tab == WorkspaceTab::Search {
            self.schedule_workspace_search(cx);
        }
        self.sync_workspace_models(cx);
        self.sync_document_search_highlights(cx);
        // 搜索不参与记忆（用户要求）：只在真的换了别的面板时更新记忆值并落盘。
        if tab != WorkspaceTab::Search {
            self.workspace.sidebar_memory_tab = tab;
            self.persist_session(cx);
        }
        cx.notify();
    }

    /// Records the current caret location before a programmatic jump
    /// (roadmap E6).
    pub(crate) fn push_cursor_location(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.capture_source_selection_snapshot(cx);
        self.cursor_history_back.push(CursorLocation {
            path: self.file_path.clone(),
            range: snapshot.range,
        });
        if self.cursor_history_back.len() > CURSOR_HISTORY_LIMIT {
            self.cursor_history_back.remove(0);
        }
        self.cursor_history_forward.clear();
    }

    /// 按落点半区把标签插到目标之前或之后。
    pub(crate) fn move_tab_to_position(
        &mut self,
        from_path: &Path,
        to_path: &Path,
        after: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if from_path == to_path {
            return;
        }
        let Some(from) = self
            .workspace
            .open_documents
            .iter()
            .position(|tab| &tab.path == from_path)
        else {
            return;
        };
        let Some(to) = self
            .workspace
            .open_documents
            .iter()
            .position(|tab| tab.path == to_path)
        else {
            return;
        };
        let tab = self.workspace.open_documents.remove(from);
        let mut insert_at = to + usize::from(after);
        if from < insert_at {
            insert_at = insert_at.saturating_sub(1);
        }
        self.workspace.open_documents.insert(insert_at, tab);
        self.persist_session(cx);
        cx.notify();
        let _ = window;
    }
    /// ⌥⌘←: return to the previous recorded caret location.
    pub(crate) fn on_cursor_history_back(
        &mut self,
        _: &CursorHistoryBack,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.cursor_history_back.pop() else {
            return;
        };
        let snapshot = self.capture_source_selection_snapshot(cx);
        self.cursor_history_forward.push(CursorLocation {
            path: self.file_path.clone(),
            range: snapshot.range,
        });
        self.goto_cursor_location(location, window, cx);
    }

    /// ⌥⌘→: re-apply the most recently undone caret jump.
    pub(crate) fn on_cursor_history_forward(
        &mut self,
        _: &CursorHistoryForward,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.cursor_history_forward.pop() else {
            return;
        };
        let snapshot = self.capture_source_selection_snapshot(cx);
        self.cursor_history_back.push(CursorLocation {
            path: self.file_path.clone(),
            range: snapshot.range,
        });
        self.goto_cursor_location(location, window, cx);
    }

    pub(crate) fn open_workspace_file(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_workspace_file_in_mode(path, WorkspaceOpenMode::Pinned, window, cx);
    }

    /// 按「单击预览 / 双击固定」的模式打开工作区文件（用户需求）。
    pub(crate) fn open_workspace_file_in_mode(
        &mut self,
        path: PathBuf,
        mode: WorkspaceOpenMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(group) = self.active_split_editor() {
            let handle = window.window_handle();
            cx.defer(move |cx| {
                if let Err(error) = handle.update(cx, |_, window, cx| group.update(cx, |editor, cx| {
                    editor.open_workspace_file_in_mode(path, mode, window, cx);
                })) { eprintln!("在活动分屏打开文件失败：{error}"); }
            });
            return;
        }
        self.close_git_review(window, cx);
        let untitled = untitled_document_id(&path).is_some();
        if self.active_document_path() == Some(&path) {
            // 已是当前文档：双击树节点要把已打开的预览标签升级为固定。
            if mode == WorkspaceOpenMode::Pinned
                && let Some(tab) = self
                    .workspace
                    .open_documents
                    .iter_mut()
                    .find(|tab| tab.path == path && tab.preview)
            {
                tab.preview = false;
                cx.notify();
            }
            return;
        }
        self.commit_csv_cell(cx);
        // Sniff the content, not the extension: dotfiles like .gitignore have
        // no extension but are text, while a .md full of NUL bytes is not
        // renderable. Non-text files still become the active tab; the content
        // area shows a centered placeholder.
        //
        // 这里以前有一趟 `has_utf16_bom` 直接拒开：那时代码没有 UTF-16 解码器，
        // 只能声明「编码不支持」。解码/编码现在是对称的（`FileShape` 带 BOM 与
        // 行尾一起走），能不能读交给唯一的读盘漏斗 `encoding::load_document` 判定，
        // 入口不再各自猜编码——否则支持的编码越加越多，这里的白名单越漏。
        let shared = self.shared_document_for_open(&path, cx);
        let existing = self.workspace.open_documents.iter().find(|tab| tab.path == path);
        let dirty_target = existing.is_some_and(|tab| tab.dirty)
            || shared.as_ref().is_some_and(|(_, dirty, _, _)| *dirty);
        let kind = if untitled || dirty_target || shared.is_some() {
            DocumentKind::Text
        } else {
            existing.map(|tab| tab.kind)
                .filter(|kind| *kind != DocumentKind::Unsupported)
                .unwrap_or_else(|| DocumentKind::for_path(&path))
        };
        if !untitled && kind == DocumentKind::Text && !dirty_target && !is_likely_text_file(&path) {
            // 占位预览也会切走当前文档；没有标签身份的草稿须先登记才能再切回来。
            if self.document_dirty && self.active_document_path().is_none() {
                self.register_untitled_document(cx);
            } else {
                self.snapshot_current_document(cx);
            }
            self.show_preview_unavailable(path.clone(), window, cx);
            self.persist_session(cx);
            return;
        }
        self.show_welcome = false;
        if self.file_path.is_none() && self.document_dirty
            && self.workspace.active_document.as_ref().is_none_or(|path| untitled_document_id(path).is_none()) {
            self.request_dropped_markdown_replace(path, window, cx);
            return;
        }

        if !self.has_external_autosave_conflict() {
            self.workspace.file_error = None;
        }
        self.snapshot_current_document(cx);
        // 单击/双击打开要替换掉「没改过」的预览标签：预览只在停留期间占标签栏，一切走
        // 就消失（用户需求）。这份清单必须在 `snapshot_current_document` **之后**算——
        // 活动标签的 `dirty` 只在那一步才写回，早算就还是打开时的 false，刚被改脏的这一篇
        // 会被当成干净预览销毁。置脏的正规入口 `finish_dirty` 已就地转正，这里的先后是给
        // 绕开它的入口（`prompts.rs:283`、`mod.rs:1820` 直接赋 `document_dirty`）兜底。
        // 只记录清单、真正删除放在函数末尾：打开流程会把旧活动文档推回标签集，提前删会
        // 被它再加回来。
        let stale_previews: Vec<PathBuf> = if mode == WorkspaceOpenMode::Activate {
            Vec::new()
        } else {
            self.workspace
                .open_documents
                .iter()
                .filter(|tab| tab.preview && !tab.dirty && tab.path != path)
                .map(|tab| tab.path.clone())
                .collect()
        };
        let mut cached = self
            .workspace
            .open_documents
            .iter()
            .find(|tab| tab.path == path)
            .cloned();
        if let Some((buffer, dirty, version, recovery_id)) = &shared {
            if let Some(tab) = cached.as_mut() {
                tab.markdown = buffer.text_snapshot(); tab.dirty = *dirty; tab.recovery_id = *recovery_id;
                tab.file_shape = buffer.file_shape();
                if let Some(version) = version { tab.file_version = *version; }
            } else {
                cached = Some(WorkspaceDocumentTab { path: path.clone(), kind: DocumentKind::Text, recovery_id: *recovery_id,
                    file_version: version.unwrap_or_default(), markdown: buffer.text_snapshot(), file_shape: buffer.file_shape(),
                    dirty: *dirty, preview: false, view: None });
            }
        }
        if untitled && cached.is_none() {
            self.restore_untitled_tabs(std::slice::from_ref(&path), cx);
            cached = self.workspace.open_documents.iter().find(|tab| tab.path == path).cloned();
            if cached.is_none() { return; }
        }
        // 这个标签上次离开时的阅读现场。取不到就是本次会话第一次读这篇，按打开新
        // 文档的口径走（渲染态、文档顶部）。
        let fresh_tab = cached.is_none() && shared.is_none();
        let cached_view = cached.as_ref().and_then(|tab| tab.view.clone());
        let cached_file_shape = cached.as_ref().filter(|tab| tab.dirty).and_then(|tab| tab.file_shape.clone());
        // `raw` 是本次读盘拿到的原始字节；脏标签的内容来自内存而不是磁盘，
        // 那种情况没有「原样写回」的依据，留空。
        let (markdown, origin, dirty, recovery_id, file_version) = if kind != DocumentKind::Text {
            // 二进制预览标签只存路径，二进制内容不能进入文本缓冲区或自动保存快照。
            let recovery_id = cached
                .as_ref()
                .map(|tab| tab.recovery_id)
                .unwrap_or_else(uuid::Uuid::new_v4);
            (String::new(), None, false, recovery_id, DiskVersion::default())
        } else if let Some(tab) = cached {
            if untitled || tab.dirty || shared.is_some() {
                (tab.markdown.to_string(), None, tab.dirty, tab.recovery_id, tab.file_version)
            } else {
                match crate::editor::encoding::load_document(&path) {
                    Ok(document) => {
                        let crate::editor::encoding::LoadedDocument { raw, text, shape } = document;
                        let file_version = DiskVersion::of(&raw);
                        (text, shape.map(|shape| (raw, shape)), false, tab.recovery_id, file_version)
                    }
                    Err(err) => {
                        self.report_document_load_failure(&err, cx);
                        return;
                    }
                }
            }
        } else {
            match crate::editor::encoding::load_document(&path) {
                Ok(document) => {
                    let crate::editor::encoding::LoadedDocument { raw, text, shape } = document;
                    let file_version =
                        DiskVersion::of(&raw);
                    (text, shape.map(|shape| (raw, shape)), false, uuid::Uuid::new_v4(), file_version)
                }
                Err(err) => {
                    self.report_document_load_failure(&err, cx);
                    return;
                }
            }
        };
        // 从磁盘重新读取成功即视为用户接受磁盘内容，该文件的冲突解除。
        if !dirty {
            self.clear_external_change_conflict_for(&path);
        }
        let preview = !untitled && mode != WorkspaceOpenMode::Pinned;
        if !self
            .workspace
            .open_documents
            .iter()
            .any(|tab| tab.path == path)
        {
            self.workspace.open_documents.push(WorkspaceDocumentTab {
                path: path.clone(),
                kind,
                recovery_id,
                file_version,
                markdown: markdown.clone().into(),
                file_shape: cached_file_shape.clone(),
                dirty,
                preview,
                view: None,
            });
        }
        if let Some(tab) = self
            .workspace
            .open_documents
            .iter_mut()
            .find(|tab| tab.path == path)
        {
            tab.kind = kind;
            tab.markdown = markdown.clone().into();
            tab.dirty = dirty;
            tab.file_version = file_version;
            if mode == WorkspaceOpenMode::Pinned {
                tab.preview = false;
            }
        }
        self.recovery_id = recovery_id;
        self.file_version = Some(file_version);
        self.recovery_source_path = None;
        self.is_recovered_document = false;
        self.workspace.active_document = Some(path.clone());
        if !untitled {
            self.workspace.selected = Some(WorkspaceSelection::File(path.clone()));
            self.reveal_path_in_tree(&path);
        }
        // CSV 与普通文本共用源码导入入口，表格在正文区从缓冲区投影。
        if kind != DocumentKind::Text {
            self.replace_document_with_preview(path.clone(), kind, cx);
        } else if untitled {
            let kind = cached_view.map(crate::editor::file_drop::ImportKind::Restore).unwrap_or(crate::editor::file_drop::ImportKind::Open);
            self.replace_document_content(markdown, None, None, kind, cx);
        } else if is_markdown_document(&path) {
            if fresh_tab {
                self.replace_document_content(markdown, Some(path.clone()), None, crate::editor::file_drop::ImportKind::NewWorkspaceTab, cx);
            } else {
                self.restore_document_from_markdown(markdown, path.clone(), cached_view, cx);
            }
        } else {
            self.restore_document_from_code_source(markdown, path.clone(), cached_view, cx);
        }
        if let Some((raw, shape)) = origin {
            self.buffer.set_file_origin(raw, shape);
        }
        if let Some(shape) = cached_file_shape {
            self.buffer.restore_file_shape(shape);
        }
        if let Some((buffer, _, _, recovery_id)) = shared {
            self.buffer = buffer;
            self.recovery_id = recovery_id;
            self.split_projection_revision = self.buffer.revision();
        }
        self.document_dirty = dirty;
        self.file_version = Some(file_version);
        if dirty || self.has_dirty_workspace_documents() {
            self.schedule_autosave(cx);
        }
        window.set_window_edited(dirty);
        // 此刻打开流程（含旧活动文档的快照回写）已结束，替换掉的未修改预览
        // 标签可以安全移除了。
        if !stale_previews.is_empty() {
            self.workspace
                .open_documents
                .retain(|tab| !stale_previews.contains(&tab.path));
        }
        self.persist_session(cx);
        cx.notify();
    }

    /// Makes the picked file the active tab but shows a centered
    /// "can't preview" placeholder instead of editor content.
    pub(crate) fn show_preview_unavailable(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_preview_unavailable_with_detail(path, None, window, cx);
    }

    pub(crate) fn show_preview_unavailable_with_detail(
        &mut self,
        path: PathBuf,
        detail: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_welcome = false;
        // 占位页也要换掉缓冲区和恢复身份，否则仍在途的另存为会把上一份草稿交给它。
        self.replace_document_with_preview(path.clone(), DocumentKind::Unsupported, cx);
        let recovery_id = self
            .workspace
            .open_documents
            .iter()
            .position(|tab| tab.path == path)
            .map(|index| self.workspace.open_documents.remove(index).recovery_id)
            .unwrap_or_else(uuid::Uuid::new_v4);
        self.recovery_id = recovery_id;
        self.recovery_source_path = None;
        self.is_recovered_document = false;
        self.workspace.open_documents.push(WorkspaceDocumentTab {
            path: path.clone(),
            kind: DocumentKind::Unsupported,
            recovery_id,
            file_version: DiskVersion::default(),
            markdown: Default::default(),
            file_shape: None,
            dirty: false,
            preview: false,
            view: None,
        });
        self.workspace.active_document = Some(path.clone());
        self.workspace.selected = Some(WorkspaceSelection::File(path.clone()));
        self.reveal_path_in_tree(&path);
        self.unsupported_preview_detail = detail;
        self.unsupported_preview_path = Some(path);
        window.set_window_edited(false);
        cx.notify();
    }
    /// Closes one tab, prompting before discarding unsaved edits.
    pub(crate) fn close_workspace_document(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_workspace_tabs(std::slice::from_ref(&path.to_path_buf()), window, cx);
    }

    pub(in crate::editor) fn active_tab_path(&self) -> Option<&PathBuf> {
        // 二进制预览和未命名草稿同样有标签身份，二者都没有可写入的 file_path。
        self.workspace.active_document.as_ref().or(self.file_path.as_ref())
    }

    /// 「关闭标签页」命令：关掉当前这一页。当前文档没有对应标签页（未保存的新文档、
    /// 恢复中的快照）时什么也不做——不顺手关窗口（误按一次不该把整窗口带走）。
    pub(crate) fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.active_tab_path().cloned() else {
            return;
        };
        self.close_workspace_document(&path, window, cx);
    }

    pub(crate) fn close_workspace_tabs_for_action(
        &mut self,
        target: &Path,
        action: TabMenuAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let TabMenuAction::Split(direction) = action {
            self.request_split_document(cx.entity().downgrade(), target.to_path_buf(), direction, true, window, cx);
            return;
        }
        let paths: Vec<PathBuf> = {
            let tabs = &self.workspace.open_documents;
            let Some(index) = tabs.iter().position(|tab| tab.path == target) else {
                return;
            };
            match action {
                TabMenuAction::Close => vec![target.to_path_buf()],
                TabMenuAction::CloseOthers => tabs
                    .iter()
                    .enumerate()
                    .filter(|(tab_index, _)| *tab_index != index)
                    .map(|(_, tab)| tab.path.clone())
                    .collect(),
                TabMenuAction::CloseLeft => tabs[..index]
                    .iter()
                    .map(|tab| tab.path.clone())
                    .collect(),
                TabMenuAction::CloseRight => tabs[index + 1..]
                    .iter()
                    .map(|tab| tab.path.clone())
                    .collect(),
                TabMenuAction::CloseAll => tabs.iter().map(|tab| tab.path.clone()).collect(),
                TabMenuAction::Split(_) => Vec::new(),
            }
        };
        self.close_workspace_tabs(&paths, window, cx);
    }

    /// Closes the listed tabs. Unsaved edits are confirmed once for the whole
    /// batch; saving writes each tab's cached markdown back to disk.
    pub(crate) fn close_workspace_tabs(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_workspace_tabs_with(paths, false, window, cx);
    }

    /// `save_first`：先落盘再关，不弹「未保存」确认（vim 的 `:wq` / `:x` / `ZZ`）。
    /// 落盘失败由 `finish_close_workspace_tabs` 报错并停在原页，与模态里的
    /// 「保存并关闭」走同一条链路，判据只有一处。
    pub(crate) fn close_workspace_tabs_with(
        &mut self,
        paths: &[PathBuf],
        save_first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        if self.active_document_path().is_some_and(|path| paths.contains(path)) {
            self.commit_csv_cell(cx);
        }
        // Capture the live editor content into its tab before deciding what is
        // dirty, so closing the active document sees up-to-date state.
        self.refresh_shared_tab_snapshots(cx);
        self.snapshot_current_document(cx);
        self.dismiss_contextual_overlays(cx);

        let closing: Vec<WorkspaceDocumentTab> = self
            .workspace
            .open_documents
            .iter()
            .filter(|tab| paths.contains(&tab.path))
            .cloned()
            .collect();
        if closing.is_empty() {
            return;
        }
        if save_first {
            self.finish_close_workspace_tabs(&closing, true, window, cx);
            return;
        }
        let dirty: Vec<WorkspaceDocumentTab> = closing
            .iter()
            .filter(|tab| tab.dirty && !self.shared_tab_has_other_view(&tab.path, cx))
            .cloned()
            .collect();

        if dirty.is_empty() {
            // Already inside this Editor's update context (the click handler
            // wraps everything in editor.update); re-entering update here
            // would panic.
            self.finish_close_workspace_tabs(&closing, false, window, cx);
            return;
        }

        let strings = cx.global::<crate::i18n::I18nManager>().strings().clone();
        let (message, detail) = if dirty.len() == 1 {
            let name = dirty[0]
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| dirty[0].path.to_string_lossy().into_owned());
            (
                strings.tab_close_dirty_message_one.replace("{name}", &name),
                String::new(),
            )
        } else {
            (
                strings
                    .tab_close_dirty_message_many
                    .replace("{count}", &dirty.len().to_string()),
                String::new(),
            )
        };
        let detail = (!detail.is_empty()).then_some(detail);
        // 关闭多个未保存标签的确认同样走应用内模态（用户要求：不用系统原生弹窗）。
        self.show_modal(
            ModalSpec {
                title: message.into(),
                detail: detail.map(Into::into),
                buttons: vec![
                    strings.unsaved_changes_save_and_close.clone().into(),
                    strings.unsaved_changes_discard_and_close.clone().into(),
                    strings.open_link_cancel.clone().into(),
                ],
                default_index: 0,
                cancel_index: 2,
            },
            move |choice, editor, window, cx| match choice {
                0 => editor.finish_close_workspace_tabs(&closing, true, window, cx),
                1 => editor.finish_close_workspace_tabs(&closing, false, window, cx),
                _ => {}
            },
            cx,
        );
    }

    /// 另存为的目标正好是**另一篇**已打开标签的文件时的拦阻。
    ///
    /// 盘上那一份归那一页：它可能带着未保存的修改（脏标记、恢复快照都在它名下），
    /// 我们的字节直接盖上去等于把那一页的未保存内容静默丢掉，随后
    /// `sync_workspace_after_document_path_change` 还会把它的脏状态抹成干净。干净的那
    /// 一页也不能绕开版本闸门——按它记的盘上版本核一次再写。
    pub(crate) fn ensure_save_as_target_is_free(&self, path: &Path) -> anyhow::Result<Option<DiskVersion>> {
        let target = crate::file_url::canonical_path(path);
        let Some(other) = self.workspace.open_documents.iter().find(|tab| {
            tab.recovery_id != self.recovery_id
                && crate::file_url::canonical_path(&tab.path) == target
        }) else {
            return Ok(None);
        };
        if other.dirty {
            anyhow::bail!(
                "「{}」已在另一个标签里打开，且有未保存的修改：先保存或关掉它，再另存到这个文件名",
                path.display()
            );
        }
        crate::editor::persistence::verify_file_version(&other.path, other.file_version)?;
        Ok(Some(other.file_version))
    }

    /// 缓存标签的批量保存：读盘校验、按盘上形状编码与临时文件暂存都在后台，
    /// 回主线程逐页提交 rename 并记账；全部成功后重入关闭流程收尾。
    fn stage_and_close_cached_tabs(
        &mut self,
        closing: Vec<WorkspaceDocumentTab>,
        cached: Vec<WorkspaceDocumentTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.entity().downgrade();
        let window_handle = window.window_handle();
        let background = cx.background_executor().clone();
        cx.spawn(async move |_this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let (staged, failures) = background
                .spawn(async move {
                    let mut staged = Vec::new();
                    let mut failures = Vec::new();
                    for tab in cached {
                        let prepared = (|| {
                            let raw = crate::editor::persistence::verify_file_version(
                                &tab.path,
                                tab.file_version,
                            )?;
                            let bytes = crate::editor::persistence::encoded_with_disk_shape(
                                &tab.markdown,
                                &raw,
                                tab.file_shape.as_ref(),
                            );
                            let write = crate::editor::persistence::StagedDocumentWrite::prepare_with_baseline(
                                &tab.path,
                                &bytes,
                                Some(&raw),
                            )?;
                            Ok::<_, anyhow::Error>((write, bytes))
                        })();
                        match prepared {
                            Ok((write, bytes)) => staged.push((tab, write, bytes)),
                            Err(error) => failures.push((tab.path.clone(), error)),
                        }
                    }
                    (staged, failures)
                })
                .await;

            let outcome = editor.update(cx, move |editor, cx| {
                // 一篇失败不拖垮整批：能写的先写，失败的逐条上报，最后整体不关标签。
                let mut failed = false;
                for (path, error) in failures {
                    failed = true;
                    if crate::editor::persistence::is_external_change(&error) {
                        editor.report_external_change_conflict(path, error.to_string(), cx);
                    } else {
                        editor.workspace.file_error = Some(error.to_string());
                        let title = cx
                            .global::<crate::i18n::I18nManager>()
                            .strings()
                            .save_failed_title
                            .clone();
                        editor.show_message_modal(title, error.to_string(), cx);
                    }
                }
                for (tab, write, bytes) in staged {
                    if !editor.workspace_save_snapshot_is_current(tab.recovery_id, &tab.path, &tab.markdown) {
                        failed = true;
                        continue;
                    }
                    if let Err(error) = write.commit_checked(&tab.path, tab.file_version) {
                        failed = true;
                        editor.workspace.file_error = Some(error.to_string());
                        let title = cx
                            .global::<crate::i18n::I18nManager>()
                            .strings()
                            .save_failed_title
                            .clone();
                        editor.show_message_modal(title, error.to_string(), cx);
                        continue;
                    }
                    let version = DiskVersion::of(&bytes);
                    editor.mark_workspace_document_saved(&tab.path, version, &tab.markdown);
                    if !editor.record_saved_history(
                        &tab.path,
                        &bytes,
                        crate::config::file_history::HistorySource::Exit,
                        cx,
                    ) {
                        failed = true;
                        continue;
                    }
                    if editor.file_path.as_ref() == Some(&tab.path) {
                        editor.document_dirty = false;
                        editor.file_version = Some(version);
                    }
                    if let Err(error) = crate::config::remove_recovery_snapshot(tab.recovery_id) {
                        eprintln!("无法移除已保存标签的恢复快照：{error}");
                    }
                }
                !failed
            });
            let Ok(saved) = outcome else {
                return;
            };
            if !saved {
                return;
            }
            let _ = cx.update_window(
                window_handle,
                move |_view: AnyView, window: &mut Window, cx: &mut App| {
                    if let Err(error) = editor.update(cx, |editor, cx| {
                        let can_close = closing.iter().all(|requested| {
                            editor.workspace.open_documents.iter().any(|tab| {
                                tab.path == requested.path && tab.recovery_id == requested.recovery_id
                                    && (!tab.dirty || editor.shared_tab_has_other_view(&tab.path, cx))
                            }) && (editor.file_path.as_ref() != Some(&requested.path) || !editor.document_dirty
                                || editor.shared_tab_has_other_view(&requested.path, cx))
                        });
                        if can_close {
                            editor.finish_close_workspace_tabs(&closing, false, window, cx);
                        }
                    }) {
                        eprintln!("批量保存后关闭标签失败：{error}");
                    }
                },
            );
        })
        .detach();
    }

    /// 活动文档那一页保存完成后重入关闭流程：它刚落盘，快照里的脏标记要清掉，
    /// 再由循环把其余标签走完。
    pub(crate) fn resume_close_workspace_tabs_after_save(
        &mut self,
        mut closing: Vec<WorkspaceDocumentTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(active) = self.file_path.clone() {
            for tab in &mut closing {
                if tab.path == active {
                    tab.dirty = false;
                }
            }
        }
        self.finish_close_workspace_tabs(&closing, true, window, cx);
    }

    /// Removes closed tabs from the strip, optionally saving their cached
    /// content first, and activates the nearest remaining neighbour.
    pub(crate) fn finish_close_workspace_tabs(
        &mut self,
        closing: &[WorkspaceDocumentTab],
        save_first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if save_first {
            if self.has_marked_document_text(cx) {
                // 组合还没落定：这一趟不写盘也不关标签，等它结束（收尾那一步会按
                // `pending_save` 再存一次）。与其余四个保存入口同一道闸门——拿正在
                // 组合的正文落盘，写出去的是半个词。
                self.pending_save = true;
                cx.notify();
                return;
            }
            if let Some(tab) = closing.iter().find(|tab| tab.dirty && untitled_document_id(&tab.path).is_some() && !self.shared_tab_has_other_view(&tab.path, cx)) {
                self.pending_tab_close_after_save = closing.iter().map(|tab| tab.recovery_id).collect();
                self.open_workspace_file_in_mode(tab.path.clone(), WorkspaceOpenMode::Activate, window, cx);
                self.save_document(window, cx);
                return;
            }
            let mut cached = Vec::new();
            for tab in closing {
                if !tab.dirty || self.shared_tab_has_other_view(&tab.path, cx) {
                    continue;
                }
                // 活动文档的正文在缓冲区里，而 `closing` 是弹框那一刻的标签快照：
                // 模态不抢焦点，用户能边打字边点「保存并关闭」，拿快照落盘就把那一
                // 步之后打的字丢在盘外（脏标记与恢复快照又被清掉，退出即丢字）。
                // 这一页走与其他保存入口同一条路：当前缓冲区字节 + 版本闸门 + 提交
                // 前现势校验。
                if self.file_path.as_ref() == Some(&tab.path)
                    && self.recovery_id == tab.recovery_id
                {
                    self.pending_save_then =
                        Some(crate::editor::persistence::SaveThen::CloseWorkspaceTabs(
                            closing.to_vec(),
                        ));
                    if !self.save_to_existing_path(&tab.path, window, cx) {
                        self.pending_save_then = None;
                        return;
                    }
                    // 保存转后台：续作在完成回调里重入本函数，把其余标签走完。
                    return;
                }
                cached.push(tab.clone());
            }
            if !cached.is_empty() {
                // 缓存标签的读盘与暂存同样转后台：逐页同步读盘+fsync，多标签
                // 一次关闭就是主线程上一串整篇 IO。
                self.stage_and_close_cached_tabs(closing.to_vec(), cached, window, cx);
                return;
            }
        }

        let closing_paths: Vec<PathBuf> = closing.iter().map(|tab| tab.path.clone()).collect();
        self.preserve_shared_history_before_close(&closing_paths, cx);
        let active_was_closed = closing_paths
            .iter()
            .any(|path| self.workspace.active_document.as_ref() == Some(path));
        let first_closed_index = self
            .workspace
            .open_documents
            .iter()
            .position(|tab| closing_paths.contains(&tab.path));

        self.workspace
            .open_documents
            .retain(|tab| !closing_paths.contains(&tab.path));

        for tab in closing {
            if untitled_document_id(&tab.path).is_some() && !self.shared_tab_has_other_view(&tab.path, cx) {
                if let Err(error) = crate::config::remove_recovery_snapshot(tab.recovery_id) {
                    eprintln!("清理已关闭草稿失败：{error}");
                }
            }
        }

        if active_was_closed {
            self.pdf_preview = None;
            let next_path = first_closed_index.and_then(|index| {
                self.workspace
                    .open_documents
                    .get(index)
                    .or_else(|| {
                        index
                            .checked_sub(1)
                            .and_then(|previous| self.workspace.open_documents.get(previous))
                    })
                    .map(|tab| tab.path.clone())
            });
            // Detach the closing document from the editor first so snapshot /
            // dirty-guard logic inside open_workspace_file cannot resurrect it.
            self.file_path = None;
            self.workspace.active_document = None;
            self.document_dirty = false;
            if let Some(next_path) = next_path {
                self.open_workspace_file(next_path, window, cx);
            } else {
                self.workspace.active_document = None;
                self.workspace.selected = None;
                self.replace_document_from_markdown(String::new(), None, cx);
                window.set_window_edited(false);
                self.show_welcome = true;
            }
        }
        if self.document_dirty || self.has_dirty_workspace_documents() {
            self.schedule_autosave(cx);
        }
        self.persist_session(cx);
        cx.notify();
    }
}
