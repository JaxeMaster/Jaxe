//! Windows counters and optional hardware readings. Used only on the sampler
//! thread. A missing driver field or counter leaves just that reading empty.

use std::cell::Cell;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Performance::*;
use windows_sys::core::w;

#[derive(Default, Clone, Copy, Debug)]
pub(super) struct Gpu {
    pub ghz: Option<f64>,
    pub temp: Option<f32>,
    pub rpm: u32,
}

#[derive(Default, Clone, Copy, Debug)]
pub(super) struct Readings {
    pub cpu_ghz: Option<f64>,
    pub cpu_temp: Option<f32>,
    pub thermal_limit: Option<bool>,
    pub gpu: Gpu,
    pub available: Option<u64>,
    pub total: u64,
    pub resident: Option<u64>,
    pub private_commit: Option<u64>,
    pub commit_mib: Option<(usize, usize)>,
    pub vram: Option<[[u64; 4]; 2]>,
    pub disk_read_mbps: Option<f64>,
    pub disk_read_ms: Option<f64>,
    pub disk_interval: Option<Duration>,
    pub drives: [DiskReadings; 2],
    pub extra: ExtraReadings,
}

pub(super) struct Counters {
    query: PDH_HQUERY,
    performance: PDH_HCOUNTER,
    reads: PDH_HCOUNTER,
    latency: PDH_HCOUNTER,
    disk_idle: PDH_HCOUNTER,
    previous: Cell<Option<Instant>>,
    nominal: Option<f64>,
    extra: Option<ExtraCounters>,
}

impl Counters {
    pub(super) fn open() -> Option<Self> {
        Self::open_with(super::hardware_log())
    }

    fn open_with(extra: bool) -> Option<Self> {
        if crate::host::on_wine() {
            return None;
        }
        let mut query = null_mut();
        // SAFETY: local real-time query, owned until Drop.
        if unsafe { PdhOpenQueryW(null(), 0, &mut query) } != 0 {
            return None;
        }
        let add = |name| {
            let mut handle = null_mut();
            // SAFETY: static, terminated counter paths and our open query.
            if unsafe { PdhAddEnglishCounterW(query, name, 0, &mut handle) } == 0 {
                handle
            } else {
                null_mut()
            }
        };
        let counters = Self {
            query,
            performance: add(w!(
                "\\Processor Information(_Total)\\% Processor Performance"
            )),
            reads: add(w!("\\PhysicalDisk(_Total)\\Disk Read Bytes/sec")),
            latency: add(w!("\\PhysicalDisk(_Total)\\Avg. Disk sec/Read")),
            disk_idle: add(w!("\\PhysicalDisk(*)\\% Idle Time")),
            previous: Cell::new(None),
            nominal: nominal_ghz(),
            extra: extra.then(|| ExtraCounters {
                load: add(w!("\\Processor(_Total)\\% Processor Time")),
                limit: add(w!("\\Processor Information(_Total)\\% Performance Limit")),
                flags: add(w!(
                    "\\Processor Information(_Total)\\Performance Limit Flags"
                )),
                page_reads: add(w!("\\Memory\\Page Reads/sec")),
                disk_reads: add(w!("\\PhysicalDisk(*)\\Disk Read Bytes/sec")),
                disk_latency: add(w!("\\PhysicalDisk(*)\\Avg. Disk sec/Read")),
                disk_queue: add(w!("\\PhysicalDisk(*)\\Avg. Disk Read Queue Length")),
            }),
        };
        // Rate counters require two samples.
        // SAFETY: the query belongs to this thread.
        if unsafe { PdhCollectQueryData(query) } == 0 {
            counters.previous.set(Some(Instant::now()));
        }
        Some(counters)
    }

