//! Adjacent, single-record indirect calls on a legacy list. Observation and
//! execution both use the same filter. Never delay a call across a list cut.
use super::Scratch;
use crate::host::transition;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use windows::Win32::Graphics::Direct3D12::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    Off,
    Observe,
    Execute,
}

fn select(legacy: bool, value: Option<&str>) -> Mode {
    match (legacy, value) {
        (true, Some("observe")) => Mode::Observe,
        (true, None | Some("1" | "auto" | "on" | "")) => Mode::Execute,
        _ => Mode::Off,
    }
}

pub(crate) fn mode() -> Mode {
    if !crate::barriers::legacy::enabled() {
        return Mode::Off;
    }
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = select(true, std::env::var("JAXE_POLARIS_PAIRS").ok().as_deref());
        if mode != Mode::Off {
            tracing::info!(?mode, "Polaris mesh pairing requested for noted lists");
        }
        mode
    })
}

// These translated mesh programs read buffers only. Their sole writes are
// to our private output. A pixel shader can still store through heap handles,
// so check both translations for stores and replacements as well.
pub(crate) fn audited(mesh: &str, pixel: &str) -> bool {
    matches!(
        (mesh, pixel),
        (
            "0a2ea81ca59d6510" | "29f7805ffefc2e63",
            "19acd330dacc8f32" | "4b3d2c8f7a15e7a1"
        ) | ("38ad582f523fd7cf", "d42a2d8a9d2c954a")
            | ("3a087a87f2a2ad3c", "89069e131eabee03")
            | ("45f081396c2c59ba", "59b1ba494f18c894")
            | ("7972997d15fd9e69", "9f14b72117e2abec")
    )
}

