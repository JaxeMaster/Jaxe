//! The PCs the plans are made for.

use jaxe_launcher::hardware::{CpuLayout, Gen, Hardware};
use jaxe_launcher::launch::intel;

/// Cores, threads, fast cores, their threads, classes, cores of the middle class.
type Layout = [u32; 6];

fn cpu(name: &str, vendor: &str, layout: Layout) -> Hardware {
    let [cores, threads, fast, fast_threads, classes, middle] = layout;
    Hardware {
        cpu: name.to_owned(),
        cpu_vendor: vendor.to_owned(),
        threads,
        cpu_layout: Some(CpuLayout {
            cores,
            threads,
            fast,
            fast_threads,
            classes,
            middle,
        }),
        ..Hardware::default()
    }
}

const AMD: &str = "AuthenticAMD";
const INTEL: &str = "GenuineIntel";

/// The five that every choice of every setting is tried on: RX 9000, 7000 and 6000, one with little memory, NVIDIA.
pub const EVERY: [usize; 5] = [0, 1, 2, 3, 4];

/// RX 400 and 500, the last ones of `CARDS`: 8 GB, 4 GB, one of a laptop, and three where the readings do not fit.
pub const POLARIS: std::ops::Range<usize> = 26..32;

pub const CARDS: [(&str, Gen, bool, u32); 32] = [
    ("AMD Radeon RX 9070 XT", Gen::Rdna4, true, 16),
    ("AMD Radeon RX 7800 XT", Gen::Rdna3, true, 16),
    ("AMD Radeon RX 6700 XT", Gen::Rdna2, true, 12),
    ("AMD Radeon RX 7600", Gen::Rdna3, true, 8),
    ("NVIDIA GeForce RTX 4070", Gen::Other, false, 12),
    ("AMD Radeon RX 9060 XT", Gen::Rdna4, true, 8),
    ("AMD Radeon RX 7900 XTX", Gen::Rdna3, true, 24),
    ("AMD Radeon RX 7900 XT", Gen::Rdna3, true, 20),
    ("AMD Radeon RX7900XT", Gen::Rdna3, true, 20),
    ("AMD Radeon RX 7900 GRE", Gen::Rdna3, true, 16),
    ("AMD Radeon RX 7600M XT", Gen::Rdna3, true, 8),
    ("AMD Radeon(TM) 890M Graphics", Gen::Rdna35, true, 16),
    ("AMD Radeon 880M", Gen::Rdna35, true, 4),
    ("AMD Radeon RX 6950 XT", Gen::Rdna2, true, 16),
    ("AMD Radeon RX 6700M", Gen::Rdna2, true, 10),
    ("AMD Radeon RX 6800S", Gen::Rdna2, true, 8),
    ("AMD Radeon RX 6600", Gen::Rdna2, true, 8),
    ("AMD Radeon RX 6400", Gen::Rdna2, true, 4),
    ("AMD Radeon RX 5700 XT", Gen::Other, true, 8),
    ("NVIDIA GeForce RTX 3080", Gen::Other, false, 10),
    ("NVIDIA GeForce RTX 5090", Gen::Other, false, 32),
    ("NVIDIA GeForce RTX 4080 Laptop GPU", Gen::Other, false, 12),
    ("Intel(R) Arc(TM) B580 Graphics", Gen::Other, false, 12),
    ("Microsoft Basic Display Adapter", Gen::Other, false, 0),
    // Readings that do not fit together, as an unknown card or a failed query gives them.
    ("AMD Radeon RX 7900 XTX", Gen::Other, true, 24),
    ("", Gen::Other, false, 0),
    ("AMD Radeon RX 580 2048SP", Gen::Polaris, true, 8),
    ("Radeon RX 460 Graphics", Gen::Polaris, true, 4),
    ("AMD Radeon RX 560X", Gen::Polaris, true, 4),
    ("Radeon RX 590 GME", Gen::Polaris, true, 16),
    ("AMD Radeon RX 570", Gen::Other, true, 8),
    ("AMD Radeon RX 580", Gen::Polaris, false, 8),
];

