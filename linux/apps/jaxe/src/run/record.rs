use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use jaxe_win32::settings::WindowSystem;

use super::child::Exit;
use super::driver::Gpu;
use super::report::Outcome;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Xid {
    pub number: u32,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub pci: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub channel: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub info: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub timestamp: Option<String>,
}

impl Xid {
    pub(crate) fn gpu_wide(&self) -> bool {
        matches!(self.number, 79 | 119 | 120)
    }

    pub fn is_fatal(&self) -> bool {
        self.gpu_wide() || (self.pid.is_some() && matches!(self.number, 13 | 31 | 43 | 109))
    }

    pub fn applies_to(&self, title_pid: Option<u32>, gpu_pcis: &[String]) -> bool {
        if let Some(pci) = &self.pci
            && !gpu_pcis.is_empty()
            && !gpu_pcis.iter().any(|gpu| pci_matches(pci, gpu))
        {
            return false;
        }
        // gpu-wide faults affect every process on the card.
        if self.gpu_wide() {
            return true;
        }
        // the driver can log channel details separately from the owner pid.
        let Some(pid) = self.pid else {
            return true;
        };
        title_pid.is_none_or(|ours| pid == ours)
    }
}

impl fmt::Display for Xid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(timestamp) = &self.timestamp {
            write!(f, "{timestamp}: ")?;
        }
        write!(f, "NVIDIA Xid {}", self.number)?;
        if let Some(pci) = &self.pci {
            write!(f, " ({pci})")?;
        }
        if let Some(pid) = self.pid {
            write!(f, ", pid {pid}")?;
        } else if !self.gpu_wide() {
            write!(f, ", unattributed")?;
        }
        if let Some(channel) = &self.channel {
            write!(f, ", channel {channel}")?;
        }
        if let Some(error) = &self.error {
            write!(f, ", {error}")?;
        }
        if let Some(info) = &self.info {
            write!(f, ", Info {info}")?;
        }
        Ok(())
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct KernelReport {
    pub reset: bool,
    pub xids: Vec<Xid>,
    /// amdgpu refused a command submission for want of memory on the title's card.
    pub out_of_memory: bool,
}

/// Why a device loss happened, when the run's evidence says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    /// The kernel's RAM side for the card filled up.
    GpuMemory,
    /// As `GpuMemory`, on a card whose resizable BAR is off, which puts the title's memory there.
    GpuMemoryRebarOff,
    SystemMemory,
    Display(WindowSystem),
}

impl Cause {
    pub fn message(self) -> &'static str {
        match self {
            Self::GpuMemory => "the GPU ran out of the system RAM it may use; close other programs using the GPU and try again",
            Self::GpuMemoryRebarOff => {
                "the GPU ran out of the system RAM it may use because resizable BAR is off; turn on Above 4G Decoding \
                 and Re-Size BAR (Smart Access Memory) in the BIOS, with CSM off"
            }
            Self::SystemMemory => "the computer was about to run out of memory",
            Self::Display(WindowSystem::Wayland) => "Wayland failed: set Window system to Auto.",
            Self::Display(WindowSystem::X11) => "X11 failed: set Window system to Auto.",
            Self::Display(WindowSystem::Auto) => "Could not connect to Wayland or X11.",
        }
    }

    pub fn said(self) -> String {
        match self {
            Self::Display(_) => self.message().to_owned(),
            Self::SystemMemory => format!("Jaxe ended the title: {}", self.message()),
            Self::GpuMemory | Self::GpuMemoryRebarOff => format!("GPU device lost: {}", self.message()),
        }
    }
}

/// The cause of a device loss: the kernel log's refused submissions, or the title's own word on the loss.
pub fn cause(outcome: Outcome, kernel: &KernelReport, lost_why: &[&str], unreached: bool) -> Option<Cause> {
    if outcome != Outcome::DeviceLost {
        return None;
    }
    let full = kernel.out_of_memory || lost_why.iter().any(|why| why.contains(jaxe_gpu::d3d12x::RAM_SIDE_FULL));
    match (full, unreached) {
        (false, _) => None,
        (true, false) => Some(Cause::GpuMemory),
        (true, true) => Some(Cause::GpuMemoryRebarOff),
    }
}

pub(crate) fn gpu_pci_slots(gpus: &[Gpu]) -> Vec<String> {
    gpus.iter()
        .filter_map(|gpu| gpu.sysfs.file_name()?.to_str().map(normalize_pci))
        .collect()
}

