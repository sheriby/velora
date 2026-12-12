//! 搜索匹配层：ripgrep 本体的库化封装（进程内调用，不起 `rg` 子进程）。
//!
//! 搜索按全文字节区间迭代，命中起点之前的 LF 决定行号。ripgrep 的
//! `SinkMatch` 可能合并连续匹配行，整段只给一个起始行号；截下来重搜还会
//! 把片段边界当成文档边界，给正则添加并不存在的零宽命中。
//! `find_iter` 对零宽命中按字节步进，所有出口都要守住 UTF-8 字符边界。

use std::ops::Range;
use std::sync::Arc;

use grep_matcher::Matcher;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::LineIter;

use super::{SearchOptions, first_fuzzy_range, fuzzy_subsequence_ranges};

/// 只有整串空白才算空查询。首尾空白可能是用户要替换的原文或正则的一部分。
pub(crate) fn is_blank_search_query(query: &str) -> bool {
    query.trim().is_empty()
}

/// 一次命中：在整段文本里的绝对字节区间，加上它起始所在的那一行（1 基）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SearchHit {
    pub(crate) range: Range<usize>,
    pub(crate) line: Option<u64>,
}

/// 模式编译失败。`message` 是 ripgrep 的原始诊断，带 `^` 指出出错列，
/// 直接进搜索面板给用户看。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QueryError {
    pub(crate) message: String,
}

/// 编译好的查询。`matcher` 为空只有两种情况：查询为空（或全空白），
/// 以及模糊模式——模糊不是 ripgrep 的能力，仍走 `fuzzy_subsequence_ranges`。
#[derive(Clone)]
pub(crate) struct CompiledQuery {
    query: String,
    matcher: Option<Arc<RegexMatcher>>,
}

