//! Which executables a Bash command runs: a small shell lexer (port of
//! exe.go). Works on bytes; words are split only at ASCII bytes.

use super::gofmt::base;

/// One simple command: its executable (basename) and the words after it.
#[derive(Debug, PartialEq, Eq)]
pub struct Segment {
    pub exe: String,
    pub args: Vec<String>,
}

const RTK_OWN: &[&str] = &["read", "recall", "bypass", "gain", "init", "proxy"];
const WRAPPERS: &[&str] = &["sudo", "env", "timeout", "nice", "command", "exec", "time"];

/// Wrapper flags that take a separate value, e.g. `sudo -u root`.
fn value_flags(wrapper: &str) -> &'static [&'static str] {
    match wrapper {
        "sudo" => &["-u", "-g", "-C", "-D", "-h", "-p", "-r", "-t", "-U"],
        "env" => &["-u", "-C"],
        "timeout" => &["-s", "-k"],
        "nice" => &["-n"],
        "exec" => &["-a"],
        _ => &[],
    }
}

/// `^[A-Za-z_][A-Za-z0-9_]*=`
fn is_assign(w: &str) -> bool {
    let b = w.as_bytes();
    match b.first() {
        Some(c) if c.is_ascii_alphabetic() || *c == b'_' => {}
        _ => return false,
    }
    match b.iter().position(|&c| c == b'=') {
        Some(eq) => b[1..eq]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || *c == b'_'),
        None => false,
    }
}

/// `^[0-9.]+[smhd]?$`
fn is_duration(w: &str) -> bool {
    let b = w.as_bytes();
    let body = match b.last() {
        Some(b's' | b'm' | b'h' | b'd') => &b[..b.len() - 1],
        _ => b,
    };
    !body.is_empty() && body.iter().all(|c| c.is_ascii_digit() || *c == b'.')
}

/// Splits a shell command into simple commands. Skips env assignments,
/// `cd` and `export` segments and the wrappers sudo, env, timeout, nice,
/// command, exec and time; unwraps `rtk <cmd>` to <cmd> (rtk's own read,
/// recall, bypass, gain, init and proxy stay rtk).
pub fn parse_command(cmd: &str) -> Vec<Segment> {
    split_segments(cmd)
        .into_iter()
        .filter_map(|w| segment_of(&w))
        .collect()
}

fn segment_of(words: &[String]) -> Option<Segment> {
    let mut i = 0;
    while i < words.len() && is_assign(&words[i]) {
        i += 1;
    }
    while i < words.len() && WRAPPERS.contains(&base(&words[i])) {
        let flags = value_flags(base(&words[i]));
        i += 1;
        while i < words.len() {
            let w = &words[i];
            if is_assign(w) || is_duration(w) || w == "--" {
                i += 1;
            } else if w.starts_with('-') {
                i += 1;
                if flags.contains(&w.as_str()) && i < words.len() {
                    i += 1;
                }
            } else {
                break;
            }
        }
    }
    let word = words.get(i)?;
    let exe = base(word);
    if exe == "cd" || exe == "export" {
        return None;
    }
    let args = &words[i + 1..];
    if exe == "rtk"
        && let Some(rest) = rtk_proxied(args)
    {
        return segment_of(rest);
    }
    Some(Segment {
        exe: exe.to_owned(),
        args: args.to_vec(),
    })
}

fn rtk_proxied(args: &[String]) -> Option<&[String]> {
    let j = args.iter().position(|a| !a.starts_with('-'))?;
    (!RTK_OWN.contains(&args[j].as_str())).then_some(&args[j..])
}

struct Lexer {
    segs: Vec<Vec<String>>,
    words: Vec<String>,
    word: Vec<u8>,
    in_word: bool,
    skip_next: bool,
}

impl Lexer {
    fn flush_word(&mut self) {
        if !self.in_word {
            return;
        }
        let w = String::from_utf8_lossy(&self.word).into_owned();
        self.word.clear();
        self.in_word = false;
        if self.skip_next {
            self.skip_next = false;
            return;
        }
        self.words.push(w);
    }

    fn end_seg(&mut self) {
        self.flush_word();
        if !self.words.is_empty() {
            self.segs.push(std::mem::take(&mut self.words));
        }
    }
}

