//! Co-op on screen: its status panel, the other player's name tag, the notices
//! ([`panels`], [`feed`]) and its page of the settings menu ([`menu`]). The overlay
//! draws them in its own places, through [`crate::host`]; the program calls [`feed::tick`]
//! at each present and the menu's page ([`menu::OTHER_PAGE`]) through its forwarders. On a
//! fork without those places co-op draws them in windows of its own ([`window`]).

#[cfg(windows)]
mod clip;
pub mod feed;
pub mod menu;
pub mod panels;
pub mod window;

pub use panels::install;
