//! The hardware, the GPU check, the automatic settings and the page file, compared with what the functions of
//! `release/jaxe.ps1` answer for the same PCs (through `tools/hardware.ps1`).
//!
//! They need PowerShell: `JAXE_PWSH`, `pwsh` or `powershell.exe`. Without one they fail rather than pass untested.

use std::cell::RefCell;
use std::fs;
use std::time::Duration;

use chrono::Local;
use jaxe_launcher::hardware::detect::{self, Controller, Cores, Module, Processor, Readings};
use jaxe_launcher::hardware::pagefile::{self, Disk, Elevated, PageFile, Pc};
use jaxe_launcher::hardware::rebar::{self, Boot, System, Tone};
use jaxe_launcher::hardware::{Adapter, Hardware, Machine, auto};
use jaxe_launcher::ini::Document;
use jaxe_launcher::schema::schema;
use jaxe_launcher::settings::Settings;
use jaxe_launcher::testing;
use jaxe_launcher::text;
use jaxe_launcher::text::Text;
use jaxe_launcher::ui::{Done, Script};
use serde_json::{Map, Value, json};

const GB: u64 = 1 << 30;

/// Asks the PowerShell launcher all cases at once and compares them one by one.
fn compare(name: &str, cases: Vec<(Value, Value)>) {
    let test = testing::ctx(name);
    let list: Vec<_> = cases.iter().map(|(case, _)| case).collect();
    let file = test.file("cases.json", serde_json::to_vec(&list).unwrap());
    let answer = testing::script("hardware.ps1", &["-Cases", file.to_str().unwrap()]);
    let answers: Vec<Value> = serde_json::from_str(&answer).unwrap();
    assert_eq!(answers.len(), cases.len());
    for ((case, ours), theirs) in cases.iter().zip(&answers) {
        assert_eq!(theirs, ours, "PowerShell's, then ours, for {case}");
    }
}

fn adapter(name: &str, pnp_id: &str, driver: &str, days: Option<i64>) -> Adapter {
    let date = |days| (Local::now().date_naive() - chrono::TimeDelta::days(days)).to_string();
    Adapter {
        name: name.into(),
        pnp_id: pnp_id.into(),
        driver: driver.into(),
        driver_date: days.map_or_else(String::new, date),
    }
}

/// A `RelationProcessorCore` record: its processors and its efficiency class.
fn core(mask: u64, class: u8) -> Vec<u8> {
    let mut record = vec![0; 48];
    record[4] = 48;
    record[9] = class;
    record[30] = 1;
    record[32..40].copy_from_slice(&mask.to_le_bytes());
    record
}

fn show(hardware: &Hardware) -> Value {
    let layout = hardware.cpu_layout.as_ref().map_or_else(String::new, |l| {
        [
            l.cores,
            l.threads,
            l.fast,
            l.fast_threads,
            l.classes,
            l.middle,
        ]
        .map(|n| n.to_string())
        .join(",")
    });
    json!({
        "gpu": hardware.gpu, "generation": hardware.generation, "isAmd": hardware.is_amd, "driver": hardware.driver,
        "vramGb": hardware.vram_gb, "classicVramGb": hardware.classic_vram_gb.unwrap_or(0), "ramGb": hardware.ram_gb,
        "ramNotice": hardware.ram_notice.unwrap_or(""), "threads": hardware.threads, "cpu": hardware.cpu,
        "cpuVendor": hardware.cpu_vendor, "adapters": hardware.adapters.len(), "cpuLayout": layout,
    })
}

