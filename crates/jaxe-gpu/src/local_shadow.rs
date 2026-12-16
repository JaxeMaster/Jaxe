//! Adapted from VODKA PR 3392 (GPL-3.0), commit 5201cd9fee055feb76cbd186931787dc0f1ceebd.
//! Jaxe 2026-12-16: AMD-only opt-in, observation counts, native identity checks and allocator kinds.
//! Launcher build workaround for a full clear and auxiliary draws reusing a local
//! shadow map after the scene's depth pass. Keep the original view available
//! for sampling and give the auxiliary list its own write-only target.
mod history {
    //! Track a recurring main-view depth target without retaining game resources.
    #[derive(Default)]
    pub(super) struct History {
        key: (usize, usize),
        last: u64,
        streak: u32,
    }

    impl History {
        pub(super) const fn new() -> Self {
            Self {
                key: (0, 0),
                last: 0,
                streak: 0,
            }
        }

        pub(super) fn observe(&mut self, key: (usize, usize), frame: u64) {
            if self.key == key && self.last == frame {
                return;
            }
            let consecutive = self.key == key && self.last.checked_add(1) == Some(frame);
            self.streak = if consecutive {
                self.streak.saturating_add(1)
            } else {
                1
            };
            self.key = key;
            self.last = frame;
        }

        pub(super) fn matches(&self, key: (usize, usize), frame: u64) -> bool {
            self.streak >= 2
                && key == self.key
                && frame.checked_sub(self.last).is_some_and(|age| age <= 3)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::History;
        const MAP: (usize, usize) = (1, 2);

        #[test]
        fn requires_two_distinct_consecutive_frames() {
            let mut h = History::new();
            h.observe(MAP, 20);
            h.observe(MAP, 20);
            assert!(!h.matches(MAP, 21));
            h.observe(MAP, 22);
            assert!(!h.matches(MAP, 22));
            h.observe(MAP, 23);
            assert!(h.matches(MAP, 23));
            assert!(h.matches(MAP, 26));
            assert!(!h.matches(MAP, 27));
            assert!(!h.matches(MAP, 22));
        }

        #[test]
        fn a_recycled_address_must_requalify() {
            let mut h = History::new();
            h.observe(MAP, 1);
            h.observe(MAP, 2);
            assert!(!h.matches((1, 3), 2));
            assert!(!h.matches((3, 2), 2));
            h.observe((1, 3), 3);
            assert!(!h.matches((1, 3), 4));
            assert!(!h.matches(MAP, 4));
        }
    }
}

use crate::host::HostList;
use crate::pipeline::host::HostPipeline;
use history::History;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

static HISTORY: Mutex<History> = Mutex::new(History::new());

// Observe by default only in detailed diagnostics. Never redirect without opt-in.
fn mode() -> u8 {
    static MODE: OnceLock<u8> = OnceLock::new();
    *MODE.get_or_init(|| {
        if !jaxe_shader::emit::host_is_amd_vendor() {
            return 0;
        }
        let mode = match std::env::var("JAXE_LOCAL_SHADOW_ISOLATION").as_deref() {
            Ok("1") => 2,
            Ok("observe") => 1,
            Err(_) if crate::lighting_probe::enabled() => 1,
            _ => 0,
        };
        tracing::info!(mode, "AMD local shadow mode (0 off, 1 observe, 2 isolate)");
        mode
    })
}
const OBSERVED: u8 = 5;
const EMPTY: u8 = 0;
const SKIN: u8 = 1;
const PAIR: u8 = 2;
const OTHER: u8 = 3;
const PRIVATE: u8 = 4;

struct Scratch {
    texture: ID3D12Resource,
    view: D3D12_DEPTH_STENCIL_VIEW_DESC,
    draws: u32,
}

// A list is recorded by one worker at a time. As with other per-list
// recording state, the submission and reset are externally synchronized.
#[derive(Default)]
pub(crate) struct OnList {
    phase: AtomicU8,
    observed_draws: AtomicUsize,
    resource: AtomicUsize,
    native: AtomicUsize,
    scratch: Mutex<Option<Scratch>>,
}

impl OnList {
    pub(crate) fn reset(&self) {
        if self.phase.swap(EMPTY, Relaxed) == PRIVATE {
            self.scratch
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
        }
    }

