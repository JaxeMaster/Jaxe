//! User-supplied Windows SDK. Check the entire bin tree including programs,
//! bridge and adapters, and keep the checked files open without write sharing.
use super::abi::*;
use std::ffi::CString;
use std::fs::{File, OpenOptions};
use std::os::windows::{
    ffi::OsStrExt,
    fs::{MetadataExt, OpenOptionsExt},
};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use windows::core::Interface;
use windows_sys::Win32::{Security::Cryptography::*, System::LibraryLoader::*};

// SHA-256 of sorted (relative path with '/', NUL, raw SHA-256) records.
// Source archive and reproduction instructions in the launcher documentation.
const BIN_HASH: &str = "66dc2759656c5df56fe596ff9f6e83308cbeff4e8ff2c9ff57166280d2e47df9";

fn digest(bytes: &[u8]) -> anyhow::Result<[u8; 32]> {
    let mut hash = [0; 32];
    // SAFETY: single-shot SHA-256, no secret, both slices live through the call.
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            std::ptr::null(),
            0,
            bytes.as_ptr(),
            bytes.len().try_into()?,
            hash.as_mut_ptr(),
            32,
        )
    };
    anyhow::ensure!(status == 0, "SHA-256 unavailable");
    Ok(hash)
}

fn files(root: &Path, dir: &Path, names: &mut Vec<String>) -> anyhow::Result<()> {
    let info = dir.symlink_metadata()?;
    anyhow::ensure!(
        info.file_attributes() & 0x400 == 0,
        "unexpected link in SDK"
    );
    if info.is_dir() {
        for entry in dir.read_dir()? {
            files(root, &entry?.path(), names)?;
        }
    } else {
        anyhow::ensure!(info.is_file() && names.len() < 59, "unexpected SDK file");
        names.push(dir.strip_prefix(root)?.to_string_lossy().replace('\\', "/"));
    }
    Ok(())
}

// The Vulkan bridge writes this private copy on first use. Never exempt a
// DLL by name alone. Check it against System32 and retain its read lock too.
const LOADER: &str = "bridge/anr-vkloader.dll";

fn system_loader() -> anyhow::Result<Vec<u8>> {
    let mut path = [0u16; 32768];
    // SAFETY: the buffer length is in UTF-16 code units.
    let n = unsafe {
        windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
            path.as_mut_ptr(),
            path.len() as u32,
        )
    } as usize;
    anyhow::ensure!(n > 0 && n < path.len(), "no Windows system directory");
    let dir = std::path::PathBuf::from(String::from_utf16(&path[..n])?);
    Ok(std::fs::read(dir.join("vulkan-1.dll"))?)
}

fn checked(root: &Path) -> anyhow::Result<Vec<File>> {
    use std::io::Read;
    let mut names = Vec::new();
    files(root, root, &mut names)?;
    names.sort_unstable();
    let mut records = Vec::new();
    let mut held = Vec::new();
    for name in names {
        let mut file = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(root.join(&name))?;
        anyhow::ensure!(file.metadata()?.len() <= 256 << 20, "oversized SDK file");
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        if name == LOADER {
            anyhow::ensure!(bytes == system_loader()?, "unexpected ANR Vulkan loader");
        } else {
            records.extend(name.as_bytes());
            records.push(0);
            records.extend(digest(&bytes)?);
        }
        held.push(file);
    }
    let hex: String = digest(&records)?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    anyhow::ensure!(
        hex == BIN_HASH,
        "expected the unmodified ANR 0.2.1 bin directory"
    );
    Ok(held)
}

pub(super) struct Api {
    pub ctx: usize,
    last_error: LastError,
    pub create: Create,
    pub destroy: Destroy,
    pub sr: Eval<Sr>,
    pub rr: Eval<Rr>,
    pub fg: Eval<Fg>,
    _assets: CString,
    _files: Vec<File>,
}

