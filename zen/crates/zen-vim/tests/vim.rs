//! Tables of keys and their result, checked against `nvim --clean`; `|` is
//! the cursor. `<x>` names a key, and `[#n]` in a text is an atom.

use std::ops::Range;

use zen_vim::{Act, Buffer, Doc, Key, Mode, Paste, Register, Vim};

#[derive(Default)]
struct Box {
    text: String,
    at: usize,
    reg: Option<Register>,
    copied: Option<String>,
}

fn atoms_in(text: &str) -> Vec<Range<usize>> {
    let ends = text
        .match_indices("[#")
        .filter_map(|(i, _)| text[i..].find(']').map(|n| i..i + n + 1));
    ends.filter(|r| {
        text[r.start + 2..r.end - 1]
            .chars()
            .all(|c| c.is_ascii_digit())
    })
    .collect()
}

impl Buffer for Box {
    fn text(&self) -> &str {
        &self.text
    }
    fn cursor(&self) -> usize {
        self.at
    }
    fn set_cursor(&mut self, at: usize) {
        self.at = at;
    }
    fn replace(&mut self, range: Range<usize>, with: &str) {
        self.text.replace_range(range, with);
    }
    fn atoms(&self) -> Vec<Range<usize>> {
        atoms_in(&self.text)
    }
    fn store(&mut self, reg: Register) {
        self.reg = Some(reg);
    }
    fn load(&mut self) -> Option<Register> {
        self.reg.clone()
    }
    fn copy(&mut self, text: &str) {
        self.copied = Some(text.to_owned());
    }
}

struct Bench {
    vim: Vim,
    buf: Box,
}

impl Bench {
    /// A box in normal mode, its cursor at the `|`.
    fn new(marked: &str) -> Self {
        let at = marked.find('|').unwrap_or(0);
        let mut buf = Box {
            text: marked.replacen('|', "", 1),
            at,
            ..Box::default()
        };
        let mut vim = Vim::new();
        vim.key(&mut buf, Key::Esc);
        buf.at = at;
        Bench { vim, buf }
    }

    fn key(&mut self, key: Key) -> Act {
        let act = self.vim.key(&mut self.buf, key);
        if act == Act::Host && self.vim.mode() == Mode::Insert {
            self.host(key);
        }
        act
    }

    /// The box's own insert keys.
    fn host(&mut self, key: Key) {
        let b = &mut self.buf;
        let d = Doc::new(&b.text, atoms_in(&b.text));
        let (prev, next) = (
            if b.at > 0 { d.prev(b.at) } else { 0 },
            if d.at_end(b.at) { b.at } else { d.next(b.at) },
        );
        match key {
            Key::Char(c) => {
                b.text.insert(b.at, c);
                b.at += c.len_utf8();
            }
            Key::Enter => {
                b.text.insert(b.at, '\n');
                b.at += 1;
            }
            Key::Backspace => {
                b.text.replace_range(prev..b.at, "");
                b.at = prev;
            }
            Key::Left => b.at = prev,
            Key::Right => b.at = next,
            _ => {}
        }
        b.at = Doc::new(&b.text, atoms_in(&b.text)).snap_end(b.at);
    }

    fn keys(&mut self, keys: &str) -> &mut Self {
        let mut rest = keys;
        while let Some(c) = rest.chars().next() {
            let named = [
                ("<esc>", Key::Esc),
                ("<c-r>", Key::Ctrl('r')),
                ("<c-c>", Key::Ctrl('c')),
                ("<cr>", Key::Enter),
                ("<bs>", Key::Backspace),
                ("<del>", Key::Delete),
                ("<left>", Key::Left),
                ("<right>", Key::Right),
                ("<up>", Key::Up),
                ("<down>", Key::Down),
                ("<home>", Key::Home),
                ("<end>", Key::End),
            ];
            let hit = named.iter().find(|(name, _)| rest.starts_with(name));
            let (len, key) = hit.map_or((c.len_utf8(), Key::Char(c)), |(n, k)| (n.len(), *k));
            self.key(key);
            rest = &rest[len..];
        }
        self
    }

