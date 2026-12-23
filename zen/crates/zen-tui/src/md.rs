//! Agent text as markdown for the panel: ANSI-16 colours, every line within
//! the asked width, and fenced blocks that y copies as written.

use std::cell::RefCell;
use std::collections::HashMap;

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;

use crate::line::{BOLD, L, PLAIN, cells, clip_line, fg, line, prefixed, under};

/// Names one rendered field: a question, context or option at a revision, a
/// note, a brief.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub id: String,
    pub rev: i64,
    pub field: String,
    pub width: usize,
}

impl Key {
    pub fn new(id: impl Into<String>, rev: i64, field: impl Into<String>) -> Self {
        Key {
            id: id.into(),
            rev,
            field: field.into(),
            width: 0,
        }
    }
}

/// One rendered line; a caller leaves its own gutter off a code line.
#[derive(Clone, Debug, PartialEq)]
pub struct MdLine {
    pub line: L,
    pub code: bool,
}

/// The cache is cleared when full, the block sources with it.
const MAX_ENTRIES: usize = 512;

/// A copy label is a span holding a block id between these, numbered once the
/// screen's order is known.
const MARK_OPEN: char = '\u{e002}';
const MARK_CLOSE: char = '\u{e003}';

const HEADING: Style = fg(5).add_modifier(Modifier::BOLD);
const CODE: Style = fg(6).bg(Color::Indexed(8));
const LINK: Style = fg(8).add_modifier(Modifier::UNDERLINED);
const LINK_TEXT: Style = fg(4)
    .add_modifier(Modifier::BOLD)
    .add_modifier(Modifier::UNDERLINED);
const ITALIC: Style = Style::new().add_modifier(Modifier::ITALIC);

#[derive(Default)]
struct State {
    cache: HashMap<Key, (String, Vec<MdLine>)>,
    /// The code blocks seen so far, by id.
    srcs: Vec<String>,
}

#[derive(Default)]
pub struct Md(RefCell<State>);

impl Md {
    /// `text` at `k.width`, rendered again only when the key or text changes.
    pub fn paint(&self, k: Key, text: &str) -> Vec<MdLine> {
        let mut st = self.0.borrow_mut();
        if let Some((t, out)) = st.cache.get(&k)
            && t == text
        {
            return out.clone();
        }
        if st.cache.len() >= MAX_ENTRIES {
            st.cache.clear();
            st.srcs.clear();
        }
        let out = render(text, k.width, &mut st.srcs);
        st.cache.insert(k, (text.to_owned(), out.clone()));
        out
    }

    /// Labels each code block header "[n] copy", n continuing from
    /// `blocks.len()`, and adds the block's source to `blocks`.
    pub fn number(&self, lines: &mut [L], blocks: &mut Vec<String>) {
        let st = self.0.borrow();
        for s in lines.iter_mut().flat_map(|l| &mut l.spans) {
            if let Some(id) = marker(&s.content)
                && let Some(src) = st.srcs.get(id)
            {
                blocks.push(src.clone());
                s.content = format!("[{}] copy", blocks.len()).into();
            }
        }
    }

    /// Drops the copy labels, for a screen where y does not copy.
    pub fn unlabel(lines: &mut [L]) {
        for s in lines.iter_mut().flat_map(|l| &mut l.spans) {
            if marker(&s.content).is_some() {
                s.content = "".into();
            }
        }
    }
}

fn marker(s: &str) -> Option<usize> {
    s.strip_prefix(MARK_OPEN)?
        .strip_suffix(MARK_CLOSE)?
        .parse()
        .ok()
}

/// `code` in a fenced block whose fence outruns any backtick run inside it.
pub fn fence(code: &str) -> String {
    let (mut n, mut run) = (2, 0);
    for c in code.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        n = n.max(run);
    }
    let fence = "`".repeat(n + 1);
    format!("{fence}\n{code}\n{fence}")
}

fn render(text: &str, width: usize, srcs: &mut Vec<String>) -> Vec<MdLine> {
    // A typed label rune would number a block that is not there.
    let text = text.replace([MARK_OPEN, MARK_CLOSE], "\u{fffd}");
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let events: Vec<Event> = Parser::new_ext(&text, opts).collect();
    let mut r = Render {
        events: &events,
        at: 0,
        srcs,
    };
    let mut out = r.blocks(width.max(1));
    trim(&mut out);
    out
}

