//! Run separately with a disposable cache, private samples and an empty
//! replacement folder. Reuse the cache across processes to test mode changes.
use super::HostPipeline;
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "requires D3D12, JAXE_TEST_CONTAINERS and JAXE_TEST_FOG_CACHE"]
fn fog_pipeline_binds_the_same_views_after_a_cache_restart() {
    let dir = PathBuf::from(env::var_os("JAXE_TEST_CONTAINERS").unwrap());
    let cache = PathBuf::from(env::var_os("JAXE_TEST_FOG_CACHE").unwrap());
    crate::shader_replace::open().unwrap();
    crate::shader_cache::use_shader_cache(cache);
    let host = crate::host::host().expect("D3D12 host");
    let mode = env::var("JAXE_FOG_FIX");
    let mode = mode.as_deref().unwrap_or("1").trim();
    let coords = host.is_amd() && matches!(mode, "1" | "coords");
    eprintln!("{} mode {mode}", host.adapter_name());
    for (id, dword) in [
        ("022eb4531da1421b", Some(24)),
        ("982f3cccd5c04294", Some(8)),
        ("d9978c76c746d809", Some(8)),
        ("e1a4af1d3785a7ab", None),
        ("db967f7b25eba39a", None),
        ("690e2883f9dd25d8", None),
        ("6697dff15287e544", None),
    ] {
        let input = fs::read(dir.join(format!("{id}.dxbc"))).unwrap();
        let shader = super::super::shader("compute", &input);
        assert_eq!(shader.hash, id);
        let pipeline = HostPipeline::new(&[shader], None, false).unwrap();
        let stage = &pipeline.stages[0];
        let translated = stage.translated();
        if !translated.replaced {
            let classified = matches!(id, crate::fog::FULL | crate::fog::LAST);
            let whole = matches!(id, "e1a4af1d3785a7ab" | "db967f7b25eba39a");
            assert_eq!(
                crate::fog::matches_views(id, &translated.used),
                classified || whole,
                "{id}"
            );
            if classified {
                assert!(
                    translated.host.user_data.iter().any(|u| u.root
                        == jaxe_shader::RootType::Other(jaxe_shader::emit::USER_GROUP_BASE)),
                    "missing split dispatch support for {id}"
                );
            }
        }
        let actual: Vec<_> = stage
            .plan
            .tables
            .iter()
            .filter_map(|t| {
                let dword = t.fog_dword?;
                assert!(t.halves.contains(&(dword / 8)));
                assert!(t.half_dwords.contains(&dword));
                Some(dword)
            })
            .collect();
        let expected = dword.filter(|_| coords && !translated.replaced);
        assert_eq!(actual, expected.as_slice(), "{id}");
        eprintln!(
            "{id} {actual:?} replacement={} dxil={}",
            translated.replaced,
            blake3::hash(&translated.host.dxil)
        );
    }
    let (hits, misses) = crate::shader_cache::counts();
    eprintln!("{hits} hits, {misses} misses");
    assert_eq!(hits + misses, 7);
    if let Ok(expected) = env::var("JAXE_TEST_FOG_HITS") {
        assert_eq!(hits, expected.parse::<u64>().unwrap());
    }
}
