//! Optional native Apex Neural Rendering on Jaxe's D3D12 lists.
pub(crate) mod abi;
pub(crate) mod guides;
mod output;
mod sdk;

use crate::host::HostList;
use abi::*;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicU32, Ordering::Relaxed},
};
use windows::{
    Win32::Graphics::{Direct3D12::*, Dxgi::Common::*},
    core::Interface,
};

// The FSR context exists before the first dispatch. Zero means we actually
// fell back to FSR, so distinguish it from a pending ANR request.
const PENDING: u32 = u32::MAX;
static ACTIVE: AtomicU32 = AtomicU32::new(PENDING);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Inactive,
    Starting(&'static str),
    Active(&'static str),
}

pub(crate) fn status() -> Status {
    status_for(requested(), ACTIVE.load(Relaxed))
}

fn status_for(request: u32, active: u32) -> Status {
    match (request, active) {
        (SR, PENDING) => Status::Starting("ANR SR"),
        (RR, PENDING) => Status::Starting("ANR RR"),
        (_, SR) => Status::Active("ANR SR"),
        (_, RR) => Status::Active("ANR RR"),
        _ => Status::Inactive,
    }
}

pub(crate) fn requested() -> u32 {
    static MODE: OnceLock<u32> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("JAXE_ANR").as_deref() {
        Ok("sr") => SR,
        Ok("rr") => RR,
        _ => 0,
    })
}

