//! One-shot launcher diagnostics. Vulkan is loaded only by the probe process.
//! The renderer independently checks D3D12 and handles allocation failures.
use ash::vk;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::*};

pub(crate) fn upload_support(device: &ID3D12Device) -> Option<bool> {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS16::default();
    // SAFETY: the feature, structure and byte count agree.
    unsafe {
        device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS16,
                (&raw mut options).cast(),
                size_of_val(&options) as u32,
            )
            .ok()?;
    }
    Some(options.GPUUploadHeapSupported.as_bool())
}

fn visible(mem: &vk::PhysicalDeviceMemoryProperties) -> Option<u64> {
    let heaps = mem.memory_heaps.get(..mem.memory_heap_count as usize)?;
    let mut largest = None;
    for ty in mem.memory_types.get(..mem.memory_type_count as usize)? {
        let heap = heaps.get(ty.heap_index as usize)?;
        if ty
            .property_flags
            .contains(vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::DEVICE_LOCAL)
            && heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL)
            && heap.size > 0
        {
            largest = Some(largest.unwrap_or(0).max(heap.size));
        }
    }
    largest
}

struct VulkanGpu {
    kind: vk::PhysicalDeviceType,
    api: u32,
    driver: String,
    mapped: Option<u64>,
}

fn field(text: &str) -> String {
    text.replace(['\n', '\r', '\t'], " ")
}

// Multiple Vulkan implementations can expose the same Windows GPU. Only
// accept duplicates when they agree on the device type and visible memory.
fn select_reading(mut matches: impl Iterator<Item = VulkanGpu>) -> Result<VulkanGpu, String> {
    let first = matches
        .next()
        .ok_or("No Vulkan 1.1+ GPU matched the DirectX adapter and node by LUID.")?;
    if matches.any(|gpu| gpu.kind != first.kind || gpu.mapped != first.mapped) {
        return Err("Vulkan drivers disagree about the selected GPU.".into());
    }
    Ok(first)
}

fn vulkan(luid: [u8; 8]) -> Result<VulkanGpu, String> {
    let mut dir = [0u16; 512];
    // SAFETY: use the system loader by absolute path. Keep the entry alive
    // through instance destruction. No surface, logical device or layers requested.
    unsafe {
        let len = windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
            dir.as_mut_ptr(),
            dir.len() as u32,
        ) as usize;
        if len == 0 || len >= dir.len() {
            return Err("Cannot locate the Windows system directory.".into());
        }
        let path =
            std::path::PathBuf::from(String::from_utf16_lossy(&dir[..len])).join("vulkan-1.dll");
        let entry = ash::Entry::load_from(path)
            .map_err(|_| "Cannot load the system Vulkan runtime (vulkan-1.dll).")?;
        // Device LUID matching requires the Vulkan 1.1 properties query.
        let version = entry
            .try_enumerate_instance_version()
            .map_err(|e| format!("Vulkan version query failed ({e:?})."))?
            .unwrap_or(vk::API_VERSION_1_0);
        if version < vk::API_VERSION_1_1 {
            return Err("The system Vulkan runtime is older than 1.1.".into());
        }
        let api = version.min(vk::API_VERSION_1_2);
        let app = vk::ApplicationInfo::default().api_version(api);
        let info = vk::InstanceCreateInfo::default().application_info(&app);
        let instance = entry
            .create_instance(&info, None)
            .map_err(|e| format!("Vulkan initialization failed ({e:?})."))?;
        let result = (|| {
            let devices = instance
                .enumerate_physical_devices()
                .map_err(|e| format!("Vulkan GPU enumeration failed ({e:?})."))?;
            if devices.is_empty() {
                return Err("Vulkan found no GPUs.".into());
            }
            select_reading(devices.into_iter().filter_map(|gpu| {
                let device_api = instance.get_physical_device_properties(gpu).api_version;
                if device_api < vk::API_VERSION_1_1 {
                    return None;
                }
                let mut id = vk::PhysicalDeviceIDProperties::default();
                let mut driver = vk::PhysicalDeviceDriverProperties::default();
                let mut props = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
                if api.min(device_api) >= vk::API_VERSION_1_2 {
                    props = props.push_next(&mut driver);
                }
                instance.get_physical_device_properties2(gpu, &mut props);
                let kind = props.properties.device_type;
                if id.device_luid_valid == 0 || id.device_luid != luid || id.device_node_mask != 1 {
                    return None;
                }
                let mapped = if kind == vk::PhysicalDeviceType::DISCRETE_GPU {
                    visible(&instance.get_physical_device_memory_properties(gpu))
                } else {
                    None
                };
                let driver = [driver.driver_name_as_c_str(), driver.driver_info_as_c_str()]
                    .into_iter()
                    .flatten()
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(" ");
                Some(VulkanGpu {
                    kind,
                    api: device_api,
                    driver,
                    mapped,
                })
            }))
        })();
        instance.destroy_instance(None);
        result
    }
}

