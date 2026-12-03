use super::*;

/// Match options for workspace/document search, mirroring VS Code's toggles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SearchOptions {
    pub(crate) match_case: bool,
    pub(crate) whole_word: bool,
    pub(crate) use_regex: bool,
    pub(crate) fuzzy: bool,
}

/// 一次搜索的编译结果。匹配本身交给 ripgrep 引擎（`search_engine::CompiledQuery`），
/// 这个类型只保留调用方惯用的「一次喂一行」的接口，并把编译诊断带出来给面板显示。
#[derive(Clone)]
pub(crate) struct SearchMatcher {
    query: String,
    options: SearchOptions,
    /// 编译失败时为 `None`：此时一切搜索都交回空结果，由 `error_message` 说明原因。
    engine: Option<CompiledQuery>,
    error: Option<QueryError>,
}

impl SearchMatcher {
    pub(crate) fn new(query: &str, options: SearchOptions) -> Self {
        let (engine, error) = match CompiledQuery::compile(query, options) {
            Ok(engine) => (Some(engine), None),
            Err(error) => (None, Some(error)),
        };
        Self {
            query: query.to_string(),
            options,
            engine,
            error,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.query.trim().is_empty()
    }

    /// 模式编译失败时引擎给的诊断原文（带出错列的 `^` 定位）。
    /// 调用方把它显示在搜索框下方，而不是继续搜出误导性的结果。
    pub(crate) fn error_message(&self) -> Option<&str> {
        self.error.as_ref().map(|error| error.message.as_str())
    }

    /// 一行内的全部命中字节区间。生产侧已全部改读命中表（find_all_in_text），
    /// 现在只服务阶段 0 的行为快照测试。
    #[cfg(test)]
    pub(crate) fn find_in_line(&self, line: &str) -> Vec<Range<usize>> {
        match self.engine.as_ref() {
            Some(engine) => engine.find_in_line(line),
            None => Vec::new(),
        }
    }

    /// 整段文本里的全部命中（绝对字节区间 + 行号）。编译失败时交回空表。
    /// 与结果列表同一份引擎输出（multi_line 整文匹配）——替换与计数的口径
    /// 必须跟列表一致，跨行正则才不会「列表有命中、替换空手」。
    pub(crate) fn find_all_in_text(&self, source: &str) -> Vec<SearchHit> {
        match self.engine.as_ref() {
            Some(engine) => engine.find_all(source.as_bytes()),
            None => Vec::new(),
        }
    }

    /// 每根含命中的行只留第一个命中，最多 `max_lines` 行，收满引擎就停止读取。
    /// 工作区结果列表的「一行一条」口径走这里（相当于 `rg -m`）。
    pub(crate) fn find_first_line_hits(&self, source: &str, max_lines: usize) -> Vec<SearchHit> {
        match self.engine.as_ref() {
            Some(engine) => engine.find_first_per_line(source.as_bytes(), max_lines),
            None => Vec::new(),
        }
    }

    /// Whether a filename matches (fuzzy subsequence or substring).
    ///
    /// 文件名匹配不是 ripgrep 的活（那是 `-g` 的 glob），所以这仍是自己做的子串
    /// 比较；大小写不敏感那档用标准的 `to_lowercase` 折叠，不再是手写的滑窗。
    pub(crate) fn matches_filename(&self, name: &str) -> bool {
        if self.options.fuzzy && !self.options.use_regex {
            return !fuzzy_ranges_up_to(name, &self.query, 1).is_empty();
        }
        if self.options.match_case {
            name.contains(&self.query)
        } else {
            name.to_lowercase().contains(&self.query.to_lowercase())
        }
    }
}

#[cfg(test)]
thread_local! {
    static FUZZY_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FUZZY_INDEX_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// fzf-style subsequence match: every query char must appear in order
/// (case-insensitive); the returned range spans the first to last consumed
/// char so the hit can be selected on jump.
pub(crate) fn fuzzy_subsequence_ranges(line: &str, query: &str) -> Vec<Range<usize>> {
    fuzzy_ranges_up_to(line, query, usize::MAX)
}

fn fuzzy_ranges_up_to(line: &str, query: &str, limit: usize) -> Vec<Range<usize>> {
    let letters: Vec<_> = query.chars().filter(|ch| !ch.is_whitespace()).flat_map(char::to_lowercase).collect();
    if letters.is_empty() {
        return Vec::new();
    }
    // 短查询只需保留每个后缀在右侧的最近终点，密集的相邻命中无需反复二分。
    const SHORT_QUERY: usize = 8;
    if letters.len() <= SHORT_QUERY && limit == usize::MAX {
        let mut ends = [0; SHORT_QUERY];
        let mut ranges = Vec::new();
        for (offset, character) in line.char_indices().rev() {
            #[cfg(test)]
            FUZZY_STEPS.set(FUZZY_STEPS.get() + 1);
            let folded = character.to_lowercase().next().unwrap_or(character);
            // 从左到右更新，重复字符不能用同一字节补全两个位置。
            for (index, &required) in letters.iter().enumerate() {
                if folded == required {
                    ends[index] = if index + 1 == letters.len() { offset + character.len_utf8() } else { ends[index + 1] };
                    if index == 0 && ends[0] != 0 {
                        ranges.push(offset..ends[0]);
                    }
                }
            }
        }
        ranges.reverse();
        return ranges;
    }
    let mut runs: Vec<(char, usize)> = Vec::new();
    let mut positions = std::collections::HashMap::<char, Vec<Range<usize>>>::new();
    for required in letters {
        if let Some((previous, count)) = runs.last_mut() && required == *previous {
            *count += 1;
        } else {
            runs.push((required, 1));
            positions.entry(required).or_default();
        }
    }
    let Some((&(first, count), rest)) = runs.split_first() else { return Vec::new() };
    for (offset, character) in line.char_indices() {
        #[cfg(test)]
        FUZZY_STEPS.set(FUZZY_STEPS.get() + 1);
        let folded = character.to_lowercase().next().unwrap_or(character);
        if let Some(indices) = positions.get_mut(&folded) {
            indices.push(offset..offset + character.len_utf8());
        }
    }
    let Some(starts) = positions.get(&first) else { return Vec::new() };
    let mut ranges = Vec::new();
    // 同字符连续出现时直接取该游程的最后一项。不同起点可以有同一个终点，
    // 所有重叠结果仍按原文顺序登记。
    for (index, start) in starts.iter().enumerate() {
        let Some(last) = starts.get(index + count - 1) else { break };
        let mut end = last.end;
        for (required, count) in rest {
            let Some(indices) = positions.get(required) else { return ranges };
            let next = indices.partition_point(|candidate| {
                #[cfg(test)]
                FUZZY_INDEX_PROBES.set(FUZZY_INDEX_PROBES.get() + 1);
                candidate.start < end
            });
            let Some(last) = indices.get(next + count - 1) else { return ranges };
            end = last.end;
        }
        ranges.push(start.start..end);
        if ranges.len() == limit { break; }
    }
    ranges
}

/// 工作区搜索的待扫文件（树序）。`searchable` 为 false 的文件（非文本）只
/// 匹配文件名，不读内容。
#[derive(Clone)]
pub(crate) struct WorkspaceSearchFile {
    pub(super) path: PathBuf,
    pub(super) label: String,
    pub(super) searchable: bool,
}

/// 把走盘名单转成待扫文件，供并行分片使用。非文本文件（图片、二进制等）沿用侧栏
/// 树时代的语义：只匹配文件名，不读内容。
// 名单来自 `collect_workspace_files_on_disk`（与侧栏同一套过滤规则），不再从树上
// 收集：树只加载到默认层数，更深一层展开前不在里面。
pub(crate) fn workspace_search_files(root: &Path, files: &[PathBuf]) -> Vec<WorkspaceSearchFile> {
    files
        .iter()
        .map(|path| WorkspaceSearchFile {
            path: path.clone(),
            label: search_file_label(path, root),
            searchable: is_markdown_file(path) || is_code_file(path),
        })
        .collect()
}

pub(crate) fn search_file_label(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

/// 文件内容缓存：上一轮搜过的文件本轮直接走内存，只付一次 stat 的代价校验
/// 是否过期。容量超限时按最久未用驱逐。
const SEARCH_CACHE_MAX_BYTES: usize = 128 * 1024 * 1024;
const SEARCH_CACHE_MAX_FILE_BYTES: u64 = 20_000_000;

pub(crate) struct SearchContentCacheEntry {
    sequence: u128,
    mtime: std::time::SystemTime,
    /// 文件长度：mtime 粒度可能粗到秒，同秒内的改写只能靠长度变
    /// 化发现（两个都同就认了，属于极端情况）。
    len: u64,
    contents: std::sync::Arc<str>,
}

/// 命中不移动条目，同一路径再次写入时获得新的驱逐顺序。
pub(crate) struct SearchContentCache {
    entries: HashMap<PathBuf, SearchContentCacheEntry>,
    order: std::collections::BTreeMap<u128, PathBuf>,
    sequence: u128,
    #[cfg(test)]
    eviction_candidates: usize,
    total_bytes: usize,
    max_bytes: usize,
}

impl SearchContentCache {
    fn new(max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: std::collections::BTreeMap::new(),
            sequence: 0,
            #[cfg(test)]
            eviction_candidates: 0,
            total_bytes: 0,
            max_bytes,
        }
    }

    fn get(&self, path: &Path) -> Option<&SearchContentCacheEntry> {
        self.entries.get(path)
    }

    /// 收下这个条目；超单条预算就拒收，否则按插入序逐出最早的条目直到放得下。
    fn insert(&mut self, path: &Path, mtime: std::time::SystemTime, len: u64, contents: std::sync::Arc<str>) {
        let bytes = contents.len();
        if let Some(previous) = self.entries.remove(path) {
            self.order.remove(&previous.sequence);
            self.total_bytes -= previous.contents.len();
        }
        if bytes > self.max_bytes {
            return;
        }
        // 空文件也占用路径与索引，单靠正文字节预算无法限制这部分。
        const MAX_ENTRIES: usize = 4096;
        while self.total_bytes > self.max_bytes - bytes || self.entries.len() >= MAX_ENTRIES {
            let Some((_, oldest)) = self.order.pop_first() else { break };
            #[cfg(test)]
            { self.eviction_candidates += 1; }
            if let Some(removed) = self.entries.remove(&oldest) {
                self.total_bytes -= removed.contents.len();
            }
        }
        self.sequence += 1;
        self.entries.insert(path.to_owned(), SearchContentCacheEntry {
            mtime, len, contents, sequence: self.sequence,
        });
        self.order.insert(self.sequence, path.to_owned());
        self.total_bytes += bytes;
    }
}

pub(crate) fn search_content_cache() -> &'static std::sync::Mutex<SearchContentCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<SearchContentCache>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        std::sync::Mutex::new(SearchContentCache::new(SEARCH_CACHE_MAX_BYTES))
    })
}