    pub(crate) fn drawn(&self, list: &HostList, resource: usize, p: &HostPipeline) {
        if mode() == 0 {
            return;
        }
        let phase = self.phase.load(Relaxed);
        if phase == OBSERVED {
            if self.resource.load(Relaxed) == resource {
                self.observed_draws.fetch_add(1, Relaxed);
            }
            return;
        }
        if phase == OTHER {
            return;
        }
        if phase == PRIVATE {
            if self.resource.load(Relaxed) == resource
                && crate::resource::host_resource(resource as crate::object::This)
                    .is_some_and(|t| t.as_raw() as usize == self.native.load(Relaxed))
            {
                self.bind_private(list);
            }
            return;
        }
        if phase != EMPTY && self.resource.load(Relaxed) != resource {
            self.phase.store(OTHER, Relaxed);
            return;
        }
        if phase == PAIR {
            return;
        }
        let [mesh, pixel] = p.stages.as_slice() else {
            if phase == EMPTY {
                self.phase.store(OTHER, Relaxed);
            }
            return;
        };
        match (phase, mesh.shader.hash.as_str(), pixel.shader.hash.as_str()) {
            (EMPTY, "f0c7efd2aceb2aaa", "7d85c9cab3c80721") => {
                // MS_VS_DepthSkin / PS_LinearDepthOpaque, followed by
                // MS_VS_LinearDepthPreSkin / PS_LinearDepth on this same DSV.
                let Some(texture) = crate::resource::host_resource(resource as crate::object::This)
                else {
                    self.phase.store(OTHER, Relaxed);
                    return;
                };
                self.native.store(texture.as_raw() as usize, Relaxed);
                self.resource.store(resource, Relaxed);
                self.phase.store(SKIN, Relaxed);
            }
            (SKIN, "75dd8eca48991f6f", "66a58953109df25c") => self.phase.store(PAIR, Relaxed),
            (EMPTY, _, _) => self.phase.store(OTHER, Relaxed),
            _ => {}
        }
    }

    // Publish the observation in submission order, not worker recording order.
    pub(crate) fn submitted(&self) {
        match self.phase.load(Relaxed) {
            OBSERVED => {
                tracing::info!(
                    frame = crate::queue::presented() + 1,
                    draws = self.observed_draws.load(Relaxed),
                    "AMD local shadow isolation candidate (unchanged)"
                );
            }
            PAIR => {
                let key = (self.resource.load(Relaxed), self.native.load(Relaxed));
                HISTORY
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .observe(key, crate::queue::presented() + 1);
            }
            PRIVATE => {
                if let Some(s) = self
                    .scratch
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                {
                    tracing::info!(
                        frame = crate::queue::presented() + 1,
                        draws = s.draws,
                        "local shadow isolation applied"
                    );
                }
            }
            _ => {}
        }
    }

    pub(crate) fn clear(
        &self,
        list: &HostList,
        resource: usize,
        texture: &ID3D12Resource,
        view: Option<D3D12_DEPTH_STENCIL_VIEW_DESC>,
        full: bool,
    ) -> Option<ID3D12Resource> {
        if mode() == 0 || list.kind != crate::allocators::DIRECT {
            return None;
        }
        if self.phase.load(Relaxed) == PRIVATE {
            return self
                .scratch
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .filter(|_| {
                    self.resource.load(Relaxed) == resource
                        && self.native.load(Relaxed) == texture.as_raw() as usize
                })
                .map(|s| s.texture.clone());
        }
        if self.phase.swap(OTHER, Relaxed) != EMPTY || !full {
            return None;
        }
        let key = (resource, texture.as_raw() as usize);
        if !HISTORY
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .matches(key, crate::queue::presented() + 1)
        {
            return None;
        }
        let view = view?;
        if !matches!(
            view.ViewDimension,
            D3D12_DSV_DIMENSION_TEXTURE2D | D3D12_DSV_DIMENSION_TEXTURE2DARRAY
        ) || view.Flags.0 != 0
            || view.Format != DXGI_FORMAT_D16_UNORM
        {
            return None;
        }
        // SAFETY: the caller holds the live clear target.
        let mut desc = unsafe { texture.GetDesc() };
        if desc.Width != 1024
            || desc.Height != 1024
            || desc.Format != DXGI_FORMAT_R16_TYPELESS
            || desc.MipLevels != 1
            || desc.DepthOrArraySize != 1
            || desc.SampleDesc.Count != 1
        {
            return None;
        }
        if mode() == 1 {
            self.resource.store(resource, Relaxed);
            self.observed_draws.store(0, Relaxed);
            self.phase.store(OBSERVED, Relaxed);
            return None;
        }
        let host = crate::host::host()?;
        desc.Alignment = 0;
        desc.Layout = D3D12_TEXTURE_LAYOUT_UNKNOWN;
        desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: matching single-plane depth texture, kept in depth-write
        // state for its entire lifetime. No game SRVs refer to this allocation.
        let result = unsafe {
            host.device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_DEPTH_WRITE,
                None,
                &mut made,
            )
        };
        if let Err(error) = result {
            tracing::warn!(%error, "local shadow isolation unavailable, using original target");
            return None;
        }
        let target = made?;
        list.keep(&target);
        *self.scratch.lock().unwrap_or_else(|e| e.into_inner()) = Some(Scratch {
            texture: target.clone(),
            view,
            draws: 0,
        });
        self.resource.store(resource, Relaxed);
        self.native.store(texture.as_raw() as usize, Relaxed);
        self.phase.store(PRIVATE, Relaxed);
        Some(target)
    }

    fn bind_private(&self, list: &HostList) {
        let mut slot = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
        let Some(s) = slot.as_mut() else { return };
        let Some(host) = crate::host::host() else {
            return;
        };
        let handle = host.dsv(&s.texture, Some(&s.view));
        // SAFETY: only depth-only draws on the diverted list reach this point.
        // Rebind even if OMSetRenderTargets preceded the clear.
        unsafe {
            list.list
                .OMSetRenderTargets(0, None, false, Some(&raw const handle))
        };
        s.draws += 1;
    }
}
