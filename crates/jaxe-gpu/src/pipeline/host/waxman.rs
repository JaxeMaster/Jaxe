//! Experimental per-pipeline alternatives for the Waxman indirect draw.
use super::*;
use jaxe_shader::emit::{self, Waxman};
use std::sync::OnceLock;

const MESH: &str = "4e12d1e7c112dfc2";
const PIXEL: &str = "a5650efaef2741c6";

pub(crate) fn requested() -> Option<Waxman> {
    static TRIAL: OnceLock<Option<Waxman>> = OnceLock::new();
    *TRIAL.get_or_init(|| {
        match std::env::var("JAXE_RDNA3_WAXMAN")
            .unwrap_or_default()
            .trim()
        {
            "depth" => Some(Waxman::Depth),
            "compute" => Some(Waxman::Compute),
            _ => None,
        }
    })
}

fn pair(shaders: &[Arc<Shader>]) -> Option<(&Arc<Shader>, &Arc<Shader>)> {
    if shaders.len() != 2 {
        return None;
    }
    let ms = shaders
        .iter()
        .find(|s| s.stage == "mesh" && s.hash == MESH)?;
    let ps = shaders
        .iter()
        .find(|s| s.stage == "pixel" && s.hash == PIXEL)?;
    Some((ms, ps))
}

pub(crate) fn compute_candidate(this: crate::object::This) -> bool {
    requested() == Some(Waxman::Compute)
        && !this.is_null()
        && emit::rdna3_lod_trial()
        && !emit::emulate_mesh()
        && pair(&crate::pipeline::pipeline(this).shaders).is_some()
}

fn eligible(g: &GraphicsState) -> bool {
    let d = &g.depth;
    // A discarded pixel must not update stencil on a failed depth or stencil test.
    let safe_stencil = !d.StencilEnable.as_bool()
        || d.StencilWriteMask == 0
        || [d.FrontFace, d.BackFace].iter().all(|face| {
            face.StencilFailOp == D3D12_STENCIL_OP_KEEP
                && face.StencilDepthFailOp == D3D12_STENCIL_OP_KEEP
        });
    g.targets.NumRenderTargets == 6
        && g.samples.Count == 1
        && !g.depth_bounds
        && g.depth_format == DXGI_FORMAT_D32_FLOAT_S8X24_UINT
        && d.DepthEnable.as_bool()
        && d.DepthWriteMask == D3D12_DEPTH_WRITE_MASK_ALL
        && matches!(
            d.DepthFunc,
            D3D12_COMPARISON_FUNC_GREATER_EQUAL | D3D12_COMPARISON_FUNC_GREATER
        )
        && safe_stencil
        && !g.blend.AlphaToCoverageEnable.as_bool()
        && g.blend.RenderTarget[..6]
            .iter()
            .all(|rt| !rt.BlendEnable.as_bool() && !rt.LogicOpEnable.as_bool())
        && g.inputs.is_empty()
}

fn variant(shader: &Shader, trial: Waxman) -> Option<Arc<Shader>> {
    let _permit = crate::pipeline::compile::translation();
    let code = emit::translate_waxman(&shader.container, trial).map_err(|error| {
        tracing::warn!(%error, hash = %shader.hash, "Waxman translation failed, using original pipeline");
    }).ok()?;
    if code.mesh_emu.is_some() != (trial == Waxman::Compute) {
        return None;
    }
    let container = jaxe_shader::Container::parse(&shader.container).ok()?;
    let programs =
        jaxe_shader::native_programs(container.part(jaxe_shader::FourCC::DXIL)?.data).ok()?;
    let translation = crate::pipeline::native_half(code, programs);
    Some(Arc::new(Shader {
        opposite_focus: false,
        cull: shader.cull,
        reflection: shader.reflection,
        stage: shader.stage,
        hash: shader.hash.clone(),
        container: shader.container.clone(),
        phone: shader.phone,
        ray_miss: false,
        translated: OnceLock::from(Some(translation)),
        quad: OnceLock::new(),
    }))
}