    fn marked(&self) -> String {
        let (a, b) = self.buf.text.split_at(self.buf.at);
        format!("{a}|{b}")
    }

    fn reg(&self) -> (&str, bool) {
        self.buf
            .reg
            .as_ref()
            .map_or(("", false), |r| (&r.text, r.lines))
    }
}

/// Runs `text`, `keys`, `result` rows.
fn table(rows: &[(&str, &str, &str)]) {
    for (text, keys, want) in rows {
        let mut b = Bench::new(text);
        b.keys(keys);
        assert_eq!(b.marked(), *want, "{keys:?} on {text:?}");
        assert_eq!(b.vim.pending(), "", "{keys:?} on {text:?}");
    }
}

#[test]
fn motions() {
    table(&[
        ("ab|c", "h", "a|bc"),
        ("|abc", "h", "|abc"),
        ("a|bc", "5l", "ab|c"),
        ("abc\nd|ef", "k", "a|bc\ndef"),
        ("ab|c\nd\nefg", "jj", "abc\nd\nef|g"),
        ("|abc\nde\nfghi", "$jj", "abc\nde\nfgh|i"),
        ("|日本\nabcd", "lj", "日本\nab|cd"),
        ("|foo.bar baz", "w", "foo|.bar baz"),
        ("|foo.bar baz", "W", "foo.bar |baz"),
        ("|foo\n\nbar", "ww", "foo\n\n|bar"),
        ("|a b c d", "3w", "a b c |d"),
        ("foo.bar ba|z", "b", "foo.bar |baz"),
        ("foo.bar |baz", "2b", "foo|.bar baz"),
        ("foo.bar |baz", "B", "|foo.bar baz"),
        ("|foo.bar baz", "e", "fo|o.bar baz"),
        ("|foo.bar baz", "E", "foo.ba|r baz"),
        ("|a bc", "2e", "a b|c"),
        ("  ab|c", "0", "|  abc"),
        ("  ab|c", "^", "  |abc"),
        ("  ab|c", "H", "  |abc"),
        ("|abc\nd", "$", "ab|c\nd"),
        ("|abc\nd", "L", "ab|c\nd"),
        ("a\nb\n|c", "gg", "|a\nb\nc"),
        ("|a\nb\nc", "G", "a\nb\n|c"),
        ("|a\nb\nc", "2G", "a\n|b\nc"),
        ("a\nb\n|c", "2gg", "a\n|b\nc"),
        ("|a,b,c,d", "f,", "a|,b,c,d"),
        ("|a,b,c,d", "2f,", "a,b|,c,d"),
        ("|a,b,c,d", "t,;", "a,|b,c,d"),
        ("|a,b,c,d", "f,;;,", "a,b|,c,d"),
        ("a,b,c|,d", "F,", "a,b|,c,d"),
        ("a,b,c,|d", "2T,", "a,b,|c,d"),
        ("|abc", "fx", "|abc"),
        ("|ação", "fã", "aç|ão"),
        ("|f(a[b]c)", "%", "f(a[b]c|)"),
        ("f(a[b]c|)", "%", "f|(a[b]c)"),
        ("|a\n  b", "<cr>", "a\n  |b"),
        ("a\n|b", "<bs>", "|a\nb"),
        ("|abc\nabc", "<right><down><end>", "abc\nab|c"),
        ("|", "hjklwbeWBE0^$HLGgg;,%", "|"),
    ]);
}

#[test]
fn graphemes_are_one_step() {
    table(&[
        ("|e\u{301}x", "l", "e\u{301}|x"),
        ("|👩‍👩‍👧x", "l", "👩‍👩‍👧|x"),
        ("a|👩‍👩‍👧x", "x", "a|x"),
        ("|🇧🇷🇯🇵", "x", "|🇯🇵"),
        ("|ção não", "dw", "|não"),
        ("|日本 語", "dw", "|語"),
        ("|ab", "ré", "|éb"),
        ("|日本", "2rx", "x|x"),
    ]);
}

