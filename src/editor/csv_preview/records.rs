use std::ops::Range;

use anyhow::{Context as _, Result, ensure};
use csv::{QuoteStyle, ReaderBuilder, StringRecord, WriterBuilder};
use csv_core::ReadFieldResult;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct CsvCell {
    // 首条记录是表头，与数据行共用源码区间。
    pub(super) record: usize,
    pub(super) column: usize,
}

#[derive(Default)]
pub(super) struct CsvRows {
    pub(super) header: StringRecord,
    pub(super) rows: Vec<StringRecord>,
    pub(super) columns: usize,
    spans: Vec<Range<usize>>,
}

impl CsvRows {
    pub(super) fn parse(source: &str) -> csv::Result<Self> {
        // 编辑中的 CSV 可能暂时不齐列，预览仍需显示每条记录已有的格子。
        let mut reader = ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .from_reader(source.as_bytes());
        let mut parsed = Self::default();
        let mut record = StringRecord::new();
        while reader.read_record(&mut record)? {
            let start = record
                .position()
                .map_or(0, |position| position.byte() as usize);
            let end = reader.position().byte() as usize;
            parsed.columns = parsed.columns.max(record.len());
            if parsed.spans.is_empty() {
                parsed.header = std::mem::take(&mut record);
            } else {
                parsed.rows.push(std::mem::take(&mut record));
            }
            parsed.spans.push(start..end);
        }
        Ok(parsed)
    }

    fn record(&self, index: usize) -> Option<&StringRecord> {
        if index == 0 {
            Some(&self.header)
        } else {
            self.rows.get(index - 1)
        }
    }

    pub(super) fn value(&self, cell: CsvCell) -> Option<&str> {
        let row = self.record(cell.record)?;
        (cell.column < self.columns).then(|| row.get(cell.column).unwrap_or_default())
    }

    pub(super) fn record_span(&self, cell: CsvCell) -> Option<Range<usize>> {
        self.spans.get(cell.record).cloned()
    }

    pub(super) fn replace_cell(
        &self,
        cell: CsvCell,
        source: &str,
        value: &str,
    ) -> Result<(Range<usize>, String)> {
        let record = self.record(cell.record).context("CSV 记录已变化")?;
        let last_column = record.len().checked_sub(1).context("CSV 记录为空")?;
        let column = cell.column.min(last_column);
        let range = field_range(source, column).context("无法定位 CSV 字段的源码区间")?;
        let raw = source.get(range.clone()).context("CSV 字段区间无效")?;
        let quoted = raw.starts_with('"');
        let encoded = if cell.column <= last_column {
            encode_field(value, quoted)?
        } else {
            // 补进缺列前先闭合最后一格，否则原文未闭合的引号会吞掉新增的逗号。
            let mut encoded = encode_field(record.get(last_column).unwrap_or_default(), quoted)?;
            encoded.push_str(&",".repeat(cell.column - last_column));
            encoded.push_str(&encode_field(value, false)?);
            encoded
        };
        Ok((range, encoded))
    }
}

fn field_range(source: &str, column: usize) -> Option<Range<usize>> {
    // csv 的记录位置包含其前面跳过的空行。先让开它们，再用同一个 CSV 状态机量字段边界。
    let record = source.trim_start_matches('\n');
    let mut start = source.len() - record.len();
    let mut decoded = vec![0; record.len().saturating_add(1)];
    let mut parser = csv_core::Reader::new();
    for field in 0..=column {
        let remaining = source.as_bytes().get(start..)?;
        let (result, consumed, _) = parser.read_field(remaining, &mut decoded);
        let end = start + consumed;
        match result {
            ReadFieldResult::Field { record_end } => {
                if field == column {
                    // 非 EOF 返回时，状态机已消费字段分隔符或记录分隔符。
                    return Some(start..end.saturating_sub(usize::from(consumed > 0)));
                }
                if record_end {
                    return None;
                }
                start = end;
            }
            ReadFieldResult::InputEmpty if field == column => {
                let (result, _, _) = parser.read_field(&[], &mut decoded);
                return matches!(result, ReadFieldResult::Field { record_end: true })
                    .then_some(start..end);
            }
            _ => return None,
        }
    }
    None
}

fn encode_field(value: &str, quoted: bool) -> Result<String> {
    let mut writer = WriterBuilder::new()
        .quote_style(if quoted {
            QuoteStyle::Always
        } else {
            QuoteStyle::Necessary
        })
        .from_writer(Vec::new());
    writer.write_record([value])?;
    let bytes = writer.into_inner().map_err(|error| error.into_error())?;
    let mut encoded = String::from_utf8(bytes)?;
    ensure!(encoded.pop() == Some('\n'), "CSV 字段编码缺少记录终止符");
    Ok(encoded)
}