fn is_blank(l: &MdLine) -> bool {
    !l.code && l.line.spans.iter().all(|s| s.content.is_empty())
}

/// Drops blank edges and keeps one of several blank lines in a row.
fn trim(out: &mut Vec<MdLine>) {
    out.dedup_by(|a, b| is_blank(a) && is_blank(b));
    if out.first().is_some_and(is_blank) {
        out.remove(0);
    }
    if out.last().is_some_and(is_blank) {
        out.pop();
    }
}

fn text_line(line: L) -> MdLine {
    MdLine { line, code: false }
}

fn blank() -> MdLine {
    text_line(Line::default())
}

/// An inline run: text with '\n' for a break, and its style.
type Run = (String, Style);

struct Render<'a, 't> {
    events: &'a [Event<'t>],
    at: usize,
    srcs: &'a mut Vec<String>,
}

impl<'t> Render<'_, 't> {
    fn next(&mut self) -> Option<Event<'t>> {
        let e = self.events.get(self.at).cloned();
        self.at += 1;
        e
    }

    /// The blocks up to the end of the enclosing container.
    fn blocks(&mut self, width: usize) -> Vec<MdLine> {
        let mut out = Vec::new();
        while let Some(e) = self.next() {
            match e {
                Event::End(_) => break,
                Event::Start(Tag::Paragraph) => {
                    let runs = self.inline(PLAIN);
                    out.extend(wrap_runs(&runs, width).into_iter().map(text_line));
                    out.push(blank());
                }
                Event::Start(Tag::Heading { level, .. }) => {
                    let mut runs = if level == HeadingLevel::H1 {
                        let st = HEADING.fg(Color::Indexed(0)).bg(Color::Indexed(5));
                        let mut runs = vec![(" ".into(), st)];
                        runs.extend(self.inline(st));
                        runs.push((" ".into(), st));
                        runs
                    } else {
                        let marks = "#".repeat(level as usize);
                        let mut runs = vec![(format!("{marks} "), HEADING)];
                        runs.extend(self.inline(HEADING));
                        runs
                    };
                    runs.retain(|(s, _)| !s.is_empty());
                    out.extend(wrap_runs(&runs, width).into_iter().map(text_line));
                }
                Event::Start(Tag::BlockQuote(_)) => {
                    let mut inner = self.blocks(width.saturating_sub(2).max(1));
                    trim(&mut inner);
                    out.extend(inner.into_iter().map(|l| MdLine {
                        line: prefixed("│ ", PLAIN, under(l.line, ITALIC)),
                        code: l.code,
                    }));
                    out.push(blank());
                }
                Event::Start(Tag::CodeBlock(_)) => {
                    let mut src = String::new();
                    while let Some(e) = self.next() {
                        match e {
                            Event::Text(t) => src.push_str(&t),
                            _ => break,
                        }
                    }
                    let src = src.strip_suffix('\n').unwrap_or(&src).to_owned();
                    out.extend(self.code(src, width));
                    out.push(blank());
                }
                Event::Start(Tag::List(start)) => {
                    out.extend(self.list(start, width));
                    out.push(blank());
                }
                Event::Start(Tag::Table(_)) => {
                    out.extend(self.table(width).into_iter().map(text_line));
                    out.push(blank());
                }
                Event::Start(Tag::HtmlBlock) => {
                    let runs = self.inline(PLAIN);
                    out.extend(wrap_runs(&runs, width).into_iter().map(text_line));
                    out.push(blank());
                }
                Event::Rule => {
                    out.push(blank());
                    out.push(text_line(line("─".repeat(width.min(8)), fg(8))));
                    out.push(blank());
                }
                // A tight list item's text comes without a paragraph.
                _ => {
                    self.at -= 1;
                    let runs = self.inline(PLAIN);
                    out.extend(wrap_runs(&runs, width).into_iter().map(text_line));
                }
            }
        }
        out
    }

    fn list(&mut self, start: Option<u64>, width: usize) -> Vec<MdLine> {
        let mut n = start;
        let mut out = Vec::new();
        while let Some(Event::Start(Tag::Item)) = self.next() {
            let (lead, st) = match (self.events.get(self.at), &mut n) {
                (Some(Event::TaskListMarker(done)), _) => {
                    self.at += 1;
                    (if *done { "[✓] " } else { "[ ] " }.to_owned(), PLAIN)
                }
                (_, Some(k)) => {
                    *k += 1;
                    (format!("{}. ", *k - 1), PLAIN)
                }
                _ => ("• ".to_owned(), fg(5)),
            };
            let indent = cells(&lead);
            let mut inner = self.blocks(width.saturating_sub(indent).max(1));
            let loose = inner.last().is_some_and(is_blank);
            trim(&mut inner);
            if inner.is_empty() {
                inner.push(blank());
            }
            for (i, mut l) in inner.into_iter().enumerate() {
                if i == 0 {
                    l.line = prefixed(lead.clone(), st, l.line);
                } else if !is_blank(&l) {
                    l.line = prefixed(" ".repeat(indent), PLAIN, l.line);
                }
                out.push(l);
            }
            if loose {
                out.push(blank());
            }
        }
        out
    }

    /// Inline content up to the end of its block, or to a block that starts.
    fn inline(&mut self, base: Style) -> Vec<Run> {
        let mut out: Vec<Run> = Vec::new();
        let mut stack = vec![base];
        // The target of each open link or image, and where its text starts.
        let mut links: Vec<(String, usize)> = Vec::new();
        while let Some(e) = self.next() {
            let st = *stack.last().unwrap_or(&base);
            match e {
                Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => {
                    out.push((t.into_string(), st));
                }
                Event::Code(t) => out.push((t.into_string(), st.patch(CODE))),
                Event::SoftBreak | Event::HardBreak => out.push(("\n".into(), st)),
                Event::Start(Tag::Strong) => stack.push(st.patch(BOLD)),
                Event::Start(Tag::Emphasis) => stack.push(st.patch(ITALIC)),
                Event::Start(Tag::Strikethrough) => {
                    stack.push(st.add_modifier(Modifier::CROSSED_OUT));
                }
                Event::Start(Tag::Link { dest_url, .. }) => {
                    links.push((dest_url.into_string(), out.len()));
                    stack.push(st.patch(LINK_TEXT));
                }
                Event::Start(Tag::Image { dest_url, .. }) => {
                    links.push((dest_url.into_string(), out.len()));
                    out.push(("Image: ".into(), st.patch(fg(4))));
                    stack.push(st.patch(fg(4)));
                }
                Event::End(TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough) => {
                    stack.pop();
                }
                Event::End(end @ (TagEnd::Link | TagEnd::Image)) => {
                    stack.pop();
                    let st = *stack.last().unwrap_or(&base);
                    let Some((url, from)) = links.pop() else {
                        continue;
                    };
                    let shown: String = out[from..].iter().map(|(s, _)| s.as_str()).collect();
                    if end == TagEnd::Image {
                        out.push((" →".into(), st.patch(fg(4))));
                    } else if shown == url || url == format!("mailto:{shown}") {
                        out.truncate(from);
                        out.push((shown, st.patch(LINK)));
                        continue;
                    }
                    out.push((" ".into(), st));
                    out.push((url, st.patch(LINK)));
                }
                Event::Start(_) | Event::Rule => {
                    self.at -= 1;
                    break;
                }
                Event::End(TagEnd::Item) => {
                    self.at -= 1;
                    break;
                }
                Event::End(_) => break,
                _ => {}
            }
        }
        out
    }

    /// Code on a tinted background padded to its widest line, a copy label
    /// above. No border sits beside it, so a drag-select copies only code.
    fn code(&mut self, src: String, width: usize) -> Vec<MdLine> {
        let id = self.srcs.iter().position(|s| *s == src).unwrap_or_else(|| {
            self.srcs.push(src.clone());
            self.srcs.len() - 1
        });
        let inner = width.saturating_sub(3).max(1);
        let mut body: Vec<String> = src
            .split('\n')
            .flat_map(|l| hard_wrap(l.replace('\t', "    ").trim_end(), inner))
            .collect();
        while body.last().is_some_and(|l| l.trim().is_empty()) {
            body.pop();
        }
        let widest = body.iter().map(|l| cells(l)).max().unwrap_or(0);
        let mut out = vec![MdLine {
            line: line(format!("{MARK_OPEN}{id}{MARK_CLOSE}"), fg(8)),
            code: true,
        }];
        out.extend(body.into_iter().map(|l| {
            let pad = " ".repeat(widest - cells(&l) + 1);
            MdLine {
                line: line(format!(" {l}{pad}"), CODE),
                code: true,
            }
        }));
        out
    }

    /// Columns as wide as their content; when they do not fit, the widest
    /// ones shrink and their cells wrap.
    fn table(&mut self, width: usize) -> Vec<L> {
        let mut rows: Vec<Vec<Vec<Run>>> = Vec::new();
        while let Some(e) = self.next() {
            match e {
                Event::Start(Tag::TableHead | Tag::TableRow) => rows.push(Vec::new()),
                Event::Start(Tag::TableCell) => {
                    let cell = self.inline(PLAIN);
                    if let Some(row) = rows.last_mut() {
                        row.push(cell);
                    }
                }
                Event::End(TagEnd::Table) => break,
                _ => {}
            }
        }
        let n = rows.iter().map(Vec::len).max().unwrap_or(0);
        if n == 0 {
            return Vec::new();
        }
        let mut cols: Vec<usize> = (0..n)
            .map(|c| {
                rows.iter()
                    .filter_map(|r| r.get(c))
                    .map(|cell| cell.iter().map(|(s, _)| cells(s)).sum())
                    .max()
                    .unwrap_or(0)
                    .max(1)
            })
            .collect();
        // Each column takes its content and a space on both sides, one │ between.
        while cols.iter().sum::<usize>() + 3 * n > width + 1 {
            let widest = (0..n).max_by_key(|&c| cols[c]).unwrap_or(0);
            if cols[widest] <= 1 {
                break;
            }
            cols[widest] -= 1;
        }
        let mut out = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let wrapped: Vec<Vec<L>> = cols
                .iter()
                .enumerate()
                .map(|(c, w)| row.get(c).map_or_else(Vec::new, |r| wrap_runs(r, *w)))
                .collect();
            let height = wrapped.iter().map(Vec::len).max().unwrap_or(0).max(1);
            for y in 0..height {
                let mut spans: Vec<Span<'static>> = Vec::new();
                for (c, w) in cols.iter().enumerate() {
                    spans.push(Span::raw(if c > 0 { "│ " } else { " " }));
                    let cell = wrapped[c].get(y).cloned().unwrap_or_default();
                    let pad = if c + 1 < n {
                        (w + 1).saturating_sub(cell.width())
                    } else {
                        0
                    };
                    spans.extend(cell.spans);
                    spans.push(Span::raw(" ".repeat(pad)));
                }
                out.push(clip_line(Line::from(spans), width));
            }
            if i == 0 {
                let rule: Vec<String> = cols.iter().map(|w| "─".repeat(w + 2)).collect();
                out.push(clip_line(line(rule.join("┼"), PLAIN), width));
            }
        }
        out
    }
}