#[test]
fn operators() {
    table(&[
        ("|foo bar", "dw", "|bar"),
        ("|a b c d", "2dw", "|c d"),
        ("|a b c d e", "d3w", "|d e"),
        ("|a b c d e f g", "2d2w", "|e f g"),
        ("foo |bar\nbaz", "dw", "foo| \nbaz"),
        ("|a(    \n\n\nz", "2dw", "|\n\n\nz"),
        ("|a(    \n\n\nz", "3dw", "|\nz"),
        ("|a b  \n\nz", "2dw", "|\n\nz"),
        ("|a b\n\nz", "3dw", "|z"),
        ("|a b\n  c d", "3dw", "|d"),
        ("|x a(  \n\n\nz", "4dw", "|\nz"),
        ("|foo bar", "cwx<esc>", "|x bar"),
        ("foo| bar", "cwx<esc>", "foo|xbar"),
        ("foo b|ar", "db", "foo |ar"),
        ("|foo bar", "de", "| bar"),
        ("a|bc\nd", "d$", "|a\nd"),
        ("a|bc\nd", "D", "|a\nd"),
        ("a|bc\nd", "dL", "|a\nd"),
        ("  ab|c", "dH", "  |c"),
        ("ab|c", "d0", "|c"),
        ("|a,b,c", "dt,", "|,b,c"),
        ("|a,b,c", "d2f,", "|c"),
        ("x|(a) b", "d%", "x| b"),
        ("a\n|b\nc", "dd", "a\n|c"),
        ("a\n|b", "dd", "|a"),
        ("|a", "dd", "|"),
        ("|a\nb\nc\nd", "2dd", "|c\nd"),
        ("|a\nb\nc", "dj", "|c"),
        ("a\nb\n|c", "dk", "|a"),
        ("a\n|b\nc", "dG", "|a"),
        ("a\n|b\nc", "dgg", "|c"),
        ("|a", "dj", "|a"),
        ("a|bc", "x", "a|c"),
        ("a|bc", "5x", "|a"),
        ("ab|c", "X", "a|c"),
        ("a|bc", "sx<esc>", "a|xc"),
        ("a\n|bc\nd", "Sx<esc>", "a\n|x\nd"),
        ("a\n|bc\nd", "ccx<esc>", "a\n|x\nd"),
        ("a|bc\nd", "Cx<esc>", "a|x\nd"),
        ("|a\nb", ">>", "|    a\nb"),
        ("|a\nb\nc", ">j", "|    a\n    b\nc"),
        ("|      a", "<<", "|  a"),
        ("|a\n\nb", "3>>", "|    a\n\n    b"),
        ("|a\n  b", "J", "|a b"),
        ("|a\nb\nc\nd", "3J", "|a b c\nd"),
        ("|a\n)", "J", "|a)"),
        ("|abc", "~~", "AB|c"),
        ("|abc", "2rx", "x|xc"),
        ("|abc", "9rx", "|abc"),
        ("a|bc", "r<cr>", "a\n|c"),
        ("a|b", "<del>", "|a"),
        ("|", "xXDddJ~.u", "|"),
    ]);
}