/// The answers of Windows, as `Get-CimInstance` and the registry give them. A 0 that means unknown is left out.
fn windows(readings: &Readings) -> Value {
    let known = |n: u64| if n == 0 { Value::Null } else { n.into() };
    let named = |name: &str| {
        if name.is_empty() {
            Value::Null
        } else {
            name.into()
        }
    };
    let processors = readings.processors.iter().map(|p| {
        json!({ "Name": p.name, "Manufacturer": p.maker, "NumberOfCores": p.cores,
            "NumberOfEnabledCore": known(p.enabled.into()), "NumberOfLogicalProcessors": p.threads })
    });
    let controllers = readings.controllers.iter().map(|c| {
        json!({ "Name": named(&c.adapter.name), "PNPDeviceID": c.adapter.pnp_id, "DriverVersion": c.adapter.driver,
            "AdapterRAM": known(c.memory.into()) })
    });
    let modules = readings
        .modules
        .iter()
        .map(|m| json!({ "Capacity": m.capacity, "ConfiguredClockSpeed": known(m.speed.into()) }));
    let drivers = readings
        .drivers
        .iter()
        .map(|(name, bytes)| json!({ "name": name, "bytes": bytes }));
    let cores = readings.cores.clone().unwrap_or_default();
    json!({
        "what": "hardware", "threads": readings.threads, "allowed": cores.allowed,
        "records": pagefile::base64(&cores.records), "drivers": drivers.collect::<Vec<_>>(),
        "wmi": {
            "Win32_Processor": processors.collect::<Vec<_>>(),
            "Win32_VideoController": controllers.collect::<Vec<_>>(),
            "Win32_PhysicalMemory": modules.collect::<Vec<_>>(),
            "Win32_ComputerSystem": [{ "TotalPhysicalMemory": readings.memory }],
        },
    })
}

fn pcs() -> Vec<Readings> {
    let card = |name: &str, memory: u32| Controller {
        adapter: adapter(name, r"PCI\VEN_1002&DEV_744C&SUBSYS_1", "32.0.1.2", None),
        memory,
    };
    let cpu = |cores, enabled, threads| Processor {
        name: "  Test CPU 9 16-Core Processor   ".into(),
        maker: "AuthenticAMD ".into(),
        cores,
        enabled,
        threads,
    };
    let module = |gb: u64, speed| Module {
        capacity: gb * GB,
        speed,
    };
    let cores = |list: &[(u64, u8)], allowed| {
        Some(Cores {
            records: list.iter().flat_map(|(m, c)| core(*m, *c)).collect(),
            allowed,
        })
    };
    let desktop = Readings {
        processors: vec![cpu(4, 4, 8)],
        threads: 8,
        controllers: vec![
            card("Intel(R) UHD Graphics", 1 << 30),
            card("AMD Radeon RX 7900 XTX", 4_293_918_720),
        ],
        drivers: vec![
            ("Intel(R) UHD Graphics".into(), GB),
            ("amd radeon rx 7900 xtx".into(), 24 * GB - (64 << 20)),
            ("AMD Radeon RX 7900 XTX".into(), 4 * GB),
        ],
        memory: 32 * GB - (700 << 20),
        modules: vec![module(16, 6000), module(16, 6000)],
        cores: cores(&[(3, 1), (12, 1), (48, 0), (192, 0)], 255),
    };
    let with = |change: &dyn Fn(&mut Readings)| {
        let mut pc = desktop.clone();
        change(&mut pc);
        pc
    };
    let named = |name: &str, memory: u32| {
        with(&|pc| {
            pc.controllers = vec![card(name, memory)];
            pc.drivers.clear();
        })
    };
    let odd_record =
        |at: usize, value: u8| with(&|pc| pc.cores.as_mut().unwrap().records[at] = value);
    let mut list = vec![
        desktop.clone(),
        Readings::default(),
        // Only an adapter that ends in "Graphics": better than none.
        named("AMD Radeon(TM) Graphics", 512 << 20),
        named("Microsoft Basic Display Adapter", 0),
        named("", 1 << 30),
        // The 32-bit size is as large as it gets: unknown, but Classic goes on with it.
        named("NVIDIA GeForce RTX 5090", 4_293_918_720),
        named(
            "NVIDIA GeForce GTX 960",
            (4u64 << 30).wrapping_sub(256 << 20) as u32,
        ),
        named(
            "NVIDIA GeForce GTX 960",
            ((4u64 << 30) - (256 << 20) - 1) as u32,
        ),
        named("AMD Radeon RX 580 2048SP", 4_293_918_720),
        // Half a gigabyte rounds to the even number.
        named("Intel(R) Arc(TM) A380", (2 << 30) + (512 << 20)),
        named("Intel(R) Arc(TM) A380", (1 << 30) + (512 << 20)),
        with(&|pc| pc.controllers.clear()),
        with(&|pc| pc.memory = 31 * GB + GB / 2),
        with(&|pc| pc.memory = 16 * GB + GB / 2),
        with(&|pc| pc.modules = vec![module(32, 6000)]),
        with(&|pc| pc.modules = vec![module(0, 0), module(32, 6000)]),
        with(&|pc| pc.modules = vec![module(16, 6000), module(32, 6000)]),
        with(&|pc| pc.modules = vec![module(16, 4800), module(16, 6000)]),
        with(&|pc| pc.modules = vec![module(16, 0), module(16, 6000)]),
        with(&|pc| pc.modules.clear()),
        // The processor's layout only counts when everything fits.
        with(&|pc| pc.processors = vec![cpu(4, 4, 8), cpu(4, 4, 8)]),
        with(&|pc| pc.processors[0].enabled = 3),
        with(&|pc| pc.processors[0].enabled = 0),
        with(&|pc| pc.processors[0].threads = 16),
        with(&|pc| pc.processors[0].cores = 0),
        with(&|pc| pc.processors[0].cores = 6),
        with(&|pc| pc.cores = None),
        with(&|pc| pc.cores.as_mut().unwrap().allowed = 127),
        with(&|pc| pc.cores.as_mut().unwrap().records.truncate(47)),
        with(&|pc| pc.cores.as_mut().unwrap().records.extend([0; 8])),
        // Three kinds of cores: performance, efficient and low power.
        with(&|pc| {
            pc.cores = cores(
                &[(3, 2), (4, 1), (8, 1), (16, 1), (32, 1), (64, 0), (128, 0)],
                255,
            );
            pc.processors = vec![cpu(7, 7, 8)];
        }),
        with(&|pc| {
            pc.cores = cores(&[(3, 1), (4, 1), (56, 1), (192, 0)], 255);
        }),
        // Everything fits, but no core has three threads.
        with(&|pc| {
            pc.cores = cores(&[(7, 1), (56, 1)], 63);
            pc.processors = vec![cpu(2, 2, 6)];
            pc.threads = 6;
        }),
        with(&|pc| pc.cores = cores(&[(3, 1), (6, 1), (48, 0), (192, 0)], 255)),
        with(&|pc| pc.cores = cores(&[(3, 1), (4, 1), (48, 0), (200, 0)], 255)),
    ];
    // Another relation, a longer record than there is, two groups, another group, no processors.
    list.extend(
        [(0, 1), (4, 200), (4, 40), (30, 2), (40, 1), (32, 0)].map(|(at, v)| odd_record(at, v)),
    );
    list
}

