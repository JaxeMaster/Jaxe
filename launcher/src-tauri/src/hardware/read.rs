//! What Windows says about this PC, in the plain form `detect.rs` and the others work with. Elsewhere nothing is known.

use super::Screen;
use super::detect::Readings;
use super::pagefile::{Disk, Elevated, PageFile, Pc};
use super::rebar::System;
use crate::ui::Done;

pub struct Windows;

#[cfg(not(windows))]
mod other {
    use super::*;

    pub fn readings() -> Readings {
        Readings::default()
    }

    pub fn system() -> System {
        super::super::rebar::system("", "", "", None)
    }

    pub fn screen() -> Screen {
        Screen::default()
    }

    pub fn hdr() -> bool {
        false
    }

    impl Pc for Windows {
        fn disks(&self) -> Option<Vec<Disk>> {
            None
        }

        fn page_files(&self) -> Vec<PageFile> {
            vec![]
        }

        fn automatic(&self) -> bool {
            true
        }

        fn elevated(&self, _: &str) -> Done<Option<Box<dyn Elevated>>> {
            Ok(None)
        }
    }
}

#[cfg(not(windows))]
pub use other::{hdr, readings, screen, system};
#[cfg(windows)]
pub use windows::{Process, elevate, hdr, readings, screen, system};

#[cfg(windows)]
mod windows {
    use std::io;
    use std::ptr::{null, null_mut};
    use std::time::Duration;

