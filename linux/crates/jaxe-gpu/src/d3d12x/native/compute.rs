use jaxe_shader::{
    HostGfx, RayNodes, ResourceType, RootType, ShaderOptions, Target, UsedResource, Wave64,
};
use sha2::{Digest, Sha256};

pub(super) struct Kernel {
    bytes: usize,
    digest: [u8; 32],
    vgprs: u16,
    sgprs: u8,
    group: [u32; 3],
    rsrc2: u32,
    lds: u32,
    wave64: bool,
    constants: &'static [UsedResource],
    supports: fn(&ShaderOptions) -> bool,
}

impl Kernel {
    fn abi(&self, opts: &ShaderOptions) -> bool {
        opts.wave64 == self.wave64
            && opts.vgprs == self.vgprs
            && opts.float_mode == 0xc0
            && opts.user_sgpr_count == self.sgprs
            && opts.user_sgpr_base == 0
            && opts.lds_bytes == self.lds
            && opts.scratch_bytes == 0
            && opts.workgroup_size == self.group
            && opts.compute_rsrc2 == self.rsrc2
            && !opts.vertex_buffer_extents.0
            && opts.table_cbvs.0.as_slice() == self.constants
    }

    pub(super) fn recognizes(&self, code: &[u8], opts: &ShaderOptions) -> bool {
        code.len() == self.bytes && self.abi(opts) && Sha256::digest(code)[..] == self.digest
    }

    pub(super) fn matches(&self, code: &[u8], opts: &ShaderOptions) -> bool {
        (self.supports)(opts) && self.recognizes(code, opts)
    }
}

const fn cbv(user_data: u8, slot: u8, byte_offset: u32, lower_bound: u32) -> UsedResource {
    UsedResource {
        kind: ResourceType::Cbv,
        root: RootType::Table,
        table_offset_dwords: byte_offset / 4,
        lower_bound,
        stride: 0,
        dwords: 4,
        user_data,
        slot,
    }
}

fn raw(t: &Target) -> bool {
    t.native_lanes()
        && t.declares_f32_flush()
        && (t.gfx != HostGfx::Gfx11 || t.gfx11_native_buffers)
}

fn irradiance(t: &Target) -> bool {
    raw(t) && t.f2i_sat && t.log2
}

pub(super) const GATHER: Kernel = Kernel {
    bytes: 14_848,
    digest: [
        0xc8, 0xa4, 0xba, 0x19, 0x39, 0x9c, 0x20, 0x5d, 0x5c, 0x9d, 0xa6, 0x7e, 0xdc, 0xbf, 0xac,
        0x8f, 0xc3, 0x9f, 0x3b, 0x13, 0xf8, 0xef, 0x4d, 0x7a, 0x27, 0xed, 0x1d, 0x18, 0x10, 0x4c,
        0x97, 0xfc,
    ],
    vgprs: 64,
    sgprs: 6,
    group: [8, 4, 1],
    rsrc2: 0x88c,
    lds: 0,
    wave64: false,
    constants: &[
        cbv(4, 0, 0xf60, 11),
        cbv(5, 1, 0x220, 0),
        cbv(5, 1, 0x240, 3),
    ],
    supports: |o| {
        if o.target.nvidia_shapes {
            !o.target.log2
        } else {
            irradiance(&o.target)
        }
    },
};

pub(super) const TRANSMISSION: Kernel = Kernel {
    bytes: 18_240,
    digest: [
        0xde, 0xf3, 0x48, 0xb3, 0xb5, 0x2b, 0x37, 0x54, 0x23, 0x42, 0x64, 0x3e, 0x63, 0x7d, 0x3b,
        0x29, 0x32, 0x5a, 0x20, 0x53, 0x09, 0x7c, 0xd3, 0x96, 0x5e, 0xa9, 0x2b, 0xf0, 0x14, 0xe9,
        0xb1, 0x95,
    ],
    vgprs: 80,
    ..GATHER
};