/// `s` in pieces of at most `width` cells; "" is one empty piece.
pub fn hard_wrap(s: &str, width: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut used = 0;
    for g in s.graphemes(true) {
        let w = cells(g);
        if used + w > width && used > 0 {
            out.push(String::new());
            used = 0;
        }
        used += w;
        if let Some(last) = out.last_mut() {
            last.push_str(g);
        }
    }
    out
}

/// Styled text wrapped at spaces; a word wider than a line is split.
fn wrap_runs(runs: &[Run], width: usize) -> Vec<L> {
    let mut w = Wrapper {
        width,
        out: Vec::new(),
        cur: Vec::new(),
        used: 0,
        word: Vec::new(),
        gap: None,
    };
    for (text, st) in runs {
        for g in text.graphemes(true) {
            match g {
                "\n" | "\r\n" => {
                    w.flush_word();
                    w.end_line();
                }
                " " | "\t" => {
                    w.flush_word();
                    let n = if g == "\t" { 4 } else { 1 };
                    w.gap = Some((w.gap.map_or(0, |(k, _)| k) + n, *st));
                }
                _ => w.word.push((g.to_owned(), *st)),
            }
        }
    }
    w.flush_word();
    if !w.cur.is_empty() || w.out.is_empty() {
        w.end_line();
    }
    w.out
}

