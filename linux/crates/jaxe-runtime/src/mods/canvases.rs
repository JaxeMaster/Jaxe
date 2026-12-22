//! Which mod made each overlay canvas, so a mod can free its canvases outside a pass and a closed
//! mod's are freed.
//!
//! Canvases live in the overlay surface and can only be destroyed during a pass. Each mod's
//! callback gets a copy of the surface whose `canvas_create` and `canvas_destroy` note the owner
//! and forward to the surface's own; a canvas released between passes is destroyed at the start of
//! the next pass, before any mod draws.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use super::Overlay;

type Create = unsafe extern "C" fn(usize, u32, u32) -> u32;
type Destroy = unsafe extern "C" fn(usize, u32);

#[derive(Default)]
pub(super) struct Registry {
    owners: Mutex<HashMap<u32, usize>>,
    released: Mutex<Vec<u32>>,
    pending: AtomicBool,
}

/// The mod drawing on this thread now, and the surface's own canvas calls.
#[derive(Clone, Copy)]
struct Pass {
    registry: *const Registry,
    owner: usize,
    create: Create,
    destroy: Destroy,
}

thread_local! {
    static PASS: Cell<Option<Pass>> = const { Cell::new(None) };
}

impl Registry {
    /// Queues `id` for the next pass when `owner` made it and it is still there.
    pub(super) fn release(&self, owner: usize, id: u32) -> bool {
        let mut owners = self.owners.lock().unwrap_or_else(|e| e.into_inner());
        if owners.get(&id) != Some(&owner) {
            return false;
        }
        owners.remove(&id);
        drop(owners);
        self.queue(vec![id]);
        true
    }

    /// Queues every canvas `owner` still holds.
    pub(super) fn close(&self, owner: usize) {
        let mut ids = Vec::new();
        self.owners.lock().unwrap_or_else(|e| e.into_inner()).retain(|&id, &mut o| {
            if o == owner {
                ids.push(id);
            }
            o != owner
        });
        self.queue(ids);
    }

    fn queue(&self, ids: Vec<u32>) {
        if ids.is_empty() {
            return;
        }
        self.released.lock().unwrap_or_else(|e| e.into_inner()).extend(ids);
        self.pending.store(true, Ordering::Release);
    }

    /// Destroys the queued canvases on `surface`. One atomic load when none are queued.
    pub(super) fn destroy_released(&self, surface: &Overlay) {
        if !self.pending.load(Ordering::Acquire) || !self.pending.swap(false, Ordering::AcqRel) {
            return;
        }
        let ids = std::mem::take(&mut *self.released.lock().unwrap_or_else(|e| e.into_inner()));
        for id in ids {
            // SAFETY: `surface` is live for this pass.
            unsafe { (surface.canvas_destroy)(surface.ctx, id) };
        }
    }

    /// Runs `draw` with a copy of `surface` whose canvases are noted as `owner`'s.
    pub(super) fn draw_as(&self, owner: usize, surface: &Overlay, draw: impl FnOnce(&Overlay)) {
        let own = Overlay { canvas_create: create, canvas_destroy: destroy, ..*surface };
        let pass = Pass {
            registry: self,
            owner,
            create: surface.canvas_create,
            destroy: surface.canvas_destroy,
        };
        let before = PASS.replace(Some(pass));
        draw(&own);
        PASS.set(before);
    }

    /// A canvas destroyed in a pass, by anyone, is no one's and needs no release.
    fn forget(&self, id: u32) {
        self.owners.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        if self.pending.load(Ordering::Acquire) {
            self.released.lock().unwrap_or_else(|e| e.into_inner()).retain(|&r| r != id);
        }
    }
}

unsafe extern "C" fn create(ctx: usize, width: u32, height: u32) -> u32 {
    let Some(pass) = PASS.get() else { return 0 };
    // SAFETY: `pass` holds the surface's own call for the pass `ctx` belongs to.
    let id = unsafe { (pass.create)(ctx, width, height) };
    if id != 0 {
        // SAFETY: the registry outlives the `draw_as` call that set `pass`.
        let registry = unsafe { &*pass.registry };
        registry.owners.lock().unwrap_or_else(|e| e.into_inner()).insert(id, pass.owner);
    }
    id
}