pub(super) fn build(
    shaders: &[Arc<Shader>],
    g: &GraphicsState,
    quad: bool,
    trial: Waxman,
) -> Option<HostPipeline> {
    let (ms, ps) = pair(shaders)?;
    if !emit::rdna3_lod_trial() || emit::emulate_mesh() {
        return None;
    }
    if ms.translated()?.replaced || ps.translated()?.replaced {
        return None;
    }
    let result = match trial {
        Waxman::Depth => {
            if quad || !eligible(g) {
                tracing::debug!(quad, "Waxman: retaining original cutout for this pipeline");
                return None;
            }
            // Zero must fail even against a cleared depth buffer. The descriptor
            // and alternate DXIL both participate in the ordinary PSO blob key.
            let mut state = GraphicsState {
                blend: g.blend,
                sample_mask: g.sample_mask,
                rasterizer: g.rasterizer,
                depth: g.depth,
                strip_cut: g.strip_cut,
                topology: g.topology,
                targets: g.targets,
                depth_format: g.depth_format,
                samples: g.samples,
                ..Default::default()
            };
            state.depth.DepthFunc = D3D12_COMPARISON_FUNC_GREATER;
            HostPipeline::ordinary(&[ms.clone(), variant(ps, trial)?], Some(&state), false)
        }
        Waxman::Compute => {
            let pipeline =
                HostPipeline::ordinary(&[variant(ms, trial)?, ps.clone()], Some(g), quad)?;
            crate::mesh_emu::Scratch::get()?;
            Some(pipeline)
        }
    };
    if result.is_some() {
        tracing::info!(
            ?shaders,
            quad,
            compute = trial == Waxman::Compute,
            "RDNA3 Waxman trial pipeline created"
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> GraphicsState {
        let mut g = GraphicsState::default();
        g.depth_format = DXGI_FORMAT_D32_FLOAT_S8X24_UINT;
        g.depth.DepthFunc = D3D12_COMPARISON_FUNC_GREATER_EQUAL;
        g.targets.NumRenderTargets = 6;
        g.targets.RTFormats[..6].fill(DXGI_FORMAT_R8G8B8A8_UNORM);
        g.topology = D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
        g
    }

    #[test]
    fn depth_requires_reversed_depth_and_safe_stencil() {
        let mut g = state();
        assert!(eligible(&g));
        g.depth.StencilEnable = true.into();
        g.depth.FrontFace.StencilDepthFailOp = D3D12_STENCIL_OP_REPLACE;
        assert!(!eligible(&g));
        g.depth.StencilWriteMask = 0;
        assert!(eligible(&g));
        g.depth.DepthFunc = D3D12_COMPARISON_FUNC_LESS;
        assert!(!eligible(&g));
        let mut g = state();
        g.blend.RenderTarget[0].BlendEnable = true.into();
        assert!(!eligible(&g));
    }

    #[test]
    #[ignore = "isolated D3D12 process with JAXE_TEST_SHADER_CACHE and JAXE_RDNA3_WAXMAN"]
    fn waxman_pipeline_uses_only_selected_variant() {
        crate::shader_replace::open().unwrap();
        host().unwrap();
        emit::set_host_amd(true);
        emit::set_host_rdna3(0x744c, "AMD Radeon RX 7900 XT");
        use crate::pipeline::created;
        let path = std::path::PathBuf::from(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap());
        let data = std::fs::read(&path).unwrap();
        let mut shaders = created::ListedShaders::new(&data);
        let pair = [
            shaders.resolve("mesh", MESH).unwrap(),
            shaders.resolve("pixel", PIXEL).unwrap(),
        ];
        let program = emit::mesh_compute_enabled();
        let selected = requested().filter(|_| emit::rdna3_lod_trial());
        let original = &pair[1].translated().unwrap().host.dxil;
        let catalog = std::fs::read(path.with_file_name("created-pipelines.bin")).unwrap();
        let (records, _) = created::parse(&catalog);
        let mut checked = 0;
        for recipe in records.iter().filter(|r| {
            r.shaders.len() == 2
                && pair.iter().all(|s| {
                    r.shaders
                        .iter()
                        .any(|(stage, hash)| *stage == s.stage && *hash == s.hash)
                })
        }) {
            let g = recipe.graphics().unwrap();
            assert!(eligible(&g));
            let mut strict = recipe.graphics().unwrap();
            strict.depth.DepthFunc = D3D12_COMPARISON_FUNC_GREATER;
            for quad in [false, true] {
                let p = HostPipeline::new(&pair, Some(&g), quad).unwrap();
                assert_eq!(p.mesh_emu.is_some(), program || selected == Some(Waxman::Compute));
                if !quad && p.mesh_emu.is_none() {
                    let ps = &p.stages[1].translated().host.dxil;
                    let depth = selected == Some(Waxman::Depth);
                    assert_eq!(ps != original, depth);
                    assert_eq!(
                        p.state,
                        if depth {
                            strict.describe()
                        } else {
                            g.describe()
                        }
                    );
                }
            }
            checked += 1;
        }
        assert!(checked > 0, "missing Waxman pipeline recipes");
        eprintln!("checked {checked} Waxman recipes");
        let g = state();
        let mut unsafe_depth = state();
        unsafe_depth.depth.DepthFunc = D3D12_COMPARISON_FUNC_LESS;
        assert!(build(&pair, &unsafe_depth, false, Waxman::Depth).is_none());
        assert!(build(&pair, &g, true, Waxman::Depth).is_none());
        assert!(build(&pair[..1], &g, false, Waxman::Compute).is_none());
    }

    // The global shader table interns containers across ListedShaders instances.
    // Use a separate process for the other adapter, as a real restart does.
    #[test]
    #[ignore = "isolated D3D12 process with JAXE_TEST_SHADER_CACHE"]
    fn waxman_rdna4_control_keeps_native_mesh_and_cutout() {
        crate::shader_replace::open().unwrap();
        host().unwrap();
        emit::set_host_amd(true);
        emit::set_host_rdna3(0x7550, "AMD Radeon RX 9070 XT");
        assert!(!emit::mesh_compute_enabled());
        let data = std::fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
        let mut fresh = crate::pipeline::created::ListedShaders::new(&data);
        let control_pair = [
            fresh.resolve("mesh", MESH).unwrap(),
            fresh.resolve("pixel", PIXEL).unwrap(),
        ];
        let original = &control_pair[1].translated().unwrap().host.dxil;
        let control = HostPipeline::new(&control_pair, Some(&state()), false).unwrap();
        assert!(control.mesh_emu.is_none());
        assert_eq!(&control.stages[1].translated().host.dxil, original);
    }
}
