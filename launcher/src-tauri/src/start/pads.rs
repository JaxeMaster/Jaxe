//! Whether a DualSense is connected: `Test-DualSense`. jaxe reads that pad itself (triggers, light bar, haptics).

use std::sync::LazyLock;

use regex::Regex;

/// Windows keeps the Bluetooth services of a paired pad that is switched off. Only the USB device or its HID child
/// counts.
fn is_dual_sense(id: &str) -> bool {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        let pad =
            r"(?i)^(?:USB|HID)\\[^\\]*VID[_&](?:0002)?054C[_&]PID[_&](?:0CE6|0DF2)(?:[^0-9A-F]|$)";
        Regex::new(pad).expect("a valid pattern")
    });
    PATTERN.is_match(id)
}

pub fn dual_sense() -> bool {
    ["USB", "HID"]
        .iter()
        .any(|kind| present(kind).iter().any(|id| is_dual_sense(id)))
}

/// The ids of connected devices.
#[cfg(windows)]
fn present(enumerator: &str) -> Vec<String> {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_GETIDLIST_FILTER_ENUMERATOR, CM_GETIDLIST_FILTER_PRESENT, CM_Get_Device_ID_List_SizeW,
        CM_Get_Device_ID_ListW, CR_BUFFER_SMALL, CR_SUCCESS,
    };
    let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    let filter: Vec<u16> = enumerator.encode_utf16().chain([0]).collect();
    // A device can come between the two calls.
    for _ in 0..3 {
        let mut length = 0;
        // SAFETY: the filter ends with a zero, and the length is written to a variable of this function.
        let asked = unsafe { CM_Get_Device_ID_List_SizeW(&mut length, filter.as_ptr(), flags) };
        if asked != CR_SUCCESS || length == 0 {
            return vec![];
        }
        let mut list = vec![0_u16; length as usize];
        // SAFETY: the buffer has the length it is said to have.
        let got =
            unsafe { CM_Get_Device_ID_ListW(filter.as_ptr(), list.as_mut_ptr(), length, flags) };
        match got {
            CR_SUCCESS => {
                let ids = list.split(|c| *c == 0).filter(|id| !id.is_empty());
                return ids.map(String::from_utf16_lossy).collect();
            }
            CR_BUFFER_SMALL => {}
            _ => return vec![],
        }
    }
    vec![]
}

#[cfg(not(windows))]
fn present(_: &str) -> Vec<String> {
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_connected_pad_counts() {
        for id in [
            r"USB\VID_054C&PID_0CE6\6&1234",
            r"HID\VID_054C&PID_0DF2&MI_03\7&1&0&0000",
            r"HID\{00001124-0000-1000-8000-00805f9b34fb}_VID&0002054c_PID&0ce6&Col01\8&2&0&0000",
        ] {
            assert!(is_dual_sense(id), "{id}");
        }
        for id in [
            r"BTHENUM\{00001124}_VID&0002054c_PID&0ce6\7&1",
            r"USB\VID_054C&PID_09CC\6&1",
            r"USB\VID_054C&PID_0CE61\6&1",
            r"USB\VID_045E&PID_0CE6\6&1",
            r"HID\OTHER\VID_054C&PID_0CE6",
        ] {
            assert!(!is_dual_sense(id), "{id}");
        }
    }
}
