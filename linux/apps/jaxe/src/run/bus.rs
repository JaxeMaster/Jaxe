//! How a graphics card reaches the CPU, read from sysfs: the window the CPU has onto the card's memory
//! (resizable BAR) and the PCIe lanes on the way. Neither keeps the title from starting; both cost frame rate.

use std::path::{Path, PathBuf};

use jaxe_gpu::um::CARD_REACH_MIN;

use super::driver::{AMD, Gpu};

#[derive(Debug, Clone, PartialEq)]
pub struct Bus {
    pub vendor: u32,
    /// The CPU's largest window onto the card's memory, in bytes.
    pub window: u64,
    /// The card's memory: amdgpu's count, else the largest window the card can be given (its resizable BAR's top
    /// size, which every vendor's card lists). Unknown on a card with neither.
    pub memory: Option<u64>,
    /// Lanes on the narrowest link between the card and the CPU, the card's internal one aside.
    pub lanes: Option<u32>,
    /// The narrowest link that runs on fewer lanes than the device below it can use: `(lanes, its lanes)`.
    pub narrowed: Option<(u32, u32)>,
    /// That link, or the narrowest one when none is narrowed: its speeds, the port above it, and why it is narrow.
    pub link: Option<Link>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub lanes: u32,
    /// The most lanes the card side of the link can use.
    pub card_lanes: u32,
    /// The most lanes the port above it can drive.
    pub slot_lanes: Option<u32>,
    /// GT/s now, which drops while the card idles, and the most each end can do.
    pub speed: Option<f32>,
    pub card_speed: Option<f32>,
    pub slot_speed: Option<f32>,
    pub cause: Cause,
}

/// Why a link runs on fewer lanes than the card can use, as far as sysfs tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cause {
    /// Not narrowed.
    None,
    /// The processor's lanes for the slot are split with another graphics card, at this address.
    SecondCard(String),
    /// Split with an M.2 drive.
    Drive(String),
    /// Split with another device, at this address.
    Device(String),
    /// The port above has no more lanes and nothing else uses the rest: a slot wired with fewer lanes, a chipset
    /// slot, or a split set in the BIOS.
    Slot,
    /// Both ends can use more lanes than the link came up with: the card's seating, a riser, or the contacts.
    Trained,
}

impl Link {
    /// The PCIe generation a speed in GT/s belongs to.
    pub fn generation(speed: f32) -> u32 {
        match speed {
            s if s >= 64.0 => 6,
            s if s >= 32.0 => 5,
            s if s >= 16.0 => 4,
            s if s >= 8.0 => 3,
            s if s >= 5.0 => 2,
            _ => 1,
        }
    }

    /// The fastest the link can run, in GT/s: the slower end's top speed.
    pub fn rated_speed(&self) -> Option<f32> {
        match (self.card_speed, self.slot_speed) {
            (Some(card), Some(slot)) => Some(card.min(slot)),
            (card, slot) => card.or(slot),
        }
    }

    /// Bytes a second each way at the rated speed on these lanes, in GB/s: 8b/10b coding up to PCIe 2.0, 128b/130b
    /// from 3.0 to 5.0, and FLIT mode on 6.0.
    pub fn bandwidth(&self) -> Option<f32> {
        let speed = self.rated_speed()?;
        let coding = if speed <= 5.0 { 0.8 } else if speed <= 32.0 { 128.0 / 130.0 } else { 242.0 / 256.0 };
        Some(speed * self.lanes as f32 * coding / 8.0)
    }

    /// Whether the lanes it has still carry as much as PCIe 3.0 x16, which costs the title little: x8 on PCIe 4.0 or
    /// newer, both ends.
    pub fn plenty(&self) -> bool {
        self.bandwidth().is_some_and(|gbps| gbps >= 15.0)
    }