#[test]
fn text_objects() {
    table(&[
        ("foo b|ar baz", "diw", "foo | baz"),
        ("foo b|ar baz", "daw", "foo |baz"),
        ("foo b|ar", "daw", "fo|o"),
        ("a f|.o b", "diW", "a | b"),
        ("a f|.o b", "daW", "a |b"),
        ("|a b c d", "d2aw", "|c d"),
        ("|a b c d", "d3iw", "| c d"),
        ("x \"a|b\" y", "di\"", "x \"|\" y"),
        ("x \"a|b\" y", "da\"", "x |y"),
        ("|x 'ab'", "ci'z<esc>", "x '|z'"),
        ("x `a|b`", "di`", "x `|`"),
        ("|x \"a\\\"b\" c", "di\"", "x \"|\" c"),
        ("f(a, (b|))", "di(", "f(a, (|))"),
        ("f(a|, (b))", "dib", "f(|)"),
        ("f(a, (b|))", "2dib", "f(|)"),
        ("f(a|, (b))", "da)", "|f"),
        ("[a|b]", "di]", "[|]"),
        ("{\n  a|b\n}", "di{", "{\n|}"),
        ("{a|b}", "daB", "|"),
        ("|ab (x)", "di(", "ab (|)"),
        ("a <b|c> d", "di<", "a <|> d"),
        ("a <b|c> d", "da>", "a | d"),
        ("|a <bc> d", "ci>x<esc>", "a <|x> d"),
        ("a\nb|\n\nc", "dip", "|\nc"),
        ("a\nb|\n\nc", "dap", "|c"),
        ("|a\nb", "dap", "|"),
        ("a\n\n|b", "dap", "|a"),
        ("|ab", "di\"", "|ab"),
    ]);
}

#[test]
fn yank_and_put() {
    table(&[
        ("|foo bar", "ywwP", "foo foo| bar"),
        ("|ab\nc", "yyp", "ab\n|ab\nc"),
        ("|ab\nc", "yyP", "|ab\nab\nc"),
        ("|ab\nc", "yyjp", "ab\nc\n|ab"),
        ("|abc", "xp", "b|ac"),
        ("|ab", "yl3p", "aaa|ab"),
        ("|a\nb", "yy2p", "a\n|a\na\nb"),
        ("|a b", "Y$p", "a ba |b"),
        ("a|b", "yiwp", "aa|bb"),
        ("|ab cd", "yiww\"_dwP", "aba|b "),
        ("|ab cd", "yiww dwP", "aba|b "),
        ("|", "p", "|"),
    ]);
    let mut b = Bench::new("|a\nb");
    b.keys("yj");
    assert_eq!(b.reg(), ("a\nb", true));
}

#[test]
fn the_system_clipboard() {
    let copied = |text: &str, keys: &str| {
        let mut b = Bench::new(text);
        b.keys(keys);
        (b.buf.copied.clone(), b.marked())
    };
    let some = |t: &str| Some(t.to_owned());
    assert_eq!(copied("|foo bar", " yiw"), (some("foo"), "|foo bar".into()));
    assert_eq!(
        copied("|foo bar", "\"+yw"),
        (some("foo "), "|foo bar".into())
    );
    assert_eq!(copied("a|b\nc", " Y"), (some("ab\n"), "a|b\nc".into()));
    assert_eq!(copied("|foo bar", "ve y"), (some("foo"), "|foo bar".into()));
    assert_eq!(copied("|foo bar", "yiw"), (None, "|foo bar".into()));

    let mut b = Bench::new("|ab");
    b.keys("\"+");
    assert_eq!(b.key(Key::Char('p')), Act::Clipboard(Paste::After));
    b.vim.paste(&mut b.buf, "X\n", Paste::After);
    assert_eq!(b.marked(), "ab\n|X");
    b.vim.paste(&mut b.buf, "YZ", Paste::Before);
    assert_eq!(b.marked(), "ab\nY|ZX");
}

#[test]
fn inserting() {
    table(&[
        ("a|b", "ix<esc>", "a|xb"),
        ("a|b", "ax<esc>", "ab|x"),
        ("  a|b", "Ix<esc>", "  |xab"),
        ("|ab\nc", "Ax<esc>", "ab|x\nc"),
        ("|a\nb", "ox<esc>", "a\n|x\nb"),
        ("a\n|b", "Ox<esc>", "a\n|x\nb"),
        ("|a", "3ix<esc>", "xx|xa"),
        ("|a", "2ox<esc>", "a\nx\n|x"),
        ("|a", "ix<c-c>", "|xa"),
        ("|", "i<esc>", "|"),
    ]);
}