#[test]
fn the_same_pc_has_the_same_hardware_in_both_launchers() {
    let rules = |name: &str| Settings::read(&Document::parse(&format!("ProfileRules={name}\n")));
    let mut cases = vec![];
    for readings in pcs() {
        let machine = Machine::default();
        machine.set(detect::hardware(&readings));
        let ours = json!({
            "read": show(&machine.get()),
            "rules": [show(&machine.for_rules(&rules("Classic"))), show(&machine.for_rules(&rules("Updated")))],
        });
        cases.push((windows(&readings), ours));
    }
    // The question for only some properties fails: the whole class answers.
    let (mut fallback, ours) = cases[0].clone();
    fallback["rejectQueries"] = true.into();
    cases.push((fallback, ours));
    let (mut without, mut ours) = cases[0].clone();
    without["missing"] = json!(["Win32_PhysicalMemory", "Win32_ComputerSystem"]);
    ours["read"]["ramGb"] = 0.into();
    ours["rules"][0]["ramGb"] = 0.into();
    ours["rules"][1]["ramGb"] = 0.into();
    cases.push((without, ours));

    for name in [
        "AMD Radeon RX 9070 XT",
        "AMD Radeon RX 9060",
        "Radeon RX9070",
        "AMD Radeon RX 7900 XTX",
        "AMD Radeon RX 7900 GRE",
        "AMD Radeon RX 7600M XT",
        "AMD Radeon RX 7600S",
        "AMD Radeon RX 7700S",
        "amd radeon rx 7800xt",
        "AMD Radeon RX 7900XTXH",
        "AMD Radeon RX 6700 XT",
        "AMD Radeon RX 6800S",
        "AMD Radeon RX6600M",
        "AMD Radeon RX 6950 XT",
        "AMD Radeon 890M",
        "AMD Radeon 880M Graphics",
        "AMD Radeon(TM) 8060S Graphics",
        "AMD Radeon 8060S",
        "Radeon 8050S",
        "AMD Radeon 780M",
        "AMD Radeon RX 5700 XT",
        "AMD Radeon RX 580",
        "AMD Radeon RX 580 2048SP",
        "Radeon RX 590 GME",
        "Radeon (TM) RX 480 Graphics",
        "amd radeon rx470",
        "AMD Radeon RX 460",
        "AMD Radeon RX 450",
        "AMD Radeon RX 490",
        "Radeon RX 550X",
        "AMD Radeon RX 560D",
        "Radeon RX 570M",
        "AMD Radeon RX 580XT",
        "AMD Radeon RX 540",
        "AMD Radeon RX 585",
        "AMD Radeon RX 5500 XT",
        "AMD Radeon RX 5800",
        "AMD Radeon PRO WX 580",
        "XRX 580",
        "Radeon RX Vega 56",
        "RX 580 with RX 9070",
        "NVIDIA GeForce RTX 3080",
        "NVIDIA GeForce RTX 4090",
        "NVIDIA RTX 6000 Ada Generation",
        "Intel(R) Arc(TM) B580 Graphics",
        "XRX 7900",
        "RX 79000",
        "",
    ] {
        cases.push((
            json!({ "what": "generation", "name": name }),
            serde_json::to_value(detect::generation(name)).unwrap(),
        ));
    }

    for (build, kind, version, firmware) in [
        ("26100", "Client", "24H2", 2),
        ("22000", "Client", "", 1),
        ("19045", "client", "22H2", 2),
        ("10240", "Client", "", 0),
        ("9600", "Client", "", 3),
        ("26100", "Server", "24H2", 2),
        ("20348", "Server", "", -1),
        ("", "", "", 2),
    ] {
        let registry = if build.is_empty() {
            Value::Null
        } else {
            json!({ "CurrentBuildNumber": build, "InstallationType": kind, "DisplayVersion": version })
        };
        let ours = rebar::system(build, kind, version, u32::try_from(firmware).ok());
        let boot = match ours.boot {
            Boot::Unknown => "Unknown",
            Boot::Legacy => "Legacy BIOS",
            Boot::Uefi => "UEFI",
        };
        cases.push((
            json!({ "what": "system", "registry": registry, "firmware": firmware }),
            format!("{}|{}|{boot}", ours.build, ours.windows).into(),
        ));
    }
    compare("compare-hardware", cases);
}

