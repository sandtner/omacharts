//! The cockpit: Oliver's trading cockpit, built on omacharts.
//!
//! Everything the cockpit adds lives under this module, in files upstream
//! never has. Upstream's own files only get registration lines, each marked
//! `// cockpit:`, so `git grep -n "cockpit:"` lists every place this branch
//! touches upstream, and a rebase onto upstream can only conflict there.
//!
//! The cockpit runs beside upstream omacharts: its own session bus name and
//! its own data folder, so the two never hand each other commands or share a
//! database that one of them has migrated.
//!
//! Design: vault note "omacharts - Mac app development base", Part 4, and
//! `sandtner/trading-desk` (`PLAN.md`).

/// The session bus name, the desktop file and the icon: not upstream's, so
/// a cockpit window and an omacharts window can be open at the same time.
pub const APP_ID: &str = "com.sandtner.OmachartsCockpit";

/// The folder under `$XDG_DATA_HOME` (or `~/.local/share`) that holds the
/// cockpit's settings and price cache: not upstream's, whose newer migrations
/// would otherwise lock an older cockpit out, or the other way round.
pub const DATA_DIR: &str = "omacharts-cockpit";

pub mod alerts;
pub mod backtest;
pub mod desk;
pub mod desk_api;
pub mod desk_login;
pub mod desk_overview;
pub mod lots;
pub mod marks;
pub mod portfolio;
pub mod sidebar;

pub use marks::with_marks;