pub(super) const TEMPORAL: Kernel = Kernel {
    bytes: 7552,
    digest: [
        0x7a, 0x78, 0x4d, 0x90, 0xaa, 0x8c, 0xfd, 0x01, 0x54, 0x5f, 0x1d, 0xc8, 0xa0, 0xaf, 0x08,
        0x32, 0x08, 0xbd, 0x5f, 0x50, 0x70, 0xfc, 0x6b, 0x53, 0x48, 0xbc, 0xfa, 0x29, 0x5c, 0x6c,
        0x37, 0x76,
    ],
    vgprs: 64,
    sgprs: 6,
    group: [8, 4, 1],
    rsrc2: 0x98c,
    lds: 0,
    wave64: false,
    constants: &[
        cbv(4, 0, 0xf00, 16),
        cbv(4, 0, 0xf60, 11),
        cbv(5, 1, 0x360, 0),
        cbv(5, 1, 0x380, 3),
    ],
    supports: |o| o.target.nvidia_shapes || (raw(&o.target) && o.target.f2i_sat),
};

pub(super) const SKINNING: Kernel = Kernel {
    bytes: 21_376,
    digest: [
        0x31, 0xd4, 0xb8, 0x6d, 0x86, 0x89, 0xc7, 0x83, 0x0a, 0xeb, 0x8f, 0x62, 0x3c, 0x8c, 0x1b,
        0x80, 0x08, 0x8c, 0x81, 0xfe, 0xc9, 0x07, 0x5f, 0xcd, 0x72, 0x8f, 0xde, 0x32, 0x9f, 0x33,
        0xc0, 0x63,
    ],
    vgprs: 80,
    sgprs: 11,
    group: [32, 1, 1],
    rsrc2: 0x96,
    lds: 0,
    wave64: false,
    constants: &[cbv(5, 1, 0x100, 9)],
    supports: |o| raw(&o.target) && o.target.turns && o.target.f2i_sat,
};

pub(super) const RIGID: Kernel = Kernel {
    bytes: 10_624,
    digest: [
        0x92, 0x86, 0x12, 0x24, 0x14, 0x96, 0xf6, 0x9f, 0x29, 0x19, 0xd9, 0x8d, 0x42, 0xab, 0xd6,
        0xe3, 0xdf, 0xbc, 0x8b, 0x1b, 0xc3, 0xf8, 0xc6, 0x3b, 0x06, 0xb2, 0x1b, 0x97, 0x3b, 0x43,
        0xb1, 0xe9,
    ],
    supports: |o| raw(&o.target) && o.target.turns,
    ..SKINNING
};

pub(super) const SHADE_VERIFY: Kernel = Kernel {
    bytes: 85_568,
    digest: [
        0x5d, 0x4e, 0xf6, 0x3c, 0x85, 0x8d, 0xe7, 0xaf, 0x17, 0x3a, 0xf1, 0xb1, 0x96, 0x97, 0x44,
        0x91, 0x59, 0x2d, 0x0e, 0xd2, 0x90, 0xcd, 0x60, 0x12, 0xbb, 0x97, 0x39, 0x53, 0x21, 0xa4,
        0xcc, 0xdf,
    ],
    vgprs: 112,
    sgprs: 7,
    group: [32, 1, 1],
    rsrc2: 0x8e,
    lds: 0,
    wave64: false,
    constants: &[
        cbv(4, 0, 0xb80, 10),
        cbv(4, 0, 0xba0, 12),
        cbv(4, 0, 0xbc0, 11),
        cbv(4, 0, 0xc00, 13),
        cbv(5, 1, 0x200, 19),
        cbv(5, 1, 0x220, 0),
        cbv(5, 1, 0x240, 3),
    ],
    supports: |o| irradiance(&o.target) && o.target.turns,
};