/// 读取文件内容用于搜索：命中缓存（mtime 与长度都没变）零拷贝返回；未命中读盘
/// 一次并入缓存。解码走 `decode_document_bytes`——UTF-8 原样、GB18030 回退、
/// 都不行才 lossy 兜底，与文档缓冲区拿到文本的方式**同一份实现**。
pub(crate) fn cached_file_source(path: &Path) -> Option<std::sync::Arc<str>> {
    let metadata = fs::metadata(path).ok()?;
    let mtime = metadata.modified().ok()?;
    let len = metadata.len();
    if len > SEARCH_CACHE_MAX_FILE_BYTES {
        // 超大文件不进缓存，但仍要读出来搜：搜索与「全部替换」必须看同一批
        // 文件，否则搜索里看不见的命中会被批量替换掉（确认框计数也没有它）。
        // 与执行路径同一条无损判据：不可无损写回的文件两边都不收。
        let bytes = fs::read(path).ok()?;
        let text = crate::editor::encoding::decode_document_bytes_lossless(bytes)?;
        return Some(std::sync::Arc::from(text));
    }

    {
        let cache = search_content_cache();
        let Ok(cache) = cache.lock() else {
            return None;
        };
        if let Some(entry) = cache.get(path) {
            if entry.mtime == mtime && entry.len == len {
                return Some(entry.contents.clone());
            }
        }
    }

    // 读盘不持锁：并行分片时不能让一把缓存锁把所有 worker 串行化。
    let bytes = fs::read(path).ok()?;
    // 与打开文档同一个解码函数。此前这里是 `String::from_utf8(bytes)` 失败就
    // `return None`，整个文件跳过内容搜索——中文 Windows 上的 GBK/GB18030 笔记
    // 因此永远搜不到正文（缺陷 #5）。缓存里存的仍是解码后的 UTF-8 文本，
    // 所以后续的字节偏移一律按解码文本算。
    // 「全部替换」的确认计数与执行都消费这份文本（评审 1b0d669）：必须与
    // 执行的 load_document 同一条无损判据，不可无损写回的文件返回 None。
    let contents: std::sync::Arc<str> = std::sync::Arc::from(
        crate::editor::encoding::decode_document_bytes_lossless(bytes)?,
    );

    if let Ok(mut cache) = search_content_cache().lock() {
        if let Some(existing) = cache.get(path) {
            if existing.mtime == mtime && existing.len == len {
                return Some(existing.contents.clone());
            }
        }
        // 总量记账在缓存内部：超预算就按插入序逐出，直到放得下。单文件上限
        // 20MB 远小于总上限，刚插入的条目不会被自己挤掉。
        cache.insert(path, mtime, len, contents.clone());
    }
    Some(contents)
}