    fn collect(&self, out: &mut Readings, show_drives: bool) {
        // SAFETY: all counters belong to this query on the sampler thread.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            self.previous.set(None);
            return;
        }
        let now = Instant::now();
        let previous = self.previous.replace(Some(now));
        let value = |counter: PDH_HCOUNTER| {
            const PDH_FMT_NOCAP100: u32 = 0x8000;
            let mut v = PDH_FMT_COUNTERVALUE::default();
            let format = PDH_FMT_DOUBLE | PDH_FMT_NOCAP100;
            // SAFETY: handle from this query or null, which we skip. On success
            // the requested format selects the double member of the union.
            unsafe {
                if counter.is_null()
                    || PdhGetFormattedCounterValue(counter, format, null_mut(), &mut v) != 0
                    || !matches!(v.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA)
                {
                    return None;
                }
                let n = v.Anonymous.doubleValue;
                (n.is_finite() && n >= 0.0).then_some(n)
            }
        };
        // Relative to nominal frequency, including boost above 100%.
        out.cpu_ghz = self
            .nominal
            .zip(value(self.performance))
            .map(|(ghz, pct)| ghz * pct / 100.0)
            .filter(|&ghz| (0.05..10.0).contains(&ghz));
        out.disk_read_mbps = value(self.reads).map(|v| v / 1e6);
        out.disk_read_ms = value(self.latency).map(|v| v * 1000.0);
        if let Some(extra) = &self.extra {
            out.extra = ExtraReadings {
                system_load: value(extra.load),
                cpu_limit: value(extra.limit),
                cpu_limit_flags: value(extra.flags).map(|n| n as u32),
                page_reads: value(extra.page_reads),
            };
        }
        if self.extra.is_none() && !show_drives {
            return;
        }
        let Some(disks) = super::drives::DISKS.get() else {
            return;
        };
        // The first present can immediately follow priming. Don't turn a
        // tiny interval (or a failed previous collection) into a load spike.
        let Some(interval) = previous
            .map(|t| now - t)
            .filter(|&d| d >= Duration::from_millis(500))
        else {
            return;
        };
        out.disk_interval = Some(interval);
        let idle = disk_values(self.disk_idle, disks);
        for (drive, idle) in out.drives.iter_mut().zip(idle) {
            // Overlapping requests can push % Disk Time above 100. The
            // complement of idle time counts each busy interval only once.
            drive.busy_pct = idle.map(|n| 100.0 - n.min(100.0));
        }
        if let Some(extra) = &self.extra {
            let read = disk_values(extra.disk_reads, disks);
            let latency = disk_values(extra.disk_latency, disks);
            let queue = disk_values(extra.disk_queue, disks);
            for (i, d) in out.drives.iter_mut().enumerate() {
                d.mbps = read[i].map(|n| n / 1e6);
                d.ms = latency[i]
                    .filter(|_| read[i].is_some_and(|v| v > 0.0))
                    .map(|n| n * 1e3);
                d.queue = queue[i];
            }
        }
    }
}

struct ExtraCounters {
    load: PDH_HCOUNTER,
    limit: PDH_HCOUNTER,
    flags: PDH_HCOUNTER,
    page_reads: PDH_HCOUNTER,
    disk_reads: PDH_HCOUNTER,
    disk_latency: PDH_HCOUNTER,
    disk_queue: PDH_HCOUNTER,
}

#[derive(Default, Debug, Clone, Copy)]
pub(super) struct ExtraReadings {
    pub system_load: Option<f64>,
    pub cpu_limit: Option<f64>,
    pub cpu_limit_flags: Option<u32>,
    pub page_reads: Option<f64>,
}

#[derive(Default, Debug, Clone, Copy)]
pub(super) struct DiskReadings {
    pub busy_pct: Option<f64>,
    pub mbps: Option<f64>,
    pub ms: Option<f64>,
    pub queue: Option<f64>,
}

// Windows names a PhysicalDisk instance with the decimal disk number followed
// by zero or more mount points. Never print the instance string.
fn instance_number(name: &[u16]) -> Option<u32> {
    let end = name.iter().position(|&w| matches!(w, 0 | 32))?;
    if end == 0 {
        return None;
    }
    name[..end].iter().try_fold(0u32, |n, &w| {
        let digit = u32::from(w).checked_sub(48).filter(|&v| v < 10)?;
        n.checked_mul(10)?.checked_add(digit)
    })
}