fn normalize_pci(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_prefix = trimmed
        .strip_prefix("PCI:")
        .or_else(|| trimmed.strip_prefix("pci:"))
        .unwrap_or(trimmed);
    let slot = without_prefix.split('.').next().unwrap_or(without_prefix);
    slot.to_ascii_lowercase()
}

fn pci_matches(a: &str, b: &str) -> bool {
    normalize_pci(a) == normalize_pci(b)
}

pub fn scan_kernel(kernel: Option<&Path>, title_pid: Option<u32>, gpus: &[Gpu]) -> KernelReport {
    let Some(bytes) = kernel.and_then(|file| std::fs::read(file).ok()) else {
        return KernelReport::default();
    };
    let gpu_pcis = gpu_pci_slots(gpus);
    parse_kernel(&String::from_utf8_lossy(&bytes), title_pid, &gpu_pcis)
}

fn parse_kernel(text: &str, title_pid: Option<u32>, gpu_pcis: &[String]) -> KernelReport {
    let mut report = KernelReport::default();
    for line in text.lines() {
        if line.contains("GPU reset")
            || line.split_once("ring ").is_some_and(|(_, rest)| rest.contains(" timeout"))
        {
            report.reset = true;
        }
        if line.contains("Not enough memory for command submission") && amdgpu_line_applies(line, gpu_pcis) {
            report.out_of_memory = true;
        }
        if let Some(xid) = parse_xid(line)
            && xid.applies_to(title_pid, gpu_pcis)
        {
            report.xids.push(xid);
        }
    }
    report
}

/// Whether an `amdgpu 0000:09:00.0: ...` line is about one of the run's cards; a line naming no card is.
pub(crate) fn amdgpu_line_applies(line: &str, gpu_pcis: &[String]) -> bool {
    let Some((_, rest)) = line.split_once("amdgpu ") else {
        return true;
    };
    let Some(pci) = rest.split_whitespace().next().map(|word| word.trim_end_matches(':')) else {
        return true;
    };
    if !pci.contains(':') || gpu_pcis.is_empty() {
        return true;
    }
    gpu_pcis.iter().any(|gpu| pci_matches(pci, gpu))
}

fn parse_timestamp(prefix: &str) -> Option<String> {
    let trimmed = prefix.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_kernel = trimmed
        .strip_suffix("kernel:")
        .map(|before| {
            let before = before.trim_end();
            match before.rsplit_once(char::is_whitespace) {
                Some((ts, tail)) if !tail.contains(':') => ts.trim_end(),
                _ => before,
            }
        })
        .unwrap_or(trimmed);
    (!without_kernel.is_empty()).then(|| without_kernel.to_owned())
}

fn parse_xid(line: &str) -> Option<Xid> {
    let start = line.find("NVRM: Xid")?;
    let body = &line[start + "NVRM: Xid".len()..];
    let (pci, after) = match body.split_once("): ") {
        Some((head, tail)) => {
            let pci = head
                .split_once('(')
                .map(|(_, addr)| normalize_pci(addr))
                .filter(|addr| !addr.is_empty());
            (pci, tail)
        }
        None => (None, body),
    };
    let number = after
        .trim_start()
        .split(|ch: char| !ch.is_ascii_digit())
        .next()?
        .parse()
        .ok()?;
    let value = |key: &str| after.split_once(key).map(|(_, rest)| rest.trim_start());
    let token = |v: &str| {
        v.split(|ch: char| ch == ',' || ch.is_whitespace())
            .next()
            .filter(|tok| !tok.is_empty())
            .map(str::to_owned)
    };
    let pid = value("pid=").and_then(|v| {
        v.split(|ch: char| !ch.is_ascii_digit())
            .next()?
            .parse()
            .ok()
    });
    let channel = value("channel ")
        .or_else(|| value("Channel "))
        .or_else(|| value("Ch "))
        .and_then(token);
    let error = value("errorString ")
        .map(|v| {
            v.split_once(", Info ")
                .map_or(v, |(err, _)| err)
                .trim_end_matches([',', '.'])
                .trim()
                .to_owned()
        })
        .or_else(|| {
            after
                .find("MMU Fault:")
                .map(|idx| after[idx..].trim().to_owned())
        })
        .or_else(|| {
            after
                .find("GPU has fallen off the bus")
                .map(|idx| after[idx..].trim_end_matches('.').trim().to_owned())
        })
        .or_else(|| {
            after
                .find(", Timeout ")
                .or_else(|| after.find(", Graphics "))
                .map(|idx| {
                    after[idx + 2..]
                        .trim_end_matches(|c: char| c == '.' || c.is_whitespace())
                        .to_owned()
                })
        })
        .filter(|s| !s.is_empty());
    let info = value("Info ").and_then(token);
    let timestamp = parse_timestamp(&line[..start]);
    Some(Xid {
        number,
        pci,
        pid,
        channel,
        error,
        info,
        timestamp,
    })
}