    /// One line for the run's log: the lanes, the speeds, the bandwidth and the cause.
    pub fn summary(&self) -> String {
        let speed = |gts: Option<f32>| gts.map_or_else(|| "unknown speed".to_owned(), |gts| format!("{gts} GT/s (PCIe {}.0)", Self::generation(gts)));
        let mut line = format!("x{} of the card's x{}, at {} now", self.lanes, self.card_lanes, speed(self.speed));
        line += &format!("; card rated {}", speed(self.card_speed));
        if self.slot_lanes.is_some() || self.slot_speed.is_some() {
            let lanes = self.slot_lanes.map_or_else(String::new, |lanes| format!("x{lanes} "));
            line += &format!(", slot {lanes}{}", speed(self.slot_speed));
        }
        if let Some(gbps) = self.bandwidth() {
            line += &format!("; {gbps:.1} GB/s each way at full speed");
        }
        let cause = match &self.cause {
            Cause::None => String::new(),
            Cause::SecondCard(at) => format!("; lanes split with the graphics card at {at}"),
            Cause::Drive(at) => format!("; lanes split with the M.2 drive at {at}"),
            Cause::Device(at) => format!("; lanes split with the device at {at}"),
            Cause::Slot => "; the slot has no more lanes".to_owned(),
            Cause::Trained => "; both ends can use more lanes: check the card's seating and any riser".to_owned(),
        };
        line + &cause
    }
}

/// The card's directory under `/sys/devices`, or its own path when that cannot be resolved.
fn device(gpu: &Gpu) -> PathBuf {
    std::fs::canonicalize(&gpu.sysfs).unwrap_or_else(|_| gpu.sysfs.clone())
}

impl Bus {
    /// The card the title will run on: of the cards on a PCIe link, the one with the most memory. A discrete card
    /// with resizable BAR off still wins over integrated graphics, by the memory it lists rather than the window it has.
    pub fn of(gpus: &[Gpu]) -> Option<Self> {
        gpus.iter()
            .filter_map(|gpu| Self::read(&device(gpu), gpu.vendor))
            .max_by_key(|bus| bus.memory.unwrap_or(bus.window))
    }

    /// The card a setting names, by vendor and device id, else the one `of` picks.
    pub fn chosen(gpus: &[Gpu], card: Option<(u32, u32)>) -> Option<Self> {
        let named = card.and_then(|(vendor, device)| gpus.iter().find(|gpu| gpu.vendor == vendor && gpu.device_id() == Some(device)));
        match named {
            Some(gpu) => Self::read(&device(gpu), gpu.vendor),
            None => Self::of(gpus),
        }
    }

    /// `device` is the card's directory under `/sys/devices`, so its parents are the bridges to the CPU.
    pub fn read(device: &Path, vendor: u32) -> Option<Self> {
        // A card with no link of its own (graphics inside the processor) has nothing to read here.
        number::<u32>(&device.join("current_link_width"))?;
        let ends = jaxe_core::gpu::pcie_ends(device);
        let ends: Vec<(&PathBuf, (u32, u32))> = ends.iter().map(|(dir, lanes, max)| (dir, (*lanes, *max))).collect();
        // The card's own link, behind a switch on the card, can be one inside it (an Arc A380's reads x1): the
        // lanes shown are those of the links above it, unless it hangs off the root port alone.
        let shown = if ends.len() > 1 { &ends[..ends.len() - 1] } else { &ends[..] };
        let narrowed = ends.iter().filter(|(_, (lanes, max))| lanes < max).min_by_key(|(_, (lanes, _))| *lanes);
        let link = narrowed.or_else(|| shown.iter().min_by_key(|(_, (lanes, _))| *lanes)).map(|&(dir, (lanes, card_lanes))| {
            let port = dir.parent();
            let slot_lanes = port.and_then(|port| number(&port.join("max_link_width")));
            Link {
                lanes,
                card_lanes,
                slot_lanes,
                speed: speed(&dir.join("current_link_speed")),
                card_speed: speed(&dir.join("max_link_speed")),
                slot_speed: port.and_then(|port| speed(&port.join("max_link_speed"))),
                cause: if lanes >= card_lanes {
                    Cause::None
                } else if slot_lanes.is_none_or(|slot| slot >= card_lanes) {
                    Cause::Trained
                } else {
                    port.map_or(Cause::Slot, sharer)
                },
            }
        });
        Some(Self {
            vendor,
            window: jaxe_core::gpu::pci_window(device)?,
            memory: memory(device),
            lanes: shown.iter().map(|(_, (lanes, _))| *lanes).min(),
            narrowed: narrowed.map(|&(_, link)| link),
            link,
        })
    }