/// AI 文档搜索的一行命中：1 基行号 + 整行文本（不含行终止符）。
pub(crate) struct TextLineHit {
    pub(crate) line: usize,
    pub(crate) content: String,
}

/// AI 工具的多词查询：空白拆出的词按 OR 交给 ripgrep 的固定字符串引擎，
/// 大小写不敏感，词里的正则元字符按字面处理。
pub(crate) struct LiteralTermsQuery {
    engine: CompiledQuery,
}

impl LiteralTermsQuery {
    pub(crate) fn new(terms: &[String]) -> Result<Self, QueryError> {
        Ok(Self {
            engine: CompiledQuery::compile_literals(terms)?,
        })
    }

    pub(crate) fn find_lines(&self, source: &str, max_lines: usize) -> Vec<TextLineHit> {
        self.engine
            .find_first_per_line(source.as_bytes(), max_lines)
            .into_iter()
            .map(|hit| {
                let (start, end) = hit_line_bounds(source, &hit.range);
                let line = hit
                    .line
                    .unwrap_or_else(|| source[..start].matches('\n').count() as u64 + 1);
                TextLineHit {
                    line: line as usize,
                    content: source[start..end].to_string(),
                }
            })
            .collect()
    }
}

/// 并行扫描一批磁盘文件，供 AI 文档搜索的冷路径使用。
///
/// 解码与缓存复用侧栏搜索那一份（`cached_file_source`）：UTF-8/GB18030 回退、
/// 单文件上限与总预算都只有一处判据。`should_stop` 在每篇文章前检查，取消后
/// 不再读后面的文件。
pub(crate) fn search_files_parallel(
    query: &LiteralTermsQuery,
    files: &[(usize, String, PathBuf)],
    should_stop: &(dyn Fn() -> bool + Sync),
) -> Vec<(usize, String, Result<Vec<TextLineHit>, String>)> {
    if files.is_empty() {
        return Vec::new();
    }
    let workers = std::thread::available_parallelism()
        .map(|parallelism| parallelism.get())
        .unwrap_or(4)
        .min(files.len());
    let chunk_size = files.len().div_ceil(workers);
    let (mut outcomes, panicked) = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk in files.chunks(chunk_size) {
            handles.push(scope.spawn(move || {
                let mut results = Vec::with_capacity(chunk.len());
                for (index, id, path) in chunk {
                    if should_stop() {
                        break;
                    }
                    let result = match cached_file_source(path) {
                        Some(source) => Ok(query.find_lines(&source, 50)),
                        None => Err("无法读取文件".to_string()),
                    };
                    results.push((*index, id.clone(), result));
                }
                results
            }));
        }
        let mut outcomes = Vec::new();
        let mut panicked = false;
        for handle in handles {
            match handle.join() {
                Ok(results) => outcomes.extend(results),
                Err(_) => panicked = true,
            }
        }
        (outcomes, panicked)
    });
    if panicked {
        // 分片 panic 不能当成「没有命中」：没交回结果的条目补一条可见错误。
        let seen = outcomes
            .iter()
            .map(|(index, ..)| *index)
            .collect::<std::collections::BTreeSet<_>>();
        for (index, id, _) in files {
            if !seen.contains(index) {
                outcomes.push((*index, id.clone(), Err("搜索线程异常".to_string())));
            }
        }
    }
    outcomes
}

