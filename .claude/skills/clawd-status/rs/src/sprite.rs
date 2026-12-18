//! Sprite frames and the half-block renderer.
//!
//! Each character is one pixel; two pixel rows pack into one terminal row with
//! the upper half block, top pixel as foreground and bottom as background.

pub const WIDTH: usize = 11;

const IDLE: [&str; 4] = [
    ".CCCCCCCC..\n.CKCCCCKC..\nCCCCCCCCCC.\n.CCCCCCCC..\n.C.C..C.C..\n.C.C..C.C..",
    "...........\n.CCCCCCCC..\n.CKCCCCKC..\nCCCCCCCCCC.\n.CCCCCCCC..\n.C.C..C.C..",
    ".CCCCCCCC..\n.CKCCCCKC..\nCCCCCCCCCC.\n.CCCCCCCC..\n.C.C..C.C..\n.C.C..C.C..",
    ".CCCCCCCC..\n.CCCCCCCC..\nCCCCCCCCCC.\n.CCCCCCCC..\n.C.C..C.C..\n.C.C..C.C..",
];

const WORK: [&str; 4] = [
    ".CCCCCCCC..\nCCKCCCCKCC.\n.CCCCCCCC..\n.CCCCCCCC..\n.C.C..C.C..\n.C.C..C.C..",
    ".CCCCCCCC..\n.CKCCCCKC..\nCCCCCCCCCC.\n.CCCCCCCC..\n.C.C..C.C..\n......C.C..",
    ".CCCCCCCC..\n.CKCCCCKC..\n.CCCCCCCC..\nCCCCCCCCCC.\n.C.C..C.C..\n.C.C..C.C..",
    ".CCCCCCCC..\n.CKCCCCKC..\nCCCCCCCCCC.\n.CCCCCCCC..\n.C.C..C.C..\n.C.C.......",
];

const WAIT: [&str; 3] = [
    ".CCCCCCCC.Y\nCCKCCCCKCCY\n.CCCCCCCC.Y\n.CCCCCCCC..\n.C.C..C.C..\n.C.C..C.C.Y",
    ".CCCCCCCC.Y\nCCKCCCCKCCY\n.CCCCCCCC.Y\n.CCCCCCCC..\n.C.C..C.C..\n.C.C..C.C.Y",
    ".CCCCCCCC..\nCCKCCCCKCC.\n.CCCCCCCC..\n.CCCCCCCC..\n.C.C..C.C..\n.C.C..C.C..",
];

fn color(c: u8) -> Option<&'static str> {
    match c {
        b'C' => Some("242;96;76"),
        b'K' => Some("20;20;20"),
        b'Y' => Some("246;193;119"),
        b'R' => Some("235;111;146"),
        _ => None,
    }
}

/// The frame for `state` at `tick`; unknown states animate as idle.
pub fn frame(state: &str, tick: u64) -> &'static str {
    let cycle: &[&str] = match state {
        "work" | "working" => &WORK,
        "wait" | "waiting" => &WAIT,
        _ => &IDLE,
    };
    cycle[(tick % cycle.len() as u64) as usize]
}

/// One ANSI string per terminal row. Each row opens with a reset so Claude
/// Code's leading-whitespace strip never shifts a row that starts transparent.
pub fn render(frame: &str) -> Vec<String> {
    let px: Vec<&[u8]> = frame.lines().map(str::as_bytes).collect();
    px.chunks(2)
        .map(|pair| {
            let top = pair[0];
            let bot = pair.get(1).copied().unwrap_or(b"");
            let mut out = String::from("\x1b[0m");
            for x in 0..WIDTH {
                let t = top.get(x).copied().and_then(color);
                let b = bot.get(x).copied().and_then(color);
                match (t, b) {
                    (None, None) => out.push(' '),
                    (Some(t), None) => out.push_str(&format!("\x1b[38;2;{t}m▀\x1b[0m")),
                    (None, Some(b)) => out.push_str(&format!("\x1b[38;2;{b}m▄\x1b[0m")),
                    (Some(t), Some(b)) => out.push_str(&format!("\x1b[38;2;{t};48;2;{b}m▀\x1b[0m")),
                }
            }
            out
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_six_rows_of_full_width() {
        for f in IDLE.iter().chain(&WORK).chain(&WAIT) {
            let rows: Vec<&str> = f.lines().collect();
            assert_eq!(rows.len(), 6);
            assert!(rows.iter().all(|r| r.len() == WIDTH));
        }
    }

    #[test]
    fn unknown_state_is_idle_and_tick_wraps() {
        assert_eq!(frame("bogus", 5), IDLE[1]);
        assert_eq!(frame("waiting", 3), WAIT[0]);
        assert_eq!(frame("work", 1), WORK[1]);
    }

    #[test]
    fn rows_open_with_reset_and_use_half_blocks() {
        let rows = render(IDLE[0]);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| r.starts_with("\x1b[0m")));
        assert!(rows[0].contains("▀"));
    }
}