    /// Whether resizable BAR is on: the CPU reaches the runtime's least of the card's memory, or all of a card with
    /// less than that. Unknown when the window is short of the least and the card's memory is unknown.
    pub fn rebar(&self) -> Option<bool> {
        if self.window >= CARD_REACH_MIN {
            return Some(true);
        }
        Some(self.window >= self.memory?)
    }

    /// Whether a run on this card can fill the kernel's RAM side for it and lose the GPU: amdgpu's, when the title's
    /// memory stays in system RAM.
    pub fn runs_out(&self) -> bool {
        self.vendor == AMD && self.rebar() == Some(false)
    }
}

/// The card's lanes are short at a root port that has no more: the other functions of the same port device are the
/// rest of the processor's lanes for that slot, split off. What sits under the first one with a link up says why.
fn sharer(port: &Path) -> Cause {
    let (Some(host), Some(name)) = (port.parent(), port.file_name().and_then(|name| name.to_str())) else {
        return Cause::Slot;
    };
    // A port inside a switch, such as the chipset's, shares nothing that sysfs shows.
    if !host.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("pci")) {
        return Cause::Slot;
    }
    let Ok(entries) = std::fs::read_dir(host) else { return Cause::Slot };
    let mut siblings: Vec<PathBuf> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|dir| {
            dir.file_name().and_then(|other| other.to_str()).is_some_and(|other| {
                function(other) && other != name && other[..10] == name[..10]
            }) && number::<u32>(&dir.join("current_link_width")).is_some_and(|lanes| lanes > 0)
        })
        .collect();
    siblings.sort();
    let mut found = Cause::Slot;
    for sibling in siblings {
        let mut below = Vec::new();
        devices(&sibling, &mut below);
        let class = |dir: &PathBuf| std::fs::read_to_string(dir.join("class")).ok().and_then(|class| u32::from_str_radix(class.trim().trim_start_matches("0x"), 16).ok());
        let at = |dir: &PathBuf| dir.file_name().and_then(|name| name.to_str()).unwrap_or_default().to_owned();
        if let Some(card) = below.iter().find(|dir| class(dir).is_some_and(|class| class >> 16 == 0x03)) {
            return Cause::SecondCard(at(card));
        }
        if let Some(drive) = below.iter().find(|dir| class(dir).is_some_and(|class| class >> 8 == 0x0108)) {
            found = Cause::Drive(at(drive));
        } else if found == Cause::Slot && let Some(device) = below.iter().find(|dir| class(dir).is_some_and(|class| class >> 16 != 0x06)) {
            found = Cause::Device(at(device));
        }
    }
    found
}

/// Every PCI function below a port, depth first.
fn devices(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.file_name().and_then(|name| name.to_str()).is_some_and(function) {
            found.push(path.clone());
            devices(&path, found);
        }
    }
}

/// A link speed as sysfs writes it, "16.0 GT/s PCIe", in GT/s; "Unknown" when the link is down.
fn speed(path: &Path) -> Option<f32> {
    std::fs::read_to_string(path).ok()?.split_whitespace().next()?.parse().ok().filter(|&gts: &f32| gts > 0.0)
}

fn function(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() == 12 && bytes[4] == b':' && bytes[7] == b':' && bytes[10] == b'.'
}

