use std::sync::LazyLock;

use jaxe_shader::{
    Addresses, CompiledShader, Descriptors, HostGfx, LiteralSamplerSlot, ShaderOptions,
    ShaderStage, Target, Wave64,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Architecture {
    Rdna2,
    Rdna3,
    Rdna4,
    Nvidia,
}

impl Architecture {
    fn of(target: &Target) -> Option<Self> {
        if !target.fast_shaders && !target.automatic_shaders {
            return None;
        }
        match (target.nvidia_shapes, target.addresses, target.descriptors) {
            (true, Addresses::Rebased, Descriptors::Indexed) => Some(Self::Nvidia),
            (false, Addresses::Identity, Descriptors::Raw) => Some(match target.gfx {
                HostGfx::Gfx10_1 => return None,
                HostGfx::Gfx10_3 => Self::Rdna2,
                HostGfx::Gfx11 => Self::Rdna3,
                HostGfx::Gfx12 => Self::Rdna4,
            }),
            _ => None,
        }
    }
}

struct Shader {
    architectures: &'static [Architecture],
    name: &'static str,
    stage: ShaderStage,
    matches: fn(&[u8], &ShaderOptions) -> bool,
    // Physical local size for kernels that process the same logical group with more lanes.
    workgroup_size: Option<[u32; 3]>,
    lds_dwords: u32,
    uses_raw_desc: bool,
    uses_demote: bool,
    explicit: bool,
    automatic: bool,
    variants: &'static [Variant],
}

struct Pair {
    architectures: &'static [Architecture],
    producer_stage: ShaderStage,
    producer_len: usize,
    producer: &'static str,
    pixel_len: usize,
    pixel: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PushLayout {
    Plain,
    MeshRows,
    QuadMask,
}

struct Variant {
    addresses: Addresses,
    wave64: Option<Wave64>,
    push: PushLayout,
    ftz: Option<bool>,
    bytes: &'static [u8],
    validation: &'static [u8],
    samplers: &'static [LiteralSamplerSlot],
    validation_samplers: &'static [LiteralSamplerSlot],
    hash: &'static LazyLock<blake3::Hash>,
}

#[derive(Clone, Copy)]
pub(crate) struct Module {
    shader: &'static Shader,
    variant: &'static Variant,
}

impl std::fmt::Debug for Module {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.shader.name)
    }
}

const fn sampler_slots<const N: usize>(
    bytes: &[u8],
    bindings: [(u32, [u32; 4], bool); N],
) -> [LiteralSamplerSlot; N] {
    const OP_DECORATE: u32 = 71;
    const SPEC_ID: u32 = 1;
    const OP_TYPE_INT: u32 = 21;
    const OP_SPEC_CONSTANT: u32 = 50;
    let (words, tail) = bytes.as_chunks::<4>();
    assert!(tail.is_empty());
    let mut ids = [0; N];
    let mut slots = [LiteralSamplerSlot {
        ssharp: [0; 4],
        compare: false,
        word_offset: 0,
    }; N];
    let mut uint = 0;
    let mut found = 0;
    let mut at = 5;
    while found < N && at < words.len() {
        let head = u32::from_le_bytes(words[at]);
        let size = (head >> 16) as usize;
        assert!(size != 0);
        if size == 4 {
            let a = u32::from_le_bytes(words[at + 1]);
            let b = u32::from_le_bytes(words[at + 2]);
            let c = u32::from_le_bytes(words[at + 3]);
            match head & 0xffff {
                OP_TYPE_INT if b == 32 && c == 0 => uint = a,
                OP_DECORATE if b == SPEC_ID => {
                    let mut i = 0;
                    while i < N {
                        if c == bindings[i].0 {
                            assert!(ids[i] == 0, "duplicate sampler SpecId");
                            ids[i] = a;
                        }
                        i += 1;
                    }
                }
                OP_SPEC_CONSTANT => {
                    let mut i = 0;
                    while i < N {
                        if b == ids[i] {
                            assert!(
                                a == uint && c == 0,
                                "sampler must be a uint defaulting to zero"
                            );
                            let (_, ssharp, compare) = bindings[i];
                            slots[i] = LiteralSamplerSlot {
                                ssharp,
                                compare,
                                word_offset: at + 3,
                            };
                            found += 1;
                        }
                        i += 1;
                    }
                }
                _ => {}
            }
        }
        at += size;
    }
    assert!(found == N, "missing sampler specialization constant");
    slots
}

