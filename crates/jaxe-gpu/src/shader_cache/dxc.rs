//! Optional post-translation pass for the classified lighting kernels.
//! Use only a paired Windows SDK compiler and validator. No PATH search,
//! shell command, runtime downloads or dependency on a bundled compiler.
use jaxe_shader::dxbc::{Container, FourCC};
use jaxe_shader::dxil::DxilProgram;
use jaxe_shader::emit::{rdna4, validator::Validator};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::OnceLock;
use windows::Win32::Graphics::Direct3D::Dxc::*;
use windows::Win32::System::LibraryLoader::*;
use windows::core::{GUID, HRESULT, Interface, PCWSTR, s, w};

type Factory = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

pub(super) struct Sdk {
    create: Factory,
    validator: PathBuf,
    fingerprint: blake3::Hash,
}

pub(super) fn selected(bytes: &[u8]) -> Option<&'static Sdk> {
    if !rdna4::enabled(rdna4::DXC) {
        return None;
    }
    let id = u64::from_be_bytes(blake3::hash(bytes).as_bytes()[..8].try_into().unwrap());
    if !rdna4::lighting(id) {
        return None;
    }
    static SDK: OnceLock<Option<Sdk>> = OnceLock::new();
    SDK.get_or_init(|| {
        let sdk = Sdk::load();
        if sdk.is_none() {
            tracing::warn!("RDNA4 DXC unavailable, using original translations");
        }
        sdk
    })
    .as_ref()
}

pub(super) fn rules(original: [u8; 32], sdk: Option<&Sdk>) -> [u8; 32] {
    let Some(sdk) = sdk else {
        return original;
    };
    let mut h = blake3::Hasher::new();
    h.update(&original);
    h.update(sdk.fingerprint.as_bytes());
    *h.finalize().as_bytes()
}

