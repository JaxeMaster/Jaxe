//! Opt-in counters for the indirect draw left unfinished during the teleport hang.
//! Only the matching pipeline gets diagnostic bytecode. Normal shader cache
//! entries must never reference the private UAV.
use crate::indirect::MeshWatch;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

const MESH: &str = "45f081396c2c59ba";
const PIXEL: &str = "59b1ba494f18c894";
const BYTES: u64 = 16;

pub(crate) fn watch(mesh: &str, pixel: &str) -> MeshWatch {
    match (mesh, pixel) {
        (MESH, PIXEL) => MeshWatch::Teleport,
        ("4e12d1e7c112dfc2", "a5650efaef2741c6") => MeshWatch::Original,
        _ => MeshWatch::Other,
    }
}

struct Buffer {
    resource: ID3D12Resource,
    mapped: usize,
}

static BUFFER: OnceLock<Option<Buffer>> = OnceLock::new();
static CODE: OnceLock<Option<Vec<u8>>> = OnceLock::new();
static BOUND: AtomicBool = AtomicBool::new(false);
static SKIPPED: AtomicU64 = AtomicU64::new(0);

fn buffer() -> Option<&'static Buffer> {
    BUFFER
        .get_or_init(|| {
            let (resource, mapped) =
                crate::host::host()?.shared_buffer(crate::hostmem::Pool::Diagnostics, BYTES)?;
            // SAFETY: this new, persistently mapped buffer is not yet published.
            unsafe { std::ptr::write_bytes(mapped, 0, BYTES as usize) };
            crate::host::name(&resource, || "teleport mesh output counters".into());
            Some(Buffer {
                resource,
                mapped: mapped as usize,
            })
        })
        .as_ref()
}

fn slot() -> u32 {
    jaxe_shader::emit::heap_view_slot() + 3
}

pub(crate) fn show(heap: &crate::descriptor::host::HostHeap, base: u32) {
    if !crate::indirect::mesh_guard_enabled() {
        return;
    }
    // Every view heap begins its dynamic range after the same title limit.
    if base + 3 != slot() {
        tracing::warn!(base, "teleport mesh counters unavailable in this heap");
        return;
    }
    if let Some(b) = buffer() {
        heap.raw_uav_at(slot(), &b.resource, 0, BYTES);
        BOUND.store(true, Relaxed);
    }
}

pub(crate) fn variant(container: &[u8]) -> Option<&'static [u8]> {
    CODE.get_or_init(|| {
        if buffer().is_none() {
            tracing::warn!("teleport mesh counter buffer unavailable");
            return None;
        }
        match jaxe_shader::emit::translate_mesh_probe(container, slot()) {
            Ok(shader) => {
                tracing::info!(
                    mesh = MESH,
                    pixel = PIXEL,
                    slot = slot(),
                    "teleport mesh output probe compiled"
                );
                Some(shader.dxil)
            }
            Err(error) => {
                tracing::warn!(
                    ?error,
                    "teleport mesh probe unavailable, using normal shader"
                );
                None
            }
        }
    })
    .as_deref()
}

pub(crate) fn skipped() {
    SKIPPED.fetch_add(1, Relaxed);
}

pub(crate) fn active() -> bool {
    CODE.get().is_some() || SKIPPED.load(Relaxed) != 0
}

/// Dispatch counts lag until completed command lists are recycled. Output
/// counters are live, best-effort u32 snapshots, never cleared during play.
pub(crate) fn summary(dispatch: &[u64]) -> String {
    let output = if BOUND.load(Relaxed)
        && CODE.get().is_some_and(Option::is_some)
        && let Some(Some(b)) = BUFFER.get()
    {
        let [v, p, i] = [0, 1, 2].map(|k| {
            // SAFETY: the mapping lives for the process. Each aligned dword
            // lies within BYTES and is only updated by GPU atomic adds.
            unsafe { (b.mapped as *const u32).add(k).read_volatile() }
        });
        format!(
            "vertex_exports_rejected={v} primitive_exports_rejected={p} invalid_triangles_culled={i}"
        )
    } else {
        "output_probe=unavailable".into()
    };
    format!(
        "teleport mesh guard {MESH}/{PIXEL} completed_records={} invalid_dimensions={} budget_drops={} unguarded_draws={} {output}",
        dispatch[0],
        dispatch[1],
        dispatch[2],
        SKIPPED.load(Relaxed)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_pair_only() {
        assert!(watch(MESH, PIXEL) == MeshWatch::Teleport);
        assert!(watch("4e12d1e7c112dfc2", "a5650efaef2741c6") == MeshWatch::Original);
        assert!(watch(MESH, "a5650efaef2741c6") == MeshWatch::Other);
        assert!(watch("4e12d1e7c112dfc2", PIXEL) == MeshWatch::Other);
        assert!(watch(PIXEL, MESH) == MeshWatch::Other);
    }
}