/// Reports of the engine, complete and cut off, of new and old versions.
fn reports() -> Vec<String> {
    let dxgi = |kind: &str, pci: &str, size: u32, upload: &str, gpu: &str| {
        format!("JAXE_DXGI\t{kind}\t{pci}\t{size}\t{upload}\t{gpu}\r\n")
    };
    let gpu = |state: &str, seen: u32, size: u32, upload: &str, gpu: &str| {
        format!("JAXE_GPU\t{state}\t{seen}\t{size}\t{upload}\t{gpu}\r\n")
    };
    let vulkan = |kind: &str, driver: &str| format!("JAXE_VK\t{kind}\t1.4.309\t{driver}\n");
    let xtx = "AMD Radeon RX 7900 XTX";
    let discrete = |upload| dxgi("discrete", "1002:744C", 24560, upload, xtx);
    let mut list = vec![
        String::new(),
        "unsupported command\n".into(),
        "JAXE_DXGI\tdiscrete\t1002:744c\t1\tyes\tlower case is not a device\n".into(),
        "log\nJAXE_GPU\tfull\t1\t1\tyes\n".into(),
    ];
    for upload in ["yes", "no", "unknown"] {
        for state in ["full", "partial", "limited", "shared", "unknown"] {
            let end = gpu(
                state,
                if state == "unknown" { 0 } else { 256 },
                24560,
                upload,
                xtx,
            );
            list.push(format!("a log line\n{end}"));
            list.push(discrete(upload) + &vulkan("discrete", "AMD 25.9.1") + &end);
        }
        for kind in ["uma", "software", "remote", "unknown", "discrete"] {
            let start = dxgi(kind, "8086:4680", 128, upload, "Intel(R) UHD Graphics 770");
            list.push(start.clone());
            for vk in ["integrated", "virtual", "cpu", "other"] {
                let end = gpu("unknown", 0, 128, upload, "Intel(R) UHD Graphics 770");
                list.push(start.clone() + &vulkan(vk, "") + &end);
            }
        }
        list.push(
            discrete(upload)
                + "JAXE_VK_ERROR\tCannot load vulkan-1.dll.\r\n"
                + &gpu("unknown", 0, 24560, upload, xtx),
        );
        list.push(discrete(upload) + &gpu("unknown", 0, 0, upload, xtx));
        list.push(
            dxgi("discrete", "1002:744C", 0, upload, xtx)
                + &vulkan("discrete", "x")
                + &gpu("unknown", 0, 0, upload, xtx),
        );
    }
    // A size beyond 32 bits, and one that rounds to nothing.
    list.push("JAXE_DXGI\tdiscrete\t1002:744C\t99999999999\tyes\tAMD Radeon RX 7900 XTX\n".into());
    list.push(dxgi(
        "discrete",
        "10DE:2684",
        512,
        "yes",
        "NVIDIA GeForce RTX 4090",
    ));
    list
}