fn disk_values(counter: PDH_HCOUNTER, disks: &[Option<u32>; 2]) -> [Option<f64>; 2] {
    let mut out = [None; 2];
    let (mut bytes, mut count) = (0u32, 0u32);
    if counter.is_null() || disks == &[None, None] {
        return out;
    }
    // SAFETY: null size query on the sampler's live handle.
    if unsafe {
        PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, null_mut())
    } != PDH_MORE_DATA
        || !(1..=65536).contains(&bytes)
    {
        return out;
    }
    // PDH writes an aligned array followed by NUL-terminated instance names.
    // Allocate the entire region as words, including space for the names.
    let mut buf = vec![0u64; (bytes as usize).div_ceil(8)];
    let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
    // SAFETY: aligned output of at least the advertised size. If the device
    // list changes between calls, drop this sample and retry on the next tick.
    if unsafe {
        PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, items)
    } != 0
        || count as usize > buf.len() * 8 / size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>()
    {
        return out;
    }
    let start = buf.as_ptr() as usize;
    let end = start + buf.len() * 8;
    // SAFETY: successful PDH call and checked count. The backing buffer is alive.
    for item in unsafe { std::slice::from_raw_parts(items, count as usize) } {
        let addr = item.szName as usize;
        if !(start..end).contains(&addr)
            || addr % 2 != 0
            || !matches!(
                item.FmtValue.CStatus,
                PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA
            )
        {
            continue;
        }
        // SAFETY: aligned and bounded to the live array. Only need the number prefix.
        let name = unsafe { std::slice::from_raw_parts(item.szName, ((end - addr) / 2).min(11)) };
        let Some(n) = instance_number(name) else {
            continue;
        };
        // SAFETY: requested PDH_FMT_DOUBLE and checked this item's status.
        let value = unsafe { item.FmtValue.Anonymous.doubleValue };
        if value.is_finite() && value >= 0.0 {
            for i in 0..2 {
                if disks[i] == Some(n) {
                    out[i] = Some(value);
                }
            }
        }
    }
    out
}

impl Drop for Counters {
    fn drop(&mut self) {
        // SAFETY: closes this query and all of its counters once.
        unsafe { PdhCloseQuery(self.query) };
    }
}

fn nominal_ghz() -> Option<f64> {
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW,
    };
    let mut mhz = 0u32;
    let mut bytes = size_of_val(&mhz) as u32;
    // SAFETY: terminated strings, DWORD output with its size.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
            w!("~MHz"),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut mhz).cast(),
            &mut bytes,
        )
    };
    (status == 0 && mhz > 0).then_some(f64::from(mhz) / 1000.0)
}

pub(super) fn sample(counters: Option<&Counters>, mask: u32) -> Readings {
    use super::perf::{CLOCKS, CPU_TEMP, GPU, GPU_TEMP, POOLS, RAM, SYSTEM, VRAM, VRAM_BAR};
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut out = Readings::default();
    if let Some(c) = counters {
        c.collect(&mut out, mask & super::perf::DRIVES != 0);
    }
    if mask & (RAM | SYSTEM) != 0 {
        let mut m = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: sized structure filled by Windows.
        if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 {
            out.total = m.ullTotalPhys;
            out.available = Some(m.ullAvailPhys);
        }
        let process = crate::host::process_private_memory();
        out.resident = process.resident;
        out.private_commit = process.commit;
    }
    if mask & (VRAM | VRAM_BAR | SYSTEM | POOLS) != 0 {
        out.vram = crate::host::host().and_then(|h| h.video_memory_groups());
    }
    if mask & CPU_TEMP != 0
        && let Some(t) = super::temperature::sample()
    {
        out.cpu_temp = t.cpu;
        out.thermal_limit = t.limited;
    }
    let clock = mask & (GPU | CLOCKS) == (GPU | CLOCKS);
    let heat = mask & GPU_TEMP != 0;
    if clock || heat {
        out.gpu = gpu(clock, heat).unwrap_or_default();
    }
    out
}

