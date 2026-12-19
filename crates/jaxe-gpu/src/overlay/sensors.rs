//! Windows counters and optional hardware readings. Used only on the sampler
//! thread. A missing driver field or counter leaves just that reading empty.

use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};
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
    pub gpu: Gpu,
    pub available: Option<u64>,
    pub total: u64,
    pub resident: Option<u64>,
    pub vram: Option<[[u64; 4]; 2]>,
    pub disk_read_mbps: Option<f64>,
    pub disk_read_ms: Option<f64>,
}

pub(super) struct Counters {
    query: PDH_HQUERY,
    performance: PDH_HCOUNTER,
    reads: PDH_HCOUNTER,
    latency: PDH_HCOUNTER,
    nominal: Option<f64>,
}

impl Counters {
    pub(super) fn open() -> Option<Self> {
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
            nominal: nominal_ghz(),
        };
        // Rate counters require two samples.
        // SAFETY: the query belongs to this thread.
        unsafe { PdhCollectQueryData(query) };
        Some(counters)
    }

    fn collect(&self, out: &mut Readings) {
        // SAFETY: all three counters belong to this query on the sampler thread.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return;
        }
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
    }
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
        c.collect(&mut out);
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
        out.resident = Some(crate::host::private_resident()).filter(|&n| n > 0);
    }
    if mask & (VRAM | VRAM_BAR | SYSTEM | POOLS) != 0 {
        out.vram = crate::host::host().and_then(|h| h.video_memory_groups());
    }
    if mask & CPU_TEMP != 0 {
        out.cpu_temp = super::temperature::cpu();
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
    fn unavailable_counters_are_optional() {
        let reading = sample(None, 0);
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
