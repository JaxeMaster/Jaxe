//! What may be downloaded: addresses and SHA-256 values, as `jaxe.ps1` pins them. Only these can be installed; nothing
//! here looks for newer releases. All of it is other people's work, fetched from their own releases and never shipped.

#[derive(Clone, Copy, Debug)]
pub struct File {
    pub version: &'static str,
    pub url: &'static str,
    pub sha: &'static str,
}

/// Tests put their own files here.
#[derive(Clone, Copy, Debug)]
pub struct Pins {
    pub suite: File,
    pub mochi: File,
    pub launcher: File,
    pub xess: File,
    pub anr: File,
    pub native: File,
    /// `vodka_nr.dll` and `dlssnr_extract_model.exe` of `native`.
    pub native_dll: &'static str,
    pub native_extractor: &'static str,
    /// `model-tools\dlssnr_extract_model.exe` of `mochi`.
    pub extractor: &'static str,
    /// The two `nvngx_dlssnr.dll` the extractors read.
    pub inputs: [&'static str; 2],
}

pub const PINS: Pins = Pins {
    // AMD-NR Suite (3zwr1/AMD-NR---OptiScaler, GPL-3.0 and MIT components).
    suite: File {
        version: "0.3.5.8.32",
        url: "https://github.com/3zwr1/AMD-NR---OptiScaler/releases/download/Alpha0.3.5.8.32/AMDNR-v0.3.5.8.32.zip",
        sha: "007CDF3CE4054096EC39B918C8A1EBD6C798757D0F5EBEB74FF8D55D621A5B6F",
    },
    mochi: File {
        version: "0.1.1",
        url: "https://github.com/3zwr1/AMD-NR---OptiScaler/releases/download/Alpha0.3.5.8.32/AMDNR-Mochi-0.1.1-component.zip",
        sha: "60649599EA2CF897E217B961668D3C129A54A87D6688CE14EE1952C9143E04AE",
    },
    launcher: File {
        version: "0.3.5.144",
        url: "https://github.com/3zwr1/AMD-NR---OptiScaler/releases/download/Alpha0.3.5.8.32/AMDNR-Launcher-0.3.5.144.exe",
        sha: "E60B09A58F1F7AE928FF417AF00E93EC4C447807AB82025EA3C8C973C512AE96",
    },
    // Intel's own SDK release; only the runtimes and the licence are kept.
    xess: File {
        version: "3.0.2",
        url: "https://github.com/intel/xess/releases/download/v3.0.2/XeSS_SDK_3.0.2.zip",
        sha: "88B8A373F30E33F3558A77A93E634F11B8132FC3047EA1A8EDEEAD32B8471990",
    },
    // Apex Neural Rendering FG has no licence that allows passing it on.
    anr: File {
        version: "V.B20",
        url: "https://github.com/apex-compute/ANR/releases/download/FG-V.B20/anr-fg-V.B20-addon.zip",
        sha: "750885D982B0E58E815004DA698999F3B85F20C84A28C33CC15AE54E555F70AE",
    },
    // VGLALALA/vodka-rdna v1.4.2 ABI 2, kept separate from the AMD-NR proxy and shaders.
    native: File {
        version: "1.4.2",
        url: "https://github.com/VGLALALA/vodka-rdna/releases/download/v1.4.2/vodka-nr-win64.zip",
        sha: "80D6C7E83BE50C2E1344A1A900407667E34902FA1B38AF4E2B0B23E7FE3428A8",
    },
    native_dll: "1E33EE940B99813D2D5749AF0D3095300B45666B810E378F3F5F5AB2C4378C94",
    native_extractor: "63B978B7B5776E930FF71FED3262E56B314A42A6EF4EEBAB5D07ED8509142F6F",
    extractor: "4FD57201C4E2A86555B82A7D023F554085C0EBAEA3A54E0406B6102B9CBDFBCF",
    inputs: [
        "2BC19BC09A7B89DD44F73E2AC0108FCC586E2154BDD0830F242F4F040E28789F", // 310.9.16
        "E16BCF15E16E13F527491CDF7845B2FE6521A738D8F7C9C721866A8496E1FC8E", // 310.8.0
    ],
};