fn owners() -> Vec<Hardware> {
    let xtx = |days| {
        adapter(
            "AMD Radeon RX 7900 XTX",
            r"PCI\VEN_1002&DEV_744C&SUBSYS_1",
            "32.0.1.2",
            days,
        )
    };
    let intel = adapter(
        "Intel(R) UHD Graphics",
        r"pci\ven_8086&dev_4680&subsys_2",
        "31.0.1",
        Some(1),
    );
    let pc = |gpu: &str, vram_gb, adapters: Vec<Adapter>| Hardware {
        gpu: gpu.into(),
        generation: detect::generation(gpu),
        is_amd: gpu.contains("AMD"),
        driver: "32.0.9".into(),
        vram_gb,
        adapters,
        ..Hardware::default()
    };
    let gpu = "AMD Radeon RX 7900 XTX";
    let renamed = adapter(
        "AMD Radeon Graphics",
        r"PCI\VEN_1002&DEV_744C&SUBSYS_1",
        "",
        None,
    );
    let mut list = vec![
        pc(
            "Intel(R) UHD Graphics",
            0,
            vec![intel.clone(), xtx(Some(400))],
        ),
        pc(gpu, 24, vec![xtx(Some(3)), xtx(Some(3))]),
        pc(gpu, 0, vec![renamed.clone()]),
        pc("AMD Radeon Graphics", 24, vec![renamed, intel]),
        pc(gpu, 24, vec![]),
        pc("", 0, vec![]),
    ];
    list.extend(
        [
            Some(-1),
            Some(0),
            Some(1),
            Some(180),
            Some(181),
            Some(20_000),
        ]
        .map(|days| pc(gpu, 24, vec![xtx(days)])),
    );
    list
}

fn english(lines: &[Text]) -> String {
    let lines: Vec<_> = lines.iter().map(Text::english).collect();
    lines.join("\n")
}