pub(super) const SHADE: Kernel = Kernel {
    bytes: 86_720,
    digest: [
        0x98, 0x8b, 0xb5, 0xcd, 0x25, 0xe0, 0x8f, 0xd7, 0x95, 0xb8, 0xe9, 0x25, 0x78, 0x53, 0xb1,
        0xc8, 0x26, 0xd1, 0x57, 0xef, 0x8f, 0x8b, 0xa0, 0x19, 0x39, 0x19, 0x7a, 0x7b, 0x1d, 0x91,
        0x06, 0x32,
    ],
    vgprs: 128,
    sgprs: 8,
    group: [64, 1, 1],
    rsrc2: 0x8090,
    lds: 512,
    wave64: true,
    constants: &[
        cbv(4, 0, 0xb80, 10),
        cbv(4, 0, 0xba0, 12),
        cbv(4, 0, 0xbc0, 11),
        cbv(4, 0, 0xc00, 13),
        cbv(5, 1, 0x1c0, 19),
        cbv(5, 1, 0x1e0, 0),
        cbv(5, 1, 0x200, 3),
    ],
    supports: |o| irradiance(&o.target) && o.target.turns && o.target.wave64 == Wave64::Native,
};

pub(super) const RAY_BINNING: Kernel = Kernel {
    bytes: 53_184,
    digest: [
        0xb0, 0x32, 0x41, 0xd4, 0xe9, 0x67, 0xb8, 0x90, 0xad, 0x75, 0x9c, 0xde, 0x21, 0x3e, 0x04,
        0x3a, 0x79, 0x56, 0x3f, 0xe6, 0x6b, 0x4b, 0xe2, 0xb4, 0xc5, 0x1a, 0x8b, 0x4b, 0x80, 0x95,
        0x12, 0x0f,
    ],
    vgprs: 80,
    sgprs: 12,
    group: [32, 1, 1],
    rsrc2: 0x20098,
    lds: 2048,
    wave64: false,
    constants: &[
        cbv(4, 0, 0x1020, 17),
        cbv(4, 0, 0x1080, 12),
        cbv(5, 1, 0x2a0, 0),
    ],
    supports: |o| {
        const COUNTER: u64 = (1 << 37) - (20 << 20);
        irradiance(&o.target)
            && o.target.turns
            && o.target.ray_nodes == RayNodes::Structures
            && o.rq_null_tlas_counter == Some(COUNTER)
            && o.rq_part_off == Some((COUNTER + 64, 1))
    },
};

pub(super) const CLOUDS: Kernel = Kernel {
    bytes: 2688,
    digest: [
        0x8b, 0x99, 0xf4, 0xe7, 0x30, 0x5f, 0x15, 0x70, 0x4a, 0x1f, 0xeb, 0x32, 0xd7, 0xf4, 0x5f,
        0xc2, 0x44, 0x1d, 0x3e, 0x6b, 0xfe, 0x8e, 0x19, 0x57, 0xc3, 0xd8, 0x3c, 0xd5, 0x27, 0x38,
        0xfe, 0x0f,
    ],
    vgprs: 24,
    sgprs: 6,
    group: [4, 4, 4],
    rsrc2: 0x138c,
    lds: 0,
    wave64: true,
    constants: &[cbv(4, 0, 0xca0, 11)],
    supports: |o| raw(&o.target),
};

pub(super) const PRIMARY_SHADE: Kernel = Kernel {
    bytes: 110_848,
    digest: [
        0x61, 0x64, 0xe1, 0x64, 0x56, 0xea, 0xbb, 0x8e, 0xa8, 0x30, 0x04, 0x5c, 0x45, 0xd0, 0x91,
        0x8c, 0x1b, 0xe3, 0x0e, 0x4e, 0xb7, 0x2c, 0xab, 0x0e, 0xac, 0x8e, 0x54, 0xda, 0x69, 0xb0,
        0xad, 0x78,
    ],
    vgprs: 112,
    sgprs: 7,
    group: [8, 4, 1],
    rsrc2: 0x88e,
    lds: 0,
    wave64: false,
    constants: &[
        cbv(4, 0, 0xb80, 10),
        cbv(4, 0, 0xba0, 12),
        cbv(4, 0, 0xbc0, 11),
        cbv(4, 0, 0xc00, 13),
        cbv(5, 1, 0x1e0, 19),
        cbv(5, 1, 0x200, 0),
        cbv(5, 1, 0x220, 3),
    ],
    supports: |o| irradiance(&o.target) && o.target.turns,
};