/// 单文件搜索：文件名匹配 +（文本文件的）内容匹配。与旧版逐文件逻辑一致。
pub(crate) fn search_single_file(
    file: &WorkspaceSearchFile,
    matcher: &SearchMatcher,
    limit: usize,
    hits: &mut Vec<WorkspaceSearchHit>,
) {
    if hits.len() >= limit {
        return;
    }
    if matcher.matches_filename(&file.label) {
        hits.push(WorkspaceSearchHit {
            path: file.path.clone(),
            label: file.label.clone(),
            line: None,
            match_range: None,
            source_range: None,
            match_ordinal: None,
            preview: String::new(),
        });
        if hits.len() >= limit {
            return;
        }
    }
    if !file.searchable {
        return;
    }
    let Some(source) = cached_file_source(&file.path) else {
        return;
    };
    // 行切分、字节偏移记账、模式编译与匹配全部交给 ripgrep；这里只把它交回的
    // 「每根含命中行的第一个命中」换算成侧栏一行（行内偏移 + 预览）。
    // `remaining` 是本轮还剩多少条位置：每文件全量收集（此前硬编码 3 条，结果不全），
    // 只受全局 limit 约束——收满引擎就停止读文件剩余部分。
    let remaining = limit - hits.len();
    let file_hits = matcher.find_first_line_hits(&source, remaining);
    for (ordinal, hit) in file_hits.iter().enumerate() {
        let (line_start, line_end) = hit_line_bounds(&source, &hit.range);
        let line_number = hit
            .line
            .unwrap_or_else(|| source[..line_start].matches('\n').count() as u64 + 1);
        hits.push(WorkspaceSearchHit {
            path: file.path.clone(),
            label: file.label.clone(),
            line: Some(line_number as usize),
            match_range: Some(in_line_match_range(&hit.range, line_start, line_end)),
            source_range: None,
            match_ordinal: Some(ordinal),
            preview: source[line_start..line_end].trim().chars().take(140).collect(),
        });
    }
}