impl Api {
    pub(super) fn error(&self) -> String {
        // SAFETY: copy the SDK-owned thread-local message under the API lock
        // before any further calls, including release of a failed feature.
        let text = unsafe { (self.last_error)(self.ctx) };
        if text.is_null() {
            return String::new();
        }
        unsafe { std::ffi::CStr::from_ptr(text) }
            .to_string_lossy()
            .trim()
            .to_owned()
    }

    fn open() -> anyhow::Result<Self> {
        let host = crate::host::host().ok_or_else(|| anyhow::anyhow!("no D3D12 device"))?;
        let root = std::env::current_exe()?.with_file_name("anr");
        let held = checked(&root)?;
        let assets = CString::new(
            root.to_str()
                .ok_or_else(|| anyhow::anyhow!("invalid SDK directory"))?,
        )?;
        let path: Vec<_> = root
            .join("anr.dll")
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        // SAFETY: fixed absolute path to the verified SDK, terminated UTF-16.
        // Keep the module and its device context alive for the process. The
        // runtime can install device hooks which outlive individual features.
        let module = unsafe {
            LoadLibraryExW(
                path.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        anyhow::ensure!(!module.is_null(), "ANR failed to load");
        macro_rules! symbol {
            ($name:literal,$ty:ty) => {{
                // SAFETY: exact SDK and signatures per the 1.0 Windows x64 ABI.
                let address = unsafe { GetProcAddress(module, concat!($name, "\0").as_ptr()) }
                    .ok_or_else(|| anyhow::anyhow!("missing {}", $name))?;
                unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(address) }
            }};
        }
        let version = symbol!("anrGetApiVersion", Version);
        let init = symbol!("anrInit", Init);
        let mut api = Self {
            ctx: 0,
            last_error: symbol!("anrGetLastError", LastError),
            create: symbol!("anrCreateFeature", Create),
            destroy: symbol!("anrDestroyFeature", Destroy),
            sr: symbol!("anrEvaluateSr", Eval<Sr>),
            rr: symbol!("anrEvaluateRr", Eval<Rr>),
            fg: symbol!("anrEvaluateFg", Eval<Fg>),
            _assets: assets,
            _files: held,
        };
        // SAFETY: loaded exports above. Device and asset path outlive the context.
        anyhow::ensure!(unsafe { version() } == VERSION, "unsupported ANR API");
        let desc = InitDesc {
            size: size_of::<InitDesc>() as u32,
            version: VERSION,
            backend: 1,
            device: host.device.as_raw() as usize,
            name: c"Jaxe".as_ptr() as usize,
            assets: api._assets.as_ptr() as usize,
            ..Default::default()
        };
        let result = unsafe { init(&desc, &mut api.ctx) };
        anyhow::ensure!(
            result == 0 && api.ctx != 0,
            "anrInit returned {result} {}",
            api.error()
        );
        Ok(api)
    }
}

pub(super) fn api() -> Option<&'static Mutex<Api>> {
    static SDK: OnceLock<Option<Mutex<Api>>> = OnceLock::new();
    SDK.get_or_init(|| match Api::open() {
        Ok(api) => Some(Mutex::new(api)),
        Err(error) => {
            tracing::warn!(%error,"ANR unavailable");
            None
        }
    })
    .as_ref()
}

#[test]
fn sha256_matches_known_digest() {
    assert_eq!(digest(b"abc").unwrap()[..4], [0xba, 0x78, 0x16, 0xbf]);
}

