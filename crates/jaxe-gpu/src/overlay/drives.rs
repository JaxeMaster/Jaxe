//! Resolve the two roots once on a background worker. Keep device paths,
//! instance IDs, volume names and serials out of the report.
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use windows_sys::Win32::Devices::{DeviceAndDriverInstallation::*, Properties::*};
use windows_sys::Win32::Foundation::DEVPROPKEY;
use windows_sys::Win32::NetworkManagement::WiFi::{
    DEVPKEY_PciDevice_CurrentLinkSpeed, DEVPKEY_PciDevice_CurrentLinkWidth,
};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::{IO::DeviceIoControl, Ioctl::*};

pub(super) static DISKS: OnceLock<[Option<u32>; 2]> = OnceLock::new();

/// Resolve the original executable and decoded store, never the translated image.
pub fn probe_drives(game: &Path, cache: &Path) {
    if !super::hardware_log() || crate::host::on_wine() {
        return;
    }
    let roots = [game.to_owned(), cache.to_owned()];
    let _ = std::thread::Builder::new()
        .name("jaxe-storage-info".into())
        .spawn(move || {
            let numbers = roots.each_ref().map(|p| volume_disk(p));
            let _ = DISKS.set(numbers);
            for (role, number) in ["game", "decoded_cache"].into_iter().zip(numbers) {
                if role == "decoded_cache" && number.is_some() && number == numbers[0] {
                    tracing::info!(role, same_disk_as_game = true, "storage device");
                    continue;
                }
                match number.and_then(describe) {
                    Some(info) => tracing::info!(role, %info, "storage device"),
                    None => tracing::info!(role, "storage device unavailable"),
                }
            }
        });
}

fn open(path: impl AsRef<Path>) -> Option<File> {
    OpenOptions::new().access_mode(0).open(path).ok()
}

// All requests here are synchronous information queries. Decode bounded byte
// slices rather than assuming a driver returned a complete native structure.
fn query<'a>(
    file: &File,
    code: u32,
    property: Option<STORAGE_PROPERTY_ID>,
    out: &'a mut [u8],
) -> Option<&'a [u8]> {
    let q = property.map(|id| STORAGE_PROPERTY_QUERY {
        PropertyId: id,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    });
    let mut used = 0;
    // SAFETY: the live file, optional property query, output slice and byte
    // count are valid until DeviceIoControl returns. No overlapped I/O.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            code,
            q.as_ref().map_or(null(), |p| std::ptr::from_ref(p).cast()),
            if q.is_some() {
                size_of::<STORAGE_PROPERTY_QUERY>() as u32
            } else {
                0
            },
            out.as_mut_ptr().cast(),
            out.len() as u32,
            &mut used,
            null_mut(),
        )
    };
    (ok != 0).then(|| out.get(..used as usize)).flatten()
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn single_disk(bytes: &[u8]) -> Option<u32> {
    // A spanned volume cannot be attributed to just its first disk.
    if word(bytes, 0)? != 1 {
        return None;
    }
    word(
        bytes,
        offset_of!(VOLUME_DISK_EXTENTS, Extents) + offset_of!(DISK_EXTENT, DiskNumber),
    )
    .filter(|&n| n != u32::MAX)
}

pub(super) fn volume_disk(path: &Path) -> Option<u32> {
    let path: Vec<u16> = path
        .canonicalize()
        .ok()?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let mut mount = vec![0u16; 32768];
    let mut volume = [0u16; 64];
    // SAFETY: a terminated canonical path and two disjoint sized UTF-16 buffers.
    unsafe {
        if GetVolumePathNameW(path.as_ptr(), mount.as_mut_ptr(), mount.len() as u32) == 0
            || GetVolumeNameForVolumeMountPointW(
                mount.as_ptr(),
                volume.as_mut_ptr(),
                volume.len() as u32,
            ) == 0
        {
            return None;
        }
    }
    let end = volume.iter().position(|&v| v == 0)?;
    let handle = open(OsString::from_wide(
        volume[..end].strip_suffix(&[b'\\' as u16])?,
    ))?;
    // winioctl.h CTL_CODE('V', 0, METHOD_BUFFERED, FILE_ANY_ACCESS).
    const GET_DISK_EXTENTS: u32 = 0x0056_0000;
    single_disk(query(
        &handle,
        GET_DISK_EXTENTS,
        None,
        &mut [0; size_of::<VOLUME_DISK_EXTENTS>()],
    )?)
}