/// 工作区搜索：文件名单由调用方给（换根后走盘那份，见
/// `collect_workspace_files_on_disk`），按 CPU 核数分片在后台线程池并行扫描；结果
/// 按分片顺序合并保持顺序稳定。上一轮读过且未变更的文件内容直接命中缓存，不再
/// 逐个重读磁盘。
#[cfg(test)]
pub(crate) async fn search_workspace_files(
    root: &Path,
    paths: &[PathBuf],
    matcher: &SearchMatcher,
    limit: usize,
    background: &gpui::BackgroundExecutor,
) -> Vec<WorkspaceSearchHit> {
    let owner = std::sync::Arc::new(());
    search_workspace_files_while_current(root, paths, matcher, limit, background, std::sync::Arc::downgrade(&owner)).await
}

pub(crate) async fn search_workspace_files_while_current(
    root: &Path,
    paths: &[PathBuf],
    matcher: &SearchMatcher,
    limit: usize,
    background: &gpui::BackgroundExecutor,
    generation: std::sync::Weak<()>,
) -> Vec<WorkspaceSearchHit> {
    if generation.strong_count() == 0 || matcher.is_empty() || limit == 0 || paths.is_empty() {
        return Vec::new();
    }
    let files = workspace_search_files(root, paths);
    let workers = std::thread::available_parallelism()
        .map(|parallelism| parallelism.get())
        .unwrap_or(4)
        .min(files.len());
    let chunk_size = files.len().div_ceil(workers);
    let matcher = std::sync::Arc::new(matcher.clone());
    let mut tasks = Vec::new();
    for chunk in files.chunks(chunk_size) {
        if generation.strong_count() == 0 { break; }
        let generation = generation.clone();
        let chunk = chunk.to_vec();
        let matcher = matcher.clone();
        tasks.push(background.spawn(async move {
            // 分片体是同步扫描，panic 隔离在这里完成（一个分片炸掉只丢自己的
            // 结果，降级为"无结果"而不是拖垮整个搜索）。
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut hits = Vec::new();
                for file in &chunk {
                    if generation.strong_count() == 0 || hits.len() >= limit { break; }
                    search_single_file(file, &matcher, limit, &mut hits);
                }
                hits
            }))
            .unwrap_or_default()
        }));
    }
    let mut hits = Vec::new();
    for task in tasks {
        if hits.len() >= limit {
            break;
        }
        hits.extend(task.await);
    }
    hits.truncate(limit);
    hits
}