fn module_hash(bytes: &[u8], samplers: &[LiteralSamplerSlot]) -> blake3::Hash {
    let mut h = blake3::Hasher::new();
    h.update(bytes);
    for sampler in samplers {
        h.update(&(sampler.word_offset as u64).to_le_bytes());
        for word in sampler.ssharp {
            h.update(&word.to_le_bytes());
        }
        h.update(&[u8::from(sampler.compare)]);
    }
    h.finalize()
}

#[allow(unused_macros)]
macro_rules! modules {
    ($name:ident, $bindings:expr; $( $address:ident($stem:literal, $args:expr, $wave64:expr, $push:ident) => [$(($suffix:literal, $ftz:expr $(, $strip:literal)?)),+], )+) => {
        &[$($({
            const BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/", stringify!($name), $stem, $suffix, ".spv"));
            const VALIDATION: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/", stringify!($name), $stem, $suffix, $($strip,)? ".spv"));
            const SAMPLERS: &[LiteralSamplerSlot] = &sampler_slots(BYTES, $bindings);
            static HASH: LazyLock<blake3::Hash> = LazyLock::new(|| module_hash(BYTES, SAMPLERS));
            Variant {
                addresses: Addresses::$address,
                wave64: $wave64,
                push: PushLayout::$push,
                ftz: $ftz,
                bytes: BYTES,
                validation: VALIDATION,
                samplers: SAMPLERS,
                validation_samplers: &sampler_slots(VALIDATION, $bindings),
                hash: &HASH,
            }
        },)+)+]
    };
}

mod animated_foliage;
mod cascade;
mod compute;
mod deferred_textured_alpha_clip_mesh;
mod deferred_textured_alpha_clip_pixel;
mod deferred_textured_terrain_normal_tint_mesh;
mod fluid_projection;
mod foliage;
mod lighting_outputs_no_half;
mod prop_foliage_deferred_mesh_gfx103;
mod radix_scatter;
mod ray_bin_offsets;
mod s13;
mod temporal_resolve;
mod terrain_material;
mod vehicle;
mod vehicle_nodeform_gfx103;
mod vehicle_nodeform_pixel;
mod vehicle_pixel;
mod vehicle_skin4_gfx103;

macro_rules! shaders {
    (@group) => { None };
    (@group $group:expr) => { Some($group) };
    (@check compute::$program:ident) => { |code, opts| compute::$program.matches(code, opts) };
    (@check $module:ident::$check:ident) => { $module::$check };
    ($($name:ident($($build:tt)*) {
        stage: $stage:ident $(($lanes:ident, $math:ident))?,
        $(literal_samplers: [$($sampler:expr),* $(,)?],)?
        matches: $module:ident::$check:ident,
        architectures: $architectures:expr,
        $(workgroup_size: $group:expr,)?
        lds_dwords: $lds_dwords:expr,
        uses_raw_desc: $uses_raw_desc:expr,
        $(uses_demote: $uses_demote:expr,)?
        $(explicit: $explicit:expr,)?
        $(automatic: $automatic:expr,)?
    })*) => {
        static SHADERS: &[Shader] = &[
            $(Shader {
                name: stringify!($name),
                stage: ShaderStage::$stage,
                matches: shaders!(@check $module::$check),
                variants: variants!($stage $(($lanes, $math))?, modules, $name, [$($($sampler),*)?]),
                architectures: $architectures,
                workgroup_size: shaders!(@group $($group)?),
                lds_dwords: $lds_dwords,
                uses_raw_desc: $uses_raw_desc,
                uses_demote: false $(|| $uses_demote)?,
                explicit: false $(|| $explicit)?,
                automatic: false $(|| $automatic)?,
            },)*
        ];
    };
}

include!("registry.rs");

pub(super) use temporal_resolve::fix_low_gi;

static PAIRS: &[Pair] = &[
    Pair {
        architectures: &[Architecture::Rdna2],
        producer_stage: ShaderStage::Mesh,
        producer_len: 4376,
        producer: "deferred_textured_alpha_clip_mesh",
        pixel_len: 4760,
        pixel: "deferred_textured_alpha_clip_pixel",
    },
    Pair {
        architectures: &[Architecture::Rdna4],
        producer_stage: ShaderStage::Mesh,
        producer_len: 4376,
        producer: "deferred_textured_alpha_clip_mesh_gfx12",
        pixel_len: 4760,
        pixel: "deferred_textured_alpha_clip_pixel_gfx12",
    },
];