#[test]
fn dot() {
    table(&[
        ("|a b c d", "dw..", "|d"),
        ("|a b c d", "dw2.", "|d"),
        ("|abcdef", "x3.", "|ef"),
        ("|a b c", "cwx<esc>w.w.", "x x |x"),
        ("|a\nb", "Ax<esc>j.", "ax\nb|x"),
        ("|a", "ox<esc>.", "a\nx\n|x"),
        ("|a b", "yiwwp.", "a ba|a"),
        ("|abcdef", "vld.", "|ef"),
        ("|a\nb\nc\nd", "Vjd.", "|"),
        ("|a\nb", ">>j.", "    a\n|    b"),
        ("|ab ab", "ciwx<bs>yz<esc>w.", "yz y|z"),
        ("|abc", "ix<right>y<esc>.", "xa|yybc"),
        ("|ab", "xu.", "|b"),
        ("|ab", ".", "|ab"),
    ]);
}

#[test]
fn undo_and_redo() {
    table(&[
        ("|a b c", "dwdwu", "|b c"),
        ("|a b c", "dwdwuu", "|a b c"),
        ("|a b c", "dwdw2u", "|a b c"),
        ("|a b c", "dwdwuu<c-r>", "|b c"),
        ("|a b c", "dwdwuu2<c-r>", "|c"),
        ("|a b c", "dwudwu<c-r><c-r>", "|b c"),
        ("|a b c", "dwux<c-r>", "| b c"),
        ("|ab", "ixyz<esc>u", "|ab"),
        ("|ab", "3ix<esc>u", "|ab"),
        ("ab |cd", "ddu", "ab |cd"),
        ("|a", "u<c-r>", "|a"),
        ("|a\nb\nc", "VJ<esc>u", "|a\nb\nc"),
    ]);
}

#[test]
fn visual() {
    table(&[
        ("|abc", "vly", "|abc"),
        ("|abc", "vld", "|c"),
        ("ab|c", "vhd", "|a"),
        ("|abc", "vlod", "|c"),
        ("|abcd", "vlohx", "|cd"),
        ("a|b\nc", "v$d", "a|c"),
        ("|a\nb\nc", "Vjd", "|c"),
        ("|a\nb\nc", "Vcx<esc>", "|x\nb\nc"),
        ("|foo bar", "viwcx<esc>", "|x bar"),
        ("a|b\n\nc", "vipd", "|\nc"),
        ("|a b", "yiwwviwp", "a |a"),
        ("|a b", "yiwwviwpp", "a a|b"),
        ("|a b", "yiwwviw pp", "a a|a"),
        ("|a\nb\nc", "yyjVp", "a\n|a\nc"),
        ("|a\nb\nc", "VJ<esc>", "b\n|a\nc"),
        ("a\nb\n|c", "VKK<esc>", "|c\na\nb"),
        ("|a\nb\nc", "VjJ<esc>", "c\na\n|b"),
        ("|a\nb", "VK<esc>", "|a\nb"),
        ("|a\nb", "Vj>", "|    a\n    b"),
        ("|a\nb", "V2>", "|        a\nb"),
        ("|abc", "vlrx", "|xxc"),
        ("|abc", "vl~", "|ABc"),
        ("|aBc", "v$U", "|ABC"),
        ("|abc\nd", "vD", "|d"),
        ("|abc", "vV<esc>", "|abc"),
        ("|a b", "vw<c-c>x", "a| "),
    ]);
    let mut b = Bench::new("|abc\nd");
    assert_eq!(b.keys("v").vim.mode(), Mode::Visual);
    assert_eq!(b.keys("V").vim.mode(), Mode::VisualLine);
    let d = Doc::new("abc\nd", Vec::new());
    assert_eq!(b.vim.selection(&d, b.buf.at), Some(0..3));
    assert_eq!(b.keys("V").vim.mode(), Mode::Normal);
}