#[cfg(test)]
mod tests {
    use super::super::{Architecture, SHADERS, select};
    use super::*;
    use jaxe_shader::{Addresses, Descriptors};

    fn binding(index: u8, offset: u32, lower_bound: u32) -> UsedResource {
        UsedResource {
            kind: ResourceType::Cbv,
            root: RootType::Table,
            table_offset_dwords: offset,
            lower_bound,
            stride: 0,
            dwords: 4,
            user_data: 4 + index,
            slot: index,
        }
    }

    fn skinning() -> ShaderOptions {
        ShaderOptions {
            target: Target {
                f2i_sat: true,
                ..Target::default()
            },
            wave64: false,
            vgprs: 80,
            float_mode: 0xc0,
            user_sgpr_count: 11,
            workgroup_size: [32, 1, 1],
            compute_rsrc2: 0x96,
            table_cbvs: vec![binding(1, 64, 9)].into(),
            ..ShaderOptions::default()
        }
    }

    fn gather() -> ShaderOptions {
        ShaderOptions {
            vgprs: 64,
            user_sgpr_count: 6,
            workgroup_size: [8, 4, 1],
            compute_rsrc2: 0x88c,
            table_cbvs: vec![binding(0, 984, 11), binding(1, 136, 0), binding(1, 144, 3)].into(),
            ..skinning()
        }
    }

    fn check(kernel: &Kernel, opts: &ShaderOptions, changes: &[fn(&mut ShaderOptions)]) {
        let bytes = vec![0; kernel.bytes];
        assert!(select(&bytes, opts).is_none());
        let fixture = Kernel {
            digest: Sha256::digest(&bytes).into(),
            ..*kernel
        };
        assert!(fixture.matches(&bytes, opts));
        for change in changes {
            let mut bad = opts.clone();
            change(&mut bad);
            assert!(!fixture.matches(&bytes, &bad), "accepted {bad:?}");
        }
    }

    #[test]
    fn native_skinning_requires_raw_buffers_and_checks_saturation_only_for_deformation() {
        let mut opts = skinning();
        for kernel in [&SKINNING, &RIGID] {
            check(
                kernel,
                &opts,
                &[
                    |o| o.target.turns = false,
                    |o| o.target.flushes_f32_denormals = false,
                    |o| o.table_cbvs.0.clear(),
                    |o| o.table_cbvs.0[0].table_offset_dwords += 1,
                    |o| o.vgprs = 64,
                ],
            );
        }
        check(&SKINNING, &opts, &[|o| o.target.f2i_sat = false]);
        opts.target.gfx = HostGfx::Gfx11;
        opts.target.gfx11_native_buffers = true;
        check(
            &SKINNING,
            &opts,
            &[|o| o.target.gfx11_native_buffers = false],
        );
        opts.target.f2i_sat = false;
        check(&RIGID, &opts, &[|o| o.target.gfx11_native_buffers = false]);
    }

    #[test]
    fn transmission_and_regular_gather_require_their_own_target_and_register_count() {
        let mut opts = gather();
        for (kernel, regs) in [(&GATHER, 64), (&TRANSMISSION, 80)] {
            opts.vgprs = regs;
            for gfx in [HostGfx::Gfx10_3, HostGfx::Gfx11, HostGfx::Gfx12] {
                opts.target = Target {
                    gfx,
                    gfx11_native_buffers: gfx == HostGfx::Gfx11,
                    f2i_sat: true,
                    ..Target::default()
                };
                check(
                    kernel,
                    &opts,
                    &[
                        |o| o.vgprs ^= 16,
                        |o| o.target.log2 = false,
                        |o| o.target.f2i_sat = false,
                        |o| o.target.flushes_f32_denormals = false,
                    ],
                );
            }
            opts.target = Target {
                addresses: Addresses::Rebased,
                descriptors: Descriptors::Indexed,
                nvidia_shapes: true,
                log2: false,
                flushes_f32_denormals: false,
                ..Target::default()
            };
            check(
                kernel,
                &opts,
                &[|o| o.vgprs ^= 16, |o| o.target.log2 = true],
            );
        }
        for (name, arch) in [
            ("final_gather_gfx103", Architecture::Rdna2),
            ("final_gather_transmission_gfx103", Architecture::Rdna2),
            ("final_gather_gfx11", Architecture::Rdna3),
            ("final_gather_transmission_gfx11", Architecture::Rdna3),
            ("final_gather_regular_gfx12", Architecture::Rdna4),
            ("final_gather_gfx12", Architecture::Rdna4),
        ] {
            let shader = SHADERS.iter().find(|s| s.name == name).unwrap();
            assert!(shader.architectures == [arch], "{name}");
            assert!(shader.uses_raw_desc, "{name}");
        }
    }

