use std::ops::Range;

const APOSTROPHES: [char; 7] = [
    '\u{2018}', '\u{2019}', '\u{201A}', '\u{201B}', '\u{2BC}', '\u{B4}', '`',
];

const SUFFIX_WORDS: [&str; 17] = [
    "remaster",
    "remastered",
    "deluxe",
    "bonus",
    "edition",
    "version",
    "remix",
    "remixed",
    "live",
    "mono",
    "stereo",
    "anniversary",
    "expanded",
    "acoustic",
    "instrumental",
    "karaoke",
    "demo",
];

const VERSION_WORDS: [&str; 8] = [
    "reprise",
    "live",
    "remix",
    "remixed",
    "acoustic",
    "instrumental",
    "karaoke",
    "demo",
];

const FEATURING_WORDS: [&str; 3] = ["feat", "ft", "featuring"];

const CREDIT_WORDS: [&str; 6] = ["feat", "ft", "featuring", "with", "and", "vs"];

const PART_WORDS: [&str; 8] = [
    "part", "pt", "volume", "vol", "number", "no", "chapter", "ch",
];

const LEADING_ARTICLES: [&str; 6] = ["the", "a", "an", "le", "la", "les"];

const COMPOSITIONS: [(char, &str, &str); 17] = [
    ('\u{300}', "aeinouwyеи", "àèìǹòùẁỳѐѝ"),
    ('\u{301}', "acegiklmnoprsuwyz", "áćéǵíḱĺḿńóṕŕśúẃýź"),
    ('\u{302}', "aceghijosuwy", "âĉêĝĥîĵôŝûŵŷ"),
    ('\u{303}', "aeinouvy", "ãẽĩñõũṽỹ"),
    ('\u{304}', "aeiouy", "āēīōūȳ"),
    ('\u{306}', "aegiouиу", "ăĕğĭŏŭйў"),
    ('\u{307}', "cegz", "ċėġż"),
    ('\u{308}', "aeiouwxyеі", "äëïöüẅẍÿёї"),
    ('\u{30A}', "au", "åů"),
    ('\u{30B}', "ou", "őű"),
    ('\u{30C}', "acdeghijklnorstuz", "ǎčďěǧȟǐǰǩľňǒřšťǔž"),
    ('\u{30F}', "aeioru", "ȁȅȉȍȑȕ"),
    ('\u{311}', "aeioru", "ȃȇȋȏȓȗ"),
    ('\u{323}', "aeiouy", "ạẹịọụỵ"),
    ('\u{326}', "st", "șț"),
    ('\u{327}', "cdeghklnrst", "çḑȩģḩķļņŗşţ"),
    ('\u{328}', "aeiou", "ąęįǫų"),
];