#[test]
fn escapes() {
    let mut b = Bench::new("a|b");
    b.keys("2d");
    assert_eq!(b.vim.pending(), "2d");
    assert_eq!(b.key(Key::Esc), Act::Done);
    assert_eq!(b.vim.pending(), "");
    assert_eq!(b.key(Key::Ctrl('c')), Act::Host);
    assert_eq!(b.key(Key::Esc), Act::Leave);
    assert_eq!(b.key(Key::Ctrl('d')), Act::Host);
    b.keys("gz");
    assert_eq!((b.vim.pending(), b.marked()), (String::new(), "a|b".into()));
}

#[test]
fn a_paste_is_one_undo() {
    let mut b = Bench::new("a|b");
    b.vim.paste(&mut b.buf, "x\ny", Paste::Terminal);
    assert_eq!((b.marked(), b.vim.mode()), ("abx\n|y".into(), Mode::Normal));
    b.keys("u");
    assert_eq!(b.marked(), "a|b");

    b.keys("iq");
    b.vim.paste(&mut b.buf, "x\ny", Paste::Terminal);
    b.keys("z");
    assert_eq!(
        (b.marked(), b.vim.mode()),
        ("aqx\nyz|b".into(), Mode::Insert)
    );
    b.keys("<esc>u");
    assert_eq!(b.buf.text, "aqx\nyb");
    b.keys("u");
    assert_eq!(b.buf.text, "aqb");
    b.keys("u");
    assert_eq!(b.buf.text, "ab");

    let mut b = Bench::new("|foo bar");
    b.keys("viw");
    b.vim.paste(&mut b.buf, "x", Paste::Terminal);
    assert_eq!((b.marked(), b.reg()), ("|x bar".into(), ("foo", false)));
    b.keys("u");
    assert_eq!(b.marked(), "|foo bar");
}

#[test]
fn a_replaced_buffer_is_one_undo() {
    let mut b = Bench::new("|ab [#1]");
    b.keys("A cd");
    b.vim.replace_all(&mut b.buf, "new\ntext");
    assert_eq!(
        (b.marked(), b.vim.mode()),
        ("new\ntext|".into(), Mode::Insert)
    );
    b.keys("<esc>u");
    assert_eq!(b.buf.text, "ab [#1] cd");
    b.keys("u");
    assert_eq!(b.buf.text, "ab [#1]");

    b.keys("ve");
    b.vim.replace_all(&mut b.buf, "");
    assert_eq!((b.marked(), b.vim.mode()), ("|".into(), Mode::Normal));
    b.keys("u");
    assert_eq!(b.buf.text, "ab [#1]");
}

#[test]
fn an_atom_is_one_cell() {
    table(&[
        ("a |[#1] b", "x", "a | b"),
        ("|a [#1] b", "ll", "a |[#1] b"),
        ("|a [#1] b", "lll", "a [#1]| b"),
        ("|a [#1][#2]", "www", "a [#1]|[#2]"),
        ("|a[#1]b", "dW", "|[#1]b"),
        ("a |[#1] b", "dw", "a |b"),
        ("a |[#1] b", "ciwx<esc>", "a |x b"),
        ("a [#1]| b", "db", "a | b"),
        ("a |[#1]", "di[", "a |[#1]"),
        ("|a [#1] ]", "f]", "a [#1] |]"),
        ("|a [#1]", "%", "|a [#1]"),
        ("|[#1] a", "yl$p", "[#1] a|[#1]"),
        ("|[#1] a", "xu", "|[#1] a"),
        ("|[#1] a", "~", "[#1]| a"),
        ("|[#1] a", "v$U", "|[#1] A"),
        ("|[#1] a", "v$rx", "|[#1]xx"),
        ("a|[#1]", "i<bs><esc>", "|[#1]"),
        ("|a [#1]", "A<bs><esc>", "a| "),
        ("|[#1] [#2]", "cw[#3]<esc>w.", "[#3] |[#3]"),
    ]);
}