fn classify(uma: Option<bool>, total: u64, mapped: Option<u64>) -> &'static str {
    if uma == Some(true) {
        return "shared";
    }
    match mapped {
        Some(n) if total > 0 && n > 0 && n <= 256 << 20 => "limited",
        Some(n) if total > 0 && n > 256 << 20 && n >= total - total / 10 => "full",
        Some(n) if total > 0 && n > 256 << 20 => "partial",
        _ => "unknown",
    }
}

/// Keep the original JAXE_GPU record for older launchers. Report DirectX
/// separately first so a Vulkan ICD crash cannot erase the selected adapter.
pub fn probe() -> windows::core::Result<()> {
    probe_device().inspect_err(|e| {
        println!("JAXE_GPU_ERROR\t{}", field(&e.to_string()));
    })
}

fn probe_device() -> windows::core::Result<()> {
    // SAFETY: use exactly the adapter selection and device creation used at game startup.
    let (device, _) = unsafe { super::host::create_host_device()? };
    let mut arch = D3D12_FEATURE_DATA_ARCHITECTURE1::default();
    // SAFETY: query node zero and the descriptor belonging to this live device.
    let (luid, desc, uma) = unsafe {
        let luid = device.GetAdapterLuid();
        let adapter: IDXGIAdapter1 =
            CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))?
                .EnumAdapterByLuid(luid)?;
        let uma = device
            .CheckFeatureSupport(
                D3D12_FEATURE_ARCHITECTURE1,
                (&raw mut arch).cast(),
                size_of_val(&arch) as u32,
            )
            .ok()
            .map(|_| arch.UMA.as_bool());
        (luid, adapter.GetDesc1()?, uma)
    };
    let name = String::from_utf16_lossy(
        desc.Description
            .split(|c| *c == 0)
            .next()
            .unwrap_or_default(),
    );
    let total = desc.DedicatedVideoMemory as u64;
    let support = match upload_support(&device) {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    };
    let name = field(&name);
    let kind = if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
        "software"
    } else if desc.Flags & DXGI_ADAPTER_FLAG_REMOTE.0 as u32 != 0 {
        "remote"
    } else {
        match uma {
            Some(true) => "uma",
            Some(false) => "discrete",
            None => "unknown",
        }
    };
    println!(
        "JAXE_DXGI\t{kind}\t{:04X}:{:04X}\t{}\t{support}\t{name}",
        desc.VendorId,
        desc.DeviceId,
        total >> 20,
    );
    let key = (u64::from(luid.LowPart) | ((luid.HighPart as u64) << 32)).to_le_bytes();
    let mut mapped = None;
    let mut shared = uma;
    if !matches!(kind, "software" | "remote") {
        match vulkan(key) {
            Ok(gpu) => {
                let vk_kind = match gpu.kind {
                    vk::PhysicalDeviceType::DISCRETE_GPU => "discrete",
                    vk::PhysicalDeviceType::INTEGRATED_GPU => "integrated",
                    vk::PhysicalDeviceType::VIRTUAL_GPU => "virtual",
                    vk::PhysicalDeviceType::CPU => "cpu",
                    _ => "other",
                };
                println!(
                    "JAXE_VK\t{vk_kind}\t{}.{}.{}\t{}",
                    vk::api_version_major(gpu.api),
                    vk::api_version_minor(gpu.api),
                    vk::api_version_patch(gpu.api),
                    field(&gpu.driver)
                );
                if gpu.kind == vk::PhysicalDeviceType::INTEGRATED_GPU {
                    shared = Some(true);
                } else if uma != Some(true) && gpu.kind == vk::PhysicalDeviceType::DISCRETE_GPU {
                    mapped = gpu.mapped;
                }
            }
            Err(reason) => println!("JAXE_VK_ERROR\t{reason}"),
        }
    }
    println!(
        "JAXE_GPU\t{}\t{}\t{}\t{support}\t{name}",
        classify(shared, total, mapped),
        mapped.unwrap_or_default() >> 20,
        total >> 20,
    );
    Ok(())
}