pub(crate) fn available() -> bool {
    sdk::api().is_some()
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Key {
    kind: u32,
    render: [u32; 2],
    output: [u32; 2],
    flags: u32,
}
impl Key {
    fn desc(self) -> CreateDesc {
        CreateDesc {
            size: size_of::<CreateDesc>() as u32,
            kind: self.kind,
            render: self.render,
            output: self.output,
            flags: self.flags,
            quality: if self.render == self.output { 5 } else { 6 },
            planes: [0.1, 10000.0],
            nits: 80.,
            max_frames: 5,
            cut_angle: 45.,
            ..Default::default()
        }
    }
}

type Provider = &'static std::sync::Mutex<sdk::Api>;
pub(crate) struct Feature {
    handle: usize,
    provider: Provider,
}
impl Drop for Feature {
    fn drop(&mut self) {
        let api = self.provider.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the last GPU submission retaining this feature retired.
        unsafe {
            (api.destroy)(api.ctx, self.handle);
        }
    }
}
impl Feature {
    fn create(provider: Provider, desc: &CreateDesc) -> Option<Self> {
        let mut handle = 0;
        let api = provider.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: active context, matching descriptor and exclusive output.
        let code = unsafe { (api.create)(api.ctx, desc, &mut handle) };
        if code != 0 || handle == 0 {
            tracing::warn!(code, kind = desc.kind, detail = %api.error(), "ANR creation failed");
            return None;
        }
        tracing::info!(kind=desc.kind,render=?desc.render,output=?desc.output,"ANR feature created");
        Some(Self { handle, provider })
    }

    pub(crate) fn generator(
        render: [u32; 2],
        picture: (u32, u32, i32),
        flags: u32,
        transfer: u32,
    ) -> Option<Self> {
        let key = Key {
            kind: FG,
            render,
            output: [picture.0, picture.1],
            flags,
        };
        Self::create(
            sdk::api()?,
            &CreateDesc {
                format: picture.2 as u32,
                transfer,
                ..key.desc()
            },
        )
    }

    pub(crate) fn generate(
        &self,
        list: &ID3D12GraphicsCommandList,
        mut frame: Fg,
        outputs: &[ID3D12Resource],
    ) -> Result<bool, String> {
        let api = self.provider.lock().unwrap_or_else(|e| e.into_inner());
        frame.size = size_of::<Fg>() as u32;
        frame.count = outputs.len() as u32;
        phases(&mut frame, |f| {
            f.interpolated = Texture::new(&outputs[(f.index - 1) as usize], 8);
            // SAFETY: presentation retains the resources and feature through its fence.
            unsafe { (api.fg)(api.ctx, self.handle, list.as_raw() as usize, f) }
        })
        .map_err(|why| format!("{why} {}", api.error()))
    }
}

// One real frame advances history once. ANR indexes the generated phases from 1.
fn phases(frame: &mut Fg, mut eval: impl FnMut(&mut Fg) -> i32) -> Result<bool, String> {
    if !(1..=5).contains(&frame.count) {
        return Err("invalid ANR frame count".into());
    }
    let mut disabled = 0;
    for index in 1..=frame.count {
        frame.index = index;
        frame.disabled = &mut disabled;
        let code = eval(frame);
        frame.disabled = std::ptr::null_mut();
        if code != 0 {
            return Err(format!("anrEvaluateFg returned {code}"));
        }
        if disabled != 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

#[derive(Default)]
struct Slot {
    feature: Option<Arc<Feature>>,
    key: Option<Key>,
    failures: u8,
    started: bool,
}

// A transient refusal (e.g. the first frame after a cut) must not
// permanently disable this resolution. Do not retry a broken backend forever.
const MAX_FAILURES: u8 = 30;

#[derive(Default)]
pub(crate) struct Upscaler {
    sr: Slot,
    rr: Slot,
    output: output::Pool,
    last: u32,
}

pub(crate) struct Frame<'a> {
    pub textures: [Option<&'a ID3D12Resource>; 7],
    pub states: [u32; 7],
    pub render: [u32; 2],
    pub output: [u32; 2],
    pub flags: u32,
    pub planes: [f32; 2],
    pub fov: f32,
    pub jitter: [f32; 2],
    pub scale: [f32; 2],
    pub pre_exposure: f32,
    pub reset: bool,
}

fn flags(ffx: u32, auto: bool) -> u32 {
    // The FFX bit denotes display-resolution vectors. ANR uses low resolution.
    ((ffx & 31) ^ 2) | if auto { 64 } else { 0 }
}

fn fits(desc: &D3D12_RESOURCE_DESC, size: [u32; 2]) -> bool {
    desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.DepthOrArraySize == 1
        && desc.SampleDesc.Count == 1
        && desc.Width >= u64::from(size[0])
        && desc.Height >= size[1]
}

fn exposure_format(d: &D3D12_RESOURCE_DESC) -> bool {
    fits(d, [1, 1])
        && d.Width == 1
        && d.Height == 1
        && matches!(d.Format, DXGI_FORMAT_R16_FLOAT | DXGI_FORMAT_R32_FLOAT)
}

type Camera = (Matrix, Matrix);

impl Upscaler {
    pub(crate) fn record(
        &mut self,
        before: &HostList,
        parts: Option<(&HostList, &HostList)>,
        frame: Frame,
    ) -> (bool, bool) {
        let previous = self.last;
        // No SDK or no separate lists also routes this frame through FSR.
        self.last = parts
            .and_then(|(pass, after)| self.evaluate(before, pass, after, frame))
            .unwrap_or(0);
        ACTIVE.store(self.last, Relaxed);
        (self.last != 0, previous != self.last)
    }

    fn evaluate(
        &mut self,
        before: &HostList,
        pass: &HostList,
        after: &HostList,
        f: Frame,
    ) -> Option<u32> {
        let api = sdk::api()?;
        let depth = f.textures[1]?;
        let guides = if requested() == RR {
            guides::prepare(before, depth, f.render).map(|g| {
                (
                    g,
                    crate::dlssfg::anr_camera(f.planes, f.fov, f.flags & 8 != 0),
                )
            })
        } else {
            None
        };
        if requested() == RR && guides.is_none() {
            static WARN: std::sync::Once = std::sync::Once::new();
            WARN.call_once(|| {
                tracing::info!("ANR RR waiting for matching scene surfaces, trying SR")
            });
        }
        let out = f.textures[6]?;
        // SAFETY: the title keeps the output alive through this dispatch.
        let desc = unsafe { out.GetDesc() };
        if desc.Format != DXGI_FORMAT_R9G9B9E5_SHAREDEXP {
            return self.dispatch(api, pass, f, guides);
        }
        if !fits(&desc, f.output)
            || !desc
                .Flags
                .contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
            || f.textures[..3].contains(&Some(out))
        {
            return None;
        }
        let target = self.output.prepare(before, after, out, f.output)?;
        let mut redirected = f;
        redirected.textures[6] = Some(target.texture.as_ref());
        redirected.states[6] = D3D12_RESOURCE_STATE_UNORDERED_ACCESS.0 as u32;
        let result = self.dispatch(api, pass, redirected, guides);
        target.finish(after, result.is_some());
        result
    }

    fn dispatch(
        &mut self,
        api: Provider,
        list: &HostList,
        f: Frame,
        guides: Option<(Arc<guides::Guides>, Option<Camera>)>,
    ) -> Option<u32> {
        let output = f.textures[6]?;
        // SAFETY: the title resources are live through submission.
        let desc = |r: &ID3D12Resource| unsafe { r.GetDesc() };
        let mv_size = if f.flags & 2 != 0 { f.output } else { f.render };
        for (i, size) in [(0, f.render), (1, f.render), (2, mv_size), (6, f.output)] {
            let t = f.textures[i]?;
            if !fits(&desc(t), size) || (i != 6 && t == output) {
                static BAD: std::sync::Once = std::sync::Once::new();
                BAD.call_once(|| {
                    tracing::warn!(slot = i, ?size, "ANR invalid texture size or output alias")
                });
                return None;
            }
        }
        let exposure = f.flags & crate::ffx::AUTO_EXPOSURE == 0
            && f.textures[3].is_some_and(|t| t != output && exposure_format(&desc(t)));
        let flags = flags(f.flags, !exposure);
        let texture = |i: usize| {
            f.textures[i]
                .map(|r| Texture::new(r, f.states[i]))
                .unwrap_or_default()
        };
        let base = |kind| Sr {
            size: size_of::<Sr>() as u32,
            color: texture(0),
            depth: texture(1),
            motion: texture(2),
            output: texture(6),
            // The game's optional FSR masks are not ANR inputs. Leave
            // those slots empty, including on the Vulkan bridge.
            exposure: if exposure {
                texture(3)
            } else {
                Texture::default()
            },
            render: f.render,
            jitter: f.jitter,
            scale: f.scale,
            pre_exposure: f.pre_exposure,
            exposure_scale: 1.,
            planes: [f.planes[0].min(f.planes[1]), f.planes[0].max(f.planes[1])],
            reset: u32::from(f.reset || self.last != kind),
            ..Default::default()
        };
        let cmd = list.list.as_raw() as usize;
        for kind in [RR, SR] {
            if kind == RR && guides.is_none() {
                continue;
            }
            let slot = if kind == RR {
                &mut self.rr
            } else {
                &mut self.sr
            };
            let key = Key {
                kind,
                render: f.render,
                output: f.output,
                flags: flags | if kind == RR { 1 << 13 } else { 0 },
            };
            let new = slot.key != Some(key);
            if new {
                *slot = Slot {
                    key: Some(key),
                    feature: Feature::create(api, &key.desc()).map(Arc::new),
                    ..Default::default()
                };
            }
            let Some(feature) = slot.feature.as_ref() else {
                continue;
            };
            list.hold(Box::new(feature.clone()));
            let mut sr = base(kind);
            sr.reset |= u32::from(new || slot.failures != 0);
            list.note_gpu_work();
            let api = api.lock().unwrap_or_else(|e| e.into_inner());
            // SAFETY: on the upscaler's open list with its prepared states.
            // Both the title resources and any converted guides are retained.
            let code = if let Some((g, camera)) = guides.as_ref().filter(|_| kind == RR) {
                let (view, projection) = camera.unwrap_or_default();
                let [diffuse, specular, normals, distance] = g.textures();
                let rr = Rr {
                    size: size_of::<Rr>() as u32,
                    base: sr,
                    diffuse,
                    specular,
                    normals,
                    distance,
                    packed: 1,
                    has_view: u32::from(camera.is_some()),
                    view,
                    has_projection: u32::from(camera.is_some()),
                    projection,
                    ..Default::default()
                };
                list.hold(Box::new(g.clone()));
                unsafe { (api.rr)(api.ctx, feature.handle, cmd, &rr) }
            } else {
                unsafe { (api.sr)(api.ctx, feature.handle, cmd, &sr) }
            };
            if code == 0 {
                slot.failures = 0;
                if !slot.started {
                    slot.started = true;
                    tracing::info!(
                        kind,
                        camera = guides.as_ref().is_some_and(|(_, c)| c.is_some()),
                        "ANR evaluation succeeded"
                    );
                }
                return Some(kind);
            }
            let detail = api.error();
            drop(api);
            slot.failures += 1;
            if slot.failures == 1 || slot.failures == MAX_FAILURES {
                let formats = f.textures.map(|t| t.map(|r| desc(r).Format.0));
                tracing::warn!(code, kind, %detail, ?formats, states=?f.states, exposure,
                    consecutive = slot.failures, "ANR evaluation failed");
            }
            if slot.failures >= MAX_FAILURES {
                slot.feature = None;
            }
            // Evaluation must be the last work on its list, even on failure.
            // FSR will record the replacement on the following list.
            return None;
        }
        None
    }
}

#[test]
fn only_single_pixel_float_exposure_is_usable() {
    let mut d = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        DepthOrArraySize: 1,
        Width: 1,
        Height: 1,
        Format: DXGI_FORMAT_R16_FLOAT,
        ..Default::default()
    };
    d.SampleDesc.Count = 1;
    assert!(exposure_format(&d));
    d.Width = 2;
    assert!(!exposure_format(&d));
    d.Width = 1;
    d.Format = DXGI_FORMAT_R8_UNORM;
    assert!(!exposure_format(&d));
}

#[test]
fn pending_request_yields_to_the_actual_provider_including_fallback() {
    assert_eq!(status_for(0, PENDING), Status::Inactive);
    assert_eq!(status_for(SR, PENDING), Status::Starting("ANR SR"));
    assert_eq!(status_for(RR, PENDING), Status::Starting("ANR RR"));
    assert_eq!(status_for(RR, SR), Status::Active("ANR SR"));
    assert_eq!(status_for(RR, RR), Status::Active("ANR RR"));
    assert_eq!(status_for(SR, 0), Status::Inactive);
    assert_eq!(status_for(RR, 0), Status::Inactive);
}

#[test]
fn phases_honor_scene_cuts_and_stop_on_failures() {
    let mut frame = Fg {
        count: 5,
        ..Default::default()
    };
    let mut seen = Vec::new();
    assert_eq!(
        phases(&mut frame, |f| {
            seen.push(f.index);
            0
        }),
        Ok(true)
    );
    assert_eq!(seen, [1, 2, 3, 4, 5]);
    assert_eq!(
        phases(&mut frame, |f| {
            unsafe { *f.disabled = 1 };
            0
        }),
        Ok(false)
    );
    assert_eq!(frame.index, 1);
    assert!(phases(&mut frame, |_| -1).is_err());
    frame.count = 6;
    assert!(phases(&mut frame, |_| panic!()).is_err());
}

#[test]
fn native_resolution_and_motion_conventions() {
    let key = Key {
        kind: SR,
        render: [1920, 1080],
        output: [1920, 1080],
        flags: flags(13, true),
    };
    assert_eq!(key.desc().quality, 5);
    assert_eq!(key.desc().flags, 79);
    assert_eq!(flags(2, false), 0);
}
