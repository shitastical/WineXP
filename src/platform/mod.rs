//! Host integration: everything that talks to the real machine.
//!
//! `vfs` bridges the Wine `C:\` prefix, `wine` runs installed Windows programs,
//! `registry` reads Wine's registry hives, `sysinfo` reads host hardware facts,
//! `sound` plays XP system sounds, `browser` captures WebKit snapshots, `setup`
//! owns the per-user installation layout, and `update` is the verified
//! self-update engine.
//!
//! Code here performs I/O and must report failure to the caller as a `Result`;
//! it never paints, and it never aborts the process.
pub mod browser;
pub mod programs;
pub mod registry;
pub mod setup;
pub mod sound;
pub mod sysinfo;
pub mod update;
pub mod vfs;
pub mod wine;
