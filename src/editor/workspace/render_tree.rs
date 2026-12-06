use super::render_panel::workspace_tree_drop_target;
use super::*;
use gpui::prelude::FluentBuilder as _;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants},
    list::ListItem,
};

impl Editor {
    /// 单击 = 预览打开，双击 = 固定打开（用户需求）；键盘触发的点击按固定处理。
    pub(crate) fn tree_click_open_mode(event: &ClickEvent) -> WorkspaceOpenMode {
        match event {
            ClickEvent::Mouse(mouse) if mouse.up.click_count >= 2 => WorkspaceOpenMode::Pinned,
            ClickEvent::Mouse(_) => WorkspaceOpenMode::Preview,
            ClickEvent::Keyboard(_) => WorkspaceOpenMode::Pinned,
            ClickEvent::Touch(_) => WorkspaceOpenMode::Preview,
        }
    }

    pub(in crate::editor) fn workspace_folder_icon_path(
        style: crate::config::FolderIconStyle,
        expanded: bool,
    ) -> SharedString {
        match (style, expanded) {
            (crate::config::FolderIconStyle::Blue, false) => "icon/workspace/folder.svg",
            (crate::config::FolderIconStyle::Blue, true) => "icon/workspace/folder-open.svg",
            (crate::config::FolderIconStyle::Outline, false) => "icon/workspace/folder-outline.svg",
            (crate::config::FolderIconStyle::Outline, true) => {
                "icon/workspace/folder-open-outline.svg"
            }
        }
        .into()
    }

    pub(in crate::editor) fn render_workspace_folder_icon(
        theme: &Theme,
        expanded: bool,
        cx: &App,
    ) -> AnyElement {
        let style = crate::config::EditorSettings::folder_icon_style(cx);
        gpui_kit::component::Icon::default()
            .path(Self::workspace_folder_icon_path(style, expanded))
            .text_color(match style {
                crate::config::FolderIconStyle::Blue => theme.colors.workspace_folder_icon,
                crate::config::FolderIconStyle::Outline => theme.colors.dialog_muted,
            })
            .size_4()
            .flex_none()
            .into_any_element()
    }

    pub(crate) fn render_workspace_files_tree(
        &mut self,
        theme: &Theme,
        strings: &I18nStrings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.workspace.root.is_none() {
            return self.render_workspace_empty_state(
                &strings.workspace_no_file_title,
                &strings.workspace_no_file_message,
                theme,
            );
        }

        if let Some(error) = self.workspace.file_error.as_ref() {
            return self.render_workspace_empty_state(
                &strings.workspace_scan_failed_title,
                error,
                theme,
            );
        }

        if self.workspace.file_tree.is_none() {
            // 后台扫描进行中（roadmap D9）：与搜索面板一致显示处理中占位，
            // 而不是误报「空文件夹」。
            if self.workspace.tree_scan_root.is_some()
                && self.workspace.tree_scan_root.as_ref() == self.workspace.root.as_ref()
            {
                return div()
                    .id("workspace-tree-loading")
                    .role(Role::ProgressIndicator)
                    .aria_label("Loading files")
                    .p_3()
                    .text_size(px(theme.typography.ui_text_size(14.0)))
                    .text_color(theme.colors.dialog_muted)
                    .child(gpui_kit::component::spinner::Spinner::new())
                    .into_any_element();
            }
            return self.render_workspace_empty_state("", &strings.workspace_empty_files, theme);
        }

        self.rebuild_workspace_file_rows();
        let total = self.workspace.file_rows.rows.len();
        let revealed_row = self.workspace.name_edit.as_ref().and_then(|edit| {
            self.workspace
                .file_rows
                .name_edit_row
                .filter(|index| {
                    edit.revealed_row != Some(*index) && self.reveal_workspace_row(*index)
                })
        });
        if let Some(index) = revealed_row
            && let Some(edit) = self.workspace.name_edit.as_mut()
        {
            edit.revealed_row = Some(index);
        }
        let name_row = self.workspace.file_rows.measured_name_row;
        self.render_workspace_virtual_list(total, name_row, theme, cx)
    }

