//! Single-player character rendering on the presenting graphics list.
//! The picture is already in RENDER_TARGET. Separate interface planes,
//! the performance panel and the VISE menus are drawn after this pass.

use super::{Host, HostList, screen_light::Depth};
use std::ffi::c_void;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use windows::{
    Win32::Graphics::Direct3D12::ID3D12Resource,
    core::{IUnknown, Interface},
};

type Ptr = *mut c_void;
type Keep = unsafe extern "C" fn(Ptr, Ptr);
/// Owner, device, graphics list, back buffer, R32 scene buffer, retention
/// context, retention function. See tools/lucia/scene.h for the C++ ABI.
pub type Draw = unsafe extern "C" fn(usize, Ptr, Ptr, Ptr, Ptr, Ptr, Keep) -> u32;

static OWNER: Mutex<Option<(usize, Draw, bool)>> = Mutex::new(None);
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub(super) fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// # Safety
/// Keep the owner and callback valid until a matching disconnect returns.
/// Calls are synchronous. Borrow the arguments only until return and keep
/// every referenced COM object through the provided function before use.
/// Never submit, close or reset the list, retain its back buffer, or call
/// back into registration while recording.
pub unsafe fn connect(owner: usize, draw: Option<Draw>) -> bool {
    register(owner, draw, false)
}

/// # Safety
/// Follow the contract of `connect` and accept a null scene buffer if there
/// was no new depth dispatch. Only a previously depth-tested image may be
/// composited in that case.
pub unsafe fn connect_repeat(owner: usize, draw: Option<Draw>) -> bool {
    register(owner, draw, true)
}

fn register(owner: usize, draw: Option<Draw>, repeat: bool) -> bool {
    if owner == 0 || (draw.is_some() && std::env::var("JAXE_LUCIA_RIG").as_deref() != Ok("1")) {
        return false;
    }
    let mut slot = OWNER.lock().unwrap_or_else(|p| p.into_inner());
    match (*slot, draw) {
        (None, Some(f)) => *slot = Some((owner, f, repeat)),
        (Some((id, _, version)), None) if id == owner && repeat == version => *slot = None,
        _ => return false,
    }
    ACTIVE.store(slot.is_some(), Ordering::Release);
    true
}

unsafe extern "C" fn retain(context: Ptr, resource: Ptr) {
    // SAFETY: record supplied the context for the duration of this call.
    let list = unsafe { &*context.cast::<HostList>() };
    // SAFETY: the caller supplies a live COM object. HostList takes a ref.
    if let Some(object) = unsafe { IUnknown::from_raw_borrowed(&resource) } {
        list.keep(object);
    }
}

pub(super) fn record(h: &Host, list: &HostList, back: &ID3D12Resource, depth: Option<Depth>) {
    let slot = OWNER.lock().unwrap_or_else(|p| p.into_inner());
    let Some((id, draw, repeat)) = *slot else {
        return;
    };
    let data = if let Some(depth) = depth {
        let ptr = depth.buffer().as_raw();
        // Keep the plane until both producing and presenting lists retire.
        list.hold(Box::new(depth));
        ptr
    } else if repeat {
        std::ptr::null_mut()
    } else {
        return;
    };
    // SAFETY: registration is held across recording, all arguments are live
    // on the same host, and no title memory or queue is handed out.
    let drew = unsafe {
        draw(
            id,
            h.device.as_raw(),
            list.list.as_raw(),
            back.as_raw(),
            data,
            std::ptr::from_ref(list).cast_mut().cast(),
            retain,
        )
    };
    if drew != 0 && !data.is_null() {
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| tracing::info!("character pass recorded with scene depth"));
    }
}