pub(crate) fn fits(budget: u64, used: u64, bytes: u64, reserve: u64) -> bool {
    bytes
        .checked_next_multiple_of(65536)
        .and_then(|n| n.checked_add(reserve))
        .is_some_and(|need| need <= budget.saturating_sub(used))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_vulkan_drivers_must_agree() {
        let card = |mapped| VulkanGpu {
            kind: vk::PhysicalDeviceType::DISCRETE_GPU,
            api: vk::API_VERSION_1_2,
            driver: String::new(),
            mapped,
        };
        let full = Some(8 << 30);
        assert!(select_reading(std::iter::empty()).is_err());
        let pair = [card(full), card(full)];
        assert_eq!(select_reading(pair.into_iter()).unwrap().mapped, full);
        for other in [Some(256 << 20), None] {
            assert!(select_reading([card(full), card(other)].into_iter()).is_err());
        }
        let integrated = VulkanGpu {
            kind: vk::PhysicalDeviceType::INTEGRATED_GPU,
            ..card(None)
        };
        assert!(select_reading([card(None), integrated].into_iter()).is_err());
    }

    #[test]
    fn driver_text_cannot_add_fields_or_records() {
        assert_eq!(field("driver\t1.2\r\nJAXE_GPU"), "driver 1.2  JAXE_GPU");
    }

    #[test]
    fn budget_includes_alignment_and_reserve() {
        assert!(fits(3 << 20, 1 << 20, 1 << 20, 1 << 20));
        assert!(!fits(65536, 0, 1, 1));
        assert!(!fits(100, 110, 1, 1));
        assert!(!fits(u64::MAX, 0, u64::MAX, 1));
    }

    #[test]
    fn aperture_states() {
        let total = 24 << 30;
        assert_eq!(classify(None, total, None), "unknown");
        assert_eq!(classify(Some(false), total, Some(0)), "unknown");
        assert_eq!(classify(Some(false), 0, Some(total)), "unknown");
        // Vulkan and DXGI can account for reserved memory differently.
        assert_eq!(
            classify(Some(false), 16191 << 20, Some(16304 << 20)),
            "full"
        );
        assert_eq!(classify(Some(true), total, Some(total)), "shared");
        assert_eq!(classify(Some(false), total, Some(256 << 20)), "limited");
        assert_eq!(classify(Some(false), total, Some(4 << 30)), "partial");
        assert_eq!(classify(Some(false), total, Some(23 << 30)), "full");
        assert_eq!(classify(None, 0, Some(total)), "unknown");
    }
    #[test]
    fn filters_host_ram_and_duplicate_types() {
        let mut m = vk::PhysicalDeviceMemoryProperties {
            memory_type_count: 3,
            memory_heap_count: 2,
            ..Default::default()
        };
        m.memory_heaps[0].size = 32 << 30;
        m.memory_heaps[1].size = 12 << 30;
        m.memory_heaps[1].flags = vk::MemoryHeapFlags::DEVICE_LOCAL;
        for (i, t) in m.memory_types[..3].iter_mut().enumerate() {
            t.heap_index = (i != 0) as u32;
            t.property_flags =
                vk::MemoryPropertyFlags::DEVICE_LOCAL | vk::MemoryPropertyFlags::HOST_VISIBLE;
        }
        assert_eq!(visible(&m), Some(12 << 30));
        m.memory_types[2].heap_index = 2;
        assert_eq!(visible(&m), None);
        m.memory_type_count = 1;
        assert_eq!(visible(&m), None);
    }
}