#[test]
fn a_huge_count_stays_small() {
    let mut b = Bench::new("|abc");
    b.keys("99999999999999999999ix<esc>yy99999999999p99999999>>99999999J");
    assert!(b.buf.text.len() < 4 << 20, "{}", b.buf.text.len());
}

/// xorshift, so a failure repeats.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 33).unwrap_or(0) % n
    }
}

const PIECES: [&str; 20] = [
    "[#1]",
    "[#23]",
    "a",
    "foo",
    " ",
    "\n",
    "\n\n",
    "e\u{301}",
    "👩‍👩‍👧",
    "🇧🇷",
    "日本",
    "(",
    ")",
    "\"",
    "'x'",
    "\u{301}",
    "\r\n",
    "\t",
    "    ",
    "[",
];

#[test]
fn no_key_sequence_splits_a_cell_or_an_atom() {
    let chars: Vec<char> =
        "hjklwbeWBE0^$HLGgfFtT;,%dcy><xXsSDCYJpPuiaIAoOrv.V~ \"+_123[](){}'`KUe\u{301}🇧日"
            .chars()
            .collect();
    let special = [
        Key::Esc,
        Key::Esc,
        Key::Ctrl('r'),
        Key::Enter,
        Key::Backspace,
        Key::Delete,
        Key::Left,
        Key::Right,
        Key::Up,
        Key::Down,
    ];
    for seed in 1..3000 {
        let mut r = Rng(seed * 0x9e37_79b9);
        let text: String = (0..r.below(12))
            .map(|_| PIECES[r.below(PIECES.len())])
            .collect();
        let mut b = Bench::new(&text);
        let mut done = Vec::new();
        for _ in 0..40 {
            let labels = atoms_in(&b.buf.text);
            let whole = |t: &str| {
                let left: String = t.replace("[#1]", "").replace("[#23]", "");
                !left.contains("[#") && !left.contains("#")
            };
            if r.below(12) == 0 {
                let text = PIECES[r.below(PIECES.len())];
                done.push(format!("paste {text:?}"));
                b.vim.paste(&mut b.buf, text, Paste::Terminal);
            } else {
                let key = if r.below(5) == 0 {
                    special[r.below(special.len())]
                } else {
                    Key::Char(chars[r.below(chars.len())])
                };
                done.push(format!("{key:?}"));
                b.key(key);
            }
            let d = Doc::new(&b.buf.text, atoms_in(&b.buf.text));
            assert!(
                d.is_edge(b.buf.at) && whole(&b.buf.text),
                "seed {seed}: {text:?} {done:?}\n{:?} at {} (was {labels:?})",
                b.buf.text,
                b.buf.at
            );
            if b.vim.mode() == Mode::Normal {
                assert_eq!(d.rest(b.buf.at), b.buf.at, "seed {seed}: {text:?} {done:?}");
            }
            if let Some(s) = b.vim.selection(&d, b.buf.at) {
                assert!(
                    d.is_edge(s.start) && d.is_edge(s.end),
                    "seed {seed}: {done:?}"
                );
            }
        }
    }
}

#[test]
fn undo_all_the_way_gives_the_first_text_back() {
    let keys: Vec<char> = "dcyxXpPJ~>wbejk$iaoOvVrs.2 ".chars().collect();
    for seed in 1..500 {
        let mut r = Rng(seed * 0x5851_f42d);
        let text: String = (0..8).map(|_| PIECES[r.below(PIECES.len())]).collect();
        let mut b = Bench::new(&text);
        for _ in 0..60 {
            b.key(Key::Char(keys[r.below(keys.len())]));
            if r.below(6) == 0 {
                b.key(Key::Esc);
            }
        }
        b.keys("<esc><esc>");
        let last = b.buf.text.clone();
        b.keys("999u");
        assert_eq!(b.buf.text, text, "seed {seed}");
        b.keys("999<c-r>");
        assert_eq!(b.buf.text, last, "seed {seed}");
    }
}