fn product(bytes: &[u8]) -> Option<&str> {
    let offset = word(
        bytes,
        offset_of!(STORAGE_DEVICE_DESCRIPTOR, ProductIdOffset),
    )? as usize;
    if offset < offset_of!(STORAGE_DEVICE_DESCRIPTOR, RawDeviceProperties) {
        return None;
    }
    // A malformed descriptor can alias the product and serial fields.
    let serial = word(
        bytes,
        offset_of!(STORAGE_DEVICE_DESCRIPTOR, SerialNumberOffset),
    )? as usize;
    let data = bytes.get(offset..)?;
    let end = data.iter().position(|&v| v == 0)?;
    if (offset..=offset + end).contains(&serial) {
        return None;
    }
    let model = std::str::from_utf8(&data[..end]).ok()?.trim();
    (!model.is_empty()
        && model.len() <= 80
        && model.bytes().all(|c| c.is_ascii_graphic() || c == b' ')
        && !model.contains(['\\', '/', ':', '"']))
    .then_some(model)
}

#[allow(non_upper_case_globals)]
fn media(bus: STORAGE_BUS_TYPE, penalty: Option<u8>) -> (&'static str, &'static str) {
    let name = match bus {
        BusTypeNvme => "NVMe",
        BusTypeSata => "SATA",
        BusTypeAta => "ATA",
        BusTypeSas => "SAS",
        BusTypeUsb => "USB",
        BusTypeRAID => "RAID",
        BusTypeScsi => "SCSI",
        BusTypeVirtual | BusTypeFileBackedVirtual => "virtual",
        BusTypeSpaces => "StorageSpaces",
        _ => "unknown",
    };
    let kind = match (bus, penalty) {
        (BusTypeNvme | BusTypeSata | BusTypeAta | BusTypeSas, Some(0)) => "SSD",
        (BusTypeSata | BusTypeAta | BusTypeSas, Some(1)) => "HDD",
        _ => "unknown",
    };
    (name, kind)
}

fn describe(disk: u32) -> Option<String> {
    use std::fmt::Write;
    let handle = open(format!(r"\\.\PhysicalDrive{disk}"))?;
    let read = |property| {
        let mut bytes = vec![0u8; 4096];
        let len = query(
            &handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(property),
            &mut bytes,
        )?
        .len();
        bytes.truncate(len);
        Some(bytes)
    };
    let data = read(StorageDeviceProperty)?;
    let bus = word(&data, offset_of!(STORAGE_DEVICE_DESCRIPTOR, BusType))? as i32;
    let seek = read(StorageDeviceSeekPenaltyProperty).and_then(|d| {
        d.get(offset_of!(
            DEVICE_SEEK_PENALTY_DESCRIPTOR,
            IncursSeekPenalty
        ))
        .copied()
    });
    let (transport, kind) = media(bus, seek);
    let mut line = format!(
        "bus={transport} media_hint={kind} model={:?}",
        product(&data).unwrap_or("unknown")
    );
    if bus == BusTypeNvme
        && let Some((generation, width)) = link(disk)
    {
        let _ = write!(line, " pcie_current=Gen{generation}x{width}");
    }
    if let Some(data) = read(StorageDeviceTemperatureProperty)
        && let Some(c) = temperature(&data)
    {
        let _ = write!(line, " temperature_c={c}");
    }
    Some(line)
}

fn temperature(d: &[u8]) -> Option<i16> {
    let value = |at: usize| Some(i16::from_le_bytes(d.get(at..at + 2)?.try_into().ok()?));
    if value(offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, InfoCount))? < 1 {
        return None;
    }
    let c = value(
        offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, TemperatureInfo)
            + offset_of!(STORAGE_TEMPERATURE_INFO, Temperature),
    )?;
    (-50..=150).contains(&c).then_some(c)
}