    fn render_workspace_measured_name_row(
        &self,
        depth: usize,
        theme: &Theme,
        editor: &WeakEntity<Editor>,
        cx: &App,
    ) -> AnyElement {
        let row = self.render_workspace_name_row(depth, theme, editor, cx);
        let owner = editor.clone();
        let focus = self
            .workspace
            .name_edit
            .as_ref()
            .map(|edit| edit.focus.clone());
        div()
            .id("workspace-name-row")
            .w_full()
            .child(row)
            .on_prepaint(move |bounds, _, cx| {
                if let Err(error) = owner.update(cx, |editor, cx| {
                    if let Some(edit) = editor.workspace.name_edit.as_mut()
                        && focus.as_ref() == Some(&edit.focus)
                        && bounds.size.height > px(0.0)
                        && edit.row_height != Some(bounds.size.height)
                    {
                        edit.row_height = Some(bounds.size.height);
                        if edit.error.is_some() {
                            edit.revealed_row = None;
                        }
                        cx.notify();
                    }
                }) {
                    eprintln!("测量文件名输入行失败：{error}");
                }
            })
            .into_any_element()
    }

    pub(super) fn navigate_workspace_tree(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if self.workspace.active_tab == WorkspaceTab::Search {
            return self.navigate_workspace_search_results(key, cx);
        }
        if !matches!(key, "up" | "down" | "left" | "right" | "home" | "end") {
            return false;
        }
        enum Movement {
            Toggle(String),
            Select(WorkspaceSelection, usize),
        }
        let movement = {
            let nodes: Vec<(usize, &WorkspaceTreeNode, usize)> = match self.workspace.active_tab {
                WorkspaceTab::Files => self
                    .workspace_files_rows()
                    .into_iter()
                    .enumerate()
                    .filter_map(|(index, row)| match row {
                        WorkspaceTreeRow::Node(node, depth) => Some((index, node, depth)),
                        _ => None,
                    })
                    .collect(),
                WorkspaceTab::Outline => self
                    .workspace_outline_rows()
                    .into_iter()
                    .enumerate()
                    .map(|(index, (node, depth))| (index, node, depth))
                    .collect(),
                WorkspaceTab::Search => return false,
            };
            let selected = nodes.iter().position(|(_, node, _)| {
                node.matches_workspace_selection(self.workspace.selected.as_ref())
            });
            let position = selected.unwrap_or(0);
            let Some((_, current, depth)) = nodes.get(position) else {
                return true;
            };
            let expandable = current.kind_dir() || !current.children.is_empty();
            let expanded = self.workspace.expanded.contains(&current.id);
            let target = match key {
                "home" => Some(0),
                "end" => Some(nodes.len().saturating_sub(1)),
                "up" => Some(position.saturating_sub(1)),
                "down" => Some(if selected.is_none() {
                    0
                } else {
                    (position + 1).min(nodes.len().saturating_sub(1))
                }),
                "left" if expanded && expandable => None,
                "left" => nodes.get(..position).and_then(|before| {
                    before
                        .iter()
                        .rposition(|(_, _, parent_depth)| parent_depth < depth)
                }),
                "right" if !expanded && expandable => None,
                "right" => nodes
                    .get(position + 1)
                    .filter(|(_, _, child_depth)| child_depth > depth)
                    .map(|_| position + 1),
                _ => None,
            };
            if (key == "left" && expanded && expandable)
                || (key == "right" && !expanded && expandable)
            {
                Some(Movement::Toggle(current.id.clone()))
            } else {
                target
                    .and_then(|index| nodes.get(index))
                    .map(|(index, node, _)| Movement::Select(node.workspace_selection(), *index))
            }
        };
        match movement {
            Some(Movement::Toggle(id)) => self.toggle_workspace_node(&id, cx),
            Some(Movement::Select(selection, index)) => {
                self.workspace.selected = Some(selection);
                if let Some(handle) = self.workspace.tree_virtual_scroll.as_ref() {
                    handle.scroll_to_item(index, ScrollStrategy::Nearest);
                }
                cx.notify();
            }
            None => {}
        }
        true
    }