fn select_shader(
    shader: &'static Shader,
    architecture: Architecture,
    code: &[u8],
    opts: &ShaderOptions,
) -> Option<Module> {
    if code.is_empty()
        || opts.entry_point != "main"
        || opts.dispatch_threads
        || opts.mesh_draws
        || opts.variants.is_some()
        || opts.harness.is_some()
        || opts.probe.is_some()
        || opts.full_buffers
        || opts.card_range.is_some()
        || opts.card_check.is_some()
    {
        return None;
    }
    let push = match (opts.stage, opts.mesh_rows, opts.target.quad_mask_word) {
        (ShaderStage::Mesh, true, _) => PushLayout::MeshRows,
        (_, true, _) => return None,
        (ShaderStage::Pixel, false, true) => PushLayout::QuadMask,
        _ => PushLayout::Plain,
    };
    if shader.stage != opts.stage
        || (opts.target.automatic_shaders && !shader.automatic)
        || !shader.architectures.contains(&architecture)
        || !(shader.matches)(code, opts)
    {
        return None;
    }
    let variant = shader.variants.iter().find(|v| {
        v.addresses == opts.target.addresses
            && v.push == push
            && v.wave64
                .is_none_or(|wave| opts.wave64 && wave == opts.target.wave64)
            && v.ftz
                .is_none_or(|ftz| ftz == opts.target.declares_f32_flush())
    })?;
    Some(Module { shader, variant })
}

fn select_in(shaders: &'static [Shader], code: &[u8], opts: &ShaderOptions) -> Option<Module> {
    let architecture = Architecture::of(&opts.target)?;
    shaders
        .iter()
        .filter(|shader| !shader.explicit)
        .find_map(|shader| select_shader(shader, architecture, code, opts))
}

pub(super) fn select(code: &[u8], opts: &ShaderOptions) -> Option<Module> {
    select_in(SHADERS, code, opts)
}

pub(super) fn lighting_outputs(code: &[u8], opts: &ShaderOptions) -> Option<Module> {
    let architecture = Architecture::of(&opts.target)?;
    SHADERS.iter().filter(|shader| shader.explicit && shader.stage == ShaderStage::Compute)
        .find_map(|shader| select_shader(shader, architecture, code, opts))
}

fn select_pair_in(
    shaders: &'static [Shader],
    pairs: &[Pair],
    producer_code: &[u8],
    producer_opts: &ShaderOptions,
    pixel_code: &[u8],
    pixel_opts: &ShaderOptions,
) -> Option<(Module, Module)> {
    let architecture = Architecture::of(&producer_opts.target)?;
    if Architecture::of(&pixel_opts.target) != Some(architecture) {
        return None;
    }
    pairs.iter().find_map(|pair| {
        if !pair.architectures.contains(&architecture)
            || pair.producer_stage != producer_opts.stage
            || pixel_opts.stage != ShaderStage::Pixel
            || pair.producer_len != producer_code.len()
            || pair.pixel_len != pixel_code.len()
        {
            return None;
        }
        let producer = shaders.iter().find(|s| s.name == pair.producer)?;
        let pixel = shaders.iter().find(|s| s.name == pair.pixel)?;
        let prod_mod = select_shader(producer, architecture, producer_code, producer_opts)?;
        let px_mod = select_shader(pixel, architecture, pixel_code, pixel_opts)?;
        Some((prod_mod, px_mod))
    })
}

pub(super) fn select_pair(
    producer_code: &[u8],
    producer_opts: &ShaderOptions,
    pixel_code: &[u8],
    pixel_opts: &ShaderOptions,
) -> Option<(Module, Module)> {
    select_pair_in(
        SHADERS,
        PAIRS,
        producer_code,
        producer_opts,
        pixel_code,
        pixel_opts,
    )
}

pub(super) fn hash(automatic: bool) -> Option<blake3::Hash> {
    if SHADERS.is_empty() {
        return None;
    }
    let mut h = blake3::Hasher::new();
    for shader in SHADERS.iter().filter(|s| !automatic || s.automatic) {
        h.update(shader.name.as_bytes());
        h.update(&[0]);
        for variant in shader.variants {
            h.update(variant.hash.as_bytes());
        }
    }
    Some(h.finalize())
}

impl Module {
    pub(super) fn hash(&self) -> blake3::Hash {
        **self.variant.hash
    }