fn probe_case(text: &str, hardware: &Hardware, system: (u32, &str, Boot)) -> (Value, Value) {
    let (build, windows, boot) = system;
    let failure = text!("hardware.checkCode", &7);
    let adapters: Vec<_> = hardware
        .adapters
        .iter()
        .map(|a| json!({ "name": a.name, "pnpId": a.pnp_id, "driver": a.driver, "driverDate": a.driver_date }))
        .collect();
    let case = json!({
        "what": "probe", "text": text, "failure": failure.english(), "build": build, "windows": windows,
        "boot": match boot { Boot::Unknown => "Unknown", Boot::Legacy => "Legacy BIOS", Boot::Uefi => "UEFI" },
        "hardware": { "gpu": hardware.gpu, "isAmd": hardware.is_amd, "driver": hardware.driver, "vramGb": hardware.vram_gb, "adapters": adapters },
    });
    let Some(probe) = rebar::parse(text, &failure) else {
        return (case, "none".into());
    };
    let system = System {
        build,
        windows: windows.into(),
        boot,
    };
    let details = rebar::details(&probe, &system, hardware, Local::now().date_naive());
    let corrected = rebar::correct(hardware, &probe);
    let now = corrected.as_ref().unwrap_or(hardware);
    let ours = json!({
        "state": details.state, "label": details.label.english(),
        "tone": match details.tone { Tone::Good => "GoodBrush", Tone::Warn => "WarnBrush", Tone::Plain => "TextBrush" },
        "tip": english(&details.tip), "notice": english(&details.notice),
        "firmware": details.firmware.as_ref().map_or_else(String::new, Text::english),
        "oldDriver": details.old_driver, "uploads": details.uploads.english(), "uploadsWarn": details.uploads_warn,
        "action": details.action.english(), "meaning": details.meaning.english(), "guide": details.guide.english(),
        "guideUrl": details.maker.guide(), "driversUrl": details.maker.drivers().unwrap_or(""),
        "changed": corrected.is_some(), "gpu": now.gpu, "generation": now.generation, "isAmd": now.is_amd,
        "driver": now.driver, "vramGb": now.vram_gb,
    });
    (case, ours)
}

#[test]
fn a_gpu_report_means_the_same_in_both_launchers() {
    let systems = [
        (26100, "Windows 11 24H2", Boot::Uefi),
        (26079, "Windows 11", Boot::Legacy),
        (0, "Windows", Boot::Unknown),
        (26080, "Windows 11", Boot::Unknown),
    ];
    let mut cases = vec![];
    for text in reports() {
        for hardware in &owners()[..2] {
            cases.push(probe_case(&text, hardware, systems[0]));
        }
    }
    // The rest changes one thing at a time.
    let all = reports();
    let pick = |start: &str| all.iter().find(|text| text.contains(start)).unwrap();
    for text in [
        pick("JAXE_GPU\tlimited"),
        pick("JAXE_DXGI\tdiscrete\t1002"),
        pick("no\tIntel"),
        pick("JAXE_GPU\tfull\t256\t24560\tno"),
    ] {
        for hardware in &owners() {
            for system in systems {
                cases.push(probe_case(text, hardware, system));
            }
        }
    }
    for gpu in [
        "NVIDIA GeForce RTX 4090",
        "GeForce GTX 1080",
        "Intel Arc",
        "Radeon Pro",
        "Another GPU",
    ] {
        cases.push(probe_case(
            &format!("JAXE_GPU\tpartial\t1\t2\tno\t{gpu}\n"),
            &owners()[0],
            systems[0],
        ));
    }
    compare("compare-probe", cases);
}

fn settings(changes: &[(&str, &str)]) -> Settings {
    let mut settings = Settings::read(&Document::default());
    for (key, value) in changes {
        settings.set(key, value);
    }
    settings
}

fn changed(settings: &Settings) -> Value {
    let defaults = schema().defaults.iter();
    // The one value `Load-Settings` changes in a new file.
    let differs =
        |(key, default): &(String, String)| key != "SmoothOnce" && settings.get(key) != default;
    let list = defaults.filter(|entry| differs(entry));
    let list: Map<_, _> = list
        .map(|(key, _)| (key.clone(), settings.get(key).into()))
        .collect();
    list.into()
}