/// 扫一遍文档文本并投影成结果列表的行。
///
/// 投影本身是 `document_matches::project_hits_into_rows`——侧栏结果列表走的是
/// 同一份实现，所以这里不可能和命中表算出两样东西。
///
/// 生产侧不再需要它：文档范围的扫描已经并进 `Editor::document_matches` 那张表
/// （调度器直接要表再投影）。留在这里只服务那批把「结果列表」当被测对象的行为
/// 快照与测试。
#[cfg(test)]
pub(crate) fn search_document_source(
    source: &str,
    matcher: &SearchMatcher,
    path: &Path,
    label: &str,
    limit: usize,
) -> Vec<WorkspaceSearchHit> {
    if matcher.is_empty() || limit == 0 {
        return Vec::new();
    }
    project_hits_into_rows(&matcher.find_all_in_text(source), source, path, label, limit)
}

/// Next match at or after `from` (or before, when reversing) across the whole
/// document source, wrapping around once.
///
/// 生产侧不再需要它：文档范围的跳转读命中表按索引取，工作区命中按 ordinal 对位
/// 也读那张表。留在这里只服务阶段 0 那批把它当被测对象的行为快照。
#[cfg(test)]
pub(crate) fn find_document_match_from(
    source: &str,
    matcher: &SearchMatcher,
    from: usize,
    reverse: bool,
) -> Option<Range<usize>> {
    if matcher.is_empty() {
        return None;
    }
    let mut from = from.min(source.len());
    while !source.is_char_boundary(from) {
        from -= 1;
    }

    let mut ranges = Vec::new();
    let mut absolute = 0usize;
    for raw_line in source.split_inclusive('\n') {
        let line = raw_line.strip_suffix('\n').unwrap_or(raw_line);
        for range in matcher.find_in_line(line) {
            ranges.push(absolute + range.start..absolute + range.end);
        }
        absolute += raw_line.len();
    }
    if ranges.is_empty() {
        return None;
    }
    if reverse {
        ranges
            .iter()
            .rev()
            .find(|range| range.start < from)
            .or_else(|| ranges.last())
            .cloned()
    } else {
        ranges
            .iter()
            .find(|range| range.start >= from)
            .or_else(|| ranges.first())
            .cloned()
    }
}

/// Heuristic text detection (same shape as Git's `is_text`): read up to the
/// first 8 KiB and accept it when the read funnel's own sniff judges the
/// prefix losslessly editable — UTF-8, BOM-bearing UTF-16 and GB18030 all
/// qualify, with no NUL byte. A window cut inside a multi-byte character is
/// still a text prefix. Bytes the loader would refuse (binary formats, broken
/// UTF-16, NUL-bearing streams) stay refused here.
pub(crate) fn is_likely_text_file(path: &Path) -> bool {
    use std::io::Read;
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(_) => return false,
    };
    let mut head = [0u8; 8192];
    let mut read = 0usize;
    loop {
        match file.read(&mut head[read..]) {
            Ok(0) => break,
            Ok(n) => {
                read += n;
                if read == head.len() {
                    break;
                }
            }
            Err(_) => return false,
        }
    }
    crate::editor::buffer::is_text_prefix(&head[..read])
}

