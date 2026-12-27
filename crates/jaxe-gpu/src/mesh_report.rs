//! Opt-in counters for indirect draws left unfinished during teleport hangs.
//! Only the matching pipeline gets diagnostic bytecode. Normal shader cache
//! entries must never reference the private UAV.
use crate::indirect::MeshWatch;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

const MESH: &str = "45f081396c2c59ba";
const PIXEL: &str = "59b1ba494f18c894";
const FIRE_MESH: &str = "63083c777948927a";
const FIRE_PIXEL: &str = "b8ca32a6899b87fb";
const BYTES: u64 = 16;

pub(crate) static PROBES: [Probe; 2] = [
    Probe::new(0, "teleport", MESH, PIXEL),
    Probe::new(1, "wind-fire", FIRE_MESH, FIRE_PIXEL),
];

pub(crate) fn probe(watch: MeshWatch) -> Option<&'static Probe> {
    match watch {
        MeshWatch::Teleport => Some(&PROBES[0]),
        MeshWatch::WindFire => Some(&PROBES[1]),
        _ => None,
    }
}

pub(crate) fn watch(mesh: &str, pixel: &str) -> MeshWatch {
    match (mesh, pixel) {
        (MESH, PIXEL) => MeshWatch::Teleport,
        (FIRE_MESH, FIRE_PIXEL) => MeshWatch::WindFire,
        ("4e12d1e7c112dfc2", "a5650efaef2741c6") => MeshWatch::Original,
        _ => MeshWatch::Other,
    }
}

struct Buffer {
    resource: ID3D12Resource,
    mapped: usize,
}

pub(crate) struct Probe {
    index: usize,
    label: &'static str,
    mesh: &'static str,
    pixel: &'static str,
    buffer: OnceLock<Option<Buffer>>,
    code: OnceLock<Option<Vec<u8>>>,
    bound: AtomicBool,
    skipped: AtomicU64,
    first: std::sync::Once,
}

pub(crate) fn show(heap: &crate::descriptor::host::HostHeap, base: u32) {
    if !crate::indirect::mesh_probes_enabled() {
        return;
    }
    if base != jaxe_shader::emit::heap_view_slot() {
        tracing::warn!(base, "mesh counters unavailable in this heap");
        return;
    }
    for probe in &PROBES {
        if let Some(b) = probe.buffer() {
            heap.raw_uav_at(probe.slot(), &b.resource, 0, BYTES);
            probe.bound.store(true, Relaxed);
        }
    }
}

impl Probe {
    const fn new(
        index: usize,
        label: &'static str,
        mesh: &'static str,
        pixel: &'static str,
    ) -> Self {
        Self {
            index,
            label,
            mesh,
            pixel,
            buffer: OnceLock::new(),
            code: OnceLock::new(),
            bound: AtomicBool::new(false),
            skipped: AtomicU64::new(0),
            first: std::sync::Once::new(),
        }
    }
    fn buffer(&self) -> Option<&Buffer> {
        self.buffer
            .get_or_init(|| {
                let (resource, mapped) =
                    crate::host::host()?.shared_buffer(crate::hostmem::Pool::Diagnostics, BYTES)?;
                // SAFETY: this new, persistently mapped buffer is not yet published.
                unsafe { std::ptr::write_bytes(mapped, 0, BYTES as usize) };
                crate::host::name(&resource, || format!("{} mesh output counters", self.label));
                Some(Buffer {
                    resource,
                    mapped: mapped as usize,
                })
            })
            .as_ref()
    }

    fn slot(&self) -> u32 {
        jaxe_shader::emit::heap_view_slot() + 3 + self.index as u32
    }

    pub(crate) fn variant(&'static self, container: &[u8]) -> Option<&'static [u8]> {
        self.code
            .get_or_init(|| {
                if self.buffer().is_none() {
                    tracing::warn!(mesh = self.mesh, "mesh counter buffer unavailable");
                    return None;
                }
                match jaxe_shader::emit::translate_mesh_probe(container, self.slot()) {
                    Ok(shader) => {
                        tracing::info!(
                            mesh = self.mesh,
                            pixel = self.pixel,
                            slot = self.slot(),
                            "{} mesh output probe compiled",
                            self.label
                        );
                        Some(shader.dxil)
                    }
                    Err(error) => {
                        tracing::warn!(
                            mesh = self.mesh,
                            ?error,
                            "mesh probe unavailable, using normal shader"
                        );
                        None
                    }
                }
            })
            .as_deref()
    }

    pub(crate) fn recorded(&self) {
        self.first.call_once(|| {
            tracing::info!(
                frame = crate::frame::current(),
                mesh = self.mesh,
                pixel = self.pixel,
                "indirect mesh guard watching {} pair",
                self.label
            )
        });
    }

    pub(crate) fn skipped(&self) {
        self.skipped.fetch_add(1, Relaxed);
    }

    // Triplets 0 and 1 belong to the aggregate and the original watched pair.
    fn dispatch<'a>(&self, totals: &'a [u64]) -> &'a [u64] {
        let first = 6 + self.index * 3;
        &totals[first..first + 3]
    }

    pub(crate) fn active(&self, totals: &[u64]) -> bool {
        self.dispatch(totals)[0] != 0
            || self.code.get().is_some()
            || self.skipped.load(Relaxed) != 0
    }

    /// Dispatch counts lag until completed command lists are recycled. Output
    /// counters are live, best-effort u32 snapshots, never cleared during play.
    pub(crate) fn summary(&self, totals: &[u64]) -> String {
        let dispatch = self.dispatch(totals);
        let output = if self.bound.load(Relaxed)
            && self.code.get().is_some_and(Option::is_some)
            && let Some(Some(b)) = self.buffer.get()
        {
            let [v, p, i, long] = [0, 1, 2, 3].map(|k| {
                // SAFETY: the mapping lives for the process. Each aligned dword
                // lies within BYTES and is only updated by GPU atomic adds.
                unsafe { (b.mapped as *const u32).add(k).read_volatile() }
            });
            format!(
                "vertex_exports_rejected={v} primitive_exports_rejected={p} invalid_triangles_culled={i} fire_lanes_past_256={long}"
            )
        } else {
            "output_probe=unavailable".into()
        };
        format!(
            "{} mesh guard {}/{} completed_records={} invalid_dimensions={} budget_drops={} unguarded_draws={} {output}",
            self.label,
            self.mesh,
            self.pixel,
            dispatch[0],
            dispatch[1],
            dispatch[2],
            self.skipped.load(Relaxed)
        )
    }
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
        assert!(watch(FIRE_MESH, FIRE_PIXEL) == MeshWatch::WindFire);
        assert!(watch(FIRE_MESH, PIXEL) == MeshWatch::Other);
        assert!(watch(MESH, FIRE_PIXEL) == MeshWatch::Other);
        assert_eq!(
            u64::from_str_radix(FIRE_MESH, 16).unwrap(),
            jaxe_shader::emit::WIND_FIRE_MESH
        );
    }

    #[test]
    fn pair_reports_are_independent() {
        let totals = [9, 3, 1, 0, 0, 0, 4, 2, 1, 5, 1, 0];
        let first = probe(watch(MESH, PIXEL)).unwrap();
        let fire = probe(watch(FIRE_MESH, FIRE_PIXEL)).unwrap();
        assert_ne!(first.slot(), fire.slot());
        assert_eq!(first.dispatch(&totals), &[4, 2, 1]);
        assert_eq!(fire.dispatch(&totals), &[5, 1, 0]);
        assert!(
            fire.summary(&totals)
                .contains("completed_records=5 invalid_dimensions=1 budget_drops=0")
        );
    }
}
