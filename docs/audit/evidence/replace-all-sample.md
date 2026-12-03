# 批量替换的前台调用采样

在指定的隔离测试进程开始 1000 命中后续一轮时，用 macOS `sample <探针进程 PID> 2 1` 采集。采样报告在编辑器测试线程只取得两个栈样本，两个均位于以下前台事务阶段。两个样本不足以用来比较各热点耗时。

```text
Entity::update_in
  App::update_window_erased
    App::flush_effects
      Editor::on_block_event
        Editor::on_block_changed
          Editor::mark_dirty_written_back
            Editor::finish_dirty
              Editor::refresh_document_find_after_edit
                Editor::schedule_workspace_search
                  Editor::sync_document_search_highlights
```

该栈证明批量替换中的块事件仍可以触发正文搜索与高亮刷新。它与 `block_target_for_hit` 的线性查表是两个独立成本。下一轮可在 `replace_all_document_matches` 里区分映射计划、块执行、前台事件排空，并用现有 `document_match_scans` 统计匹配表重建次数。 [正常入口数据](../measurements/debug-workspace.json)
