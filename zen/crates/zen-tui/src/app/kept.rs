//! A text box whose unsent text is kept per place and shown again only there.

use std::collections::HashMap;
use std::hash::Hash;

use crate::textbox::TextBox;

pub(super) struct Kept<K> {
    /// The box of the place it was last opened from.
    pub now: TextBox,
    pub at: K,
    /// The other places' text; never blank.
    away: HashMap<K, TextBox>,
}

impl<K: Clone + Default + Eq + Hash> Kept<K> {
    pub fn new(now: TextBox) -> Self {
        Kept {
            now,
            at: K::default(),
            away: HashMap::new(),
        }
    }

    /// Shows the text typed at `at`, else an empty box from `fresh`.
    pub fn open(&mut self, at: &K, fresh: impl FnOnce() -> TextBox) {
        if *at == self.at {
            return;
        }
        let next = self.away.remove(at).unwrap_or_else(fresh);
        let left = std::mem::replace(&mut self.now, next);
        let from = std::mem::replace(&mut self.at, at.clone());
        if !left.is_blank() {
            self.away.insert(from, left);
        }
    }

    /// `flying`: the box on screen is being sent.
    pub fn unsent(&self, flying: bool) -> bool {
        (!flying && !self.now.is_blank()) || !self.away.is_empty()
    }
}
