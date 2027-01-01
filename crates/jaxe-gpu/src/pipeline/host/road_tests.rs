// Replay a real saved pipeline offline. Run once with each setting, then repeat
// with the same disposable shader cache to exercise the cached bindings.
#[test]
#[ignore = "requires D3D12, JAXE_LIST_BENCH_DIR and JAXE_TEST_ROAD_CACHE"]
fn road_sampler_survives_pipeline_replay() {
    use super::HostPipeline;
    use crate::pipeline::created::{ListedShaders, parse};
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var_os("JAXE_LIST_BENCH_DIR").unwrap());
    let cache = PathBuf::from(env::var_os("JAXE_TEST_ROAD_CACHE").unwrap());
    crate::shader_replace::open().unwrap();
    crate::shader_cache::use_shader_cache(cache);
    let device = crate::host::host().unwrap();
    let data = fs::read(dir.join("created-shaders.bin")).unwrap();
    let mut shaders = ListedShaders::new(&data);
    let (list, _) = parse(&fs::read(dir.join("created-pipelines.bin")).unwrap());
    for id in ["d4f7cbbbf181e452", "a09dcf112c9345a7"] {
        let recipe = list
            .iter()
            .find(|r| r.shaders.iter().any(|(s, h)| *s == "pixel" && h == id))
            .unwrap();
        let stages: Vec<_> = recipe
            .shaders
            .iter()
            .map(|(s, h)| shaders.resolve(s, h).unwrap())
            .collect();
        let p = HostPipeline::new(&stages, recipe.graphics().as_deref(), false).unwrap();
        let pixel = p.stages.iter().find(|s| s.shader.hash == id).unwrap();
        let t = pixel.translated();
        assert!(!t.replaced);
        let protected = id == "d4f7cbbbf181e452" && crate::sampler::protect_road();
        let marker = t
            .host
            .user_data
            .iter()
            .find(|u| u.root == jaxe_shader::RootType::Other(crate::sampler::ROAD_WORD));
        assert_eq!(marker.map(|u| u.index), protected.then_some(11));
        eprintln!(
            "{} {id} protected={protected} dxil={}",
            device.adapter_name(),
            blake3::hash(&t.host.dxil)
        );
    }
    let (hits, misses) = crate::shader_cache::counts();
    eprintln!("{hits} hits, {misses} misses");
    assert!(hits + misses >= 2);
}