    /// 缓存行变成元素：节点按路径解析回树上的实体，避免行里长期借用整棵树。
    pub(super) fn render_workspace_file_row(
        &self,
        row: &WorkspaceFileRow,
        theme: &Theme,
        editor: &WeakEntity<Editor>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match row.kind {
            WorkspaceFileRowKind::Node => {
                let node = self.workspace_file_row_node(row)?;
                Some(self.render_workspace_node(node, row.depth, theme, editor, cx))
            }
            WorkspaceFileRowKind::NameEdit => Some(self.render_workspace_measured_name_row(
                row.depth, theme, editor, cx,
            )),
            WorkspaceFileRowKind::Loading => {
                let node = self.workspace_file_row_node(row)?;
                let loading = WorkspaceTreeRow::Loading(&node.id, row.depth);
                Some(self.render_workspace_tree_row(&loading, theme, editor, cx))
            }
        }
    }

    /// 摊平出来的一行变成元素。
    pub(crate) fn render_workspace_tree_row(
        &self,
        row: &WorkspaceTreeRow<'_>,
        theme: &Theme,
        editor: &WeakEntity<Editor>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match row {
            WorkspaceTreeRow::Node(node, depth) => {
                self.render_workspace_node(node, *depth, theme, editor, cx)
            }
            WorkspaceTreeRow::NameEdit(depth) => {
                self.render_workspace_measured_name_row(*depth, theme, editor, cx)
            }
            WorkspaceTreeRow::Loading(id, depth) => div()
                .id(("workspace-tree-loading", stable_node_hash(id)))
                .role(Role::ProgressIndicator)
                .aria_label("Loading folder")
                .flex()
                .items_center()
                .w_full()
                .h(px(Self::workspace_node_height(theme)))
                .pl(Self::workspace_tree_indent(*depth))
                .text_size(px(theme.typography.ui_text_size(14.0)))
                .text_color(theme.colors.dialog_muted)
                .child(gpui_kit::component::spinner::Spinner::new().small())
                .into_any_element(),
        }
    }