fn save_dump(source: &Path, to: &Path) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    let bytes = std::fs::read(source)?;
    if bytes.is_empty() {
        return Err(Error::new(ErrorKind::UnexpectedEof, "empty GPU dump"));
    }
    let mut file = tempfile::NamedTempFile::new_in(to.parent().unwrap_or(Path::new(".")))?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(to)?;
    Ok(())
}

#[derive(Default)]
pub struct GpuDumps {
    previous: Vec<PathBuf>,
    pub preserved: Vec<PathBuf>,
    pub saved: Vec<PathBuf>,
    pub errors: Vec<String>,
}

impl GpuDumps {
    // The PCI link points at a particular devcdN. Never attribute a surviving
    // dump to this run or clear an earlier dump before preserving its contents.
    pub fn collect(&mut self, gpus: &[Gpu], to: &Path, before: bool, note: impl Fn(&str)) {
        for (index, gpu) in gpus.iter().enumerate() {
            let source = gpu.sysfs.join("devcoredump/data");
            let path = match source.canonicalize() {
                Ok(path) => path,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    self.failed(&source, e, &note);
                    continue;
                }
            };
            if before {
                self.previous.push(path.clone());
            } else if self.previous.contains(&path) {
                continue;
            }
            let target = if before {
                to.with_extension(format!("previous-{index}.dump"))
            } else if self.saved.is_empty() {
                to.to_owned()
            } else {
                to.with_extension(format!("{index}.dump"))
            };
            // Keep the PCI path used by existing noninteractive read permissions.
            if let Err(e) = save_dump(&source, &target) {
                self.failed(&source, e, &note);
                if before {
                    note("An earlier GPU dump remains pending and may prevent a new dump.");
                }
                continue;
            }
            note(&format!("GPU dump saved to {}.", target.display()));
            if before {
                self.preserved.push(target);
                // Only release this devcd instance, even if the PCI link has changed.
                if path.exists() && std::fs::write(&path, "1").is_err() && path.exists() {
                    let message = format!("An earlier dump at {} may prevent a new GPU dump.", path.display());
                    note(&message);
                    self.errors.push(message);
                }
            } else {
                self.saved.push(target);
            }
        }
    }

    fn failed(&mut self, path: &Path, error: std::io::Error, note: &impl Fn(&str)) {
        let message = format!("Could not save the GPU dump from {}: {error}", path.display());
        note(&message);
        self.errors.push(message);
    }
}

pub fn kernel_log(since: &str, to: &Path) -> Option<PathBuf> {
    let journal = ["journalctl", "-k", "--since", since, "--no-pager"];
    let bytes = Command::new(journal[0])
        .args(&journal[1..])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success() && !output.stdout.is_empty())
        .map(|output| output.stdout)?;
    std::fs::write(to, bytes).ok()?;
    Some(to.to_path_buf())
}

pub fn session_locked() -> &'static str {
    let Some(session) = std::env::var_os("XDG_SESSION_ID") else {
        return "unknown";
    };
    let hint = Command::new("loginctl")
        .arg("show-session")
        .arg(session)
        .args(["-p", "LockedHint", "--value"])
        .stderr(Stdio::null())
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned());
    match hint.as_deref() {
        Ok("yes") => "yes",
        Ok("no") => "no",
        _ => "unknown",
    }
}

