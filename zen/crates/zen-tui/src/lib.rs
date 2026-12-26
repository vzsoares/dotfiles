//! The cockpit (`zen inbox watch`): one row per task and asking session, the
//! walk through a session's questions, notes, chats to chief and deliveries.

mod app;
mod cleanup;
pub mod clipboard;
mod editor;
pub mod guard;
pub mod input;
mod line;
mod md;
mod quota;
mod textbox;
mod view;
mod watch;

pub use app::Ctx;
pub use watch::run;
