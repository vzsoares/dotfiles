//! ctrl+g on the panel's side: asking for the editor and taking the text back.

use super::App;
use crate::editor::Edited;

/// Where an edit stands. While it is not idle no key reaches the panel.
#[derive(Debug, Default, PartialEq)]
pub(super) enum Editing {
    #[default]
    Idle,
    /// The text to hand the editor, until the runtime takes it.
    Asked(String),
    Running,
}

impl App {
    pub(super) fn ask_editor(&mut self) {
        // What was read would land under the edit.
        if self.reading() {
            return;
        }
        if let Some(b) = self.text_box() {
            self.editing = Editing::Asked(b.for_editor());
        }
    }

    /// The text to edit, once per ctrl+g.
    pub(crate) fn take_edit(&mut self) -> Option<String> {
        match std::mem::replace(&mut self.editing, Editing::Running) {
            Editing::Asked(text) => Some(text),
            other => {
                self.editing = other;
                None
            }
        }
    }

    pub(crate) fn edited(&mut self, result: Edited) {
        self.editing = Editing::Idle;
        match result {
            Edited::Saved(text) => {
                if let Some(b) = self.text_box() {
                    b.edited(&text);
                }
            }
            Edited::Same => {}
            Edited::Failed(why) => self.note_paste(&format!("{why}: text unchanged")),
            Edited::Kept { why, file } => {
                let file = file.strip_prefix(&self.home).map_or_else(
                    |_| file.display().to_string(),
                    |p| format!("~/{}", p.display()),
                );
                self.note_paste(&format!("{why}: text unchanged; your save is in {file}"));
            }
        }
    }
}
