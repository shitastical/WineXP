//! Shell core: the pieces that own desktop state rather than pixels.
//!
//! `app` drives the session lifecycle (boot, logon, desktop), `wm` owns the
//! window stack and focus rules, `settings` persists user preferences, and
//! `accounts` persists the local user list.
//!
//! Everything in here may depend on `crate::ui` for drawing constants, but the
//! reverse is not allowed: the UI layer never reaches into core state directly.
pub mod accounts;
pub mod app;
pub mod settings;
pub mod wm;
