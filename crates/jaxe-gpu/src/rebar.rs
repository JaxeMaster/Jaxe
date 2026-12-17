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

fn aperture(luid: [u8; 8]) -> Option<u64> {
    let mut dir = [0u16; 512];
    // SAFETY: use the system loader by absolute path. Keep the entry alive
    // through instance destruction. No surface, logical device or layers requested.
    unsafe {
        let len = windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
            dir.as_mut_ptr(),
            dir.len() as u32,
        ) as usize;
        if len == 0 || len >= dir.len() {
            return None;
        }
        let path =
            std::path::PathBuf::from(String::from_utf16(&dir[..len]).ok()?).join("vulkan-1.dll");
        let entry = ash::Entry::load_from(path).ok()?;
        // Device LUID matching requires the Vulkan 1.1 properties query.
        if entry.try_enumerate_instance_version().ok()?? < vk::API_VERSION_1_1 {
            return None;
        }
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_1);
        let info = vk::InstanceCreateInfo::default().application_info(&app);
        let instance = entry.create_instance(&info, None).ok()?;
        let result = (|| {
            let mut found = None;
            for gpu in instance.enumerate_physical_devices().ok()? {
                if instance.get_physical_device_properties(gpu).api_version < vk::API_VERSION_1_1 {
                    continue;
                }
                let mut id = vk::PhysicalDeviceIDProperties::default();
                let mut props = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
                instance.get_physical_device_properties2(gpu, &mut props);
                let kind = props.properties.device_type;
                if id.device_luid_valid == 0 || id.device_luid != luid {
                    continue;
                }
                if id.device_node_mask != 1
                    || kind != vk::PhysicalDeviceType::DISCRETE_GPU
                    || found.is_some()
                {
                    return None;
                }
                found = Some(visible(
                    &instance.get_physical_device_memory_properties(gpu),
                )?);
            }
            found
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

/// Emit one tab-delimited record. A missing measurement never means off.
pub fn probe() -> windows::core::Result<()> {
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
    let key = (u64::from(luid.LowPart) | ((luid.HighPart as u64) << 32)).to_le_bytes();
    let mapped = if uma == Some(true) {
        None
    } else {
        aperture(key)
    };
    println!(
        "JAXE_GPU\t{}\t{}\t{}\t{}\t{}",
        classify(uma, total, mapped),
        mapped.unwrap_or_default() >> 20,
        total >> 20,
        support,
        name.replace(['\n', '\r', '\t'], " ")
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
