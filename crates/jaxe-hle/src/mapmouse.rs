//! The world-map camera the DualSense touchpad drives in larp (`mapmouse`).
//! Jaxe has no such map camera hook yet, so the touchpad's map pan and
//! pinch-zoom do nothing here; its gameplay swipes (D-pad) still work.

/// Whether the world map is open and its camera can be driven. Always
/// `false` until Jaxe has a map camera hook.
pub fn is_map_active() -> bool {
    false
}

/// Pans the world map by a touchpad drag (screen fractions).
pub(crate) fn on_touchpad_drag(_dnx: f32, _dny: f32) {}

/// Zooms the world map by a pinch, in `WM_MOUSEWHEEL` units.
pub(crate) fn on_touchpad_zoom(_delta: i32) {}