// Only the disk's own NVMe controller. A bridge further up the tree can
// negotiate an unrelated link. Never infer the generation from the model.
fn link(disk: u32) -> Option<(u32, u32)> {
    let mut len = 0;
    // SAFETY: the list size and capacity are in UTF-16 code units.
    let paths = unsafe {
        if CM_Get_Device_Interface_List_SizeW(&mut len, &GUID_DEVINTERFACE_DISK, null(), 0)
            != CR_SUCCESS
            || !(2..=65536).contains(&len)
        {
            return None;
        }
        let mut paths = vec![0u16; len as usize];
        if CM_Get_Device_Interface_ListW(
            &GUID_DEVINTERFACE_DISK,
            null(),
            paths.as_mut_ptr(),
            len,
            0,
        ) != CR_SUCCESS
        {
            return None;
        }
        paths
    };
    for path in paths.split_inclusive(|&v| v == 0) {
        let Some(name) = path.strip_suffix(&[0]).filter(|p| !p.is_empty()) else {
            continue;
        };
        let Some(file) = open(OsString::from_wide(name)) else {
            continue;
        };
        let mut bytes = [0u8; size_of::<STORAGE_DEVICE_NUMBER>()];
        if query(&file, IOCTL_STORAGE_GET_DEVICE_NUMBER, None, &mut bytes)
            .and_then(|d| word(d, offset_of!(STORAGE_DEVICE_NUMBER, DeviceNumber)))
            != Some(disk)
        {
            continue;
        }
        let mut id = [0u16; 256];
        let mut size = size_of_val(&id) as u32;
        let (mut ty, mut node, mut controller) = (0, 0, 0);
        // SAFETY: terminated interface, bounded instance ID, and local output words.
        unsafe {
            if CM_Get_Device_Interface_PropertyW(
                path.as_ptr(),
                &DEVPKEY_Device_InstanceId,
                &mut ty,
                id.as_mut_ptr().cast(),
                &mut size,
                0,
            ) != CR_SUCCESS
                || ty != DEVPROP_TYPE_STRING
                || !id.contains(&0)
                || CM_Locate_DevNodeW(&mut node, id.as_ptr(), 0) != CR_SUCCESS
                || CM_Get_Parent(&mut controller, node, 0) != CR_SUCCESS
            {
                return None;
            }
        }
        let property = |key: &DEVPROPKEY| {
            let (mut value, mut ty, mut size) = (0u32, 0, 4);
            // SAFETY: only accept a complete 32-bit property from this node.
            let ok = unsafe {
                CM_Get_DevNode_PropertyW(
                    controller,
                    key,
                    &mut ty,
                    (&raw mut value).cast(),
                    &mut size,
                    0,
                )
            };
            (ok == CR_SUCCESS && ty == DEVPROP_TYPE_UINT32 && size == 4).then_some(value)
        };
        let generation = property(&DEVPKEY_PciDevice_CurrentLinkSpeed)?;
        let width = property(&DEVPKEY_PciDevice_CurrentLinkWidth)?;
        return ((1..=7).contains(&generation) && (1..=32).contains(&width))
            .then_some((generation, width));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_backing_and_unreported_media_remain_unknown() {
        assert_eq!(single_disk(&[]), None);
        let mut bytes = [0; size_of::<VOLUME_DISK_EXTENTS>()];
        bytes[0] = 2;
        assert_eq!(single_disk(&bytes), None);
        bytes[0] = 1;
        bytes[offset_of!(VOLUME_DISK_EXTENTS, Extents)] = 5;
        assert_eq!(single_disk(&bytes), Some(5));
        assert_eq!(media(BusTypeSata, Some(0)), ("SATA", "SSD"));
        assert_eq!(media(BusTypeSata, Some(1)), ("SATA", "HDD"));
        assert_eq!(media(BusTypeSata, None), ("SATA", "unknown"));
        assert_eq!(media(BusTypeRAID, Some(0)), ("RAID", "unknown"));
        assert_eq!(media(BusTypeNvme, Some(0)), ("NVMe", "SSD"));
        assert_eq!(temperature(&[]), None);
    }

    #[test]
    fn product_stops_at_terminator_and_rejects_bad_offsets_and_log_injection() {
        let mut data = vec![0; 64];
        assert_eq!(product(&data), None);
        data[offset_of!(STORAGE_DEVICE_DESCRIPTOR, ProductIdOffset)] = 64;
        data.extend_from_slice(b"Example SSD \0private\0");
        assert_eq!(product(&data), Some("Example SSD"));
        let serial = offset_of!(STORAGE_DEVICE_DESCRIPTOR, SerialNumberOffset);
        data[serial] = 64;
        assert_eq!(product(&data), None);
        data[serial] = 0;
        data[66] = b'\n';
        assert_eq!(product(&data), None);
        assert_eq!(product(&data[..67]), None);
    }

    #[test]
    #[ignore = "requires a local Windows volume with storage descriptors"]
    fn local_volume_has_a_storage_descriptor() {
        let disk = volume_disk(&std::env::current_dir().unwrap()).unwrap();
        let info = describe(disk).unwrap();
        assert!(info.contains("bus=") && !info.contains('\\'));
        eprintln!(
            "{} model omitted, link={}, temperature={}",
            info.split(" model=").next().unwrap(),
            info.contains("pcie_current="),
            info.contains("temperature_c=")
        );
    }
}