/// Quotes group words; ; & | && || newline ( ) { } end a segment;
/// redirections are dropped and heredoc bodies skipped.
fn split_segments(cmd: &str) -> Vec<Vec<String>> {
    let c = cmd.as_bytes();
    let n = c.len();
    let mut lx = Lexer {
        segs: Vec::new(),
        words: Vec::new(),
        word: Vec::new(),
        in_word: false,
        skip_next: false,
    };
    let mut heredocs: Vec<String> = Vec::new();
    let mut i = 0;
    while i < n {
        let ch = c[i];
        match ch {
            b'\'' => {
                lx.in_word = true;
                match c[i + 1..].iter().position(|&b| b == b'\'') {
                    None => {
                        lx.word.extend_from_slice(&c[i + 1..]);
                        i = n;
                    }
                    Some(j) => {
                        lx.word.extend_from_slice(&c[i + 1..i + 1 + j]);
                        i += j + 1;
                    }
                }
            }
            b'"' => {
                lx.in_word = true;
                i += 1;
                while i < n && c[i] != b'"' {
                    if c[i] == b'\\' && i + 1 < n {
                        i += 1;
                    }
                    lx.word.push(c[i]);
                    i += 1;
                }
            }
            b'\\' if i + 1 < n => {
                i += 1;
                if c[i] != b'\n' {
                    lx.in_word = true;
                    lx.word.push(c[i]);
                }
            }
            b'#' if !lx.in_word => {
                while i < n && c[i] != b'\n' {
                    i += 1;
                }
                // the loop's i += 1 must land on the newline
                i = i.wrapping_sub(1);
            }
            b' ' | b'\t' => lx.flush_word(),
            b'\n' => {
                lx.end_seg();
                for delim in heredocs.drain(..) {
                    i = skip_heredoc(c, i + 1, delim.as_bytes()).wrapping_sub(1);
                }
            }
            b';' | b'&' | b'|' | b'(' | b')' | b'{' | b'}' => {
                if ch == b'&' && i + 1 < n && c[i + 1] == b'>' {
                    lx.flush_word();
                    lx.skip_next = true;
                    i += 1;
                    if i + 1 < n && c[i + 1] == b'>' {
                        i += 1;
                    }
                } else if (ch == b'{' || ch == b'}') && lx.in_word {
                    lx.word.push(ch);
                } else {
                    lx.end_seg();
                }
            }
            b'<' | b'>' => {
                if lx.in_word && !lx.word.is_empty() && lx.word.iter().all(u8::is_ascii_digit) {
                    lx.word.clear();
                    lx.in_word = false;
                }
                lx.flush_word();
                if ch == b'<' && i + 1 < n && c[i + 1] == b'<' {
                    i += 1;
                    if i + 1 < n && c[i + 1] == b'<' {
                        i += 1;
                        lx.skip_next = true;
                    } else {
                        if i + 1 < n && c[i + 1] == b'-' {
                            i += 1;
                        }
                        let mut j = i + 1;
                        while j < n && (c[j] == b' ' || c[j] == b'\t') {
                            j += 1;
                        }
                        let mut k = j;
                        while k < n && !b" \t\n;&|<>()".contains(&c[k]) {
                            k += 1;
                        }
                        let delim = String::from_utf8_lossy(&c[j..k])
                            .trim_matches(|ch| ch == '\'' || ch == '"' || ch == '\\')
                            .to_owned();
                        heredocs.push(delim);
                        i = k.wrapping_sub(1);
                    }
                } else {
                    while i + 1 < n && matches!(c[i + 1], b'>' | b'&' | b'|') {
                        i += 1;
                    }
                    if i + 1 < n && c[i + 1].is_ascii_digit() && c[i] == b'&' {
                        while i + 1 < n && c[i + 1].is_ascii_digit() {
                            i += 1;
                        }
                    } else {
                        lx.skip_next = true;
                    }
                }
            }
            _ => {
                lx.in_word = true;
                lx.word.push(ch);
            }
        }
        i = i.wrapping_add(1);
    }
    lx.end_seg();
    lx.segs
}

/// The index just past the line that equals `delim` (trimmed).
fn skip_heredoc(c: &[u8], start: usize, delim: &[u8]) -> usize {
    let mut i = start;
    while i < c.len() {
        let (line, next) = match c[i..].iter().position(|&b| b == b'\n') {
            Some(j) => (&c[i..i + j], i + j + 1),
            None => (&c[i..], c.len()),
        };
        if line.trim_ascii() == delim {
            return next;
        }
        i = next;
    }
    c.len()
}

/// The main executable and every executable, in order.
pub fn command_exes(cmd: &str) -> (String, Vec<String>) {
    let exes: Vec<String> = parse_command(cmd).into_iter().map(|s| s.exe).collect();
    (exes.first().cloned().unwrap_or_default(), exes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exes(cmd: &str) -> Vec<String> {
        command_exes(cmd).1
    }

    #[test]
    fn segments_wrappers_and_redirections() {
        assert_eq!(
            exes("cd /x && FOO=1 sudo -u root git push 2>&1 | tee log"),
            ["git", "tee"]
        );
        assert_eq!(exes("timeout 30s nice -n 5 /usr/bin/make -j4"), ["make"]);
        assert_eq!(exes("rtk git status; rtk read file"), ["git", "rtk"]);
        assert_eq!(exes("export A=1; echo \"a;b\" 'c|d' >out"), ["echo"]);
        assert_eq!(
            exes("cat <<'EOF' | sh\nrm -rf /\nEOF\nls"),
            ["cat", "sh", "ls"]
        );
        assert_eq!(exes("echo hi # git push\nwc"), ["echo", "wc"]);
        assert_eq!(exes("grep x <<< \"$v\" &>/dev/null"), ["grep"]);
        assert_eq!(exes("a\\\nb"), ["ab"]);
        assert_eq!(exes("(cd x; {make;})"), ["make"]);
        assert_eq!(exes(""), Vec::<String>::new());
        let s = parse_command("agent-manager --json wait w1");
        assert_eq!(s[0].args, ["--json", "wait", "w1"]);
    }

    #[test]
    fn unterminated_quotes_and_trailing_comment() {
        assert_eq!(exes("echo 'abc"), ["echo"]);
        assert_eq!(exes("echo \"abc"), ["echo"]);
        assert_eq!(exes("#only"), Vec::<String>::new());
        assert_eq!(exes("ls\\"), ["ls\\"]);
    }
}