impl CompiledQuery {
    /// 编译查询。非法正则**不再**静默退化成字面量搜索，而是返回诊断，
    /// 由调用方显示给用户并停止搜索。
    pub(crate) fn compile(query: &str, options: SearchOptions) -> Result<Self, QueryError> {
        let fuzzy = options.fuzzy && !options.use_regex;
        let matcher = if is_blank_search_query(query) || fuzzy {
            None
        } else {
            Some(Arc::new(build_matcher(query, options)?))
        };
        Ok(Self {
            query: query.to_string(),
            matcher,
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        is_blank_search_query(&self.query)
    }

    /// 整段文本里的全部命中，按出现顺序。`haystack` 必须是 UTF-8 字节
    /// （调用方交的都是 `str::as_bytes()`）。
    pub(crate) fn find_all(&self, haystack: &[u8]) -> Vec<SearchHit> {
        self.find_hits(haystack, None)
    }

    /// 工作区列表每行只收第一条，按起始行计数，收满就停。
    pub(crate) fn find_first_per_line(&self, haystack: &[u8], max_lines: usize) -> Vec<SearchHit> {
        self.find_hits(haystack, Some(max_lines))
    }

    fn find_hits(&self, haystack: &[u8], max_lines: Option<usize>) -> Vec<SearchHit> {
        if self.is_empty() || haystack.is_empty() || max_lines == Some(0) {
            return Vec::new();
        }
        let Some(matcher) = self.matcher.as_ref() else {
            return Self::fuzzy_hits(haystack, &self.query, max_lines);
        };

        let mut hits: Vec<SearchHit> = Vec::new();
        let mut line = 1;
        let mut previous_start = 0;
        let result = matcher.find_iter(haystack, |matched| {
            let range = matched.start()..matched.end();
            if !Self::is_on_char_boundary(haystack, &range) {
                return true;
            }
            // 只数相邻起点之间的换行，跨行命中本身包含的换行归到下一次计数。
            if let Some(prefix) = haystack.get(previous_start..range.start) {
                line += memchr::memchr_iter(b'\n', prefix).count() as u64;
            }
            previous_start = range.start;
            if max_lines.is_some() && hits.last().is_some_and(|hit| hit.line == Some(line)) {
                return true;
            }
            hits.push(SearchHit { range, line: Some(line) });
            max_lines != Some(hits.len())
        });
        if result.is_err() {
            eprintln!("搜索引擎无法完成匹配");
        }
        hits
    }

    /// 把「每行可能有好几个命中」的表压成「每行只留第一个」，取满 `max_lines` 行为止。
    #[cfg(test)]
    pub(crate) fn first_hit_per_line(hits: Vec<SearchHit>, max_lines: usize) -> Vec<SearchHit> {
        let mut out = Vec::with_capacity(max_lines.min(hits.len()));
        let mut last_line: Option<u64> = None;
        for hit in hits {
            if out.len() >= max_lines {
                break;
            }
            let Some(line) = hit.line else {
                out.push(hit);
                continue;
            };
            if Some(line) == last_line {
                continue;
            }
            last_line = Some(line);
            out.push(hit);
        }
        out
    }

    /// 单行里的命中区间。生产消费方已改走 find_all/命中表，现在只服务
    /// SearchMatcher::find_in_line 的行为快照测试。
    #[cfg(test)]
    pub(crate) fn find_in_line(&self, line: &str) -> Vec<Range<usize>> {
        self.find_all(line.as_bytes())
            .into_iter()
            .map(|hit| hit.range)
            .collect()
    }

    /// 模糊模式：逐行找子序列，区间偏移换成整段文本里的绝对位置。
    fn fuzzy_hits(haystack: &[u8], query: &str, max_lines: Option<usize>) -> Vec<SearchHit> {
        let mut hits = Vec::new();
        let mut absolute = 0usize;
        for (index, raw_line) in LineIter::new(b'\n', haystack).enumerate() {
            let Ok(text) = std::str::from_utf8(raw_line) else {
                return Vec::new();
            };
            let line = text.strip_suffix('\n').unwrap_or(text);
            let ranges = match max_lines {
                Some(_) => first_fuzzy_range(line, query).into_iter().collect(),
                None => fuzzy_subsequence_ranges(line, query),
            };
            for range in ranges {
                // 子序列匹配天生不切字符，但和引擎那条出口规矩保持一致，一律核对。
                let absolute_range = (absolute + range.start)..(absolute + range.end);
                if !CompiledQuery::is_on_char_boundary(haystack, &absolute_range) {
                    continue;
                }
                // 出口 normalize：起点升序生成时只与上一条留用项比一次，
                // 被它整段盖住的（`ab` 对 `aab` 同时给 0..3 与 1..3）不进表——
                // 「从后往前替换」的前提靠它成立。
                if hits
                    .last()
                    .is_some_and(|last: &SearchHit| {
                        absolute_range.start >= last.range.start
                            && absolute_range.end <= last.range.end
                    })
                {
                    continue;
                }
                hits.push(SearchHit {
                    range: absolute_range,
                    line: Some(index as u64 + 1),
                });
                if max_lines == Some(hits.len()) {
                    return hits;
                }
            }
            absolute += raw_line.len();
        }
        hits
    }

    /// 硬闸门：零宽命中可能落在多字节字符内部，出口一律滤掉。
    fn is_on_char_boundary(haystack: &[u8], range: &Range<usize>) -> bool {
        range.start <= haystack.len()
            && range.end <= haystack.len()
            && is_char_boundary(haystack, range.start)
            && is_char_boundary(haystack, range.end)
    }
}

/// 字节切片上的 `str::is_char_boundary`：越界处之后是 UTF-8 的**延续字节**
/// （`0b10xx_xxxx`）就不在字符边界上；文本末尾算边界。
fn is_char_boundary(haystack: &[u8], at: usize) -> bool {
    match haystack.get(at) {
        Some(byte) => byte & 0xC0 != 0x80,
        None => true,
    }
}

/// 把模式组合交给引擎：大小写、字面量、单词边界三档与 ripgrep CLI 的
/// `--ignore-case` / `--fixed-strings` / `--word-regexp` 一一对应，
/// 跨行档（`-U`）在正则模式下打开。
fn build_matcher(query: &str, options: SearchOptions) -> Result<RegexMatcher, QueryError> {
    let mut builder = RegexMatcherBuilder::new();
    builder.case_insensitive(!options.match_case);
    if !options.use_regex {
        builder.fixed_strings(true);
    }
    if options.whole_word {
        builder.word(true);
    }
    if options.use_regex {
        // 与 ripgrep 的 `-U/--multiline` 同一档：模式里写了 `\n`、`[\s\S]` 或开了
        // `(?s)` 才真会跨行，`.*` 之类默认仍然不跨过换行（`.` 不匹配 `\n`）。
        // 字面量模式的输入框是单行的，装了也没有模式能跨行，所以只在正则下打开。
        builder.multi_line(true);
    }
    builder
        .build(query)
        .map_err(|error| QueryError { message: error.to_string() })
}