// The input is two single dispatch records in one buffer. Only X is
// consumed. Require both complete records, including the unused fields.
pub(crate) fn records(base: u64, size: u64, offsets: [u64; 2]) -> Option<[u64; 2]> {
    if base == 0 || base % 4 != 0 || offsets[0].abs_diff(offsets[1]) < 12 {
        return None;
    }
    base.checked_add(size)?;
    if offsets
        .iter()
        .any(|&at| at % 4 != 0 || size.saturating_sub(at) < 12)
    {
        return None;
    }
    Some(offsets.map(|at| base + at))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Result {
    State,
    Pipeline,
    Arguments,
    Scratch,
    Bind,
    Observed,
    Paired,
}

static COUNTS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
pub(crate) static SINGLE: AtomicU64 = AtomicU64::new(0);
pub(crate) fn count(result: Result) {
    COUNTS[result as usize].fetch_add(1, Relaxed);
}

pub(crate) fn report() {
    let [state, pipeline, arguments, scratch, bind, observed, paired] =
        COUNTS.each_ref().map(|n| n.swap(0, Relaxed));
    tracing::info!(
        single_records = SINGLE.swap(0, Relaxed),
        state,
        pipeline,
        arguments,
        scratch,
        bind,
        observed,
        paired,
        "Polaris adjacent mesh pairs in interval"
    );
}

pub(crate) struct Layout {
    pub group_bytes: u32,
    pub primitives: u32,
    pub output_uav: u32,
    pub vertices_srv: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Prepare,
    Compute,
    Unpack,
}

impl Scratch {
    /// Two independent, uncounted X records. The fast path in PREP_SOURCE
    /// never reads or writes a slot map. Reuse its first 32 bytes for the
    /// second dispatch/draw, with the original layout for each command.
    ///
    /// # Safety
    /// A direct list and valid aligned input words held through execution.
    /// The caller binds the corresponding compute and graphics pipelines.
    /// The compute stage must only write the output slice. No graphics
    /// command is issued until both binds have succeeded.
    pub(crate) unsafe fn record_pair(
        &self,
        list: &ID3D12GraphicsCommandList,
        args: [u64; 2],
        layout: Layout,
        mut bind: impl FnMut(Phase) -> bool,
    ) -> bool {
        let cap = self.capacity(layout.group_bytes);
        let Some(second) = self.pair_output() else { return false };
        if cap == 0 || !bind(Phase::Prepare) {
            return false;
        }
        let common = D3D12_RESOURCE_STATE_COMMON;
        let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let srv = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        let input = srv | D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT;
        // SAFETY: each independent output retains the full per-draw capacity.
        // Each prep writes 32 bytes at most. Both sets of commands are
        // consumed before scratch returns to the shared COMMON state.
        unsafe {
            let outputs = [self.output.GetGPUVirtualAddress(), second.GetGPUVirtualAddress()];
            let base = self.indirect.GetGPUVirtualAddress();
            list.ResourceBarrier(&[transition(&self.indirect, common, uav)]);
            list.SetComputeRootSignature(&self.prep.0);
            list.SetPipelineState(&self.prep.1);
            for (i, addr) in args.into_iter().enumerate() {
                let offset = (addr & 15) as u32;
                let params = [1, 12, cap, layout.primitives, offset, offset, 0, 0];
                list.SetComputeRoot32BitConstants(0, 8, params.as_ptr().cast(), 0);
                list.SetComputeRootShaderResourceView(1, addr & !15);
                list.SetComputeRootShaderResourceView(2, addr & !15);
                list.SetComputeRootUnorderedAccessView(3, base + i as u64 * 32);
                list.Dispatch(1, 1, 1);
            }
            list.ResourceBarrier(&[
                transition(&self.indirect, uav, input),
                transition(&self.output, common, uav),
                transition(second, common, uav),
            ]);
            let computed = bind(Phase::Compute);
            if computed {
                for i in 0..2u64 {
                    list.SetComputeRootUnorderedAccessView(
                        layout.output_uav,
                        outputs[i as usize],
                    );
                    list.ExecuteIndirect(&self.dispatch, 1, &self.indirect, i * 32, None, 0);
                }
                list.ResourceBarrier(&[
                    transition(&self.output, uav, srv),
                    transition(second, uav, srv),
                ]);
            }
            let drawn = computed && bind(Phase::Unpack);
            if drawn {
                list.IASetPrimitiveTopology(
                    windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
                );
                for i in 0..2u64 {
                    list.SetGraphicsRootShaderResourceView(
                        layout.vertices_srv,
                        outputs[i as usize],
                    );
                    list.ExecuteIndirect(&self.draw, 1, &self.indirect, 16 + i * 32, None, 0);
                }
            }
            list.ResourceBarrier(&[
                transition(&self.output, if computed { srv } else { uav }, common),
                transition(second, if computed { srv } else { uav }, common),
                transition(&self.indirect, input, common),
            ]);
            drawn
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_defaults_to_legacy_only_and_respects_opt_out() {
        for value in [None, Some("0"), Some("1"), Some("observe"), Some("yes")] {
            assert_eq!(select(false, value), Mode::Off);
        }
        assert_eq!(select(true, None), Mode::Execute);
        assert_eq!(select(true, Some("0")), Mode::Off);
        assert_eq!(select(true, Some("off")), Mode::Off);
        assert_eq!(select(true, Some("yes")), Mode::Off);
        assert_eq!(select(true, Some("observe")), Mode::Observe);
        assert_eq!(select(true, Some("1")), Mode::Execute);
    }

    #[test]
    fn single_records_need_alignment_bounds_and_disjoint_ranges() {
        assert_eq!(records(16, 24, [0, 12]), Some([16, 28]));
        assert_eq!(records(16, 32, [20, 4]), Some([36, 20]));
        for bad in [[0, 8], [0, 0], [1, 16], [0, 24], [0, u64::MAX]] {
            assert_eq!(records(16, 32, bad), None);
        }
        assert_eq!(records(16, 23, [0, 12]), None);
        assert_eq!(records(u64::MAX - 15, 32, [0, 12]), None);
    }

    #[test]
    fn reject_unknown_combinations_and_pixel_shader_writes() {
        assert!(audited("0a2ea81ca59d6510", "19acd330dacc8f32"));
        assert!(!audited("0a2ea81ca59d6510", "59b1ba494f18c894"));
        for ps in ["8ba01719b71d1d35", "f7e1d1eb6ccd3923", "6a95a0ddf9ce7d21"] {
            assert!(!audited("29f7805ffefc2e63", ps));
        }
    }
}
