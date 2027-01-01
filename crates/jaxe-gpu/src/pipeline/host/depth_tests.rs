use super::*;

#[test]
fn promoted_depth_changes_only_the_constant_and_the_matching_pso() {
    if std::env::var_os("JAXE_TEST_DEPTH_CHILD").is_none() {
        for setting in [None, Some("0"), Some("1")] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .arg("promoted_depth_changes_only_the_constant_and_the_matching_pso")
                .env("JAXE_TEST_DEPTH_CHILD", "1")
                .env_remove("JAXE_D16_BIAS");
            if let Some(value) = setting {
                child.env("JAXE_D16_BIAS", value);
            }
            let out = child.output().unwrap();
            assert!(
                out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
                "{} {}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
        return;
    }
    let enabled = std::env::var("JAXE_D16_BIAS").as_deref() == Ok("1");
    for bias in [0i32, 3, -9, i32::MAX, i32::MIN] {
        let mut raster = [0u32; 16];
        raster[0] = 10;
        raster[4] = bias as u32;
        raster[5] = 0.125f32.to_bits();
        raster[6] = 2.0f32.to_bits();
        for first in [true, false] {
            let mut state = GraphicsState::default();
            let set_depth = |s: &mut GraphicsState, format: u32| {
                let depth = [16, format];
                // SAFETY: kind followed by one format word.
                assert!(unsafe { s.read(16, depth.as_ptr().cast()) });
            };
            if first {
                set_depth(&mut state, 118);
            }
            // SAFETY: kind followed by room for a full rasterizer descriptor.
            assert!(unsafe { state.read(10, raster.as_ptr().cast()) });
            if !first {
                set_depth(&mut state, 118);
            }
            let expected = if enabled {
                bias.saturating_mul(256)
            } else {
                bias
            };
            assert_eq!(state.depth_format, DXGI_FORMAT_D24_UNORM_S8_UINT);
            for dynamic in [true, false] {
                let (r, override_bias) = state.host_raster(dynamic);
                assert!(override_bias.is_none());
                assert_eq!(r.DepthBias, expected);
                assert_eq!(r.DepthBiasClamp, 0.125);
                assert_eq!(r.SlopeScaledDepthBias, 2.0);
                assert_eq!(state.describe_raster(r), state.describe());
            }
            let key = state.describe();
            set_depth(&mut state, 45);
            assert_eq!(state.host_raster(false).0.DepthBias, bias);
            assert_eq!(key != state.describe(), bias != expected);
            set_depth(&mut state, 55);
            assert_eq!(state.host_raster(false).0.DepthBias, bias);
        }
    }
}
