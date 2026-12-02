//! Claude Code as a chat (DECISIONS D17): its stream-json protocol, the transcript the chat
//! page shows, and the process (local or over ssh). UI-agnostic; the page is `app/claude_chat_view.rs`.

pub mod protocol;
pub mod session;
pub mod transcript;

pub use protocol::{Event, Image, ModelInfo, SlashCommand, claude_args};
pub use session::Session;
pub use transcript::{Item, Transcript};

#[cfg(test)]
mod tests;
