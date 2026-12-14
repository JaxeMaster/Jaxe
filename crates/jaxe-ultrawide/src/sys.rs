//! The Win32 calls the patches need (from VI-Ultrawide's sys.rs, MIT, PicaroDL).
use std::ffi::c_void;

unsafe extern "system" {
    pub fn VirtualAlloc(addr: *mut c_void, size: usize, ty: u32, protect: u32) -> *mut c_void;
    pub fn VirtualProtect(addr: *mut c_void, size: usize, new: u32, old: *mut u32) -> i32;
}