const MARKS: [(u32, u32); 71] = [
    (0x0300, 0x036F),
    (0x0483, 0x0489),
    (0x0591, 0x05BD),
    (0x05BF, 0x05BF),
    (0x05C1, 0x05C2),
    (0x05C4, 0x05C5),
    (0x05C7, 0x05C7),
    (0x0610, 0x061A),
    (0x064B, 0x065F),
    (0x0670, 0x0670),
    (0x06D6, 0x06DC),
    (0x06DF, 0x06E4),
    (0x06E7, 0x06E8),
    (0x06EA, 0x06ED),
    (0x0900, 0x0903),
    (0x093A, 0x093C),
    (0x093E, 0x094F),
    (0x0951, 0x0957),
    (0x0962, 0x0963),
    (0x0981, 0x0983),
    (0x09BC, 0x09BC),
    (0x09BE, 0x09D7),
    (0x09E2, 0x09E3),
    (0x0A01, 0x0A03),
    (0x0A3C, 0x0A51),
    (0x0A70, 0x0A71),
    (0x0A75, 0x0A75),
    (0x0A81, 0x0A83),
    (0x0ABC, 0x0ABC),
    (0x0ABE, 0x0ACD),
    (0x0AE2, 0x0AE3),
    (0x0B01, 0x0B03),
    (0x0B3C, 0x0B3C),
    (0x0B3E, 0x0B57),
    (0x0B62, 0x0B63),
    (0x0B82, 0x0B82),
    (0x0BBE, 0x0BCD),
    (0x0BD7, 0x0BD7),
    (0x0C00, 0x0C04),
    (0x0C3C, 0x0C3C),
    (0x0C3E, 0x0C56),
    (0x0C62, 0x0C63),
    (0x0C81, 0x0C83),
    (0x0CBC, 0x0CBC),
    (0x0CBE, 0x0CD6),
    (0x0CE2, 0x0CE3),
    (0x0D00, 0x0D03),
    (0x0D3B, 0x0D3C),
    (0x0D3E, 0x0D4D),
    (0x0D57, 0x0D57),
    (0x0D62, 0x0D63),
    (0x0D81, 0x0D83),
    (0x0DCA, 0x0DDF),
    (0x0DF2, 0x0DF3),
    (0x0E31, 0x0E31),
    (0x0E34, 0x0E3A),
    (0x0E47, 0x0E4E),
    (0x0EB1, 0x0EB1),
    (0x0EB4, 0x0EBC),
    (0x0EC8, 0x0ECE),
    (0x0F71, 0x0F84),
    (0x0F8D, 0x0FBC),
    (0x102B, 0x103E),
    (0x17B4, 0x17D3),
    (0x17DD, 0x17DD),
    (0x1AB0, 0x1AFF),
    (0x1DC0, 0x1DFF),
    (0x20D0, 0x20F0),
    (0x302A, 0x302F),
    (0x3099, 0x309A),
    (0xFE20, 0xFE2F),
];

fn is_mark(c: char) -> bool {
    let code = u32::from(c);
    MARKS
        .iter()
        .any(|&(first, last)| (first..=last).contains(&code))
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() && !is_mark(c)
}

fn compatible(c: char) -> String {
    let plain = match c {
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(u32::from(c) - 0xFEE0).unwrap_or(c),
        '¹' => '1',
        '²' => '2',
        '³' => '3',
        'ﬀ' => return "ff".into(),
        'ﬁ' => return "fi".into(),
        'ﬂ' => return "fl".into(),
        'ﬃ' => return "ffi".into(),
        'ﬄ' => return "ffl".into(),
        'ﬅ' | 'ﬆ' => return "st".into(),
        _ => c,
    };
    plain.to_string()
}

fn composed(base: char, mark: char) -> Option<char> {
    let (_, bases, results) = COMPOSITIONS.iter().find(|(m, _, _)| *m == mark)?;
    let index = bases.chars().position(|c| c == base)?;
    results.chars().nth(index)
}

fn compose(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match out.chars().next_back().and_then(|base| composed(base, c)) {
            Some(joined) => {
                out.pop();
                out.push(joined);
            }
            None => out.push(c),
        }
    }
    out
}

pub(crate) fn fold(text: &str) -> String {
    let plain: String = text
        .chars()
        .map(|c| if APOSTROPHES.contains(&c) { '\'' } else { c })
        .map(compatible)
        .collect();
    compose(&plain.to_lowercase())
}

pub(crate) fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn clean(text: &str) -> String {
    let kept: String = text
        .chars()
        .filter(|&c| {
            c.is_alphanumeric() || is_mark(c) || c.is_whitespace() || c == '_' || c == '\''
        })
        .collect();
    let cleaned = collapse(&kept);
    if cleaned.chars().any(is_word) {
        cleaned
    } else {
        String::new()
    }
}

fn word_ranges(text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = None;
    for (index, c) in text.char_indices() {
        if is_word(c) {
            start.get_or_insert(index);
        } else if let Some(first) = start.take() {
            ranges.push(first..index);
        }
    }
    if let Some(first) = start {
        ranges.push(first..text.len());
    }
    ranges
}

fn has_word(text: &str, list: &[&str]) -> bool {
    word_ranges(text)
        .into_iter()
        .any(|range| list.contains(&&text[range]))
}

fn has_suffix_word(text: &str) -> bool {
    let lower = text.to_lowercase();
    if has_word(&lower, &SUFFIX_WORDS) {
        return true;
    }
    word_ranges(&lower).windows(2).any(|pair| {
        &lower[pair[0].clone()] == "re"
            && &lower[pair[0].end..pair[1].start] == "-"
            && matches!(&lower[pair[1].clone()], "master" | "mastered")
    })
}

