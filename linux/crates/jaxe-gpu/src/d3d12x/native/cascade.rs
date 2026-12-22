use jaxe_shader::ShaderOptions;
use jaxe_shader::spirv::{
    MESH_ROW_COUNT, MESH_ROW_PREFIX, MESH_ROW_WORDS, MeshTopology, mesh_row,
};
use sha2::{Digest, Sha256};

const SKINNED_CASCADE: [u8; 32] = [
    0xb7, 0x39, 0xdc, 0x7b, 0xb7, 0xd1, 0x7d, 0x22, 0xc0, 0xc9, 0x60, 0x47, 0x27, 0x86, 0x4e, 0xdb,
    0x41, 0xe3, 0xd7, 0x47, 0x16, 0xe9, 0x81, 0x86, 0x29, 0x3b, 0x4a, 0x0c, 0xd2, 0x12, 0x99, 0x6e,
];

const _: () = {
    assert!(MESH_ROW_COUNT == 7 && MESH_ROW_WORDS.start == 9 && MESH_ROW_WORDS.end == 15);
    assert!(mesh_row(6).start == 57 && MESH_ROW_PREFIX.start == 23 && MESH_ROW_PREFIX.end == 25);
};

fn matches_abi(code: &[u8], opts: &ShaderOptions) -> bool {
    let target = &opts.target;
    let supported = target.nvidia_shapes
        || opts.mesh_rows
            && target.native_lanes()
            && !target.uniform_mesh_outputs
            && target.declares_f32_flush();
    code.len() == 3096
        && supported
        && opts.wave64
        && opts.vgprs == 48
        && opts.float_mode == 0xc0
        && opts.user_sgpr_count == 17
        && opts.user_sgpr_base == 0
        && opts.lds_bytes == 512
        && opts.workgroup_size == [128, 1, 1]
        && opts.ngg_es_verts == 128
        && opts.mesh_max_vertices == 128
        && opts.mesh_max_primitives == 128
        && opts.mesh_topology == MeshTopology::Triangles
        && !opts.mesh_statistics
        && opts.payload_bytes == 0
        && opts.vs_pos_format == 4
        && opts.vs_clip_cntl == 0
        && opts.vs_out_config == 0
        && opts.ps_in_control == 0
        && opts.ps_input_cntl.is_empty()
        && opts.ps_input_splits.is_empty()
        && opts.pixel_reads.0.unwrap_or_default() == [0; 4]
        && opts.table_cbvs.0.is_empty()
        && !opts.vertex_buffer_extents.0
}

pub(super) fn matches(code: &[u8], opts: &ShaderOptions) -> bool {
    matches_abi(code, opts) && Sha256::digest(code)[..] == SKINNED_CASCADE
}

#[cfg(test)]
mod tests {
    use super::super::{LazyLock, SHADERS, Shader, ShaderStage, select_in};
    use super::*;
    use jaxe_shader::{HostGfx, Target};

    #[test]
    fn nvidia_cascade_rows_use_rebased_addresses_and_radeon_requires_rows() {
        // Skip only the digest check for the synthetic input.
        static CASCADE: LazyLock<[Shader; 1]> = LazyLock::new(|| {
            let shader = SHADERS.iter().find(|s| s.name == "cascade").unwrap();
            [Shader {
                matches: matches_abi,
                ..*shader
            }]
        });
        let nvidia = crate::vk::host::nvidia_target();
        let rdna2 = Target {
            gfx: HostGfx::Gfx10_3,
            ..Target::default()
        };
        let rdna4 = Target {
            gfx: HostGfx::Gfx12,
            ..Target::default()
        };
        let rebased_rows: &[u8] =
            include_bytes!(concat!(env!("OUT_DIR"), "/cascade.rebased.rows.spv"));
        let rebased = include_bytes!(concat!(env!("OUT_DIR"), "/cascade.rebased.spv"));
        let rows = include_bytes!(concat!(env!("OUT_DIR"), "/cascade.rows.spv"));
        let cases = [
            (nvidia, true, Some(rebased_rows)),
            (nvidia, false, Some(rebased)),
            (rdna2, true, Some(rows)),
            (rdna2, false, None),
            (rdna4, true, Some(rows)),
            (rdna4, false, None),
        ];
        for (target, mesh_rows, expected) in cases {
            let opts = ShaderOptions {
                target,
                mesh_rows,
                stage: ShaderStage::Mesh,
                vgprs: 48,
                float_mode: 0xc0,
                user_sgpr_count: 17,
                lds_bytes: 512,
                workgroup_size: [128, 1, 1],
                ngg_es_verts: 128,
                mesh_max_vertices: 128,
                mesh_max_primitives: 128,
                vs_pos_format: 4,
                ..ShaderOptions::default()
            };
            let selected =
                select_in(&*CASCADE, &[0; 3096], &opts).map(|module| module.variant.bytes);
            assert!(
                selected == expected,
                "gfx={:?} NVIDIA={} mesh_rows={mesh_rows}",
                target.gfx,
                target.nvidia_shapes
            );
        }
    }
}
