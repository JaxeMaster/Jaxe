//! Optional temperature feeds from running monitors. Open their published mappings
//! read-only for a single poll so closing the monitor removes its readings too.

use std::time::UNIX_EPOCH;

#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub(super) struct Thermal {
    pub cpu: Option<f32>,
    // HWiNFO can cover several adapters. Do not attribute a reported limit to
    // the active renderer, or infer a limit from a temperature or clock alone.
    pub limited: Option<bool>,
}

pub(super) fn sample() -> Option<Thermal> {
    let now = UNIX_EPOCH.elapsed().ok()?.as_secs();
    let mut result = snapshot(r"Global\HWiNFO_SENS_SM2")
        .and_then(|data| hwinfo(&data, now))
        .unwrap_or_default();
    if result.cpu.is_none() {
        result.cpu = snapshot("MAHMSharedMemory").and_then(|data| afterburner(&data, now));
    }
    Some(result)
}

fn snapshot(name: &str) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Memory::{
        FILE_MAP_READ, MEM_COMMIT, MEMORY_BASIC_INFORMATION, MapViewOfFile, OpenFileMappingW,
        PAGE_READONLY, UnmapViewOfFile, VirtualQuery,
    };
    let name: Vec<_> = name.encode_utf16().chain([0]).collect();
    // SAFETY: the name is nul-terminated. Bound the copy by
    // the actual readable view, never by lengths supplied by the monitor.
    unsafe {
        let handle = OpenFileMappingW(FILE_MAP_READ, 0, name.as_ptr());
        if handle.is_null() {
            return None;
        }
        let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, 0);
        CloseHandle(handle);
        if view.Value.is_null() {
            return None;
        }
        let mut info = MEMORY_BASIC_INFORMATION::default();
        let data = (VirtualQuery(view.Value, &mut info, size_of_val(&info)) != 0
            && info.State == MEM_COMMIT
            && info.Protect == PAGE_READONLY
            && info.BaseAddress == view.Value
            && info.RegionSize <= 4 << 20)
            .then(|| {
                let mut bytes = vec![0u8; info.RegionSize];
                std::ptr::copy_nonoverlapping(view.Value.cast(), bytes.as_mut_ptr(), bytes.len());
                bytes
            });
        UnmapViewOfFile(view);
        data
    }
}

fn read<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..)?.get(..N)?.try_into().ok()
}

fn word(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(read(data, at)?))
}

fn entries(
    data: &[u8],
    offset: usize,
    size: usize,
    count: usize,
    min: usize,
) -> Option<std::slice::ChunksExact<'_, u8>> {
    if size < min {
        return None;
    }
    Some(
        data.get(offset..)?
            .get(..size.checked_mul(count)?)?
            .chunks_exact(size),
    )
}

fn celsius(value: f32, unit: &[u8]) -> Option<f32> {
    let unit = unit.split(|&v| v == 0).next()?;
    let t = match unit {
        b"C" | b"\xb0C" | b"\xc2\xb0C" => value,
        b"F" | b"\xb0F" | b"\xc2\xb0F" => (value - 32.0) / 1.8,
        _ => return None,
    };
    (t > 0.0 && t <= 125.0).then_some(t)
}

/// HWiNFO Shared Memory v2, packed header and reading records. Use the
/// original English label. Newer revisions append localized strings.
fn hwinfo(data: &[u8], now: u64) -> Option<Thermal> {
    if !matches!(data.get(..4)?, b"SiWH" | b"HWiS")
        || now.abs_diff(u64::from_le_bytes(read(data, 12)?)) > 15
    {
        return None;
    }
    let readings = entries(
        data,
        word(data, 32)? as usize,
        word(data, 36)? as usize,
        word(data, 40)? as usize,
        316,
    )?;
    let mut result = Thermal::default();
    for r in readings {
        let label = r[12..140].split(|&v| v == 0).next()?;
        if word(r, 0)? != 1 {
            // Fixed original flag names and binary current readings only.
            if matches!(
                label,
                b"Core Thermal Throttling"
                    | b"Package/Ring Thermal Throttling"
                    | b"Thermal Throttling (HTC)"
                    | b"Performance Limit - Thermal"
            ) {
                let v = f64::from_le_bytes(read(r, 284)?);
                if matches!(v, 0.0 | 1.0) {
                    result.limited = Some(result.limited.unwrap_or(false) || v == 1.0);
                }
            }
            continue;
        }
        if !matches!(
            label,
            b"CPU Package" | b"CPU (Tctl/Tdie)" | b"CPU Die (average)" | b"CPU (Tdie)"
        ) {
            continue;
        }
        if let Some(t) = celsius(f64::from_le_bytes(read(r, 284)?) as f32, &r[268..284]) {
            result.cpu = Some(result.cpu.map_or(t, |old| old.max(t)));
        }
    }
    Some(result)
}

