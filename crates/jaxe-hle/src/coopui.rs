//! Co-op's places in the overlay: this build has none, so co-op draws its status, name tag and notices in
//! small click-through windows of its own over the game's (borderless windowed; `jaxe_coop::screen::window`),
//! and its menu is its own (F6). Same names as a fork with places, doing nothing.

pub use jaxe_abi::panel::Panel;

/// No places of the program's own: co-op uses its windows.
pub const HAS_PLACES: bool = false;

pub fn set_present_hook(_hook: fn()) {}
pub fn show_status(_panel: Panel) {}
pub fn hide_status() {}
pub fn show_tag(_panel: Panel) {}
pub fn move_tag(_x: f32, _y: f32) {}
pub fn hide_tag() {}
pub fn show_toast(_panel: Panel) {}
pub fn hide_toast() {}
pub fn slide(_off: f32) {}