fn strip_roman_group<'a>(text: &'a str, nine: &str, four: &str, five: char, one: char) -> &'a str {
    if let Some(rest) = text.strip_prefix(nine).or_else(|| text.strip_prefix(four)) {
        return rest;
    }
    let mut rest = text.strip_prefix(five).unwrap_or(text);
    for _ in 0..3 {
        rest = rest.strip_prefix(one).unwrap_or(rest);
    }
    rest
}

fn is_roman(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let mut rest = text;
    for _ in 0..3 {
        rest = rest.strip_prefix('m').unwrap_or(rest);
    }
    rest = strip_roman_group(rest, "cm", "cd", 'd', 'c');
    rest = strip_roman_group(rest, "xc", "xl", 'l', 'x');
    rest = strip_roman_group(rest, "ix", "iv", 'v', 'i');
    rest.is_empty()
}

fn is_numbered_part(text: &str) -> bool {
    let lower = text.to_lowercase();
    let trimmed = lower.trim();
    PART_WORDS.iter().any(|word| {
        trimmed.strip_prefix(word).is_some_and(|rest| {
            let number = rest.strip_prefix('.').unwrap_or(rest).trim_start();
            is_roman(number) || (!number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
        })
    })
}

fn next_bracket(text: &str) -> Option<Range<usize>> {
    text.char_indices().find_map(|(start, c)| {
        let close = match c {
            '(' => ')',
            '[' => ']',
            _ => return None,
        };
        let length = text[start + 1..].find(close)?;
        Some(start..start + length + 2)
    })
}

pub(crate) fn replace_brackets(
    text: &str,
    mut replace: impl FnMut(&str, &str) -> String,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(range) = next_bracket(rest) {
        let all = &rest[range.clone()];
        out.push_str(&rest[..range.start]);
        out.push_str(&replace(all, &all[1..all.len() - 1]));
        rest = &rest[range.end..];
    }
    out.push_str(rest);
    out
}

fn dashes(text: &str) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    let mut floor = 0;
    for (index, c) in text.char_indices() {
        if !matches!(c, '-' | '\u{2013}' | '\u{2014}') {
            continue;
        }
        let end = index + c.len_utf8();
        let start = floor + text[floor..index].trim_end().len();
        let after = text.len() - text[end..].trim_start().len();
        if start < index || after > end {
            found.push(start..after);
            floor = after;
        }
    }
    found
}

fn split_dashes(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut from = 0;
    for dash in dashes(text) {
        parts.push(&text[from..dash.start]);
        from = dash.end;
    }
    parts.push(&text[from..]);
    parts
}

struct SplitTitle {
    base: String,
    qualifiers: Vec<String>,
}

fn split_title(title: &str) -> SplitTitle {
    let mut qualifiers = Vec::new();
    let bare = replace_brackets(title, |all, inner| {
        if is_numbered_part(inner) {
            return format!(" {all} ");
        }
        qualifiers.push(inner.to_string());
        " ".into()
    });
    for dash in dashes(&bare) {
        let suffixes = split_dashes(&bare[dash.end..]);
        if suffixes.first().is_some_and(|s| has_suffix_word(s)) {
            qualifiers.extend(suffixes.iter().map(|s| s.to_string()));
            return SplitTitle {
                base: bare[..dash.start].to_string(),
                qualifiers,
            };
        }
    }
    SplitTitle {
        base: bare,
        qualifiers,
    }
}

pub fn normalize(text: &str) -> String {
    clean(&split_title(&fold(text)).base)
}

pub(crate) fn search_title(title: &str) -> String {
    collapse(&split_title(title).base)
}

fn is_featuring(qualifier: &str) -> bool {
    let trimmed = qualifier.trim_start();
    word_ranges(trimmed)
        .first()
        .is_some_and(|range| range.start == 0 && FEATURING_WORDS.contains(&&trimmed[range.clone()]))
}

