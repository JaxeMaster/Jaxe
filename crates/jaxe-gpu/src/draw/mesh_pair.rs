//! The noted-list recorder has established adjacency. Recheck the live
//! pipeline and list state at replay, before either draw has been consumed.
use super::*;
use crate::mesh_emu::{
    ARG_BYTES, Scratch,
    pairs::{Layout, Mode, Phase, Result as Outcome},
};

impl State {
    pub(crate) fn mesh_pair(
        &mut self,
        list: &HostList,
        addresses: [u64; 2],
        mode: Mode,
        edits: &mut crate::mesh_emu::pairs::Edits<'_>,
    ) -> Outcome {
        if mode == Mode::Off
            || list.kind != crate::allocators::DIRECT
            || self.part != 0
            || self.tables_gone
            || self.quad_mask.is_some()
            || list.queries().open()
            || self.targets.is_empty()
            || crate::lighting::trace_frame().is_some()
        {
            return Outcome::State;
        }
        let pipeline = self.pipeline as This;
        if crate::pipeline::is_skipped(pipeline) || crate::pipeline::is_builder(pipeline) {
            return Outcome::Pipeline;
        }
        let Some(p) = crate::pipeline::published_host(pipeline) else {
            return Outcome::Pipeline;
        };
        let rdna1 = jaxe_shader::emit::rdna1();
        let Some(emu) = p.mesh_emu.as_ref().filter(|emu| emu.pair_safe && (rdna1 || !emu.indexed)) else {
            return Outcome::Pipeline;
        };
        // Each X word must resolve in the same shadow as its original call.
        let [Some(args), Some(second)] =
            addresses.map(|addr| self.memo.lend(addr, 12, Asker::Indirect))
        else {
            return Outcome::Arguments;
        };
        if (!rdna1 && !std::sync::Arc::ptr_eq(&args, &second))
            || args.left(addresses[0]) < 12 || second.left(addresses[1]) < 12
        {
            return Outcome::Arguments;
        }
        let gpu = [args.gpu(addresses[0]), second.gpu(addresses[1])];
        if gpu.iter().any(|addr| addr % 4 != 0) || gpu[0].abs_diff(gpu[1]) < 12 {
            return Outcome::Arguments;
        }
        if mode == Mode::Observe {
            return Outcome::Observed;
        }
        let Some(s) = Scratch::get().filter(|s| {
            rdna1 || (s.indirect_passes(s.capacity(emu.info.group_bytes())) == 1 && s.pair_output().is_some())
        }) else {
            return Outcome::Scratch;
        };
        // Keep ordinary first-use accounting even when both calls pair.
        if crate::pipeline::host_pipeline(pipeline).is_none() {
            return Outcome::Pipeline;
        }
        self.reflection = None;
        if crate::perf_flags::stage_barriers() {
            list.stages.shader(false);
        }
        for (src, addr) in [&args, &second].into_iter().zip(addresses) {
            src.refresh(list, addr, 4, Ask::sized(Who::Indirect, 4));
        }
        list.keep(&args.buffer);
        if !std::sync::Arc::ptr_eq(&args, &second) {
            list.keep(&second.buffer);
        }
        self.memo.lent = Some(second);
        if rdna1 {
            // Share one PREP dispatch. Consume each call in full before
            // reusing the output, including indexed multi-pass calls.
            let [a, b] = gpu.map(|addr| (addr & 15) as u32);
            let params = [1, 12, 0, 0, a, b, crate::mesh_emu::PAIR_ARGS, 0];
            let indirect = (gpu[0] & !15, gpu[1] & !15, params);
            return match self.emulated_mesh(list, p, 1, Some(indirect), edits) {
                Ok(()) => Outcome::Paired,
                Err(failure) => {
                    if matches!(failure, MeshFailure::FirstPartial | MeshFailure::SecondPartial) {
                        lost_draw(self.pipeline, Miss::Mesh);
                    }
                    failure.pair_result()
                }
            };
        }
        list.note_gpu_work();
        let mark = |name: &'static str| {
            if s.time_passes {
                crate::cardzones::mark(list, name.as_ptr() as u64, || name.into());
            }
            let label = || format!("pair {name} {}", p.name);
            #[cfg(feature = "diagnostics")]
            list.note_op(label);
            #[cfg(not(feature = "diagnostics"))]
            list.note_program(label);
        };
        let layout = Layout {
            group_bytes: emu.info.group_bytes(),
            primitives: emu.info.max_primitives,
            output_uav: emu.cs_uav_param,
            vertices_srv: emu.gfx_srv_param,
        };
        // SAFETY: the two reads are kept by list. The vetted mesh program
        // writes only scratch and reads no render targets. Both unpack draws
        // use the same bindings and preserve raster order.
        let drawn = unsafe {
            s.record_pair(&list.list, gpu, layout, |stage| {
                match stage {
                    Phase::Prepare => {
                        mark(crate::cardzones::MESH_PREP);
                        self.host_roots[1] = 0;
                        self.host_pipeline = 0;
                    }
                    Phase::Compute => {
                        if !self.bind_pass::<true>(list, p, false, None) {
                            return false;
                        }
                        if let Some(i) = emu.cs_base_param {
                            list.list.SetComputeRoot32BitConstant(i, 0, 0);
                        }
                        if let Some(i) = emu.cs_map_param {
                            list.list.SetComputeRootShaderResourceView(
                                i,
                                s.indirect.GetGPUVirtualAddress() + ARG_BYTES,
                            );
                        }
                        mark(crate::cardzones::MESH_COMPUTE);
                    }
                    Phase::Unpack => {
                        if !self.bind(list, p, false) {
                            return false;
                        }
                        self.targets_used(list);
                        // record_pair writes two different root SRVs directly.
                        // A following ordinary draw must bind its own slice.
                        self.sent.forget(false, emu.gfx_srv_param);
                        mark(crate::cardzones::MESH_UNPACK);
                    }
                }
                true
            })
        };
        if s.time_passes {
            crate::cardzones::mark(list, p.pso.as_raw() as u64, || {
                crate::cardzones::pipeline(p)
            });
        }
        if !drawn {
            return Outcome::Bind;
        }
        if self.topology_set && self.topology != 4 {
            self.topology_set = false;
            self.set_topology(list, self.topology);
        }
        DRAWN.add(2);
        Outcome::Paired
    }
}