pub fn all() -> Vec<Hardware> {
    let cpus = cpus();
    let (common, sound) = (&cpus[0], &cpus[1]);
    let with = |cpu: &Hardware, card: usize, ram: u32| {
        let (gpu, generation, is_amd, vram_gb) = CARDS[card];
        Hardware {
            gpu: gpu.to_owned(),
            generation,
            is_amd,
            vram_gb,
            driver: "32.0.21025.1024".to_owned(),
            ram_gb: ram,
            ..cpu.clone()
        }
    };
    let mut pcs: Vec<Hardware> = (0..CARDS.len())
        .map(|card| with(common, card, 32))
        .collect();
    // Around every step of the video memory, the RAM and the threads.
    for card in [0, 1, 2, 4] {
        for vram_gb in [0, 1, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 20, 24] {
            pcs.push(Hardware {
                vram_gb,
                ..with(sound, card, 16)
            });
        }
    }
    for ram in [0, 4, 14, 15, 16, 17, 22, 23, 24, 25, 31, 64] {
        pcs.push(with(&cpus[2], 0, ram));
        pcs.push(with(&cpus[3], 4, ram));
    }
    for cpu in &cpus {
        for card in [0, 2, 4] {
            pcs.push(with(cpu, card, 32));
        }
    }
    // Every Intel processor as it is and with a part of it switched off, beside a Radeon and beside another card.
    for (n, model) in intel::names().enumerate() {
        let card = if n % 2 == 0 { 0 } else { 4 };
        for cpu in intel_layouts(&model) {
            pcs.push(with(&cpu, card, [16, 24, 32][n % 3]));
        }
    }
    pcs
}

fn cpus() -> Vec<Hardware> {
    let mut unknown = cpu("AMD Ryzen 7 5800X 8-Core Processor", AMD, [0; 6]);
    unknown.threads = 16;
    unknown.cpu_layout = None;
    let mut list = vec![
        cpu(
            "AMD Ryzen 7 7800X3D 8-Core Processor",
            AMD,
            [8, 16, 8, 16, 1, 0],
        ),
        cpu(
            "AMD Ryzen 5 5600X 6-Core Processor",
            AMD,
            [6, 12, 6, 12, 1, 0],
        ),
        cpu(
            "12th Gen Intel(R) Core(TM) i9-12900K",
            INTEL,
            [16, 24, 8, 16, 2, 8],
        ),
        cpu(
            "Intel(R) Core(TM) Ultra 7 155H",
            INTEL,
            [16, 22, 6, 12, 3, 8],
        ),
        cpu(
            "AMD Ryzen 7 9800X3D 8-Core Processor",
            AMD,
            [8, 16, 8, 16, 1, 0],
        ),
        cpu(
            "AMD Ryzen 9 9950X3D 16-Core Processor",
            AMD,
            [16, 32, 16, 32, 1, 0],
        ),
        cpu(
            "AMD Ryzen 9 3900X 12-Core Processor",
            AMD,
            [12, 24, 12, 24, 1, 0],
        ),
        cpu("AMD Ryzen 3 3100 4-Core Processor", AMD, [4, 8, 4, 8, 1, 0]),
        // Switched off: threads, cores.
        cpu(
            "AMD Ryzen 5 5600X 6-Core Processor",
            AMD,
            [6, 6, 6, 6, 1, 0],
        ),
        cpu(
            "AMD Ryzen 7 5800X 8-Core Processor",
            AMD,
            [6, 12, 6, 12, 1, 0],
        ),
        cpu(
            "AMD Ryzen AI 9 HX 370 w/ Radeon 890M",
            AMD,
            [12, 24, 4, 8, 2, 8],
        ),
        cpu(
            "AMD Ryzen Threadripper 1900X 8-Core Processor",
            AMD,
            [8, 16, 8, 16, 1, 0],
        ),
        cpu("AMD FX-8350 Eight-Core Processor", AMD, [4, 8, 4, 8, 1, 0]),
        cpu("AMD Ryzen 5 3600", "authenticamd", [6, 12, 6, 12, 1, 0]),
        cpu("AMD Ryzen 5 3600", INTEL, [6, 12, 6, 12, 1, 0]),
        cpu("AMD Ryzen 5 3600", "", [6, 12, 6, 12, 1, 0]),
        cpu(
            "Intel(R) Core(TM) i7 6700K CPU @ 4.00GHz",
            INTEL,
            [4, 8, 4, 8, 1, 0],
        ),
        cpu(
            "Intel(R) Core(TM) i7-2600K CPU @ 3.40GHz",
            INTEL,
            [4, 8, 4, 8, 1, 0],
        ),
        cpu(
            "Intel(R) Xeon(R) CPU E5-1650 v3",
            INTEL,
            [6, 12, 6, 12, 1, 0],
        ),
        cpu(
            "Intel(R) Core(TM) Ultra 7 Processor 155H",
            INTEL,
            [16, 22, 6, 12, 2, 10],
        ),
        unknown,
        Hardware::default(),
    ];
    // Answers of Windows that contradict themselves.
    for layout in [
        [8, 16, 8, 16, 2, 0],
        [8, 16, 6, 12, 1, 0],
        [8, 16, 8, 8, 1, 0],
        [8, 16, 0, 0, 1, 0],
        [8, 16, 9, 18, 1, 0],
        [16, 24, 8, 16, 2, 7],
        [16, 24, 8, 12, 2, 8],
        [16, 24, 8, 16, 3, 8],
        [16, 24, 8, 16, 4, 4],
        [4, 24, 4, 8, 1, 0],
        [40, 80, 40, 80, 1, 0],
    ] {
        list.push(cpu("12th Gen Intel(R) Core(TM) i9-12900K", INTEL, layout));
        list.push(cpu("AMD Ryzen 7 7800X3D 8-Core Processor", AMD, layout));
    }
    // The count of threads and the layout disagree.
    let mut odd = list[0].clone();
    odd.threads = 12;
    list.push(odd);
    for threads in [2, 4, 11, 12, 13, 16, 17, 32] {
        list.push(Hardware {
            threads,
            ..Hardware::default()
        });
    }
    list
}