    #[test]
    fn nvidia_gather_binds_clamp_and_wrap_without_driver_extensions() {
        for name in ["final_gather_nvidia", "final_gather_transmission_nvidia"] {
            let shader = SHADERS.iter().find(|s| s.name == name).unwrap();
            assert_eq!(shader.variants.len(), 2);
            for v in shader.variants {
                assert!(!v.bytes.windows(5).any(|w| w == b"RADV."));
                let [clamp, wrap] = v.samplers else {
                    panic!("{name}: missing sampler")
                };
                assert_eq!(clamp.ssharp, [0x92, 0xc0_0000, 0x1450_0000, 0]);
                assert_eq!(wrap.ssharp, [0x1b6, 0xc0_0000, 0x1850_0000, 0]);
            }
        }
    }

    #[test]
    fn verification_and_ray_binning_check_the_bound_tables_and_counters() {
        let mut opts = skinning();
        opts.vgprs = 112;
        opts.user_sgpr_count = 7;
        opts.compute_rsrc2 = 0x8e;
        opts.table_cbvs = vec![
            binding(0, 736, 10),
            binding(0, 744, 12),
            binding(0, 752, 11),
            binding(0, 768, 13),
            binding(1, 128, 19),
            binding(1, 136, 0),
            binding(1, 144, 3),
        ]
        .into();
        check(
            &SHADE_VERIFY,
            &opts,
            &[
                |o| o.target.log2 = false,
                |o| o.target.turns = false,
                |o| o.target.f2i_sat = false,
                |o| o.table_cbvs.0[6].table_offset_dwords += 4,
            ],
        );
        let mut shade = opts.clone();
        shade.wave64 = true;
        shade.vgprs = 128;
        shade.user_sgpr_count = 8;
        shade.workgroup_size = [64, 1, 1];
        shade.lds_bytes = 512;
        shade.compute_rsrc2 = 0x8090;
        shade.table_cbvs = vec![
            binding(0, 736, 10),
            binding(0, 744, 12),
            binding(0, 752, 11),
            binding(0, 768, 13),
            binding(1, 112, 19),
            binding(1, 120, 0),
            binding(1, 128, 3),
        ]
        .into();
        check(
            &SHADE,
            &shade,
            &[
                |o| o.target.log2 = false,
                |o| o.target.turns = false,
                |o| o.target.f2i_sat = false,
                |o| o.target.wave64 = Wave64::Paired,
                |o| o.wave64 = false,
                |o| o.lds_bytes = 0,
                |o| o.table_cbvs.0[4].table_offset_dwords += 4,
            ],
        );
        opts.target.ray_nodes = RayNodes::Structures;
        opts.vgprs = 80;
        opts.user_sgpr_count = 12;
        opts.lds_bytes = 2048;
        opts.compute_rsrc2 = 0x20098;
        opts.table_cbvs = vec![
            binding(0, 1032, 17),
            binding(0, 1056, 12),
            binding(1, 168, 0),
        ]
        .into();
        opts.rq_null_tlas_counter = Some(0x1f_fec0_0000);
        opts.rq_part_off = Some((0x1f_fec0_0040, 1));
        check(
            &RAY_BINNING,
            &opts,
            &[
                |o| o.target.ray_nodes = RayNodes::Lowered,
                |o| o.rq_null_tlas_counter = None,
                |o| o.rq_part_off = None,
                |o| o.lds_bytes = 0,
            ],
        );
    }