/// MSI Afterburner MAHM_SHARED_MEMORY_HEADER / ENTRY. The aggregate CPU
/// temperature has source id 0x80 and no per-core index.
fn afterburner(data: &[u8], now: u64) -> Option<f32> {
    if word(data, 0)? != 0x4d41_484d || now.abs_diff(u64::from(word(data, 20)?)) > 15 {
        return None;
    }
    let readings = entries(
        data,
        word(data, 8)? as usize,
        word(data, 16)? as usize,
        word(data, 12)? as usize,
        1324,
    )?;
    for r in readings {
        if word(r, 1320)? == 0x80 && word(r, 1316)? == u32::MAX {
            return celsius(f32::from_le_bytes(read(r, 1300)?), &r[260..520]);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_temporary_windows_mapping_and_releases_it() {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, FILE_MAP_WRITE, MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile,
        };
        let name = format!(r"Local\jaxe-test-sensors-{}", std::process::id());
        let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
        // SAFETY: our own page-file backed test mapping with a unique name.
        let bytes = unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                PAGE_READWRITE,
                0,
                4096,
                wide.as_ptr(),
            );
            assert!(!handle.is_null());
            let view = MapViewOfFile(handle, FILE_MAP_WRITE, 0, 0, 4096);
            assert!(!view.Value.is_null());
            view.Value.cast::<u8>().write(42);
            UnmapViewOfFile(view);
            let data = snapshot(&name);
            CloseHandle(handle);
            data.unwrap()
        };
        assert_eq!(bytes[0], 42);
        assert!(snapshot(&name).is_none());
    }

    #[test]
    fn hwinfo_uses_live_cpu_readings_and_declared_stride() {
        let mut data = vec![0u8; 64 + 460 * 2];
        for (at, v) in [(0, 0x4857_6953u32), (12, 100), (32, 64), (36, 460), (40, 2)] {
            data[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        for (i, label) in ["GPU Temperature", "CPU (Tctl/Tdie)"].iter().enumerate() {
            let r = &mut data[64 + i * 460..];
            r[0] = 1;
            r[12..12 + label.len()].copy_from_slice(label.as_bytes());
            r[268..270].copy_from_slice(b"\xb0C");
            r[284..292].copy_from_slice(&(90.0 - i as f64 * 20.0).to_le_bytes());
        }
        let sample = hwinfo(&data, 101).unwrap();
        assert_eq!(sample.cpu, Some(70.0));
        assert_eq!(sample.limited, None);
        assert_eq!(hwinfo(&data, 120), None);
        assert_eq!(hwinfo(&data[..data.len() - 1], 101), None);
        data[36..44].fill(0xff);
        assert_eq!(hwinfo(&data, 101), None);
    }

    #[test]
    fn thermal_flags_require_a_current_binary_sensor_and_do_not_infer_a_cause() {
        let mut data = vec![0u8; 64 + 316 * 2];
        for (at, v) in [(0, 0x4857_6953u32), (12, 100), (32, 64), (36, 316), (40, 2)] {
            data[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        for (i, label) in ["Core Thermal Throttling", "Performance Limit - Thermal"]
            .iter()
            .enumerate()
        {
            let r = &mut data[64 + 316 * i..];
            r[0] = 8;
            r[12..12 + label.len()].copy_from_slice(label.as_bytes());
            r[284..292].copy_from_slice(&(1.0 - i as f64).to_le_bytes());
        }
        assert_eq!(hwinfo(&data, 101).unwrap().limited, Some(true));
        data[348..356].copy_from_slice(&f64::NAN.to_le_bytes());
        assert_eq!(hwinfo(&data, 101).unwrap().limited, Some(false));
        data[64 + 316 + 12] = 0;
        assert_eq!(hwinfo(&data, 101).unwrap().limited, None);
        assert_eq!(hwinfo(&data, 120), None);
    }

    #[test]
    fn afterburner_requires_live_aggregate_cpu_temperature() {
        let mut data = vec![0u8; 32 + 1324];
        for (at, v) in [
            (0, 0x4d41_484du32),
            (8, 32),
            (12, 1),
            (16, 1324),
            (20, 100),
            (32 + 1316, u32::MAX),
            (32 + 1320, 0x80),
        ] {
            data[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        data[292..294].copy_from_slice(b"\xb0C");
        data[1332..1336].copy_from_slice(&72f32.to_le_bytes());
        assert_eq!(afterburner(&data, 100), Some(72.0));
        assert_eq!(afterburner(&data, 116), None);
        data[32 + 1320] = 0;
        assert_eq!(afterburner(&data, 100), None);
        for value in [f32::NAN, 0.0, f32::MAX, -1.0] {
            assert_eq!(celsius(value, b"C"), None);
        }
        assert_eq!(celsius(212.0, b"F"), Some(100.0));
    }
}
