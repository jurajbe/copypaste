//! Platform-independent core: what gets remembered, for how long, and what
//! counts as a password. The macOS app in `main.rs` is a thin shell around it.

pub mod engine;
pub mod history;
pub mod secret;
