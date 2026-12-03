mod baseline { use std::ops::Range;
pub(crate) fn fuzzy_subsequence_ranges(line: &str, query: &str) -> Vec<Range<usize>> {
    let query_chars: Vec<char> = query
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .flat_map(|ch| ch.to_lowercase())
        .collect();
    if query_chars.is_empty() || line.is_empty() {
        return Vec::new();
    }
    let positions: Vec<(usize, char)> = line.char_indices().collect();
    let mut ranges = Vec::new();
    for start_index in 0..positions.len() {
        // 起点必须真的命中查询首字符：以前从这里往后扫到能补全子序列就算命中，
        // 区间会从没参与匹配的字符开始。
        let (start_offset, start_char) = positions[start_index];
        let folded_start = start_char.to_lowercase().next().unwrap_or(start_char);
        if folded_start != query_chars[0] {
            continue;
        }
        let mut query_index = 1usize;
        let mut cursor = start_index + 1;
        while cursor < positions.len() && query_index < query_chars.len() {
            let (_, line_char) = positions[cursor];
            let folded = line_char.to_lowercase().next().unwrap_or(line_char);
            if folded == query_chars[query_index] {
                query_index += 1;
            }
            cursor += 1;
        }
        if query_index == query_chars.len() {
            let end = positions
                .get(cursor)
                .map(|(offset, _)| *offset)
                .unwrap_or(line.len());
            ranges.push(start_offset..end);
        }
    }
    ranges
}
}
mod head { use std::ops::Range;
pub(crate) fn fuzzy_subsequence_ranges(line: &str, query: &str) -> Vec<Range<usize>> {
    fuzzy_ranges_up_to(line, query, usize::MAX)
}
fn fuzzy_ranges_up_to(line: &str, query: &str, limit: usize) -> Vec<Range<usize>> {
    let mut runs: Vec<(char, usize)> = Vec::new();
    let mut positions = std::collections::HashMap::<char, Vec<Range<usize>>>::new();
    for required in query.chars().filter(|ch| !ch.is_whitespace()).flat_map(char::to_lowercase) {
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
}
fn measure(f:fn(&str,&str)->Vec<std::ops::Range<usize>>, line:&str, q:&str, count:usize)->u128{
    let start=std::time::Instant::now();for _ in 0..count { std::hint::black_box(f(std::hint::black_box(line),std::hint::black_box(q))); } start.elapsed().as_nanos()/count as u128
}
fn main(){
    let alphabet=['a','B','甲','乙','İ','\u{307}',' '];
    let mut state=17u64;
    for i in 0..40000{
        let mut make=|n:usize| -> String {(0..n).map(|_| {state=state.wrapping_mul(6364136223846793005).wrapping_add(1);alphabet[((state>>32)as usize)%alphabet.len()]}).collect()};
        let s=make(i%20);let q=make(i%7);assert_eq!(baseline::fuzzy_subsequence_ranges(&s,&q),head::fuzzy_subsequence_ranges(&s,&q),"{s} {q}");
    }
    println!("随机新旧区间比对通过 40000 组");
    for (label,s,q,n) in [("短行常见命中","general editor config path".to_owned(),"ed",40000),("短行无命中","general editor config path".to_owned(),"zzz",40000),("交错字符密集","ab".repeat(600),"ababa",80),("同字长行","甲".repeat(4096)+"终","甲终",3),("长行无命中","甲".repeat(4096)+"终","甲乙终",3)]{
        let mut old=vec![];let mut new=vec![];
        for i in 0..7{if i%2==0{old.push(measure(baseline::fuzzy_subsequence_ranges,&s,q,n));new.push(measure(head::fuzzy_subsequence_ranges,&s,q,n));}else{new.push(measure(head::fuzzy_subsequence_ranges,&s,q,n));old.push(measure(baseline::fuzzy_subsequence_ranges,&s,q,n));}}
        println!("{label} {q} old(ns)={old:?} new(ns)={new:?}");
    }
}