fn skip_space(text: &str) -> Option<&str> {
    let rest = text.trim_start();
    (rest.len() < text.len()).then_some(rest)
}

fn skip_year(text: &str) -> Option<&str> {
    let digits = text.bytes().take(4).filter(u8::is_ascii_digit).count();
    (digits == 4).then(|| &text[4..])
}

fn after_remaster(text: &str) -> Option<&str> {
    let mut rest = skip_year(text).and_then(skip_space).unwrap_or(text);
    if let Some(digital) = rest.strip_prefix("digital") {
        let digital = digital.strip_prefix("ly").unwrap_or(digital);
        rest = skip_space(digital).unwrap_or(rest);
    }
    let rest = rest.strip_prefix("re")?;
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    let rest = rest.strip_prefix("master")?;
    let rest = rest.strip_prefix("ed").unwrap_or(rest);
    Some(skip_space(rest).and_then(skip_year).unwrap_or(rest))
}

fn remove_remaster(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        match after_remaster(rest) {
            Some(after) => {
                out.push(' ');
                rest = after;
            }
            None => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out
}

pub fn version_key(title: &str) -> String {
    let mut words: Vec<String> = split_title(&fold(title))
        .qualifiers
        .iter()
        .filter(|q| !is_featuring(q) && has_word(q, &VERSION_WORDS))
        .flat_map(|q| {
            clean(&remove_remaster(q).replace(['/', ',', ';'], " "))
                .split(' ')
                .map(|w| if w == "remixed" { "remix" } else { w }.to_string())
                .collect::<Vec<_>>()
        })
        .filter(|w| !w.is_empty() && w != "version")
        .collect();
    words.sort();
    words.dedup();
    words.join(" ")
}

pub fn normalize_isrc(isrc: &str) -> String {
    isrc.replace('-', "").trim().to_uppercase()
}

pub(crate) fn without_article(mut words: Vec<String>) -> Vec<String> {
    if words.len() > 1 && LEADING_ARTICLES.contains(&words[0].as_str()) {
        words.remove(0);
    }
    words
}

pub(crate) fn contains_run(longer: &[String], shorter: &[String]) -> bool {
    !shorter.is_empty() && longer.windows(shorter.len()).any(|w| w == shorter)
}

pub(crate) fn artist_name(artist: &str) -> String {
    clean(&fold(artist))
}

fn credit_separator(text: &str, index: usize) -> Option<usize> {
    let rest = &text[index..];
    let mut chars = rest.chars();
    let first = chars.next()?;
    if ",;&()[]•·|、".contains(first) {
        return Some(first.len_utf8());
    }
    if first.is_whitespace() {
        let middle = chars.next()?;
        let last = chars.next()?;
        return ("/+x×".contains(middle) && last.is_whitespace())
            .then(|| first.len_utf8() + middle.len_utf8() + last.len_utf8());
    }
    if text[..index].chars().next_back().is_some_and(is_word) {
        return None;
    }
    let length = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
    CREDIT_WORDS
        .contains(&&rest[..length])
        .then(|| length + usize::from(rest[length..].starts_with('.')))
}

fn credit_names(artist: &str) -> Vec<String> {
    let folded = fold(artist);
    let mut parts = Vec::new();
    let mut from = 0;
    let mut index = 0;
    while let Some(c) = folded[index..].chars().next() {
        match credit_separator(&folded, index) {
            Some(length) => {
                parts.push(&folded[from..index]);
                index += length;
                from = index;
            }
            None => index += c.len_utf8(),
        }
    }
    parts.push(&folded[from..]);
    parts
        .into_iter()
        .map(clean)
        .filter(|name| !name.is_empty())
        .collect()
}

fn same_artist(a: &str, b: &str) -> bool {
    let left = artist_name(a);
    let right = artist_name(b);
    if left.is_empty() || right.is_empty() {
        return false;
    }
    if left == right {
        return true;
    }
    let left_names = credit_names(a);
    let right_names = credit_names(b);
    contains_run(&left_names, &right_names) || contains_run(&right_names, &left_names)
}

pub fn artist_overlap(a: &[String], b: &str) -> bool {
    a.iter().any(|artist| same_artist(artist, b))
}