/// The same adapter as the renderer. Node 0 supplies the engine clock in
/// hertz. The adapter-wide frequency is the memory clock.
fn gpu(clock: bool, heat: bool) -> Option<Gpu> {
    /// `D3DKMT_OPENADAPTERFROMLUID`.
    #[repr(C)]
    #[allow(dead_code)]
    struct OpenFromLuid {
        luid_low: u32,
        luid_high: i32,
        adapter: u32,
    }
    /// `D3DKMT_QUERYADAPTERINFO`.
    #[repr(C)]
    struct Query {
        adapter: u32,
        kind: u32,
        data: *mut std::ffi::c_void,
        size: u32,
    }
    /// `D3DKMT_ADAPTER_PERFDATA`.
    #[repr(C)]
    #[allow(dead_code)]
    #[derive(Default)]
    struct PerfData {
        physical_adapter_index: u32,
        memory_frequency: u64,
        max_memory_frequency: u64,
        max_memory_frequency_oc: u64,
        memory_bandwidth: u64,
        pcie_bandwidth: u64,
        fan_rpm: u32,
        /// Tenths of a percent.
        power: u32,
        /// Tenths of a degree Celsius.
        temperature: u32,
        power_state_override: u8,
    }
    #[link(name = "gdi32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn D3DKMTOpenAdapterFromLuid(open: *mut OpenFromLuid) -> i32;
        fn D3DKMTQueryAdapterInfo(query: *const Query) -> i32;
    }
    const KMTQAITYPE_ADAPTERPERFDATA: u32 = 62;
    /// The card's kernel handle, opened once and kept for the process's life; 0 until opened.
    static ADAPTER: AtomicU32 = AtomicU32::new(0);
    let mut adapter = ADAPTER.load(Ordering::Relaxed);
    if adapter == 0 {
        let host = crate::host::host()?;
        // SAFETY: a plain query of the device's adapter.
        let luid = unsafe { host.device.GetAdapterLuid() };
        let mut open = OpenFromLuid {
            luid_low: luid.LowPart,
            luid_high: luid.HighPart,
            adapter: 0,
        };
        // SAFETY: fills the handle of the adapter with that LUID.
        if unsafe { D3DKMTOpenAdapterFromLuid(&mut open) } < 0 || open.adapter == 0 {
            return None;
        }
        ADAPTER.store(open.adapter, Ordering::Relaxed);
        adapter = open.adapter;
    }
    #[repr(C)]
    #[derive(Default)]
    struct NodePerfData {
        node: u32,
        physical_adapter_index: u32,
        frequency: u64,
        max_frequency: u64,
        max_frequency_oc: u64,
        voltage: u32,
        voltage_max: u32,
        voltage_max_oc: u32,
        max_transition_latency: u64,
    }
    const KMTQAITYPE_NODEPERFDATA: u32 = 61;
    let ask = |kind, data, size| {
        let query = Query {
            adapter,
            kind,
            data,
            size,
        };
        // SAFETY: the adapter's open handle and the sized buffer for this query kind.
        unsafe { D3DKMTQueryAdapterInfo(&query) >= 0 }
    };
    let mut data = PerfData::default();
    let mut node = NodePerfData::default();
    let ok = heat
        && ask(
            KMTQAITYPE_ADAPTERPERFDATA,
            (&raw mut data).cast(),
            size_of_val(&data) as u32,
        );
    let clock = clock
        && ask(
            KMTQAITYPE_NODEPERFDATA,
            (&raw mut node).cast(),
            size_of_val(&node) as u32,
        );
    Some(Gpu {
        ghz: (clock && (50_000_000..10_000_000_000).contains(&node.frequency))
            .then_some(node.frequency as f64 / 1e9),
        temp: (ok && (1..=1250).contains(&data.temperature))
            .then_some(data.temperature as f32 / 10.0),
        rpm: if ok && data.fan_rpm < 100_000 {
            data.fan_rpm
        } else {
            0
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counter_names_match_exact_disk_numbers() {
        let number = |s: &str| instance_number(&s.encode_utf16().chain([0]).collect::<Vec<_>>());
        assert_eq!(number("1 C:"), Some(1));
        assert_eq!(number("10 D: E:"), Some(10));
        assert_eq!(number("0"), Some(0));
        assert_eq!(number("_Total"), None);
        assert_eq!(number("12junk"), None);
        assert_eq!(number("4294967296"), None);
    }

    #[test]
    #[ignore = "requires local Windows disk and memory counters"]
    fn storage_roles_use_only_their_own_device_counters() {
        let disk = super::super::drives::volume_disk(&std::env::current_dir().unwrap()).unwrap();
        let _ = super::super::drives::DISKS.set([Some(disk), None]);
        let c = Counters::open_with(true).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(1));
        let reading = sample(Some(&c), super::super::perf::ALL_ITEMS);
        eprintln!("{:?}", reading.drives);
        assert!(reading.drives[0].mbps.is_some());
        assert!(reading.drives[0].queue.is_some());
        assert!((0.0..=100.0).contains(&reading.drives[0].busy_pct.unwrap()));
        assert!(reading.drives[1].mbps.is_none());
        assert!(reading.drives[1].busy_pct.is_none());
        assert!(reading.extra.page_reads.is_some());
        assert!(Counters::open_with(false).unwrap().extra.is_none());
    }

    #[test]
    fn unavailable_counters_are_optional() {
        let reading = sample(None, 0);
        assert!(reading.drives.iter().all(|d| d.busy_pct.is_none()));
        assert!(reading.cpu_ghz.is_none() && reading.cpu_temp.is_none());
        assert!(reading.gpu.ghz.is_none() && reading.disk_read_mbps.is_none());
    }

    #[test]
    #[ignore = "manual check with local Windows performance counters"]
    fn local_counters() {
        let c = Counters::open();
        std::thread::sleep(std::time::Duration::from_secs(1));
        let reading = sample(c.as_ref(), super::super::perf::ALL_ITEMS);
        eprintln!("{reading:?}");
        assert!(reading.cpu_ghz.is_some() && reading.available.is_some());
    }
}