pub fn outcome(
    exit: Exit,
    interrupted: bool,
    device_lost: bool,
    kernel: &KernelReport,
    dump: Option<&Path>,
) -> Outcome {
    let fatal_xid = kernel.xids.iter().any(Xid::is_fatal);
    match exit {
        _ if device_lost || kernel.reset || fatal_xid || dump.is_some() => Outcome::DeviceLost,
        _ if interrupted => Outcome::Interrupted,
        Exit::Code(0) => Outcome::Exited,
        Exit::Code(_) => Outcome::Failed,
        Exit::Signal(_) => Outcome::Killed,
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct Last {
    pub started: String,
    pub profile: Option<String>,
    pub exit_code: i32,
    pub outcome: Outcome,
    #[serde(default)]
    pub cause: Option<Cause>,
    pub log: PathBuf,
}

pub fn last(logs: &Path) -> Option<Last> {
    serde_json::from_str(&std::fs::read_to_string(logs.join("last.json")).ok()?).ok()
}

pub fn link(target: &Path, name: &str) {
    let Some(dir) = target.parent() else {
        return;
    };
    let link = dir.join(name);
    let _ = std::fs::remove_file(&link);
    if let Some(file) = target.file_name() {
        let _ = std::os::unix::fs::symlink(file, link);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_surviving_dump_is_not_evidence_against_the_next_run() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let gpu = |sysfs| Gpu { sysfs, vendor: 0x1002, device: String::new(), revision: String::new(), boot: true, memory: 0 };
        let other = root.join("second");
        std::fs::create_dir_all(other.join("devcoredump")).unwrap();
        let pending = other.join("devcoredump/data");
        std::fs::write(&pending, b"prior").unwrap();
        let gpus = [gpu(root.to_owned()), gpu(other)];
        let link = root.join("devcoredump");
        let to = root.join("run.gpu.dump");
        let mut dumps = GpuDumps::default();
        for (name, bytes) in [("devcd0", &b""[..]), ("devcd1", b"raw\0data")] {
            std::fs::create_dir(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("data"), bytes).unwrap();
        }
        symlink("devcd0", &link).unwrap();
        dumps.collect(&gpus, &to, true, |_| {});
        assert_eq!(dumps.errors.len(), 1);
        assert_eq!(std::fs::read(&dumps.preserved[0]).unwrap(), b"prior");
        assert_eq!(std::fs::read(&pending).unwrap(), b"1");
        std::fs::write(root.join("devcd0/data"), b"old").unwrap();
        dumps.collect(&gpus, &to, false, |_| {});
        assert!(dumps.saved.is_empty());
        std::fs::remove_file(&link).unwrap();
        symlink("devcd1", &link).unwrap();
        dumps.collect(&gpus, &to, false, |_| {});
        assert_eq!(dumps.saved.as_slice(), std::slice::from_ref(&to));
        assert_eq!(std::fs::read(&to).unwrap(), b"raw\0data");
        assert_eq!(to.metadata().unwrap().permissions().mode() & 0o077, 0);
        std::fs::write(root.join("devcd1/data"), b"later").unwrap();
        assert!(save_dump(&root.join("devcd1/data"), &to).is_err());
        assert_eq!(std::fs::read(to).unwrap(), b"raw\0data");
    }

    #[test]
    fn parses_real_xid_109_31_79_and_119_as_device_lost() {
        let gpus = vec!["0000:01:00".to_owned()];

        let multi = concat!(
            "Dec 10 20:56:30 cachypc kernel: NVRM: Xid (PCI:0000:01:00): 109, pid=3367555, name=jaxe, channel 0x0000000f, errorString CTX SWITCH TIMEOUT, Info 0x4c017\n",
            "Dec 10 20:57:16 cachypc kernel: NVRM: Xid (PCI:0000:01:00): 31, pid=3367555, name=jaxe, intr 00000000. MMU Fault: ENGINE GRAPHICS GPC2 UNRECOGNIZED_CLIENT faulted @ 0x1813f2_00000008. Fault is of type UNRECOGNIZED_FAULT UNRECOGNIZED_ACCESS_TYPE\n",
        );
        let report = parse_kernel(multi, Some(3367555), &gpus);
        assert!(!report.reset);
        assert_eq!(report.xids.len(), 2);
        assert_eq!(report.xids[0].number, 109);
        assert_eq!(report.xids[0].pci.as_deref(), Some("0000:01:00"));
        assert_eq!(report.xids[0].pid, Some(3367555));
        assert_eq!(report.xids[0].channel.as_deref(), Some("0x0000000f"));
        assert_eq!(report.xids[0].error.as_deref(), Some("CTX SWITCH TIMEOUT"));
        assert_eq!(report.xids[0].info.as_deref(), Some("0x4c017"));
        assert_eq!(report.xids[0].timestamp.as_deref(), Some("Dec 10 20:56:30"));
        assert_eq!(
            report.xids[0].to_string(),
            "Dec 10 20:56:30: NVIDIA Xid 109 (0000:01:00), pid 3367555, channel 0x0000000f, CTX SWITCH TIMEOUT, Info 0x4c017"
        );
        assert_eq!(report.xids[1].number, 31);
        assert!(
            report.xids[1]
                .error
                .as_deref()
                .is_some_and(|err| err.starts_with("MMU Fault: ENGINE GRAPHICS"))
        );
        assert_eq!(outcome(Exit::Code(1), false, false, &report, None), Outcome::DeviceLost);

        let xid79 = "Dec 10 21:00:00 kernel: NVRM: Xid (PCI:0000:01:00): 79, GPU has fallen off the bus.\n";
        let report79 = parse_kernel(xid79, Some(3367555), &gpus);
        assert_eq!(report79.xids.len(), 1);
        assert_eq!(report79.xids[0].number, 79);
        assert_eq!(report79.xids[0].timestamp.as_deref(), Some("Dec 10 21:00:00"));
        assert_eq!(report79.xids[0].error.as_deref(), Some("GPU has fallen off the bus"));
        assert_eq!(outcome(Exit::Code(0), false, false, &report79, None), Outcome::DeviceLost);

        let xid119 = "Dec 10 21:01:00 cachypc kernel: NVRM: Xid (PCI:0000:01:00): 119, pid=5742, name=python, Timeout after 45s of waiting for RPC response from GPU0 GSP!\n";
        let report119 = parse_kernel(xid119, Some(3367555), &gpus);
        assert_eq!(report119.xids.len(), 1);
        assert_eq!(report119.xids[0].number, 119);
        assert_eq!(
            report119.xids[0].error.as_deref(),
            Some("Timeout after 45s of waiting for RPC response from GPU0 GSP!")
        );
        assert_eq!(outcome(Exit::Code(1), false, false, &report119, None), Outcome::DeviceLost);
    }

    #[test]
    fn nonfatal_xids_channel_spellings_and_amd_resets_behave_as_expected() {
        let gpus = vec!["0000:03:00".to_owned()];

        let nonfatal = parse_kernel(
            "Dec 10 20:00:00 cachypc kernel: NVRM: Xid (0000:03:00): 45, pid=1234, Channel 00000001\n",
            Some(1234),
            &gpus,
        );
        assert_eq!(nonfatal.xids.len(), 1);
        assert_eq!(nonfatal.xids[0].number, 45);
        assert_eq!(nonfatal.xids[0].pci.as_deref(), Some("0000:03:00"));
        assert_eq!(nonfatal.xids[0].channel.as_deref(), Some("00000001"));
        assert_eq!(outcome(Exit::Code(1), false, false, &nonfatal, None), Outcome::Failed);

        let ch_short = parse_xid("NVRM: Xid (PCI:0000:01:00): 31, pid=1, Ch 0000000e").unwrap();
        assert_eq!(ch_short.channel.as_deref(), Some("0000000e"));

        let clean = parse_kernel("Dec 10 20:00:00 cachypc kernel: clean kernel log\n", Some(1234), &gpus);
        assert!(clean.xids.is_empty());
        assert_eq!(outcome(Exit::Code(1), false, false, &clean, None), Outcome::Failed);

        let amd_reset = parse_kernel("amdgpu: GPU reset\n", Some(1234), &gpus);
        assert!(amd_reset.reset);
        assert_eq!(outcome(Exit::Code(1), false, false, &amd_reset, None), Outcome::DeviceLost);

        let amd_ring = parse_kernel("amdgpu: ring gfx timeout\n", Some(1234), &gpus);
        assert!(amd_ring.reset);
        assert_eq!(outcome(Exit::Code(1), false, false, &amd_ring, None), Outcome::DeviceLost);
    }

    #[test]
    fn nvidia_channel_faults_mark_device_loss_only_for_the_titles_process_and_card() {
        let gpus = vec!["0000:01:00".to_owned()];
        for number in [13, 43, 45] {
            for (pci, pid, attributed) in [
                ("0000:01:00", "3367555", true),
                ("0000:01:00", "9999", false),
                ("0000:02:00", "3367555", false),
                ("0000:01:00", "'<unknown>'", false),
            ] {
                let line = format!(
                    "Dec 12 20:00:00 host kernel: NVRM: Xid (PCI:{pci}): {number}, pid={pid}, name=jaxe, channel 0x00000001\n"
                );

                let report = parse_kernel(&line, Some(3367555), &gpus);
                let actual = outcome(Exit::Code(0), false, false, &report, None);

                if pid == "'<unknown>'" {
                    assert_eq!(report.xids.len(), 1);
                    assert!(report.xids[0].to_string().contains("unattributed"));
                } else if !attributed {
                    assert!(report.xids.is_empty());
                }
                let expected = if attributed && number != 45 {
                    Outcome::DeviceLost
                } else {
                    Outcome::Exited
                };
                assert_eq!(actual, expected, "Xid {number}, PCI {pci}, PID {pid}");
            }
        }
        let other = parse_kernel("NVRM: Xid (0000:02:00): 79, GPU has fallen off the bus.", Some(3367555), &gpus);
        assert!(other.xids.is_empty());
    }

    // From a 7700 XT run with resizable BAR off: no reset, only refused submissions.
    const REFUSED: &str = concat!(
        "Dec 13 23:05:34 cachyos-x8664 kernel: amdgpu 0000:09:00.0: [drm] *ERROR* Not enough memory for command submission!\n",
        "Dec 13 23:05:34 cachyos-x8664 kernel: amdgpu 0000:09:00.0: [drm] *ERROR* amdgpu_vm_validate() failed.\n",
    );

    #[test]
    fn refused_submissions_on_the_titles_card_mark_out_of_memory_but_not_device_loss() {
        let ours = parse_kernel(REFUSED, Some(17779), &["0000:09:00".to_owned()]);
        assert!(ours.out_of_memory && !ours.reset);
        // The refusal alone does not turn a clean exit into a loss; the title says when it lost the device.
        assert_eq!(outcome(Exit::Code(0), false, false, &ours, None), Outcome::Exited);

        let other_card = parse_kernel(REFUSED, Some(17779), &["0000:03:00".to_owned()]);
        assert!(!other_card.out_of_memory);

        let no_cards_known = parse_kernel(REFUSED, Some(17779), &[]);
        assert!(no_cards_known.out_of_memory);

        let clean = parse_kernel("Dec 13 23:05:34 host kernel: amdgpu 0000:09:00.0: [drm] fine\n", None, &[]);
        assert!(!clean.out_of_memory);
    }

    #[test]
    fn a_device_loss_with_a_full_ram_side_names_its_cause() {
        let refused = parse_kernel(REFUSED, None, &[]);
        let quiet = KernelReport::default();
        let lost = Outcome::DeviceLost;
        let said_full = format!("VK_ERROR_DEVICE_LOST in vkQueueSubmit2: {} (7949 of 7949 MB)", jaxe_gpu::d3d12x::RAM_SIDE_FULL);

        assert_eq!(cause(lost, &refused, &[], true), Some(Cause::GpuMemoryRebarOff));
        assert_eq!(cause(lost, &refused, &[], false), Some(Cause::GpuMemory));
        // The title's own word stands in for a kernel log that could not be read.
        assert_eq!(cause(lost, &quiet, &[said_full.as_str()], true), Some(Cause::GpuMemoryRebarOff));
        assert_eq!(cause(lost, &quiet, &["VK_ERROR_DEVICE_LOST in vkQueueSubmit2"], true), None);
        assert_eq!(cause(Outcome::Exited, &refused, &[], true), None);
    }

    #[test]
    fn a_last_run_from_before_causes_still_reads() {
        let old = r#"{"started":"2026-12-13T23:05:22+0000","profile":null,"exit_code":1,"outcome":"device_lost","log":"/x.log"}"#;
        let last: Last = serde_json::from_str(old).unwrap();
        assert_eq!(last.cause, None);
        let new = old.replace(r#""log""#, r#""cause":"gpu_memory","log""#);
        assert_eq!(serde_json::from_str::<Last>(&new).unwrap().cause, Some(Cause::GpuMemory));
    }

    #[test]
    fn xid_optional_fields_parse() {
        let parsed = parse_xid("NVRM: Xid 79").unwrap();
        assert_eq!(parsed.number, 79);
        assert_eq!(parsed.pci, None);
        assert_eq!(parsed.pid, None);
        assert_eq!(parsed.channel, None);
        assert_eq!(parsed.error, None);
        assert_eq!(parsed.info, None);
        assert_eq!(parsed.timestamp, None);
        assert_eq!(parsed.to_string(), "NVIDIA Xid 79");
    }
}