fn number<T: std::str::FromStr>(path: &Path) -> Option<T> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// amdgpu's count of the card's memory, else the largest size any of its BARs can be resized to: in
/// `resourceN_resize`, bit n stands for 2^n MiB.
fn memory(device: &Path) -> Option<u64> {
    number(&device.join("mem_info_vram_total")).or_else(|| {
        (0..6)
            .filter_map(|bar| {
                let sizes = std::fs::read_to_string(device.join(format!("resource{bar}_resize"))).ok()?;
                let sizes = u64::from_str_radix(sizes.trim(), 16).ok().filter(|&sizes| sizes != 0)?;
                (1u64 << 20).checked_mul(1u64.checked_shl(63 - sizes.leading_zeros())?)
            })
            .max()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use jaxe_core::gpu::{INTEL, NVIDIA};

    const GIB: u64 = 1 << 30;

    /// One PCI function in a fake `/sys/devices` tree: its address, and its link's lanes now and at most.
    struct Hop(&'static str, Option<(u32, u32)>);

    /// The chain from the root port down to the card, with the card's largest BAR.
    fn tree(root: &Path, hops: &[Hop], bar: u64) -> PathBuf {
        let mut dir = root.join("pci0000:00");
        for Hop(address, link) in hops {
            dir.push(address);
            std::fs::create_dir_all(&dir).unwrap();
            if let Some((lanes, max)) = link {
                std::fs::write(dir.join("current_link_width"), format!("{lanes}\n")).unwrap();
                std::fs::write(dir.join("max_link_width"), format!("{max}\n")).unwrap();
            }
        }
        // A 256 KiB register BAR, the frame buffer BAR, an I/O BAR and a ROM larger than either.
        let resource = format!(
            "0x00000000fcf00000 0x00000000fcf3ffff 0x0000000000040200\n\
             0x0000007800000000 0x{:016x} 0x000000000014220c\n\
             0x000000000000e000 0x000000000000e0ff 0x0000000000040101\n\
             0x0000000000000000 0x0000000000000000 0x0000000000000000\n\
             0x0000000000000000 0x0000000000000000 0x0000000000000000\n\
             0x0000000000000000 0x0000000000000000 0x0000000000000000\n\
             0x0000008000000000 0x0000009fffffffff 0x0000000000046200\n",
            0x78_0000_0000 + bar - 1
        );
        std::fs::write(dir.join("resource"), resource).unwrap();
        dir
    }

    #[test]
    fn a_link_is_narrow_only_where_the_card_side_could_use_more_lanes() {
        let x16 = Some((16, 16));
        // Radeons since RDNA 1 carry a switch: the GPU's own link is inside the card.
        let radeon = |root, upstream| vec![
            Hop("0000:00:01.1", root), Hop("0000:01:00.0", upstream), Hop("0000:02:00.0", x16), Hop("0000:03:00.0", x16),
        ];
        let cases = [
            ("a x16 card in a x16 slot", radeon(x16, x16), Some(16), None),
            ("a x16 card in a slot split to x8", radeon(Some((8, 16)), Some((8, 16))), Some(8), Some((8, 16))),
            ("a x8 card in a x16 slot", radeon(Some((8, 16)), Some((8, 8))), Some(8), None),
            (
                "a x16 card in a chipset slot of x4",
                vec![
                    Hop("0000:00:01.2", Some((4, 4))), Hop("0000:01:00.0", Some((4, 4))), Hop("0000:02:08.0", Some((4, 4))),
                    Hop("0000:03:00.0", Some((4, 16))), Hop("0000:04:00.0", x16), Hop("0000:05:00.0", x16),
                ],
                Some(4),
                Some((4, 16)),
            ),
            (
                "an Arc A380, a x8 card with a x1 link inside it, in a x16 slot",
                vec![Hop("0000:00:01.0", Some((8, 16))), Hop("0000:01:00.0", Some((8, 8))), Hop("0000:02:01.0", Some((1, 1))), Hop("0000:03:00.0", Some((1, 1)))],
                Some(8),
                None,
            ),
            ("a card on the root port, no switch", vec![Hop("0000:00:01.1", x16), Hop("0000:01:00.0", Some((8, 16)))], Some(8), Some((8, 16))),
        ];
        for (case, hops, lanes, narrowed) in cases {
            let root = tempfile::tempdir().unwrap();
            let bus = Bus::read(&tree(root.path(), &hops, 16 * GIB), AMD).expect(case);
            assert_eq!((bus.lanes, bus.narrowed), (lanes, narrowed), "{case}");
        }
    }

    /// A root port of `host` at `address` with its link, and a device under it of `class` with its own.
    fn port(host: &Path, address: &str, lanes: (u32, u32), device: &str, class: &str, link: (u32, u32), gts: &str) -> PathBuf {
        let write = |dir: &Path, (now, max): (u32, u32), speed: &str| {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("current_link_width"), format!("{now}\n")).unwrap();
            std::fs::write(dir.join("max_link_width"), format!("{max}\n")).unwrap();
            std::fs::write(dir.join("current_link_speed"), format!("{speed} GT/s PCIe\n")).unwrap();
            std::fs::write(dir.join("max_link_speed"), format!("{speed} GT/s PCIe\n")).unwrap();
        };
        let root = host.join(address);
        write(&root, lanes, gts);
        std::fs::write(root.join("class"), "0x060400\n").unwrap();
        let below = root.join(device);
        write(&below, link, gts);
        std::fs::write(below.join("class"), format!("{class}\n")).unwrap();
        // One 256 MiB memory BAR: a bus is read only for a device with a memory window.
        std::fs::write(below.join("resource"), "0x0000007800000000 0x000000780fffffff 0x000000000014220c\n").unwrap();
        below
    }

    #[test]
    fn a_narrow_link_says_what_took_the_lanes() {
        let cause = |siblings: &[(&str, &str, &str)], root: (u32, u32)| {
            let dir = tempfile::tempdir().unwrap();
            let host = dir.path().join("pci0000:00");
            let card = port(&host, "0000:00:01.1", root, "0000:01:00.0", "0x030000", (8, 16), "16.0");
            for (address, device, class) in siblings {
                port(&host, address, (8, 8), device, class, (8, 8), "16.0");
            }
            Bus::read(&card, AMD).unwrap().link.unwrap()
        };
        assert_eq!(cause(&[("0000:00:01.3", "0000:04:00.0", "0x030000")], (8, 8)).cause, Cause::SecondCard("0000:04:00.0".into()));
        assert_eq!(cause(&[("0000:00:01.2", "0000:05:00.0", "0x010802")], (8, 8)).cause, Cause::Drive("0000:05:00.0".into()));
        // Another root port device, 00:02.1, holds lanes of its own and takes none from the slot.
        assert_eq!(cause(&[("0000:00:02.1", "0000:05:00.0", "0x010802")], (8, 8)).cause, Cause::Slot);
        assert_eq!(cause(&[], (8, 16)).cause, Cause::Trained);
        let link = cause(&[], (8, 8));
        assert_eq!((link.lanes, link.card_lanes, link.slot_lanes, link.rated_speed()), (8, 16, Some(8), Some(16.0)));
        // x8 on PCIe 4.0 matches x16 on PCIe 3.0: enough.
        assert!(link.plenty() && (link.bandwidth().unwrap() - 15.75).abs() < 0.1, "{link:?}");
        assert!(link.summary().contains("PCIe 4.0"), "{}", link.summary());
    }

    #[test]
    fn graphics_inside_the_processor_have_no_bus_to_judge() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(Bus::read(&tree(root.path(), &[Hop("0000:00:02.0", None)], 256 << 20), INTEL), None);
    }

    /// What sysfs says of the card's memory: amdgpu's count, or the BAR sizes it can be resized to.
    enum Memory {
        Amdgpu(u64),
        Resizable(u64),
        Unknown,
    }

    fn card(hops: &[Hop], bar: u64, memory: Memory) -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let device = tree(root.path(), hops, bar);
        match memory {
            Memory::Amdgpu(total) => std::fs::write(device.join("mem_info_vram_total"), format!("{total}\n")).unwrap(),
            // Every size from 256 MiB up to the card's own, as the RX 9070 XT lists them (0x7f00 for 16 GiB).
            Memory::Resizable(top) => {
                let sizes = (8..=(top >> 20).ilog2()).fold(0u64, |sizes, bit| sizes | 1 << bit);
                std::fs::write(device.join("resource2_resize"), format!("{sizes:016x}\n")).unwrap();
            }
            Memory::Unknown => {}
        }
        (root, device)
    }

    const SLOT: [Hop; 2] = [Hop("0000:00:01.1", Some((16, 16))), Hop("0000:01:00.0", Some((16, 16)))];

    #[test]
    fn resizable_bar_is_on_when_the_cpu_reaches_4_gib_or_all_of_a_smaller_card() {
        let cases = [
            ("a 16 GB card at 256 MB", 256 << 20, Memory::Resizable(16 * GIB), Some(false)),
            ("a 16 GB card at 16 GB", 16 * GIB, Memory::Resizable(16 * GIB), Some(true)),
            ("a 16 GB card at the runtime's least", 4 * GIB, Memory::Resizable(16 * GIB), Some(true)),
            ("a 2 GB card at 2 GB", 2 * GIB, Memory::Resizable(2 * GIB), Some(true)),
            ("a 2 GB card at 256 MB", 256 << 20, Memory::Resizable(2 * GIB), Some(false)),
            ("amdgpu's 12 GB card at 256 MB", 256 << 20, Memory::Amdgpu(12272 << 20), Some(false)),
            ("amdgpu's 4 GB card, all reached", 4 * GIB, Memory::Amdgpu(4080 << 20), Some(true)),
            ("no word on the card's memory, 256 MB", 256 << 20, Memory::Unknown, None),
            ("no word on the card's memory, 8 GB", 8 * GIB, Memory::Unknown, Some(true)),
        ];
        for (case, bar, memory, on) in cases {
            let (_root, device) = card(&SLOT, bar, memory);
            let bus = Bus::read(&device, NVIDIA).unwrap();
            // The window is the frame buffer BAR, not the ROM line below the six BARs, larger than it.
            assert_eq!((bus.window, bus.rebar()), (bar, on), "{case}");
        }
    }

    #[test]
    fn only_amdgpu_runs_out_of_memory_with_resizable_bar_off() {
        let (_root, device) = card(&SLOT, 256 << 20, Memory::Resizable(16 * GIB));
        assert!(Bus::read(&device, AMD).unwrap().runs_out());
        assert!(!Bus::read(&device, NVIDIA).unwrap().runs_out());
        let (_root, device) = card(&SLOT, 16 * GIB, Memory::Resizable(16 * GIB));
        assert!(!Bus::read(&device, AMD).unwrap().runs_out());
    }

    #[test]
    fn the_title_runs_on_the_discrete_card_even_when_its_window_is_smaller_than_the_integrated_one() {
        let gpu = |sysfs: &Path, vendor| Gpu {
            sysfs: sysfs.to_path_buf(),
            vendor,
            device: String::new(),
            revision: String::new(),
            boot: vendor == AMD,
            memory: 0,
        };
        // A Ryzen processor's graphics behind its own internal link, all of its 512 MB carve-out reached.
        let (_apu_root, apu) = card(&[Hop("0000:00:08.1", Some((16, 16))), Hop("0000:05:00.0", Some((16, 16)))], 512 << 20, Memory::Amdgpu(512 << 20));
        let (_nv_root, nv) = card(&SLOT, 256 << 20, Memory::Resizable(16 * GIB));
        let bus = Bus::of(&[gpu(&apu, AMD), gpu(&nv, NVIDIA)]).unwrap();
        assert_eq!((bus.vendor, bus.rebar()), (NVIDIA, Some(false)));
    }
}