#[test]
fn the_automatic_settings_and_the_page_file_are_those_of_the_powershell_launcher() {
    let mut cases = vec![];
    // Everything away from its default, to see what comes back.
    let all: Vec<_> = schema()
        .defaults
        .iter()
        .map(|(key, _)| (key.as_str(), "x"))
        .filter(|(key, _)| *key != "SmoothOnce")
        .collect();
    let as_json = |list: &[(&str, &str)]| {
        Value::Object(
            list.iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).into()))
                .collect(),
        )
    };
    for changes in [&all[..], &[]] {
        let mut ours = settings(changes);
        auto::reset(&mut ours);
        cases.push((
            json!({ "what": "reset", "settings": as_json(changes) }),
            changed(&ours),
        ));
    }

    let guards = "JAXE_LOG=1; jaxe_kills_go_on = 1;JAXE_NO_LIVE_QUADS=0;JAXE_RX6000_GLASS_OPT=2;XJAXE_HEAP_FIRST_LANE=1";
    for (i, (gpu, changes)) in [
        (
            "AMD Radeon RX 6700 XT",
            vec![
                ("Engine", "Newest"),
                ("CrashFix", "Off"),
                ("Extra", guards),
                ("Theme", "Gold"),
            ],
        ),
        (
            "AMD Radeon RX 6700 XT",
            vec![("Extra", "JAXE_LOG=1"), ("Ultrawide", "3440x1440 (21:9)")],
        ),
        (
            "AMD Radeon RX 6700 XT",
            vec![("Extra", "JAXE_HEAP_FIRST_LANE=1")],
        ),
        (
            "AMD Radeon RX 7900 XTX",
            vec![
                ("Engine", "Newest"),
                ("Extra", guards),
                ("D_lod_scale", "0.5"),
            ],
        ),
        (
            "NVIDIA GeForce RTX 4090",
            vec![("ProfileRules", "Updated"), ("Profile", "Low end")],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let test = testing::ctx(&format!("compare-detect-{i}"));
        test.machine.set(Hardware {
            gpu: gpu.into(),
            generation: detect::generation(gpu),
            is_amd: gpu.contains("AMD"),
            ..Hardware::default()
        });
        test.ctx.change(&changes).unwrap();
        let ui = Script::answering(&[Some(0)]);
        auto::detect(&test.ctx, &ui).unwrap();
        let mut now = changed(&test.settings());
        // The test install's own theme is the default.
        now.as_object_mut().unwrap().retain(|_, v| v != "Red");
        let case = json!({ "what": "detect", "gpu": gpu, "settings": as_json(&changes) });
        cases.push((case, json!({ "said": ui.told()[0], "changes": now })));
    }

    let pc =
        |free: Option<u64>, now: Option<(&str, u32, u32)>, automatic: bool, exit, after| FakePc {
            disk: free.map(|free| Disk {
                id: "D:".into(),
                name: "Games".into(),
                free: Some(free),
            }),
            now: RefCell::new(now.map(|(name, first, most)| PageFile {
                name: name.into(),
                first,
                most,
            })),
            automatic,
            exit,
            after,
            scripts: RefCell::default(),
        };
    let set = Some((32768, 32768));
    let file = r"D:\pagefile.sys";
    for pc in [
        pc(Some(100 * GB), None, true, Some(0), set),
        pc(
            Some(100 * GB),
            Some((r"d:\pagefile.sys", 16384, 16384)),
            false,
            Some(0),
            set,
        ),
        // Set already, but not in effect while Windows manages it.
        pc(
            Some(100 * GB),
            Some((file, 40000, 50000)),
            true,
            Some(0),
            set,
        ),
        pc(
            Some(100 * GB),
            Some((file, 40000, 50000)),
            false,
            Some(0),
            set,
        ),
        pc(
            Some(100 * GB),
            Some((r"C:\pagefile.sys", 40000, 50000)),
            false,
            Some(0),
            set,
        ),
        pc(Some(40 * GB), None, true, Some(0), set),
        pc(Some(40 * GB - 1), None, true, Some(0), set),
        pc(None, None, true, Some(0), set),
        // The player says no, the script fails, or Windows keeps another size.
        pc(Some(100 * GB), None, true, None, None),
        pc(Some(100 * GB), None, true, Some(1), None),
        pc(Some(100 * GB), None, true, Some(0), None),
        pc(Some(100 * GB), None, true, Some(0), Some((32768, 65536))),
    ] {
        let row = |file: &PageFile| json!([{ "Name": file.name, "InitialSize": file.first, "MaximumSize": file.most }]);
        let after = pc.after.map(|(first, most)| {
            row(&PageFile {
                name: file.into(),
                first,
                most,
            })
        });
        let case = json!({
            "what": "page", "drive": "D:", "exit": pc.exit, "after": after,
            "wmi": {
                "Win32_LogicalDisk": pc.disk.iter().map(|d| json!({ "DeviceID": d.id, "FreeSpace": d.free })).collect::<Vec<_>>(),
                "Win32_PageFileSetting": pc.now.borrow().as_ref().map(row),
                "Win32_ComputerSystem": [{ "AutomaticManagedPagefile": pc.automatic }],
            },
        });
        let ui = Script::default();
        pagefile::set_on(&pc, "D:", &ui, &|| false).unwrap();
        cases.push((
            case,
            json!({ "said": ui.told(), "commands": *pc.scripts.borrow() }),
        ));
    }
    compare("compare-settings", cases);
}