#[test]
#[ignore = "requires a D3D12 adapter with enhanced barriers"]
fn native_calls_receive_guides_and_fall_back_on_failure() {
    use super::{Feature, Frame, Upscaler, guides::Guides};
    use std::sync::{
        Arc,
        atomic::{AtomicU32, Ordering::Relaxed},
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;
    // The test provider sees the actual ABI descriptors and list. It records
    // no GPU work and never loads a library. Return an error on the second RR.
    static CALLS: AtomicU32 = AtomicU32::new(0);
    unsafe extern "C" fn create(_: usize, d: &CreateDesc, h: &mut usize) -> i32 {
        *h = d.kind as usize;
        if d.size == 120 && d.render == [16, 16] {
            0
        } else {
            -1
        }
    }
    unsafe extern "C" fn destroy(_: usize, _: usize) -> i32 {
        0
    }
    unsafe extern "C" fn sr(_: usize, h: usize, cmd: usize, d: &Sr) -> i32 {
        if h == 1
            && cmd != 0
            && d.size == 616
            && d.scale == [16., 16.]
            && d.reset == 1
            && d.exposure.absent()
            && d.reactive.absent()
            && d.transparency.absent()
        {
            0
        } else {
            -1
        }
    }
    unsafe extern "C" fn rr(_: usize, h: usize, cmd: usize, d: &Rr) -> i32 {
        let frame = CALLS.fetch_add(1, Relaxed);
        let camera = u32::from(frame < 2);
        if h == 2
            && cmd != 0
            && d.size == 1200
            && d.base.size == 616
            && d.packed == 1
            && d.has_view == camera
            && d.has_projection == camera
            && d.base.exposure.absent()
            && d.base.reactive.absent()
            && d.base.transparency.absent()
            && frame != 1
            && (frame != 2 || d.base.reset != 0)
        {
            0
        } else {
            -1
        }
    }
    unsafe extern "C" fn fg(_: usize, h: usize, cmd: usize, d: &Fg) -> i32 {
        if h == 3 && cmd != 0 && d.size == 840 && d.count == 5 && (1..=5).contains(&d.index) {
            0
        } else {
            -1
        }
    }
    unsafe extern "C" fn last_error(_: usize) -> *const std::ffi::c_char {
        c"simulated refusal".as_ptr()
    }
    static STUB: OnceLock<Mutex<Api>> = OnceLock::new();
    let api = STUB.get_or_init(|| {
        Mutex::new(Api {
            ctx: 1,
            last_error,
            create,
            destroy,
            sr,
            rr,
            fg,
            _assets: CString::default(),
            _files: vec![],
        })
    });
    let host = crate::host::host().unwrap();
    let list = host.new_list().unwrap();
    let size = [16, 16];
    let texture = || {
        crate::reflection::convert::create_texture(
            &host.device,
            size,
            DXGI_FORMAT_R16G16B16A16_FLOAT,
        )
        .unwrap()
    };
    let inputs = [texture(), texture(), texture(), texture()];
    let frame = || Frame {
        textures: [
            Some(&inputs[0]),
            Some(&inputs[1]),
            Some(&inputs[2]),
            Some(&inputs[0]),
            Some(&inputs[0]),
            Some(&inputs[0]),
            Some(&inputs[3]),
        ],
        states: [64, 64, 64, 0, 0, 0, 8],
        render: size,
        output: size,
        flags: 0,
        planes: [0.1, 1000.],
        fov: 1.,
        jitter: [0.; 2],
        scale: [16., 16.],
        pre_exposure: 1.,
        reset: false,
    };
    let guides = Arc::new(Guides::new(&host.device, size).unwrap());
    let mut up = Upscaler::default();
    for expected in [Some(RR), None] {
        let data = Some((guides.clone(), Some(Default::default())));
        assert_eq!(up.dispatch(api, &list, frame(), data), expected);
        up.last = expected.unwrap_or(0);
    }
    assert_eq!(CALLS.load(Relaxed), 2);
    assert!(up.rr.feature.is_some());
    assert_eq!(
        up.dispatch(api, &list, frame(), Some((guides.clone(), None))),
        Some(RR)
    );
    assert_eq!(up.rr.failures, 0);
    up.last = RR;
    assert_eq!(up.dispatch(api, &list, frame(), None), Some(SR));
    let generator = Feature::create(
        api,
        &CreateDesc {
            size: 120,
            kind: FG,
            render: size,
            ..Default::default()
        },
    )
    .unwrap();
    let outputs: Vec<_> = (0..5).map(|_| texture()).collect();
    assert_eq!(
        generator.generate(&list.list, Fg::default(), &outputs),
        Ok(true)
    );
    list.close();
}