impl Sdk {
    fn load() -> Option<Self> {
        use std::os::windows::ffi::OsStrExt;
        let mut dirs: Vec<_> = std::fs::read_dir(r"C:\Program Files (x86)\Windows Kits\10\bin")
            .ok()?
            .filter_map(Result::ok)
            .map(|d| d.path().join("x64"))
            .filter(|p| p.join("dxcompiler.dll").is_file() && p.join("dxil.dll").is_file())
            .collect();
        dirs.sort();
        let dir = dirs.pop()?;
        let compiler = dir.join("dxcompiler.dll");
        let validator = dir.join("dxil.dll");
        let mut hash = blake3::Hasher::new();
        hash.update(include_bytes!("dxc.rs"));
        for path in [&compiler, &validator] {
            hash.update(&std::fs::read(path).ok()?);
        }
        let name: Vec<_> = compiler.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: NUL terminated absolute SDK path. Keep the module loaded for
        // the process, including until the last worker drops its COM objects.
        let create = unsafe {
            let dll = LoadLibraryExW(
                PCWSTR(name.as_ptr()),
                None,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
            .ok()?;
            let entry = GetProcAddress(dll, s!("DxcCreateInstance"))?;
            std::mem::transmute::<_, Factory>(entry)
        };
        Some(Self {
            create,
            validator,
            fingerprint: hash.finalize(),
        })
    }

    fn object<T: Interface>(&self, class: &GUID) -> anyhow::Result<T> {
        let mut p = std::ptr::null_mut();
        // SAFETY: DxcCreateInstance returns a new reference of precisely T::IID.
        unsafe {
            (self.create)(class, &T::IID, &mut p).ok()?;
            anyhow::ensure!(!p.is_null(), "empty DXC object");
            Ok(T::from_raw(p))
        }
    }

    pub(super) fn optimize(&self, bytes: &[u8]) -> anyhow::Result<Vec<u8>> {
        let old = Container::parse(bytes)?;
        let program = DxilProgram::parse(
            old.part(FourCC::DXIL)
                .ok_or_else(|| anyhow::anyhow!("no DXIL"))?
                .data,
        )?;
        let utils: IDxcUtils = self.object(&CLSID_DxcUtils)?;
        let optimizer: IDxcOptimizer = self.object(&CLSID_DxcOptimizer)?;
        let assembler: IDxcAssembler = self.object(&CLSID_DxcAssembler)?;
        // SAFETY: CreateBlob copies the complete bitcode. Every COM reference
        // is local to this worker and covers the read of its returned buffer.
        let mut result = unsafe {
            let input = utils.CreateBlob(
                program.bitcode.as_ptr().cast(),
                program.bitcode.len().try_into()?,
                DXC_CP(0),
            )?;
            let mut module = None;
            optimizer.RunOptimizer(
                &input,
                &[w!("-opt-mod-passes"), w!("-early-cse"), w!("-dce")],
                &mut module,
                None,
            )?;
            let module = module.ok_or_else(|| anyhow::anyhow!("empty optimized module"))?;
            let op = assembler.AssembleToContainer(&module)?;
            op.GetStatus()?.ok()?;
            let blob = op.GetResult()?;
            let data = blob.GetBufferPointer().cast::<u8>();
            let len = blob.GetBufferSize();
            anyhow::ensure!(
                !data.is_null() && len > 0 && len <= bytes.len().saturating_mul(2),
                "invalid DXC output"
            );
            std::slice::from_raw_parts(data, len).to_vec()
        };
        let new = Container::parse(&result)?;
        let output = DxilProgram::parse(
            new.part(FourCC::DXIL)
                .ok_or_else(|| anyhow::anyhow!("missing optimized DXIL"))?
                .data,
        )?;
        anyhow::ensure!(
            program.kind == output.kind && program.shader_model == output.shader_model,
            "changed shader profile"
        );
        for tag in [*b"PSV0", *b"ISG1", *b"OSG1", *b"RTS0", *b"SFI0"] {
            let part = FourCC(tag);
            anyhow::ensure!(
                old.part(part).map(|p| p.data) == new.part(part).map(|p| p.data),
                "changed interface {part:?}"
            );
        }
        let mut validator = Validator::load(Some(&self.validator)).map_err(anyhow::Error::msg)?;
        validator
            .validate(&mut result)
            .map_err(anyhow::Error::msg)?;
        Ok(result)
    }
}

#[test]
#[ignore = "isolated native RDNA4 with default settings, Windows SDK and JAXE_TEST_SHADER_CACHE"]
fn rdna4_real_translations_validate_and_create_pipelines() {
    use jaxe_shader::emit::{self, host::Host};
    crate::host::host().unwrap();
    for flag in [
        rdna4::TILES,
        rdna4::DISPATCH,
        rdna4::PROBE,
        rdna4::LIMIT,
        rdna4::MESH,
        rdna4::MIPS,
        rdna4::PREBUILD,
        rdna4::PLACE,
        rdna4::DXC,
    ] {
        assert!(rdna4::enabled(flag), "missing default trial {flag}");
    }
    let device = Host::new().unwrap();
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    let file = std::fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = file.strip_prefix(b"VICPSHD1").unwrap();
    let mut seen = std::collections::HashSet::new();
    let (mut optimized, mut placed, mut rays) = (0, 0, 0);
    while let Some((size, rest)) = records.split_first_chunk::<4>() {
        let (input, next) = rest.split_at(u32::from_le_bytes(*size) as usize);
        records = next;
        let hash = u64::from_be_bytes(blake3::hash(input).as_bytes()[..8].try_into().unwrap());
        if !(rdna4::placement(hash)
            || rdna4::lighting(hash)
            || matches!(
                hash,
                0xf22a76fcb967ee59
                    | 0xf607780aa8e502d0
                    | 0x0873f80dd84a3c5c
                    | 0x32ed072b9f845048
                    | 0x36f04a4ed0ad1d9b
                    | 0x3592426e3e9142d8
                    | 0xb58eb3ca6ee46427
            ))
            || !seen.insert(hash)
        {
            continue;
        }
        let mut host = emit::translate(input).unwrap_or_else(|e| panic!("{hash:x}: {e}"));
        let key = emit::rules_for(input);
        // This isolated test runs single-threaded. Compare the same program
        // without these trials and restore the adapter policy before use.
        rdna4::configure(0, 0, false);
        if !rdna4::lighting(hash) {
            assert_ne!(key, emit::rules_for(input), "unkeyed shader {hash:x}");
        }
        let baseline = rdna4::placement(hash).then(|| emit::translate(input).unwrap());
        rdna4::configure(0x1002, 0x7550, false);
        let sdk = selected(input);
        if baseline.is_some_and(|original| host.dxil != original.dxil) {
            placed += 1;
            eprintln!("{hash:x} placed");
        }
        if rdna4::lighting(hash) {
            assert_ne!(rules([0; 32], sdk), rules([0; 32], None));
            let original = host.dxil.len();
            host.dxil = sdk
                .unwrap()
                .optimize(&host.dxil)
                .unwrap_or_else(|e| panic!("{hash:x}: {e}"));
            eprintln!("{hash:x} DXC {original} -> {}", host.dxil.len());
            optimized += 1;
        } else if !rdna4::placement(hash) {
            assert!(sdk.is_none());
            eprintln!("{hash:x} ray");
            rays += 1;
        }
        let cached = super::host_shader(input).unwrap();
        assert_eq!(blake3::hash(&cached.dxil), blake3::hash(&host.dxil));
        validator
            .validate(&mut host.dxil)
            .unwrap_or_else(|e| panic!("{hash:x}: {e}"));
        device
            .compute_pipeline(&host)
            .unwrap_or_else(|e| panic!("{hash:x}: {e}"));
    }
    eprintln!(
        "validated {} pipelines, {optimized} DXC, {placed} changed by placement and {rays} ray programs",
        seen.len()
    );
    assert!(optimized > 0 && placed > 0 && rays > 0 && seen.contains(&0xf22a76fcb967ee59));
}