fn intel_layouts(model: &intel::Model) -> Vec<Hardware> {
    let intel::Model {
        name,
        fast,
        efficient,
        low_power,
        threads,
    } = *model;
    let name = intel_name(name);
    let others = efficient + low_power;
    let cores = fast + others;
    let mut layouts: Vec<Layout> = Vec::new();
    if others == 0 {
        layouts.push([cores, threads, fast, threads, 1, 0]);
        layouts.push([cores, cores, fast, fast, 1, 0]);
    } else {
        layouts.push([cores, threads, fast, threads - others, 2, others]);
        layouts.push([cores, cores, fast, fast, 2, others]);
        if efficient > 0 && low_power > 0 {
            layouts.push([cores, threads, fast, threads - others, 3, efficient]);
        }
        layouts.push([fast, 2 * fast, fast, 2 * fast, 1, 0]);
    }
    layouts
        .into_iter()
        .map(|layout| cpu(&name, INTEL, layout))
        .collect()
}

/// As Windows says it: `Intel(R) Core(TM) Ultra 7 270K Plus` for `Ultra7270KPlus`.
fn intel_name(model: &str) -> String {
    if let Some(rest) = model.strip_prefix("Arc") {
        return format!("Intel(R) Arc(TM) {}", rest.replace("Extreme", " Extreme"));
    }
    if model.starts_with('i') {
        return format!("12th Gen Intel(R) Core(TM) {model} CPU @ 2.90GHz");
    }
    let (family, rest) = match model.strip_prefix("Ultra") {
        Some(rest) => ("Ultra ", rest),
        None => ("", model),
    };
    let class = if rest.starts_with('X') { 2 } else { 1 };
    let (class, number) = rest.split_at(class);
    let number = number.replace("Plus", " Plus");
    format!("Intel(R) Core(TM) {family}{class} {number}")
}
