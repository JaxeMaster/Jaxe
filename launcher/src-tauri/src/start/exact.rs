//! Select a separate FSR runtime. Never update files in the stock directory.
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
pub(crate) const MODULE: &str = "amd_fidelityfx_upscaler_dx12.dll";
const INT6: &str = "08dfca86c15bb1d4e8d12740e68df6f054f12434f0d9d254a76387b86a621ea0";
const INT7: &str = "bc0d8dafcebc44f89b98febcd45442f02231f9a5d68f3265b364a04efb96b067";
const FP8: &str = "036aaf8898da9d08bcfe985f391e64cf8f6dd2ece9e69525c161d5fdf7e05681";
const STOCK: &str = "aad4fccccb29084a655f9a4f9f613bd22c8c03fb4a0f8840148cc6543b4ccace";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Variant {
    Int8,
    Fp8,
}

impl Variant {
    pub(crate) fn selection(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("FSR 4 INT8 Exact (RX 6000/7000)") {
            Some(Self::Int8)
        } else if name.eq_ignore_ascii_case("FSR 4 FP8 Exact (RX 9000)") {
            Some(Self::Fp8)
        } else {
            None
        }
    }
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Fp8 => "fp8-exact",
            Self::Int8 => "exact",
        }
    }
    pub(crate) fn family(self, series: u8) -> Option<&'static str> {
        match (self, series) {
            (Self::Int8, b'6') => Some("rx6000"),
            (Self::Int8, b'7') => Some("rx7000"),
            (Self::Fp8, b'9') => Some("rx9000"),
            _ => None,
        }
    }
}
fn parse_pin(data: &str) -> Option<&str> {
    let value = data.trim_start_matches('\u{feff}').trim();
    (data.len() <= 68
        && value.len() == 64
        && value.bytes().all(|b| b.is_ascii_hexdigit())
        && !value.eq_ignore_ascii_case(STOCK))
    .then_some(value)
}

pub(crate) fn runtime(
    root: &Path,
    bin: &Path,
    family: &str,
    linked: impl Fn(&Path) -> bool,
    hash: impl Fn(&Path) -> io::Result<String>,
) -> Option<PathBuf> {
    let dir = bin.join("fsr-exact").join(family);
    let stock = bin.join("fsr");
    if linked(&dir) || linked(&stock) || fs::read_dir(&dir).ok()?.take(4).count() != 3 {
        return None;
    }
    let approved;
    let pin = match family {
        "rx6000" => INT6,
        "rx7000" => INT7,
        "rx9000" => {
            let current = stock.join(MODULE);
            if linked(&current) || !hash(&current).ok()?.eq_ignore_ascii_case(STOCK) {
                return None;
            }
            let file = root.join("fp8-exact.sha256");
            if linked(&file) {
                return None;
            }
            if file.try_exists().ok()? {
                if !file.is_file() {
                    return None;
                }
                let mut value = String::new();
                fs::File::open(file)
                    .ok()?
                    .take(69)
                    .read_to_string(&mut value)
                    .ok()?;
                approved = value;
                parse_pin(&approved)?
            } else {
                FP8
            }
        }
        _ => return None,
    };
    for name in [
        "amd_fidelityfx_loader_dx12.dll",
        "amd_fidelityfx_framegeneration_dx12.dll",
        MODULE,
    ] {
        let path = dir.join(name);
        if linked(&path) || !path.is_file() {
            return None;
        }
        let expected = if name == MODULE {
            pin.to_owned()
        } else {
            let path = stock.join(name);
            if linked(&path) || !path.is_file() {
                return None;
            }
            hash(&path).ok()?
        };
        if !hash(&path).ok()?.eq_ignore_ascii_case(&expected) {
            return None;
        }
    }
    Some(dir)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn variant_must_match_hardware() {
        let i = Variant::selection("FSR 4 INT8 Exact (RX 6000/7000)").unwrap();
        let f = Variant::selection("FSR 4 FP8 Exact (RX 9000)").unwrap();
        assert_eq!(i.label(), "exact");
        assert_eq!(f.label(), "fp8-exact");
        assert_eq!(i.family(b'6'), Some("rx6000"));
        assert_eq!(i.family(b'7'), Some("rx7000"));
        assert_eq!(i.family(b'9'), None);
        assert_eq!(f.family(b'9'), Some("rx9000"));
        assert_eq!(f.family(b'7'), None);
        assert_eq!(Variant::selection("FSR"), None);
    }
    #[test]
    fn reject_stock_invalid_or_oversized_approvals() {
        assert_eq!(parse_pin(&format!("{FP8}\r\n")), Some(FP8));
        for bad in [
            STOCK.to_uppercase(),
            "0".repeat(63),
            "g".repeat(64),
            format!("{FP8}     "),
        ] {
            assert_eq!(parse_pin(&bad), None);
        }
    }
}