struct Wrapper {
    width: usize,
    out: Vec<L>,
    cur: Vec<Span<'static>>,
    used: usize,
    word: Vec<Run>,
    /// Spaces before the word and their style; dropped at a line break.
    gap: Option<(usize, Style)>,
}

impl Wrapper {
    fn push(&mut self, text: &str, st: Style) {
        self.used += cells(text);
        match self.cur.last_mut() {
            Some(s) if s.style == st => s.content.to_mut().push_str(text),
            _ => self.cur.push(Span::styled(text.to_owned(), st)),
        }
    }

    fn end_line(&mut self) {
        self.gap = None;
        self.used = 0;
        self.out.push(Line::from(std::mem::take(&mut self.cur)));
    }

    fn flush_word(&mut self) {
        let word = std::mem::take(&mut self.word);
        if word.is_empty() {
            return;
        }
        let need: usize = word.iter().map(|(g, _)| cells(g)).sum();
        if let Some((n, st)) = self.gap.take() {
            if self.used + n + need <= self.width {
                self.push(&" ".repeat(n), st);
            } else if self.used > 0 {
                self.end_line();
            }
        }
        for (g, st) in word {
            if self.used + cells(&g) > self.width && self.used > 0 {
                self.end_line();
            }
            self.push(&g, st);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::text_of;

    fn shown(text: &str, width: usize) -> Vec<String> {
        let md = Md::default();
        let key = Key {
            width,
            ..Key::new("t", 0, "t")
        };
        let mut ls: Vec<L> = md.paint(key, text).into_iter().map(|l| l.line).collect();
        md.number(&mut ls, &mut Vec::new());
        ls.iter().map(text_of).collect()
    }

    const SAMPLE: &str = "**Done.** see `x y`\n\n## What *changed*\n\n- one `code` item\n- two\n  - nested\n\n\
        1. first\n2. second\n\n```sh\nzen-inbox list --json | jq '.[0].id'\n```\n\n\
        | Store | Reads |\n|---|---|\n| SQLite | 2ms |\n| JSON | 40ms |\n\n> quoted\n> text\n\n\
        - [x] done\n- [ ] open\n\nSpec: [the note](https://example.com/856). <https://a.b>\n\n---\nend";

    #[test]
    fn lays_out_every_block() {
        assert_eq!(
            shown(SAMPLE, 60),
            [
                "Done. see x y",
                "",
                "## What changed",
                "• one code item",
                "• two",
                "  • nested",
                "",
                "1. first",
                "2. second",
                "",
                "[1] copy",
                " zen-inbox list --json | jq '.[0].id' ",
                "",
                " Store  │ Reads",
                "────────┼───────",
                " SQLite │ 2ms",
                " JSON   │ 40ms",
                "",
                "│ quoted",
                "│ text",
                "",
                "[✓] done",
                "[ ] open",
                "",
                "Spec: the note https://example.com/856. https://a.b",
                "",
                "────────",
                "",
                "end",
            ]
        );
    }

    #[test]
    fn no_line_outruns_the_width() {
        for w in 8..100 {
            let md = Md::default();
            let key = Key {
                width: w,
                ..Key::new("t", 0, "t")
            };
            for l in md.paint(key, SAMPLE) {
                // The label is numbered, then clipped, by the layout.
                if marker(&text_of(&l.line)).is_none() {
                    assert!(l.line.width() <= w, "{w}: {:?}", text_of(&l.line));
                }
            }
        }
    }

    #[test]
    fn blocks_copy_as_written() {
        let md = Md::default();
        let src = "a\tb  \n\n```inner\n  c";
        let mut ls: Vec<L> = md
            .paint(
                Key {
                    width: 8,
                    ..Key::new("t", 0, "t")
                },
                &format!("{}\n\nx\n\n{}", fence(src), fence("two")),
            )
            .into_iter()
            .map(|l| l.line)
            .collect();
        let mut blocks = vec!["zero".to_owned()];
        md.number(&mut ls, &mut blocks);
        assert_eq!(blocks, ["zero", src, "two"]);
        assert!(ls.iter().any(|l| text_of(l) == "[3] copy"));
    }

    #[test]
    fn a_typed_label_rune_copies_nothing() {
        let md = Md::default();
        let mut ls: Vec<L> = md
            .paint(
                Key {
                    width: 40,
                    ..Key::new("t", 0, "t")
                },
                "\u{e002}0\u{e003}\n\n```\nx\n```",
            )
            .into_iter()
            .map(|l| l.line)
            .collect();
        let mut blocks = Vec::new();
        md.number(&mut ls, &mut blocks);
        assert_eq!(blocks, ["x"]);
    }

    fn painted(md: &Md, width: usize, text: &str) -> (Vec<L>, Vec<String>) {
        let key = Key {
            width,
            ..Key::new("t", 0, "t")
        };
        let mut ls: Vec<L> = md.paint(key, text).into_iter().map(|l| l.line).collect();
        let mut blocks = Vec::new();
        md.number(&mut ls, &mut blocks);
        (ls, blocks)
    }

    #[test]
    fn inline_code_loses_its_backticks_and_alone_takes_the_colour() {
        let (ls, _) = painted(&Md::default(), 40, "run `go vet` now");
        assert_eq!(text_of(&ls[0]), "run go vet now");
        let styled: Vec<(&str, Style)> = ls[0]
            .spans
            .iter()
            .map(|s| (s.content.as_ref(), s.style))
            .collect();
        assert_eq!(styled, [("run ", PLAIN), ("go vet", CODE), (" now", PLAIN)]);
    }

    #[test]
    fn code_blocks_copy_the_source_and_carry_no_border() {
        let md = Md::default();
        let text = "```sh\n  sed -i 's/a/b/' f \\\n\t--flag \\\n```\n\ntext\n\n~~~\nsecond\n~~~\n\n    indented\n\n> ```\n> quoted\n> ```";
        let (ls, blocks) = painted(&md, 60, text);
        assert_eq!(
            blocks,
            [
                "  sed -i 's/a/b/' f \\\n\t--flag \\",
                "second",
                "indented",
                "quoted"
            ]
        );
        let shown: Vec<String> = ls.iter().map(text_of).collect();
        assert_eq!(shown.iter().filter(|l| l.ends_with("copy")).count(), 4);
        assert!(
            !shown
                .iter()
                .any(|l| l.starts_with("│ │") || l.contains('╭'))
        );
    }

    #[test]
    fn a_long_code_line_breaks_only_at_the_pane_edge() {
        let cmd = "aws s3 sync ./dist s3://example-bucket/app --delete --exclude '*.map' --cache-control max-age=31536000,immutable";
        let (ls, blocks) = painted(&Md::default(), 60, &fence(cmd));
        assert_eq!(blocks, [cmd]);
        let code: Vec<String> = ls.iter().skip(1).map(text_of).collect();
        assert!(code.iter().all(|l| cells(l) <= 60), "{code:?}");
        let joined: String = code.iter().map(|l| l.trim()).collect();
        assert_eq!(joined.replace(' ', ""), cmd.replace(' ', ""));
        assert!(code[..code.len() - 1].iter().all(|l| cells(l) >= 58));
    }

    #[test]
    fn a_fence_outruns_the_backticks_inside() {
        for code in ["plain", "a `b` c", "x ``` y", "```` four"] {
            let (_, blocks) = painted(&Md::default(), 40, &fence(code));
            assert_eq!(blocks, [code]);
        }
    }

    #[test]
    fn a_long_token_wraps_without_losing_a_letter() {
        let text = format!("see {} end", "x".repeat(120));
        for w in [20, 38, 90] {
            let (ls, _) = painted(&Md::default(), w, &text);
            assert!(ls.iter().all(|l| l.width() <= w), "{w}");
            let all: String = ls.iter().map(text_of).collect();
            assert_eq!(all.matches('x').count(), 120, "{w}");
        }
    }

    #[test]
    fn a_new_text_under_the_same_key_is_rendered_again() {
        let md = Md::default();
        assert_eq!(text_of(&painted(&md, 30, "\n\none\n\n").0[0]), "one");
        assert_eq!(painted(&md, 30, "one\ntwo").0.len(), 2);
        assert_eq!(text_of(&painted(&md, 30, "changed").0[0]), "changed");
    }
}