    #[test]
    fn temporal_resolve_checks_the_gfx11_buffer_mode_and_bound_compute_abi() {
        let mut opts = gather();
        opts.target.gfx = HostGfx::Gfx11;
        opts.target.gfx11_native_buffers = true;
        opts.compute_rsrc2 = 0x98c;
        opts.table_cbvs = vec![
            binding(0, 960, 16),
            binding(0, 984, 11),
            binding(1, 216, 0),
            binding(1, 224, 3),
        ]
        .into();
        check(
            &TEMPORAL,
            &opts,
            &[
                |o| o.target.gfx11_native_buffers = false,
                |o| o.target.descriptors = Descriptors::Indexed,
                |o| o.target.addresses = Addresses::Rebased,
                |o| o.target.f2i_sat = false,
                |o| o.target.flushes_f32_denormals = false,
                |o| o.wave64 = true,
                |o| o.vgprs = 80,
                |o| o.float_mode = 0,
                |o| o.workgroup_size = [4, 8, 1],
                |o| o.user_sgpr_count = 7,
                |o| o.user_sgpr_base = 1,
                |o| o.lds_bytes = 4,
                |o| o.scratch_bytes = 4,
                |o| o.compute_rsrc2 ^= 1,
                |o| o.vertex_buffer_extents.0 = true,
                |o| o.table_cbvs.0.swap(0, 1),
            ],
        );
        for i in 0..4 {
            for change in 0..7 {
                let mut bad = opts.clone();
                let cbv = &mut bad.table_cbvs.0[i];
                match change {
                    0 => cbv.table_offset_dwords += 1,
                    1 => cbv.lower_bound += 1,
                    2 => cbv.stride += 1,
                    3 => cbv.dwords -= 1,
                    4 => cbv.user_data += 1,
                    5 => cbv.slot += 1,
                    6 => cbv.kind = ResourceType::Srv,
                    _ => unreachable!(),
                }
                assert!(
                    !TEMPORAL.abi(&bad),
                    "CBV {i} mutation {change} selected temporal resolve"
                );
            }
        }
    }

    #[test]
    fn primary_shade_checks_target_and_bound_tables() {
        let mut opts = skinning();
        opts.vgprs = 112;
        opts.user_sgpr_count = 7;
        opts.workgroup_size = [8, 4, 1];
        opts.compute_rsrc2 = 0x88e;
        opts.table_cbvs = vec![
            binding(0, 736, 10),
            binding(0, 744, 12),
            binding(0, 752, 11),
            binding(0, 768, 13),
            binding(1, 120, 19),
            binding(1, 128, 0),
            binding(1, 136, 3),
        ]
        .into();
        check(
            &PRIMARY_SHADE,
            &opts,
            &[
                |o| o.target.log2 = false,
                |o| o.target.turns = false,
                |o| o.target.f2i_sat = false,
                |o| o.target.flushes_f32_denormals = false,
                |o| o.workgroup_size = [32, 1, 1],
                |o| o.compute_rsrc2 = 0x8e,
                |o| o.table_cbvs.0[4].table_offset_dwords += 8,
            ],
        );
        let shader = SHADERS
            .iter()
            .find(|s| s.name == "primary_shade_gfx103")
            .unwrap();
        assert!(shader.architectures == [Architecture::Rdna2]);
        assert!(shader.uses_raw_desc);
        assert!(shader.automatic);

        for name in ["irradiance_cache_shade_gfx12", "primary_shade_gfx12"] {
            let shader = SHADERS.iter().find(|s| s.name == name).unwrap();
            assert!(shader.architectures == [Architecture::Rdna4], "{name}");
            assert!(shader.uses_raw_desc, "{name}");
            assert!(shader.automatic, "{name}");
        }
        for name in ["vehicle_skin4", "vehicle_nodeform"] {
            let shader = SHADERS.iter().find(|s| s.name == name).unwrap();
            assert!(shader.architectures == [Architecture::Rdna4], "{name}");
            assert!(shader.uses_raw_desc, "{name}");
        }
    }
}
