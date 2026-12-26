//! What a prod run ask lets through, the panel's own drawing has to show.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use zen_inbox::text::{shows, stray_mark};

fn drawn(s: &str) -> String {
    let area = Rect::new(0, 0, 8, 1);
    let mut buf = Buffer::empty(area);
    buf.set_string(0, 0, s, Style::default());
    buf.content.iter().map(|c| c.symbol()).collect()
}

#[test]
fn every_character_that_shows_is_drawn() {
    let lost: Vec<u32> = ('\0'..=char::MAX)
        .filter(|c| shows(*c) && *c != ' ')
        .filter(|c| {
            let inside = drawn(&format!("a{c}b")).contains(*c);
            // At the start of a line, only a refused stray mark may vanish.
            let first = drawn(&c.to_string()).contains(*c) || stray_mark(&c.to_string()).is_some();
            !inside || !first
        })
        .map(u32::from)
        .collect();
    assert!(lost.is_empty(), "{} not drawn: {lost:04x?}", lost.len());
}
