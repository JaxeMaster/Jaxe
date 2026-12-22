#![allow(unsafe_code, non_snake_case)]

pub const MODE_WINDOWED: i32 = 1;

pub fn mode_name(mode: i32) -> &'static str {
    match mode {
        MODE_WINDOWED => "Windowed",
        _ => "Fullscreen",
    }
}

pub fn apply_live(mode: i32) {
    let want_fullscreen = mode != MODE_WINDOWED;
    jaxe_win32::window::set_fullscreen(want_fullscreen);
    jaxe_gpu::vk::swapchain::request_live_resize();
    super::log(&format!(
        "display: applied native {}",
        mode_name(mode),
    ));
}