struct FakePc {
    disk: Option<Disk>,
    now: RefCell<Option<PageFile>>,
    automatic: bool,
    exit: Option<u32>,
    /// The sizes Windows has after the script.
    after: Option<(u32, u32)>,
    scripts: RefCell<Vec<String>>,
}

impl Pc for FakePc {
    fn disks(&self) -> Option<Vec<Disk>> {
        Some(self.disk.clone().into_iter().collect())
    }

    fn page_files(&self) -> Vec<PageFile> {
        self.now.borrow().clone().into_iter().collect()
    }

    fn automatic(&self) -> bool {
        self.automatic
    }

    fn elevated(&self, script: &str) -> Done<Option<Box<dyn Elevated>>> {
        self.scripts.borrow_mut().push(script.to_owned());
        if let Some((first, most)) = self.after {
            let name = r"D:\pagefile.sys".into();
            *self.now.borrow_mut() = Some(PageFile { name, first, most });
        }
        Ok(self.exit.map(|code| Box::new(Ended(code)) as _))
    }
}

struct Ended(u32);

impl Elevated for Ended {
    fn wait(&mut self, _: Duration) -> Option<u32> {
        Some(self.0)
    }
}

#[test]
fn the_first_start_writes_the_file_the_powershell_launcher_writes() {
    let game = r#"<Game><TitleId>1a2b</TitleId><Executable Name="Game.exe" Id="G"/></Game>"#;
    let (above, inside) = ("MicrosoftGame.Config", "jaxe/MicrosoftGame.Config");
    let places: [&[(&str, &str)]; 5] = [
        &[],
        &[(above, game)],
        &[(inside, game)],
        &[(above, game), (inside, game)],
        &[
            (above, "<Game><TitleId>1a2b</TitleId></Game>"),
            (inside, game),
        ],
    ];
    let mut cases = vec![];
    let mut installs = vec![];
    for (i, files) in places.into_iter().enumerate() {
        let test = testing::ctx(&format!("compare-first-{i}"));
        for (path, content) in files {
            test.file(path, content);
        }
        let ini = test.install.ini();
        fs::remove_file(&ini).unwrap();
        auto::first_start(&test.ctx);
        let text = fs::read_to_string(&ini).unwrap();
        let ours: Vec<_> = text.trim_start_matches('\u{feff}').lines().collect();
        cases.push((
            json!({ "what": "first", "root": test.install.root }),
            json!(ours),
        ));
        // PowerShell writes its own in the same folder.
        fs::remove_file(ini).unwrap();
        installs.push((test, text));
    }
    compare("compare-first", cases);
    // Byte for byte on Windows. PowerShell 7 writes no byte-order mark, Windows PowerShell does.
    for (test, ours) in installs.iter().filter(|_| cfg!(windows)) {
        let theirs = fs::read_to_string(test.install.ini()).unwrap();
        let ours = match theirs.starts_with('\u{feff}') {
            true => ours,
            false => ours.trim_start_matches('\u{feff}'),
        };
        assert!(theirs == *ours, "{theirs:?}\n{ours:?}");
    }
}

#[test]
fn nothing_but_a_drive_letter_reaches_the_script() {
    let pc = FakePc {
        disk: Some(Disk::default()),
        now: RefCell::default(),
        automatic: true,
        exit: Some(0),
        after: None,
        scripts: RefCell::default(),
    };
    for drive in ["", "d:", "D", r"D:\", "D:'; exit", "ÄÄ"] {
        let ui = Script::default();
        assert_eq!(pagefile::set_on(&pc, drive, &ui, &|| false), Ok(None));
        assert!(
            ui.told().is_empty() && pc.scripts.borrow().is_empty(),
            "{drive}"
        );
    }
}
