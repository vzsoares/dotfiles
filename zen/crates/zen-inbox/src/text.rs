//! The Python string behaviour zen-inbox's output keeps (its Go pyfmt package).

use std::sync::LazyLock;

use super::print_ranges::PRINT_RANGES;

/// Python's `str.isspace` for one code point.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

pub fn rstrip(s: &str) -> &str {
    s.trim_end_matches(is_space)
}

/// Whether `s.strip()` is empty.
pub fn blank(s: &str) -> bool {
    strip(s).is_empty()
}

/// `text` up to `width` code points, ending in "…" when cut.
pub fn clip(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(width.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Drops inline markdown markers (code ticks, bold, italic, strike, link
/// targets) for one-line rows; the text inside stays.
pub fn plain(s: &str) -> String {
    static MARKS: LazyLock<Vec<(regex::Regex, &str)>> = LazyLock::new(|| {
        [
            (r"`+([^`]+)`+", "$1"),
            (r"!?\[([^\]]*)\]\([^)]*\)", "$1"),
            (r"\*\*([^*\s](?:[^*]*[^*\s])?)\*\*", "$1"),
            (r"~~([^~\s](?:[^~]*[^~\s])?)~~", "$1"),
            (r"(^|[^*\w])\*([^*\s](?:[^*]*[^*\s])?)\*", "$1$2"),
        ]
        .into_iter()
        .map(|(p, r)| (regex::Regex::new(p).expect("valid regex"), r))
        .collect()
    });
    if !s.contains(['`', '[', '*', '~']) {
        return s.to_owned();
    }
    MARKS.iter().fold(s.to_owned(), |s, (re, r)| {
        re.replace_all(&s, *r).into_owned()
    })
}

/// Word-wraps each paragraph at `width` with `first` before the first line
/// and `rest` before the others; a word longer than a line is split. `cells`
/// is a character's width.
pub fn wrap(
    text: &str,
    width: usize,
    first: &str,
    rest: &str,
    cells: fn(char) -> usize,
) -> Vec<String> {
    let measure = |c: &[char]| c.iter().map(|c| cells(*c)).sum::<usize>();
    let mut result = Vec::new();
    let normalized = text.replace("\r\n", "\n");
    let mut paragraphs: Vec<&str> = normalized
        .split_terminator([
            '\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}',
        ])
        .collect();
    if paragraphs.is_empty() {
        paragraphs.push("");
    }
    for paragraph in paragraphs {
        let mut expanded = Vec::new();
        for c in paragraph.chars() {
            if c == '\t' {
                expanded.extend(std::iter::repeat_n(' ', 8 - expanded.len() % 8));
            } else {
                expanded.push(c);
            }
        }
        let mut chunks: std::collections::VecDeque<Vec<char>> = std::collections::VecDeque::new();
        for c in expanded {
            if let Some(last) = chunks
                .back_mut()
                .filter(|last| (last[0] == ' ') == (c == ' '))
            {
                last.push(c);
            } else {
                chunks.push_back(vec![c]);
            }
        }
        let before = result.len();
        let initial = if result.is_empty() { first } else { rest };
        while !chunks.is_empty() {
            let indent = if result.len() == before {
                initial
            } else {
                rest
            };
            let room = width.saturating_sub(indent.chars().map(cells).sum()).max(1);
            if result.len() > before
                && chunks
                    .front()
                    .is_some_and(|c| c.iter().all(|x| is_space(*x)))
            {
                chunks.pop_front();
            }
            let mut line: Vec<Vec<char>> = Vec::new();
            let mut len = 0;
            while chunks.front().is_some_and(|c| len + measure(c) <= room) {
                let chunk = chunks.pop_front().expect("front exists");
                len += measure(&chunk);
                line.push(chunk);
            }
            if let Some(chunk) = chunks.front_mut().filter(|c| measure(c) > room) {
                let mut n = 0;
                while n < chunk.len() && len + cells(chunk[n]) <= room {
                    len += cells(chunk[n]);
                    n += 1;
                }
                // A character wider than the whole line still goes on one.
                n = n.max(usize::from(line.is_empty()));
                if n > 0 {
                    line.push(chunk.drain(..n).collect());
                }
            }
            if line.last().is_some_and(|c| c.iter().all(|x| is_space(*x))) {
                line.pop();
            }
            if !line.is_empty() {
                result.push(format!(
                    "{indent}{}",
                    line.into_iter().flatten().collect::<String>()
                ));
            }
        }
        if result.len() == before {
            result.push(rstrip(initial).into());
        }
    }
    result
}

/// Go's `unicode.IsPrint`: letters, marks, numbers, punctuation, symbols and
/// ASCII space.
pub fn is_print(c: char) -> bool {
    let u = u32::from(c);
    let after = PRINT_RANGES.partition_point(|r| r.0 <= u);
    after > 0 && u <= PRINT_RANGES[after - 1].1
}

/// Python's `repr()` of a str.
pub fn repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in s.chars() {
        let u = c as u32;
        match c {
            _ if c == quote || c == '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ if u < 0x20 || u == 0x7f => out.push_str(&format!("\\x{u:02x}")),
            _ if u < 0x7f || is_print(c) => out.push(c),
            _ if u < 0x100 => out.push_str(&format!("\\x{u:02x}")),
            _ if u < 0x10000 => out.push_str(&format!("\\u{u:04x}")),
            _ => out.push_str(&format!("\\U{u:08x}")),
        }
    }
    out.push(quote);
    out
}

/// `s` up to its first newline, cut to `n` code points with an ellipsis.
pub fn first_line(s: &str, n: usize) -> String {
    let line = s.split('\n').next().unwrap_or_default();
    clip(line, n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repr_like_python() {
        assert_eq!(repr("it's"), "\"it's\"");
        assert_eq!(
            repr("a\tb\u{7f}é\u{a0}\u{2028}😀"),
            "'a\\tb\\x7fé\\xa0\\u2028😀'"
        );
        assert_eq!(repr("\u{e000}\u{10ffff}"), "'\\ue000\\U0010ffff'");
    }

    #[test]
    fn blank_clip_print() {
        assert!(blank(" \u{1c}\t\u{3000}"));
        assert!(!blank(" x "));
        assert_eq!(clip("héllo", 3), "hé…");
        assert_eq!(clip("hé", 2), "hé");
        assert_eq!(first_line("abc\ndef", 60), "abc");
        assert!(is_print('é') && is_print('😀') && is_print(' '));
        assert!(!is_print('\u{2028}') && !is_print('\u{a0}') && !is_print('\u{200b}'));
    }

    #[test]
    fn is_print_is_gos_table() {
        let ordered = PRINT_RANGES.windows(2).all(|w| w[0].1 + 1 < w[1].0);
        assert!(ordered && PRINT_RANGES.iter().all(|r| r.0 <= r.1));
        // Go's count of printable code points.
        let all = '\0'..=char::MAX;
        assert_eq!(all.filter(|c| is_print(*c)).count(), 148_998);
        for c in [
            '\0',
            '\u{7f}',
            '\u{378}',
            '\u{110bd}',
            '\u{13430}',
            '\u{1bca0}',
            '\u{1d173}',
            '\u{e0001}',
            '\u{10ffff}',
        ] {
            assert!(!is_print(c), "{c:?}");
        }
        for c in [
            '~',
            '\u{a1}',
            '\u{377}',
            '\u{37a}',
            '\u{323af}',
            '\u{e0100}',
            '\u{e01ef}',
        ] {
            assert!(is_print(c), "{c:?}");
        }
    }
}