pub(crate) fn is_code_file(path: &Path) -> bool {
    const CODE_EXTENSIONS: &[&str] = &[
        "c", "cc", "cpp", "cs", "css", "go", "h", "hpp", "html", "java", "js", "json", "jsx", "kt",
        "php", "py", "rb", "rs", "sh", "sql", "swift", "toml", "ts", "tsx", "xml", "yaml", "yml",
        "zsh", "txt", "csv", "log", "ini", "conf", "lock",
    ];

    path.extension().is_some_and(|extension| {
        let extension = extension.to_string_lossy();
        CODE_EXTENSIONS
            .iter()
            .any(|candidate| extension.eq_ignore_ascii_case(candidate))
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn indexed_fuzzy_ranges_agree_with_greedy_matching_for_each_start() {
        for line in ["", "aaa", "aBa巴bA", "甲x甲乙中乙", "İi\u{307} İ", "aBbAaBbAaBbAaBbA"] {
            for query in ["", " a ", "aa", "aaa", "aba", "a巴a", "甲乙", "乙中乙", "İ", "abbaabbaa", "aaaaaaaaa"] {
                let chars: Vec<_> = query.chars().filter(|ch| !ch.is_whitespace())
                    .flat_map(char::to_lowercase).collect();
                let mut expected = Vec::new();
                for (start, first) in line.char_indices() {
                    if first.to_lowercase().next() != chars.first().copied() { continue; }
                    let mut end = start + first.len_utf8();
                    let mut rest = line.get(end..).unwrap().char_indices();
                    let base = end;
                    if chars.iter().skip(1).all(|wanted| {
                        rest.find(|(_, ch)| ch.to_lowercase().next() == Some(*wanted))
                            .map(|(offset, ch)| end = base + offset + ch.len_utf8()).is_some()
                    }) { expected.push(start..end); }
                }
                assert_eq!(super::fuzzy_subsequence_ranges(line, query), expected, "{line} / {query}");
                assert_eq!(super::fuzzy_ranges_up_to(line, query, 1), expected.into_iter().take(1).collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn audit_perf01_dense_fuzzy_hits_keep_overlaps_without_rescanning_the_suffix() {
        let line = format!("{}终", "甲".repeat(4096));
        for (query, matches) in [("甲终", 4096), ("甲甲甲终", 4094)] {
            super::FUZZY_STEPS.set(0);
            super::FUZZY_INDEX_PROBES.set(0);
            let ranges = super::fuzzy_subsequence_ranges(&line, query);
            assert_eq!(ranges.len(), matches);
            assert!(ranges.iter().enumerate().all(|(index, range)|
                range.start == index * "甲".len() && range.end == line.len()));
            assert!(super::FUZZY_STEPS.get() + super::FUZZY_INDEX_PROBES.get() <= 4 * 4097,
                "高密度成功匹配访问了 {} 次字符", super::FUZZY_STEPS.get());
        }
    }

    #[test]
    fn dense_nearby_fuzzy_hits_have_linear_search_work() {
        let line = "ab".repeat(600);
        super::FUZZY_STEPS.set(0);
        super::FUZZY_INDEX_PROBES.set(0);
        let hits = super::fuzzy_subsequence_ranges(&line, "ababa");
        let expected: Vec<_> = (0..=line.len() - 5).step_by(2).map(|start| start..start + 5).collect();
        assert_eq!(hits, expected);
        let visits = super::FUZZY_STEPS.get() + super::FUZZY_INDEX_PROBES.get();
        assert!(visits <= line.len() * 8, "近邻匹配执行了 {visits} 次查找");
    }

    #[test]
    fn audit_failed_fuzzy_subsequence_visits_the_suffix_once() {
        let mut line = "a".repeat(4096);
        line.push('z');
        for query in ["ab", "abz", "za"] {
            super::FUZZY_STEPS.set(0);
            assert!(super::fuzzy_subsequence_ranges(&line, query).is_empty());
            assert!(super::FUZZY_STEPS.get() <= line.len(), "一次失配重复扫描了同一行");
        }
    }

    // 不写 `use super::*`：父模块 glob 了 `gpui::*`，其中的 `test` 属性宏会把内建
    // 的 `#[test]` 顶掉（展开成 gpui 的测试脚手架，直接撞编译递归上限）。
    use super::SearchContentCache;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::SystemTime;

    fn contents(bytes: usize) -> Arc<str> {
        Arc::from("x".repeat(bytes))
    }

    fn path_at(index: usize) -> PathBuf {
        PathBuf::from(format!("/corpus/file-{index}.md"))
    }

    /// 记账自证：`total_bytes` 必须始终等于表内条目字节之和。
    fn accounted(cache: &SearchContentCache) -> usize {
        cache.entries.values().map(|e| e.contents.len()).sum()
    }

    #[test]
    fn eviction_follows_insertion_order_and_keeps_the_byte_accounting_exact() {
        let mut cache = SearchContentCache::new(1_000);
        for index in 0..50 {
            cache.insert(&path_at(index), SystemTime::now(), 1, contents(120));
            assert_eq!(
                cache.total_bytes,
                accounted(&cache),
                "第 {index} 次插入后记账漂了"
            );
            assert!(cache.total_bytes <= 1_000, "超预算");
        }
        // 120 字节一条，预算最多容纳 8 条；最早插入的 42 条必须已被逐出。
        for index in 0..42 {
            assert!(
                cache.get(&path_at(index)).is_none(),
                "{index} 号最早插入，应当已被逐出"
            );
        }
        for index in 42..50 {
            assert!(cache.get(&path_at(index)).is_some(), "{index} 号还该在表里");
        }
    }

    #[test]
    fn rewriting_a_path_reaccounts_instead_of_double_counting() {
        let mut cache = SearchContentCache::new(10_000);
        cache.insert(&path_at(0), SystemTime::now(), 1, contents(4_000));
        cache.insert(&path_at(0), SystemTime::now(), 2, contents(1_000));
        assert_eq!(cache.total_bytes, 1_000, "同一路径覆盖后只按最新那份记账");
        assert_eq!(cache.entries.len(), 1);

        // 队列里那条 4000 字节的旧项此时是陈迹：弹出它对不上当前条目，必须跳过
        // 而不是减出负数。逼它出来。
        cache.insert(&path_at(1), SystemTime::now(), 1, contents(9_500));
        assert_eq!(cache.total_bytes, accounted(&cache));
        assert_eq!(cache.total_bytes, 9_500);
        assert!(cache.get(&path_at(0)).is_none(), "陈迹跳过后仍要逐出真正最早的那份");
    }

    #[test]
    fn a_single_file_bigger_than_the_budget_is_not_cached() {
        let mut cache = SearchContentCache::new(100);
        cache.insert(&path_at(0), SystemTime::now(), 1, contents(101));
        assert!(cache.entries.is_empty());
        assert!(cache.order.is_empty());
        assert_eq!(cache.total_bytes, 0);
    }

    #[test]
    fn audit_search_cache_bounds_versions_and_empty_files() {
        let mut cache = SearchContentCache::new(1024);
        for _ in 0..10_000 {
            cache.insert(&path_at(0), SystemTime::now(), 1, contents(1));
        }
        assert_eq!(cache.order.len(), 1);
        for index in 1..20_000 {
            cache.insert(&path_at(index), SystemTime::now(), 0, contents(0));
        }
        assert!(cache.entries.len() < 20_000);
        assert_eq!(cache.order.len(), cache.entries.len());
    }

    #[test]
    fn eviction_does_not_walk_the_whole_table_on_every_insert() {
        let mut cache = SearchContentCache::new(30_000);
        for index in 0..1200 {
            cache.insert(&path_at(index), SystemTime::now(), 100, contents(100));
        }
        assert_eq!(cache.entries.len(), 300);
        assert_eq!(cache.eviction_candidates, 900);
    }
}

#[cfg(test)]
mod oversized_file_tests {
    use super::cached_file_source;

    /// 超过单文件缓存上限的文件仍要能搜正文（不进缓存）：搜索跳过它而
    /// 「全部替换」照改，是用户看不见的批量改写。
    #[test]
    fn oversized_files_are_still_searchable_without_caching() {
        let path = std::env::temp_dir().join(format!(
            "velora-oversized-search-{}.md",
            uuid::Uuid::new_v4()
        ));
        let mut contents = String::with_capacity(super::SEARCH_CACHE_MAX_FILE_BYTES as usize + 64);
        contents.push_str("开头\n");
        while contents.len() as u64 <= super::SEARCH_CACHE_MAX_FILE_BYTES {
            contents.push_str("填充文本。\n");
        }
        contents.push_str("needle 在后面\n");
        std::fs::write(&path, &contents).expect("write oversized fixture");
        let source = cached_file_source(&path).expect("超大文件也要能读出来搜");
        assert!(
            source.contains("needle"),
            "超大文件的正文没被读出来：搜索会跳过它而全部替换照改"
        );
        let _ = std::fs::remove_file(&path);
    }
}
