//! Styled lines measured and cut in terminal cells, and the panel's colours:
//! ANSI-16 indexes, so it follows the terminal theme.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use zen_inbox::text;

pub type L = Line<'static>;

/// Text wraps no narrower than this; a thinner pane cuts the lines.
pub const MIN_WIDTH: usize = 10;

pub const PLAIN: Style = Style::new();
pub const CURSOR: Style = fg(5).add_modifier(Modifier::BOLD);
pub const BANNER: Style = fg(3);
pub const SELECTED: Style = fg(0).bg(Color::Indexed(4));
pub const FAINT: Style = Style::new().add_modifier(Modifier::DIM);
pub const BOLD: Style = Style::new().add_modifier(Modifier::BOLD);
pub const OK: Style = fg(2).add_modifier(Modifier::BOLD);
pub const FAIL: Style = fg(1);

pub const fn fg(i: u8) -> Style {
    Style::new().fg(Color::Indexed(i))
}

pub fn cells(s: &str) -> usize {
    s.width()
}

/// `s` in at most `w` cells, ending in "…" when cut.
pub fn clip(s: &str, w: usize) -> String {
    if cells(s) <= w {
        return s.to_owned();
    }
    let mut out = head(s, w.saturating_sub(1)).to_owned();
    if w > 0 {
        out.push('…');
    }
    out
}

/// The longest prefix of `s` within `w` cells.
pub fn head(s: &str, w: usize) -> &str {
    let mut used = 0;
    for (i, g) in s.grapheme_indices(true) {
        used += cells(g);
        if used > w {
            return &s[..i];
        }
    }
    s
}

pub fn line(s: impl Into<String>, st: Style) -> L {
    Line::from(Span::styled(s.into(), st))
}

pub fn raw(s: impl Into<String>) -> L {
    line(s, PLAIN)
}

pub fn lines(v: Vec<String>, st: Style) -> Vec<L> {
    v.into_iter().map(|s| line(s, st)).collect()
}

/// `l` in at most `w` cells, ending in "…" when cut.
pub fn clip_line(l: L, w: usize) -> L {
    if l.width() <= w {
        return l;
    }
    cut_line(l, w.saturating_sub(1), if w > 0 { "…" } else { "" })
}

/// The first `w` cells of `l`, then `tail` in the last kept style.
pub fn cut_line(l: L, w: usize, tail: &str) -> L {
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut left = w;
    for s in l.spans {
        let part = head(&s.content, left).to_owned();
        let whole = part.len() == s.content.len();
        left -= cells(&part);
        out.push(Span::styled(part, s.style));
        if !whole {
            break;
        }
    }
    let st = out.last().map_or(PLAIN, |s| s.style);
    if !tail.is_empty() {
        out.push(Span::styled(tail.to_owned(), st));
    }
    Line::from(out)
}

/// `l` with `st` under its own styles.
pub fn under(mut l: L, st: Style) -> L {
    for s in &mut l.spans {
        s.style = st.patch(s.style);
    }
    l
}

/// `over`, `w` cells wide, in place of the cells of `under` from `x` on.
pub fn overlay(under: L, over: L, x: usize, w: usize) -> L {
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut after: Vec<Span<'static>> = Vec::new();
    let (mut at, mut left) = (0, 0);
    for s in under.spans {
        let st = under.style.patch(s.style);
        let (mut before, mut rest) = (String::new(), String::new());
        for g in s.content.graphemes(true) {
            let end = at + cells(g);
            if end <= x {
                before += g;
                left = end;
            } else if at >= x + w {
                rest += g;
            } else if end > x + w {
                // A wide character cut by the right edge leaves blanks.
                rest += &" ".repeat(end - (x + w));
            }
            at = end;
        }
        out.push(Span::styled(before, st));
        after.push(Span::styled(rest, st));
    }
    out.push(Span::raw(" ".repeat(x.saturating_sub(left))));
    out.extend(over.spans);
    out.extend(after);
    out.retain(|s| !s.content.is_empty());
    Line::from(out)
}

/// `pre` before `l`.
pub fn prefixed(pre: impl Into<String>, st: Style, mut l: L) -> L {
    let pre = pre.into();
    if !pre.is_empty() {
        l.spans.insert(0, Span::styled(pre, st));
    }
    l
}

#[cfg(test)]
pub fn text_of(l: &L) -> String {
    l.spans.iter().map(|s| s.content.as_ref()).collect()
}

fn char_cells(c: char) -> usize {
    c.width().unwrap_or(0)
}

/// Word-wraps with a hanging indent the width of `first`.
pub fn wrap(s: &str, width: usize, first: &str) -> Vec<String> {
    wrap_rest(s, width, first, &" ".repeat(cells(first)))
}

/// Word-wraps with an explicit indent for every line after the first.
pub fn wrap_rest(s: &str, width: usize, first: &str, rest: &str) -> Vec<String> {
    text::wrap(s, width.max(MIN_WIDTH), first, rest, char_cells)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_in_cells() {
        assert_eq!(clip("héllo", 3), "hé…");
        assert_eq!(clip("日本語", 5), "日本…");
        assert_eq!(clip("日本語", 4), "日…");
        assert_eq!(clip("ab", 0), "");
        let l = Line::from(vec![Span::raw("ab"), Span::styled("cdef", FAIL)]);
        let cut = clip_line(l.clone(), 4);
        assert_eq!(text_of(&cut), "abc…");
        assert_eq!(cut.spans.last().map(|s| s.style), Some(FAIL));
        assert_eq!(clip_line(l.clone(), 6), l);
        assert_eq!(text_of(&clip_line(l, 0)), "");
    }

    #[test]
    fn wide_text_wraps_inside_the_width() {
        for w in MIN_WIDTH..30 {
            for l in wrap_rest(&"日本語 text とても長い行です ".repeat(4), w, "a) ", "   ")
            {
                assert!(cells(&l) <= w, "{w}: {l}");
            }
        }
    }
}

#[cfg(test)]
mod overlay_tests {
    use super::*;

    #[test]
    fn wide_and_combining_characters_at_an_edge_keep_the_row_in_place() {
        let over = || raw("[--]");
        let cut = |under: &str| text_of(&overlay(raw(under), over(), 3, 4));
        assert_eq!(cut("abcdefghij"), "abc[--]hij");
        // A wide character across either edge turns into blanks.
        assert_eq!(cut("ab界defghij"), "ab [--]ghij");
        assert_eq!(cut("abcdef界ij"), "abc[--] ij");
        // A mark stays with its letter.
        assert_eq!(cut("abe\u{301}defgh\u{301}i"), "abe\u{301}[--]h\u{301}i");
        // A short row is padded up to the box.
        assert_eq!(cut("a"), "a  [--]");
    }
}