    pub(crate) fn render_workspace_node(
        &self,
        node: &WorkspaceTreeNode,
        depth: usize,
        theme: &Theme,
        editor: &WeakEntity<Editor>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.workspace.name_edit.as_ref().is_some_and(|edit| {
            matches!(&edit.kind, WorkspaceEditKind::Rename { source, .. }
                if tree_node_path(node) == source.as_path())
        }) {
            return self.render_workspace_measured_name_row(depth, theme, editor, cx);
        }
        let expanded = self.workspace.expanded.contains(&node.id);
        let expandable = node.kind_dir() || !node.children.is_empty();
        let selected = node.matches_workspace_selection(self.workspace.selected.as_ref());
        let hash = stable_node_hash(&node.id);
        let disclosure = if expandable {
            let id = node.id.clone();
            Button::new(("workspace-node-toggle", hash))
                .xsmall()
                .ghost()
                .size_5()
                .p_0()
                .flex_none()
                .tab_stop(false)
                .child(
                    svg()
                        .path(if expanded {
                            "icon/workspace/tree-chevron-down.svg"
                        } else {
                            "icon/workspace/tree-chevron-right.svg"
                        })
                        .size_3p5()
                        .text_color(theme.colors.dialog_muted)
                        .debug_selector(move || format!("workspace-node-chevron-{hash}")),
                )
                .accessibility_label(format!(
                    "{} {}",
                    if expanded { "Collapse" } else { "Expand" },
                    node.label
                ))
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.toggle_workspace_node(&id, cx);
                    editor.focus_workspace_tree(window, cx);
                    cx.stop_propagation();
                }))
                .into_any_element()
        } else {
            div().size_5().flex_none().into_any_element()
        };
        let icon = match &node.kind {
            WorkspaceTreeKind::Directory(_) => Some(Self::render_workspace_folder_icon(theme, expanded, cx)),
            WorkspaceTreeKind::Heading { .. } => None,
            kind => {
                let path = match kind {
                    WorkspaceTreeKind::MarkdownFile(_) => MARKDOWN_ICON,
                    WorkspaceTreeKind::CodeFile(path) | WorkspaceTreeKind::OtherFile(path)
                        if crate::components::Block::has_supported_image_extension(path) =>
                    {
                        IMAGE_ICON
                    }
                    WorkspaceTreeKind::CodeFile(_) => CODE_ICON,
                    _ => GENERIC_FILE_ICON,
                };
                Some(
                    svg()
                        .path(path)
                        .size_4()
                        .flex_none()
                        .text_color(if matches!(kind, WorkspaceTreeKind::MarkdownFile(_)) {
                            theme.colors.dialog_primary_button_bg
                        } else {
                            theme.colors.dialog_muted
                        })
                        .into_any_element(),
                )
            }
        };
        let icon = icon.map(|icon| {
            div()
                .id(("workspace-node-icon", hash))
                .debug_selector(move || format!("workspace-node-icon-{hash}"))
                .mr_1p5()
                .flex_none()
                .child(icon)
        });
        let is_directory = node.kind_dir();
        let git_mark = (!matches!(node.kind, WorkspaceTreeKind::Heading { .. }))
            .then(|| self.git_tree_mark(tree_node_path(node), is_directory))
            .flatten();
        let git_color = git_mark.map(|status| status.color(&theme.git_decoration_colors()));
        let content = div()
            .flex()
            .items_center()
            .w_full()
            .min_w_0()
            .gap_0()
            .pl(Self::workspace_tree_indent(depth))
            .pr_2()
            .child(div().w_5().flex_none().mr_0p5().child(disclosure))
            .children(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(
                        matches!(node.kind, WorkspaceTreeKind::Heading { .. }),
                        |label| {
                            label.text_xs().text_color(if selected {
                                theme.colors.dialog_body
                            } else {
                                theme.colors.dialog_muted
                            })
                        },
                    )
                    .when(
                        !matches!(node.kind, WorkspaceTreeKind::Heading { .. }),
                        |label| {
                            // 行文字自己定字号与颜色：`ListItem` 的默认前景接近纯黑，
                            // 一屏目录压过来太重；字号也不跟 Kit 的 `text_sm` 走。
                            label
                                .text_size(px(theme.typography.ui_text_size(
                                    WORKSPACE_NODE_TEXT_SIZE,
                                )))
                                .text_color(if selected {
                                    theme.colors.dialog_title
                                } else {
                                    theme.colors.dialog_body
                                })
                        },
                    )
                    .when_some(git_color, |label, color| label.text_color(color))
                    .child(node.label.clone()),
            )
            .when_some(
                git_mark.zip(git_color).filter(|_| !is_directory),
                |row, (status, color)| {
                    row.child(
                        div()
                            .debug_selector(move || {
                                format!("workspace-git-status-{}", status.glyph())
                            })
                            .ml_2()
                            .w_4()
                            .flex_none()
                            .text_center()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color)
                            .child(status.glyph()),
                    )
                },
            );
        let click_kind = node.kind.clone();
        let click_id = node.id.clone();
        let context_kind = node.kind.clone();
        let facts = TreeTooltipFacts::from_node(node);
        let mut row = ListItem::new(("workspace-node", hash))
            .debug_selector(move || format!("workspace-node-{hash}"))
            .role(Role::TreeItem)
            .aria_level(depth + 1)
            .aria_selected(selected)
            .accessibility_label(git_mark.map_or_else(|| node.label.clone(), |status| {
                format!("{}, {}", node.label, status.glyph()).into()
            }))
            .when(expandable, |row| row.aria_expanded(expanded))
            .selected(selected)
            .h(px(Self::workspace_node_height(theme)))
            .w_full()
            .py_0()
            .px_0()
            .rounded(cx.theme().radius)
            .when(
                !node.kind_dir()
                    && self.workspace.context_menu.is_none()
                    && self.workspace.name_edit.is_none(),
                |row| {
                    row.tooltip(move |_, cx| {
                        cx.new(|_| WorkspaceTooltip {
                            label: tree_node_tooltip(&facts),
                        })
                        .into()
                    })
                },
            )
            .child(content)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |editor, event: &MouseDownEvent, window, cx| {
                    let selection = match &context_kind {
                        WorkspaceTreeKind::Directory(path) => {
                            Some(WorkspaceSelection::Directory(path.clone()))
                        }
                        WorkspaceTreeKind::MarkdownFile(path)
                        | WorkspaceTreeKind::CodeFile(path)
                        | WorkspaceTreeKind::OtherFile(path) => {
                            Some(WorkspaceSelection::File(path.clone()))
                        }
                        WorkspaceTreeKind::Heading { .. } => None,
                    };
                    editor.open_workspace_context_menu(event.position, selection, cx);
                    editor.focus_workspace_tree(window, cx);
                    cx.stop_propagation();
                }),
            )
            .on_click(cx.listener(move |editor, event: &ClickEvent, window, cx| {
                if !event.standard_click() {
                    return;
                }
                let file_tree = !matches!(click_kind, WorkspaceTreeKind::Heading { .. });
                match &click_kind {
                    WorkspaceTreeKind::Directory(path) => {
                        editor.workspace.selected =
                            Some(WorkspaceSelection::Directory(path.clone()));
                        editor.toggle_workspace_node(&click_id, cx);
                    }
                    WorkspaceTreeKind::MarkdownFile(path)
                    | WorkspaceTreeKind::CodeFile(path)
                    | WorkspaceTreeKind::OtherFile(path) => {
                        editor.open_workspace_file_in_mode(
                            path.clone(),
                            Self::tree_click_open_mode(event),
                            window,
                            cx,
                        );
                    }
                    WorkspaceTreeKind::Heading { line, .. } => {
                        if event.click_count() >= 2 {
                            editor.rename_outline_heading(*line, cx);
                        } else {
                            editor.open_outline_node(click_id.clone(), *line, cx);
                        }
                    }
                }
                if file_tree && event.click_count() < 2 {
                    editor.focus_workspace_tree(window, cx);
                }
            }));
        match &node.kind {
            WorkspaceTreeKind::MarkdownFile(path)
            | WorkspaceTreeKind::CodeFile(path)
            | WorkspaceTreeKind::OtherFile(path) => {
                let path = path.clone();
                row = row.on_drag(
                    EditorFileDrag {
                        from_path: path,
                        source: None,
                    },
                    |drag, _, _, cx| {
                        cx.new(|_| DraggedTabPreview {
                            label: file_label(&drag.from_path).into(),
                        })
                    },
                );
            }
            WorkspaceTreeKind::Directory(path) if self.workspace.root.as_ref() != Some(path) => {
                row = row.on_drag(
                    WorkspaceDirectoryDrag { path: path.clone() },
                    |drag, _, _, cx| {
                        cx.new(|_| DraggedTabPreview {
                            label: file_label(&drag.path).into(),
                        })
                    },
                );
            }
            _ => {}
        }
        let drop_directory = match &node.kind {
            WorkspaceTreeKind::Directory(path) => Some(path.clone()),
            WorkspaceTreeKind::Heading { .. } => None,
            _ => tree_node_path(node).parent().map(Path::to_path_buf),
        };
        if let Some(directory) = drop_directory {
            row = workspace_tree_drop_target(row, directory, editor, Some(theme.colors.selection));
        }
        row.into_any_element()
    }
}
