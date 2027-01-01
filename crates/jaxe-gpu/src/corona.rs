//! The title adds light halos directly to the scene before compositing lens flares.
//! Use a dynamic RGB blend factor so F10 can scale those halos without recompiling.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};
use windows::Win32::Graphics::Direct3D12::*;

static FLARE_PERCENT: AtomicU8 = AtomicU8::new(100);

/// Called by the verified title's post-processing hook, including when effects
/// are toggled off or the slider returns to 100%.
pub fn set_flare_percent(percent: usize) {
    FLARE_PERCENT.store(percent.min(100) as u8, Ordering::Relaxed);
}

// Separate from the road sampler selector and the translator's host words.
// A zero-initialized padding word means full bloom, even with an older host.
pub(crate) const FOCUS_WORD: u32 = 0x10b;
const _: () = assert!(FOCUS_WORD != crate::sampler::ROAD_WORD);

pub(crate) fn bloom_reduction() -> u32 {
    u32::from(100 - FLARE_PERCENT.load(Ordering::Relaxed))
}

pub(crate) fn bind_focus(words: &mut Vec<jaxe_shader::emit::UserData>) -> bool {
    use jaxe_shader::{RootType, emit::UserData};
    if !matches!(words.as_slice(), [
        UserData { root: RootType::Table, slot: 0, index: 8, dword: 0 },
        UserData { root: RootType::Table, slot: 1, index: 9, dword: 0 },
    ]) {
        return false;
    }
    words.push(UserData {
        index: 10,
        root: RootType::Other(FOCUS_WORD),
        slot: 0,
        dword: 0,
    });
    true
}

/// Only PS_corona's additive light sprites. Eye reflections, reflected lights,
/// beams, the destination color and the alpha blend keep their native behavior.
pub(crate) fn enable(ps: &str, desc: &mut D3D12_GRAPHICS_PIPELINE_STATE_DESC) -> bool {
    let rt = &mut desc.BlendState.RenderTarget[0];
    if ps != "aa234683ca380edb"
        || desc.NumRenderTargets != 1
        || !rt.BlendEnable.as_bool()
        || rt.SrcBlend != D3D12_BLEND_ONE
        || rt.DestBlend != D3D12_BLEND_ONE
        || rt.BlendOp != D3D12_BLEND_OP_ADD
    {
        return false;
    }
    rt.SrcBlend = D3D12_BLEND_BLEND_FACTOR;
    true
}

fn gain(percent: u8, soft: bool) -> f32 {
    // Soft uses the same strength for the halo as for a starburst pass.
    (f32::from(percent) / 100.0) * if soft { 0.65 } else { 1.0 }
}

/// The title can set its own factor between draws. Keep its saved state intact
/// and restore it on the next ordinary graphics bind, even across a list cut.
#[derive(Default)]
pub(crate) struct Override(bool);

impl Override {
    #[inline]
    pub(crate) fn factor(&mut self, corona: bool, title: Option<[f32; 4]>) -> Option<[f32; 4]> {
        if corona {
            static SOFT: OnceLock<bool> = OnceLock::new();
            let soft = *SOFT.get_or_init(|| {
                jaxe_shader::emit::optics::focused()
                    || std::env::var("JAXE_SOFT_BLOOM").as_deref() == Ok("1")
            });
            let k = gain(FLARE_PERCENT.load(Ordering::Relaxed), soft);
            self.0 = true;
            Some([k, k, k, 1.0])
        } else if std::mem::take(&mut self.0) {
            Some(title.unwrap_or([1.0; 4]))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corona_only_scales_additive_rgb() {
        let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            NumRenderTargets: 1,
            ..Default::default()
        };
        desc.BlendState.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_ONE,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_ONE,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            RenderTargetWriteMask: 7,
            ..Default::default()
        };
        for other in ["5afa4ba534cd6ba7", "030a7ff7dd829f61", "9b75e0fbdd13c3aa"] {
            assert!(!enable(other, &mut desc));
        }
        let ps = "aa234683ca380edb";
        desc.NumRenderTargets = 2;
        assert!(!enable(ps, &mut desc));
        desc.NumRenderTargets = 1;
        desc.BlendState.RenderTarget[0].DestBlend = D3D12_BLEND_ZERO;
        assert!(!enable(ps, &mut desc));
        desc.BlendState.RenderTarget[0].DestBlend = D3D12_BLEND_ONE;
        let mut expected = desc.BlendState;
        expected.RenderTarget[0].SrcBlend = D3D12_BLEND_BLEND_FACTOR;
        assert!(enable(ps, &mut desc));
        assert_eq!(desc.BlendState, expected);
    }

    #[test]
    fn corona_follows_slider_and_restores_latest_title_factor() {
        assert_eq!(gain(100, false), 1.0);
        assert_eq!(gain(50, false), 0.5);
        assert_eq!(gain(50, true), 0.325);
        assert_eq!(gain(0, true), 0.0);
        let mut state = Override::default();
        let title = [0.2, 0.5, 0.9, 0.8];
        assert_eq!(state.factor(false, Some(title)), None);
        set_flare_percent(0);
        assert_eq!(state.factor(true, None), Some([0.0, 0.0, 0.0, 1.0]));
        set_flare_percent(100);
        assert!(state.factor(true, None).unwrap()[0] > 0.0);
        assert_eq!(state.factor(false, Some(title)), Some(title));
        assert_eq!(state.factor(false, Some(title)), None);
        state.factor(true, Some(title));
        assert_eq!(state.factor(false, None), Some([1.0; 4]));
    }
}