unsafe extern "C" fn destroy(ctx: usize, id: u32) {
    let Some(pass) = PASS.get() else { return };
    // SAFETY: as in `create`.
    unsafe { (pass.destroy)(ctx, id) };
    unsafe { &*pass.registry }.forget(id);
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU32, Ordering};

    use jaxe_mod::{HostApi, ModCallbacks};

    use crate::mods::tests::discovered;
    use crate::mods::{Entry, HostServices, InitEnv, Overlay, input};

    #[test]
    fn a_released_canvas_goes_before_the_next_pass_and_only_its_maker_may_release_it() {
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Seen {
            Made(usize, u32),
            Destroyed(u32),
            Drew(usize),
        }
        static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());
        static NEXT_ID: AtomicU32 = AtomicU32::new(0);
        // 0: each mod makes a canvas; 1: the second mod destroys canvas 2.
        static STEP: AtomicU32 = AtomicU32::new(0);
        let seen = || std::mem::take(&mut *SEEN.lock().unwrap());

        unsafe extern "C" fn surface_create(_: usize, _: u32, _: u32) -> u32 {
            NEXT_ID.fetch_add(1, Ordering::Relaxed) + 1
        }
        unsafe extern "C" fn surface_destroy(_: usize, id: u32) {
            SEEN.lock().unwrap().push(Seen::Destroyed(id));
        }
        unsafe extern "C" fn overlay(user: usize, surface: *const Overlay) {
            let s = unsafe { &*surface };
            SEEN.lock().unwrap().push(Seen::Drew(user));
            match STEP.load(Ordering::Relaxed) {
                0 => {
                    let id = unsafe { (s.canvas_create)(s.ctx, 4, 4) };
                    SEEN.lock().unwrap().push(Seen::Made(user, id));
                }
                1 if user == 2 => unsafe { (s.canvas_destroy)(s.ctx, 2) },
                _ => {}
            }
        }
        unsafe extern "C" fn entry<const USER: usize>(_: *const HostApi, cb: *mut ModCallbacks) -> bool {
            let cb = unsafe { &mut *cb };
            cb.user = USER;
            cb.overlay = Some(overlay);
            true
        }

        let dir = tempfile::tempdir().unwrap();
        let mut env = InitEnv::new(dir.path(), 0x10000, 0x1000, 0, HostServices::noop(), input::InputState::new());
        let one = env.init(&discovered("one", &dir.path().join("one")), Entry::Native(entry::<1>)).unwrap();
        let two = env.init(&discovered("two", &dir.path().join("two")), Entry::Native(entry::<2>)).unwrap();
        let runtime = env.finish(vec![one, two], false, |_| Ok(())).unwrap();
        let release = |m: usize, id| {
            let api = runtime.loaded[m]._host_api.0.session;
            unsafe { (api.canvas_release)(api.ctx, id) }
        };
        let mut canvas = jaxe_gpu::hud::ModCanvas::default();
        let mut pass = || {
            canvas.collect((64, 64), |s| {
                runtime.render_overlay(&Overlay { canvas_create: surface_create, canvas_destroy: surface_destroy, ..*s });
            });
        };

        pass();
        assert_eq!(seen(), [Seen::Drew(1), Seen::Made(1, 1), Seen::Drew(2), Seen::Made(2, 2)]);
        assert!(!release(0, 2), "the first mod releases the second's canvas");
        assert!(release(0, 1));
        assert!(!release(0, 1), "a second release");
        assert!(seen().is_empty(), "destroyed outside a pass");

        STEP.store(1, Ordering::Relaxed);
        pass();
        assert_eq!(seen(), [Seen::Destroyed(1), Seen::Drew(1), Seen::Drew(2), Seen::Destroyed(2)]);
        assert!(!release(1, 2), "released after its maker destroyed it in a pass");

        STEP.store(0, Ordering::Relaxed);
        pass();
        assert_eq!(seen().len(), 4);
        runtime.shutdown(false);
        pass();
        let mut after = seen();
        after.sort_by_key(|s| if let Seen::Destroyed(id) = s { *id } else { 0 });
        assert_eq!(after, [Seen::Destroyed(3), Seen::Destroyed(4)], "closed mods' canvases");
    }
}
