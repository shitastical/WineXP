//! Presentation layer: XP design tokens and the chrome every window shares.
//!
//! `theme` holds the colour and metric constants taken from Windows XP SP3,
//! `assets` and `fonts` supply bitmap art and typefaces, and the remaining
//! modules draw reusable chrome: menu bars, the taskbar, the Start menu,
//! modal dialogs, balloon tips, and icons.
//!
//! This layer is deliberately stateless apart from the small widget-state
//! types it hands back to callers, so screens can compose it freely.
pub mod assets;
pub mod balloon;
pub mod fonts;
pub mod icons;
pub mod menu;
pub mod modal;
pub mod startmenu;
pub mod taskbar;
pub mod theme;