    use windows_sys::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO,
        DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS,
        QueryDisplayConfig,
    };
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_QWORD, RRF_RT_REG_SZ, RegCloseKey,
        RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    };
    use windows_sys::Win32::System::SystemInformation::{
        GetFirmwareType, GetLogicalProcessorInformationEx, RelationProcessorCore,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetExitCodeProcess, GetProcessAffinityMask, GetProcessDefaultCpuSets,
        GetProcessId, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
    };
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE,
    };

    use super::super::Adapter;
    use super::super::detect::{Controller, Cores, Module, Processor, local_date};
    use super::super::pagefile::encoded;
    use super::super::rebar;
    use super::super::wmi::{Com, Wmi};
    use super::*;
    use crate::process::system32;
    use crate::text;

    /// The display drivers: `Win32_VideoController` has no size above 4 GB, their keys do.
    const DISPLAY: &str =
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";
    const VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// The questions of `Get-Hardware`. A class that does not answer must not prevent the start.
    pub fn readings() -> Readings {
        let wmi = Wmi::connect();
        let rows = |class, properties: &[&str]| {
            let rows = wmi.as_ref().and_then(|wmi| wmi.rows(class, properties, ""));
            rows.unwrap_or_default()
        };
        // Only the properties used: the whole processor class also measures live values and takes about a second.
        let processors = rows(
            "Win32_Processor",
            &[
                "Name",
                "Manufacturer",
                "NumberOfCores",
                "NumberOfEnabledCore",
                "NumberOfLogicalProcessors",
            ],
        );
        let controllers = rows(
            "Win32_VideoController",
            &[
                "Name",
                "PNPDeviceID",
                "DriverVersion",
                "DriverDate",
                "AdapterRAM",
            ],
        );
        let modules = rows(
            "Win32_PhysicalMemory",
            &["Capacity", "ConfiguredClockSpeed"],
        );
        let computer = rows("Win32_ComputerSystem", &["TotalPhysicalMemory"]);
        Readings {
            processors: processors
                .iter()
                .map(|row| Processor {
                    name: row.text("Name"),
                    maker: row.text("Manufacturer"),
                    cores: row.count("NumberOfCores"),
                    enabled: row.count("NumberOfEnabledCore"),
                    threads: row.count("NumberOfLogicalProcessors"),
                })
                .collect(),
            threads: std::thread::available_parallelism().map_or(1, |n| n.get() as u32),
            controllers: controllers
                .iter()
                .map(|row| Controller {
                    adapter: Adapter {
                        name: row.text("Name"),
                        pnp_id: row.text("PNPDeviceID"),
                        driver: row.text("DriverVersion"),
                        driver_date: local_date(&row.text("DriverDate"), &chrono::Local),
                    },
                    memory: row.count("AdapterRAM"),
                })
                .collect(),
            drivers: drivers(),
            memory: computer
                .first()
                .map_or(0, |row| row.number("TotalPhysicalMemory")),
            modules: modules
                .iter()
                .map(|row| Module {
                    capacity: row.number("Capacity"),
                    speed: row.count("ConfiguredClockSpeed"),
                })
                .collect(),
            cores: cores(),
        }
    }

    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: opened by `open`, closed once.
            unsafe { RegCloseKey(self.0) };
        }
    }

    impl Key {
        fn open(path: &str) -> Option<Self> {
            let path = wide(path);
            let mut key = null_mut();
            // SAFETY: the path ends in a zero, and the key is only kept when it was opened.
            let code =
                unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, KEY_READ, &mut key) };
            (code == 0).then_some(Self(key))
        }

        fn below(&self) -> Vec<String> {
            let mut names = vec![];
            loop {
                let mut name = [0u16; 256];
                let mut length = name.len() as u32;
                // SAFETY: the name has room for `length` characters; everything else may be null.
                let code = unsafe {
                    RegEnumKeyExW(
                        self.0,
                        names.len() as u32,
                        name.as_mut_ptr(),
                        &mut length,
                        null(),
                        null_mut(),
                        null_mut(),
                        null_mut(),
                    )
                };
                if code != 0 {
                    return names;
                }
                names.push(String::from_utf16_lossy(&name[..length as usize]));
            }
        }

        /// A value of this key, or of the one named below it.
        fn text(&self, below: &str, name: &str) -> Option<String> {
            let (below, name) = (wide(below), wide(name));
            let mut value = [0u16; 512];
            let mut bytes = size_of_val(&value) as u32;
            // SAFETY: the value has room for `bytes`, and RegGetValueW ends the text with a zero.
            let code = unsafe {
                RegGetValueW(
                    self.0,
                    below.as_ptr(),
                    name.as_ptr(),
                    RRF_RT_REG_SZ,
                    null_mut(),
                    value.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            let end = value.iter().position(|c| *c == 0).unwrap_or(value.len());
            (code == 0).then(|| String::from_utf16_lossy(&value[..end]))
        }

        fn number(&self, below: &str, name: &str) -> Option<u64> {
            let (below, name) = (wide(below), wide(name));
            let mut value = 0u64;
            let mut bytes = size_of::<u64>() as u32;
            // SAFETY: the value has room for `bytes`.
            let code = unsafe {
                RegGetValueW(
                    self.0,
                    below.as_ptr(),
                    name.as_ptr(),
                    RRF_RT_REG_QWORD,
                    null_mut(),
                    (&raw mut value).cast(),
                    &mut bytes,
                )
            };
            (code == 0).then_some(value)
        }
    }

    fn drivers() -> Vec<(String, u64)> {
        let Some(class) = Key::open(DISPLAY) else {
            return vec![];
        };
        let sizes = |key: &String| {
            let name = class.text(key, "DriverDesc")?;
            Some((name, class.number(key, "HardwareInformation.qwMemorySize")?))
        };
        class.below().iter().filter_map(sizes).collect()
    }

    /// `[jaxeLauncher.CpuLayout]::Read`: nothing when this process may not use every processor.
    fn cores() -> Option<Cores> {
        if cfg!(not(target_pointer_width = "64")) {
            return None;
        }
        let (mut allowed, mut system) = (0usize, 0usize);
        let mut selected = 0u32;
        let mut bytes = 0u32;
        // SAFETY: the pseudo handle needs no closing, and each call gets room for what it writes. The records are
        // kept as u64, so that they are aligned as the structure is.
        unsafe {
            let process = GetCurrentProcess();
            if GetProcessAffinityMask(process, &mut allowed, &mut system) == 0
                || allowed == 0
                || allowed != system
                || GetProcessDefaultCpuSets(process, null_mut(), 0, &mut selected) == 0
                || selected != 0
            {
                return None;
            }
            GetLogicalProcessorInformationEx(RelationProcessorCore, null_mut(), &mut bytes);
            let mut records = vec![0u64; (bytes as usize).div_ceil(8)];
            if records.is_empty()
                || GetLogicalProcessorInformationEx(
                    RelationProcessorCore,
                    records.as_mut_ptr().cast(),
                    &mut bytes,
                ) == 0
            {
                return None;
            }
            let mut records: Vec<u8> = records.into_iter().flat_map(u64::to_le_bytes).collect();
            records.truncate(bytes as usize);
            Some(Cores {
                records,
                allowed: allowed as u64,
            })
        }
    }

    pub fn system() -> System {
        let key = Key::open(VERSION);
        let value = |name| {
            let text = key.as_ref().and_then(|key| key.text("", name));
            text.unwrap_or_default()
        };
        let mut firmware = 0;
        // SAFETY: it only writes the number.
        let known = unsafe { GetFirmwareType(&mut firmware) } != 0;
        rebar::system(
            &value("CurrentBuildNumber"),
            &value("InstallationType"),
            &value("DisplayVersion"),
            known.then_some(firmware as u32),
        )
    }

    pub fn screen() -> Screen {
        // SAFETY: the thread gets its own setting back. Without it the size would be the scaled one.
        let (width, height) = unsafe {
            let before = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let size = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
            if !before.is_null() {
                SetThreadDpiAwarenessContext(before);
            }
            size
        };
        Screen {
            width: width.max(0) as u32,
            height: height.max(0) as u32,
        }
    }

    /// `Test-WindowsHdr`: whether any screen in use has HDR on.
    pub fn hdr() -> bool {
        let (mut paths, mut modes) = (0u32, 0u32);
        // SAFETY: both lists have the lengths that Windows asked for, and the packet has its own size in it.
        unsafe {
            if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) != 0 {
                return false;
            }
            let mut path = vec![std::mem::zeroed(); paths as usize];
            let mut mode = vec![std::mem::zeroed(); modes as usize];
            let result = QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut paths,
                path.as_mut_ptr(),
                &mut modes,
                mode.as_mut_ptr(),
                null_mut(),
            );
            if result != 0 {
                return false;
            }
            path.iter().take(paths as usize).any(|path| {
                let mut color: DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO = std::mem::zeroed();
                color.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO;
                color.header.size = size_of_val(&color) as u32;
                color.header.adapterId = path.targetInfo.adapterId;
                color.header.id = path.targetInfo.id;
                // Bit 1: advancedColorEnabled.
                DisplayConfigGetDeviceInfo(&mut color.header) == 0 && color.Anonymous.value & 2 != 0
            })
        }
    }

    impl Pc for Windows {
        fn disks(&self) -> Option<Vec<Disk>> {
            let wmi = Wmi::connect()?;
            let rows = wmi.rows(
                "Win32_LogicalDisk",
                &["DeviceID", "VolumeName", "FreeSpace"],
                "DriveType = 3",
            )?;
            let disk = |row: &super::super::wmi::Row| Disk {
                id: row.text("DeviceID"),
                name: row.text("VolumeName"),
                free: row.has("FreeSpace").then(|| row.number("FreeSpace")),
            };
            Some(rows.iter().map(disk).collect())
        }

        fn page_files(&self) -> Vec<PageFile> {
            let rows = Wmi::connect().and_then(|wmi| {
                wmi.rows(
                    "Win32_PageFileSetting",
                    &["Name", "InitialSize", "MaximumSize"],
                    "",
                )
            });
            let file = |row: &super::super::wmi::Row| PageFile {
                name: row.text("Name"),
                first: row.count("InitialSize"),
                most: row.count("MaximumSize"),
            };
            rows.unwrap_or_default().iter().map(file).collect()
        }

        fn automatic(&self) -> bool {
            let rows = Wmi::connect().and_then(|wmi| {
                wmi.rows("Win32_ComputerSystem", &["AutomaticManagedPagefile"], "")
            });
            rows.unwrap_or_default()
                .first()
                .is_some_and(|row| row.number("AutomaticManagedPagefile") != 0)
        }

        fn elevated(&self, script: &str) -> Done<Option<Box<dyn Elevated>>> {
            let program = system32(r"WindowsPowerShell\v1.0\powershell.exe");
            let arguments = format!("-NoProfile -EncodedCommand {}", encoded(script));
            match elevate(&program, &arguments) {
                Ok(Some(process)) => Ok(Some(Box::new(process))),
                Ok(None) => Ok(None),
                Err(error) => Err(text!("hardware.pageNotStarted", &error).into()),
            }
        }
    }

    /// Starts a program as administrator, hidden, after Windows' own question. `None` when the player said no.
    /// `arguments` is the rest of a command line.
    pub fn elevate(program: &std::path::Path, arguments: &str) -> io::Result<Option<Process>> {
        let program = wide(&program.to_string_lossy());
        let arguments = wide(arguments);
        let verb = wide("runas");
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            // This thread has no message loop, so the call must be complete when it returns.
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpVerb: verb.as_ptr(),
            lpFile: program.as_ptr(),
            lpParameters: arguments.as_ptr(),
            nShow: SW_HIDE,
            // SAFETY: all other fields may be null.
            ..unsafe { std::mem::zeroed() }
        };
        let com = Com::apartment();
        // SAFETY: the texts outlive the call.
        let started = unsafe { ShellExecuteExW(&mut info) } != 0 && !info.hProcess.is_null();
        let error = io::Error::last_os_error();
        // Not kept for the wait: such a thread would have to answer messages.
        drop(com);
        if started {
            Ok(Some(Process(info.hProcess)))
        } else if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            Ok(None)
        } else {
            Err(error)
        }
    }

    /// A program that runs as administrator.
    pub struct Process(HANDLE);

    impl Process {
        /// Its process number; 0 when Windows does not tell.
        pub fn id(&self) -> u32 {
            // SAFETY: the handle is open until this is dropped.
            unsafe { GetProcessId(self.0) }
        }
    }

    impl Elevated for Process {
        fn wait(&mut self, limit: Duration) -> Option<u32> {
            // SAFETY: the handle is open until this is dropped.
            unsafe {
                if WaitForSingleObject(self.0, limit.as_millis() as u32) == WAIT_TIMEOUT {
                    return None;
                }
                let mut code = 1;
                GetExitCodeProcess(self.0, &mut code);
                Some(code)
            }
        }
    }

    impl Drop for Process {
        fn drop(&mut self) {
            // SAFETY: it was opened for this, and is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
}
