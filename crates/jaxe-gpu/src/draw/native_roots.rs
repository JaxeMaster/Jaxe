//! Predecode the initial run of ordinary root views while making the
//! pipeline. Addresses stay in the list's existing invalidated cache.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Read {
    slot: u8,
    kind: u8,
    param: u32,
}

pub(crate) fn compile(
    cbvs: &[(u8, u32)],
    srvs: &[(u8, u32)],
    biased: impl Fn(u8) -> bool,
) -> Box<[Read]> {
    use jaxe_shader::emit::{SLOT_MEMORY, SLOT_SHIFTS, SLOT_STRIDES, SLOT_TABLES, sites};
    let constants = cbvs.iter().map(|&(slot, param)| Read {
        slot,
        param,
        kind: 0,
    });
    let views = srvs
        .iter()
        .take_while(|&&(s, _)| {
            !matches!(s, SLOT_MEMORY | SLOT_TABLES | SLOT_STRIDES | SLOT_SHIFTS)
                && !sites::is_rtas_slot(s)
        })
        .map(|&(slot, param)| Read {
            slot,
            param,
            kind: 1 + u8::from(biased(slot)),
        });
    constants.chain(views).collect()
}

thread_local! {
    static BOUND: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub(crate) fn publish() {
    let n = BOUND.replace(0);
    if n != 0 {
        crate::native_trials::DIRECT_ROOTS.add(n);
    }
}

impl State {
    // Called after the normal root cache sync and signature selection.
    // Stop at the first uncertain entry. The general binder owns the suffix.
    #[inline]
    pub(super) fn bind_cached(
        &mut self,
        list: &HostList,
        compute: bool,
        host_compute: bool,
        reads: &[Read],
    ) -> usize {
        let mut done = 0;
        for &Read { slot, kind, param } in reads {
            let Some(&Root::View(addr, size)) = self.roots_ref(compute).get(usize::from(slot))
            else {
                break;
            };
            let Some(gpu) = self
                .root_cache
                .get(compute, slot, usize::from(kind), addr, size)
            else {
                break;
            };
            let arg = if kind == 0 { Arg::Cbv } else { Arg::Srv };
            // SAFETY: this parameter comes from the current stage's signature
            // and the resolved buffer still belongs to the synchronized list.
            unsafe { self.sent.set(list, host_compute, param, arg, gpu) };
            done += 1;
        }
        if done != 0 {
            BOUND.set(BOUND.get() + done as u64);
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn special_views_and_every_view_after_them_stay_with_the_general_binder() {
        use jaxe_shader::emit::{SLOT_MEMORY, SLOT_SHIFTS, SLOT_STRIDES, SLOT_TABLES, sites};
        for special in [
            SLOT_MEMORY,
            SLOT_TABLES,
            SLOT_SHIFTS,
            SLOT_STRIDES,
            sites::SLOT_RTAS,
        ] {
            let reads = compile(&[(1, 5)], &[(1, 6), (2, 8), (special, 9), (3, 10)], |s| {
                s == 2
            });
            assert_eq!(
                &*reads,
                &[
                    Read {
                        slot: 1,
                        param: 5,
                        kind: 0
                    },
                    Read {
                        slot: 1,
                        param: 6,
                        kind: 1
                    },
                    Read {
                        slot: 2,
                        param: 8,
                        kind: 2
                    },
                ]
            );
        }
    }

    #[test]
    #[ignore = "isolated D3D12 compute readback"]
    fn native_root_reads_reach_a_dispatch_and_stop_at_stale_views() {
        use crate::host;
        use crate::hostmem::Pool;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::core::s;
        crate::native_trials::start();
        let enabled = crate::native_trials::options().roots;
        let h = host::host().unwrap();
        let list = h.new_list().unwrap();
        let root = host::root_signature_from_params(
            &h.device,
            &[
                host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_CBV, 0),
                host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
                host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
            ],
        )
        .unwrap();
        let bytes = host::compile(
            "cbuffer C : register(b0) { uint a; };
            ByteAddressBuffer b : register(t0); RWByteAddressBuffer dst : register(u0);
            [numthreads(1,1,1)] void main() { dst.Store(0, 7*a+b.Load(0)); }",
            s!("main"),
            s!("cs_5_0"),
        )
        .unwrap();
        let (upload, ptr) = h.upload_buffer(Pool::Upload, 512).unwrap();
        let target = h.uav_buffer(Pool::Copies, 256).unwrap();
        let read = h.read_back_buffer(Pool::ReadBack, 256).unwrap();
        let mut state = State::default();
        let reads = compile(&[(1, 0)], &[(2, 1)], |_| true);
        let key = (
            list.id(),
            list.refresh_key(),
            crate::descriptor::stage::seq(),
            crate::frame::current(),
            0,
        );
        // SAFETY: input and output buffers, root signature and PSO stay alive
        // through completion. Read the output only after the queue drains.
        unsafe {
            ptr.cast::<u32>().write(17);
            ptr.cast::<u32>().add(64).write(23);
            upload.Unmap(0, None);
            let va = upload.GetGPUVirtualAddress();
            let pso: ID3D12PipelineState = h
                .device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: bytes.as_ptr().cast(),
                        BytecodeLength: bytes.len(),
                    },
                    ..Default::default()
                })
                .unwrap();
            list.list.SetPipelineState(&pso);
            list.list.SetComputeRootSignature(&root);
            state.sent.begin(true);
            state.root_cache.sync(key);
            state.set_view(true, 1, 0x1000, 256);
            state.set_view(true, 2, 0x2000, 4);
            if enabled {
                assert_eq!(state.bind_cached(&list, true, true, &reads), 0);
                state.root_cache.put(true, 1, 0, 0x1000, 256, va);
                state.root_cache.put(true, 2, 1, 0x2000, 4, va + 256);
                assert_eq!(state.bind_cached(&list, true, true, &reads), 1);
                state.root_cache.put(true, 2, 2, 0x2000, 4, va + 256);
                state.set_view(true, 2, 0x2000, 8);
                assert_eq!(state.bind_cached(&list, true, true, &reads), 1);
                state.set_view(true, 2, 0x2000, 4);
                assert_eq!(state.bind_cached(&list, false, true, &reads), 0);
                state.sent.begin(true);
                assert_eq!(state.bind_cached(&list, true, true, &reads), 2);
                state.set_view(true, 1, 0x3000, 256);
                assert_eq!(state.bind_cached(&list, true, true, &reads), 0);
                state.set_view(true, 1, 0x1000, 256);
                state.root_cache.sync((key.0, key.1, key.2, key.3, 1));
                assert_eq!(state.bind_cached(&list, true, true, &reads), 0);
            } else {
                list.list.SetComputeRootConstantBufferView(0, va);
                list.list.SetComputeRootShaderResourceView(1, va + 256);
            }
            list.list
                .SetComputeRootUnorderedAccessView(2, target.GetGPUVirtualAddress());
            list.list.Dispatch(1, 1, 1);
            list.list.ResourceBarrier(&[host::transition(
                &target,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            list.list.CopyBufferRegion(&read, 0, &target, 0, 4);
            list.close();
            h.execute(&[&list]);
            h.device.GetDeviceRemovedReason().unwrap();
            let mut addr = std::ptr::null_mut();
            read.Map(0, None, Some(&mut addr)).unwrap();
            let result = addr.cast::<u32>().read();
            read.Unmap(0, Some(&D3D12_RANGE::default()));
            assert_eq!(result, 142);
        }
        publish();
        assert_eq!(
            crate::native_trials::DIRECT_ROOTS.get(),
            if enabled { 4 } else { 0 }
        );
        assert_eq!(h.log_messages(), None);
    }
}