    pub(super) fn compile(&self, opts: &ShaderOptions) -> CompiledShader {
        let strip = opts.strip_custom_ext_for_validation;
        let (bytes, samplers) = if strip {
            (self.variant.validation, self.variant.validation_samplers)
        } else {
            (self.variant.bytes, self.variant.samplers)
        };
        CompiledShader {
            stage: self.shader.stage,
            words: bytes
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .map(u32::from_le_bytes)
                .collect(),
            entry_point: opts.entry_point.clone(),
            workgroup_size: self.shader.workgroup_size.unwrap_or(opts.workgroup_size),
            lds_dwords: self.shader.lds_dwords,
            uses_raw_desc: self.shader.uses_raw_desc
                && self.variant.addresses == Addresses::Identity
                && !strip,
            uses_bvh64: false,
            uses_demote: self.shader.uses_demote || self.variant.push == PushLayout::QuadMask,
            wave64: opts.wave64,
            harness_points: Vec::new(),
            literal_samplers: samplers.to_vec(),
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use jaxe_shader::spirv::{HashedPixelReads, MeshTopology};

    use super::*;

    #[test]
    fn validation_modules_are_valid_spirv_without_radv_extensions() {
        assert!(hash(false).is_some());
        for shader in SHADERS {
            for v in shader.variants {
                assert_eq!(v.validation.len() % 4, 0, "{}: not 4-byte aligned", shader.name);
                let magic = u32::from_le_bytes(v.validation[0..4].try_into().unwrap());
                assert_eq!(magic, 0x0723_0203, "{}: bad SPIR-V magic", shader.name);
                assert!(!v.validation.windows(5).any(|w| w == b"RADV."), "{}: contains RADV extension", shader.name);
            }
        }
    }

    fn rdna2_target() -> Target {
        Target {
            gfx: HostGfx::Gfx10_3,
            descriptors: Descriptors::Raw,
            addresses: Addresses::Identity,
            wave64: Wave64::Native,
            native_mix_f16: true,
            turns: true,
            f2i_sat: true,
            ..Target::default()
        }
    }

    fn s19_ms_opts(target: Target) -> ShaderOptions {
        ShaderOptions {
            stage: ShaderStage::Mesh,
            target,
            wave64: true,
            vgprs: 56,
            float_mode: 0xc0,
            user_sgpr_count: 17,
            user_sgpr_base: 0,
            lds_bytes: 512,
            workgroup_size: [128, 1, 1],
            ngg_es_verts: 128,
            mesh_max_vertices: 128,
            mesh_max_primitives: 128,
            mesh_topology: MeshTopology::Triangles,
            vs_pos_format: 4,
            vs_clip_cntl: 0,
            vs_out_config: 8,
            ps_in_control: 5,
            ps_input_cntl: vec![0, 1, 2, 3, 0x0308_0004],
            pixel_reads: HashedPixelReads(Some([0x6f, 0x6f, 0x6f, 0x27])),
            ..ShaderOptions::default()
        }
    }

    fn s19_ps_opts(target: Target) -> ShaderOptions {
        ShaderOptions {
            stage: ShaderStage::Pixel,
            target,
            wave64: true,
            vgprs: 56,
            float_mode: 0xc0,
            user_sgpr_count: 17,
            user_sgpr_base: 0,
            ps_input_addr: 0x0000_8802,
            ps_in_control: 5,
            ps_input_cntl: vec![0, 1, 2, 3, 0x0308_0004],
            ps_col_format: 0x0004_4444,
            ps_shader_mask: 0x000f_ffff,
            ps_z_format: 0,
            db_shader_control: 0x50,
            ps_baryc_cntl: 0,
            ps_output_kinds: [0; 8],
            ..ShaderOptions::default()
        }
    }

    #[test]
    fn pair_gating_requires_both_validated_stages_and_rejects_unmatched_partners() {
        // Substitute only the program digests. Keep the real pair table, compiled
        // variants, ABI checks and architecture gates for these synthetic inputs.
        fn match_synthetic_ms(code: &[u8], opts: &ShaderOptions) -> bool {
            code.len() == 4376
                && code[0] == 0x8b
                && deferred_textured_alpha_clip_mesh::supported(opts)
        }
        fn match_synthetic_ps(code: &[u8], opts: &ShaderOptions) -> bool {
            code.len() == 4760
                && code[0] == 0x65
                && deferred_textured_alpha_clip_pixel::supported(opts)
        }
        static FIXTURE: LazyLock<Vec<Shader>> = LazyLock::new(|| {
            SHADERS
                .iter()
                .map(|shader| Shader {
                    matches: match shader.name {
                        "deferred_textured_alpha_clip_mesh"
                        | "deferred_textured_alpha_clip_mesh_gfx12" => match_synthetic_ms,
                        "deferred_textured_alpha_clip_pixel"
                        | "deferred_textured_alpha_clip_pixel_gfx12" => match_synthetic_ps,
                        _ => shader.matches,
                    },
                    ..*shader
                })
                .collect()
        });
        let rdna2 = rdna2_target();
        let mut mesh = vec![0u8; 4376];
        mesh[0] = 0x8b;
        let mut pixel = vec![0u8; 4760];
        pixel[0] = 0x65;
        let select = |ms: &[u8], ms_opts: &ShaderOptions, ps: &[u8], ps_opts: &ShaderOptions| {
            select_pair_in(&FIXTURE, PAIRS, ms, ms_opts, ps, ps_opts)
        };

        for (gfx, suffix) in [(HostGfx::Gfx10_3, ""), (HostGfx::Gfx12, "_gfx12")] {
            let target = Target { gfx, ..rdna2 };
            let ms = s19_ms_opts(target);
            let ps = s19_ps_opts(target);
            let (producer, fragment) =
                select(&mesh, &ms, &pixel, &ps).expect("S19 pair with the hardware quad mask");
            assert_eq!(
                producer.shader.name,
                format!("deferred_textured_alpha_clip_mesh{suffix}")
            );
            assert_eq!(
                fragment.shader.name,
                format!("deferred_textured_alpha_clip_pixel{suffix}")
            );
            assert!(!producer.compile(&ms).uses_demote);
            assert!(fragment.compile(&ps).uses_demote);
            assert!(select_in(&FIXTURE, &mesh, &ms).is_none());
            assert!(select_in(&FIXTURE, &pixel, &ps).is_none());

            // A different producer or the opaque 42dc sibling must disable both stages.
            let mut other_mesh = mesh.clone();
            other_mesh[0] = 0x11;
            assert!(select(&other_mesh, &ms, &pixel, &ps).is_none());
            assert!(select(&[0x8b; 4380], &ms, &pixel, &ps).is_none());
            assert!(select(&mesh, &ms, &[0x79; 4376], &ps).is_none());
            assert!(select(&mesh, &ms, &[0x79; 4760], &ps).is_none());
            let mut opaque = ps.clone();
            opaque.db_shader_control = 0x10;
            assert!(select(&mesh, &ms, &pixel, &opaque).is_none());

            // Neither pixel module implements masking via push word 63.
            let word = Target {
                quad_mask_word: true,
                ..target
            };
            assert!(select(&mesh, &s19_ms_opts(word), &pixel, &s19_ps_opts(word)).is_none());
        }

        for target in [
            Target {
                gfx: HostGfx::Gfx11,
                ..rdna2
            },
            Target {
                nvidia_shapes: true,
                addresses: Addresses::Rebased,
                descriptors: Descriptors::Indexed,
                ..rdna2
            },
        ] {
            assert!(select(&mesh, &s19_ms_opts(target), &pixel, &s19_ps_opts(target)).is_none());
        }
    }

    pub(in crate::d3d12x) fn nvidia_vehicle_opts(vgprs: u16) -> ShaderOptions {
        ShaderOptions {
            stage: ShaderStage::Mesh,
            vgprs,
            target: crate::vk::host::nvidia_target(),
            float_mode: 0xc0,
            user_sgpr_count: 17,
            lds_bytes: 512,
            workgroup_size: [128, 1, 1],
            ngg_es_verts: 128,
            mesh_max_vertices: 128,
            mesh_max_primitives: 128,
            vs_pos_format: 4,
            vs_out_config: 14,
            ps_in_control: 8,
            ps_input_cntl: vec![0, 1, 2, 3, 0x404, 0x0308_0005, 0x0308_0006, 0x0308_0007],
            pixel_reads: HashedPixelReads(Some([0x3f1f, 0x3f0f, 0x1f07, 0x0f07])),
            ..ShaderOptions::default()
        }
    }

    pub(in crate::d3d12x) fn select_vehicle(code: &[u8], opts: &ShaderOptions) -> Option<Module> {
        // Keep the registry and ABI checks, skipping the title program digests.
        static VEHICLES: LazyLock<Vec<Shader>> = LazyLock::new(|| {
            SHADERS
                .iter()
                .filter_map(|s| Some(Shader {
                    matches: match s.name {
                        "vehicle_nvidia" => |_, opts| vehicle::matches_abi(opts, 72),
                        "vehicle_skin4_nvidia" => |_, opts| vehicle::matches_abi(opts, 80),
                        "vehicle_nodeform_nvidia" => |_, opts| vehicle_nodeform_gfx103::matches_abi(opts),
                        _ => return None,
                    },
                    ..*s
                }))
                .collect()
        });
        select_in(&VEHICLES, code, opts)
    }

    #[test]
    fn nvidia_vehicle_meshes_select_their_rebased_modules() {
        let mut nodeform = nvidia_vehicle_opts(72);
        nodeform.vs_out_config = 16;
        nodeform.ps_in_control = 9;
        nodeform.ps_input_cntl.push(0x0308_0008);
        nodeform.pixel_reads = HashedPixelReads(Some([0x1fe1f, 0x1fe0f, 0x1fe07, 0x7e07]));
        let vehicle: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vehicle_nvidia.rebased.spv"));
        let skin4 = include_bytes!(concat!(env!("OUT_DIR"), "/vehicle_skin4_nvidia.rebased.spv"));
        let no_deform = include_bytes!(concat!(env!("OUT_DIR"), "/vehicle_nodeform_nvidia.rebased.spv"));
        for (opts, expected) in [
            (nvidia_vehicle_opts(72), vehicle),
            (nvidia_vehicle_opts(80), skin4),
            (nodeform, no_deform),
        ] {
            let selected = select_vehicle(&[1], &opts).unwrap();
            assert!(selected.variant.bytes == expected, "wrong module {selected:?}");
        }
    }

    #[test]
    fn ray_bin_offsets_require_fixed_waves_and_the_grid_table() {
        // The hardware replay checks the program identity. Exercise the real
        // architecture gates and binaries without the program digest.
        static OFFSETS: LazyLock<Vec<Shader>> = LazyLock::new(|| {
            SHADERS
                .iter()
                .filter(|s| s.name.starts_with("ray_bin_offsets"))
                .map(|s| Shader {
                    matches: ray_bin_offsets::matches_abi,
                    ..*s
                })
                .collect()
        });
        let rdna = |gfx| Target {
            gfx,
            fast_shaders: true,
            gfx11_native_buffers: true,
            ..rdna2_target()
        };
        let opts = ShaderOptions {
            target: crate::vk::host::nvidia_target(),
            vgprs: 24,
            float_mode: 0xc0,
            compute_rsrc2: 0x8c,
            user_sgpr_count: 6,
            table_cbvs: vec![ray_bin_offsets::GRID].into(),
            ..ShaderOptions::default()
        };
        let code = [0; 768];
        for (target, lanes, shared) in [
            (rdna(HostGfx::Gfx10_3), 512, 1040),
            (rdna(HostGfx::Gfx11), 64, 0),
            (rdna(HostGfx::Gfx12), 512, 1040),
            (opts.target, 64, 40),
        ] {
            let opts = ShaderOptions {
                target,
                ..opts.clone()
            };
            let module = select_in(&OFFSETS, &code, &opts).unwrap();
            let compiled = module.compile(&opts);
            assert_eq!(compiled.workgroup_size, [lanes, 1, 1]);
            assert_eq!(compiled.lds_dwords, shared);
            assert!(compiled.wave64);
            assert!(!jaxe_shader::spirv::independent_lanes(&compiled.words));
            // OpExecutionMode LocalSize must agree with the physical size.
            assert!(compiled.words.windows(6).any(|w| {
                w[0] == (6 << 16 | 16) && w[2] == 17 && w[3..] == compiled.workgroup_size
            }));
        }

        let mutations: &[fn(&mut ShaderOptions)] = &[
            |o| o.target.nvidia_shapes = false,
            |o| o.target.addresses = Addresses::Identity,
            |o| o.target.descriptors = Descriptors::Raw,
            |o| o.target.wave64 = Wave64::Native,
            |o| o.wave64 = false,
            |o| o.workgroup_size[0] = 32,
            |o| o.table_cbvs.0[0].table_offset_dwords += 1,
        ];
        for mutate in mutations {
            let mut changed = opts.clone();
            mutate(&mut changed);
            assert!(
                !ray_bin_offsets::matches_abi(&code, &changed),
                "accepted {changed:?}"
            );
        }
    }
}
