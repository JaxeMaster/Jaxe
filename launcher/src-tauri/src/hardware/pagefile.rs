//! The fixed 32 GB page file, `Set-Pagefile32`. Windows only lets an administrator set it: PowerShell does, started
//! with Windows' own question, and with the script `jaxe.ps1` uses. `encoded` is after `pcsetup.rs` of the vicity
//! launcher (GPL-3.0-or-later).

use std::time::Duration;

use serde::Serialize;

use super::read;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Question, Stop, Ui};

/// `$want`, in megabytes.
const WANT: u32 = 32768;
const GB: u64 = 1 << 30;
/// How often the wait for the script looks whether the launcher closes.
const LOOK: Duration = Duration::from_millis(100);

/// `Win32_LogicalDisk`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Disk {
    /// `C:`.
    pub id: String,
    pub name: String,
    pub free: Option<u64>,
}

/// `Win32_PageFileSetting`, in megabytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageFile {
    pub name: String,
    pub first: u32,
    pub most: u32,
}

/// What this needs of Windows.
pub trait Pc {
    /// The fixed drives; `None` when they cannot be listed.
    fn disks(&self) -> Option<Vec<Disk>>;
    fn page_files(&self) -> Vec<PageFile>;
    /// `AutomaticManagedPagefile`.
    fn automatic(&self) -> bool;
    /// Starts a script as administrator; `None` when the player said no.
    fn elevated(&self, script: &str) -> Done<Option<Box<dyn Elevated>>>;
}

/// A script that runs as administrator. It cannot be ended from here.
pub trait Elevated {
    /// Its exit code, after waiting for that at most this long.
    fn wait(&mut self, limit: Duration) -> Option<u32>;
}

/// A drive as the dialog lists it.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    id: String,
    /// `C: (Windows)`, `D: Games`.
    name: String,
    free_gb: u64,
    windows: bool,
}

fn is_drive(id: &str) -> bool {
    matches!(id.as_bytes(), [b'A'..=b'Z', b':'])
}

/// `Select-PagefileDrive`: what there is to choose from.
fn choices(disks: Option<Vec<Disk>>, windows: &str) -> Result<Vec<Choice>, Text> {
    let mut list: Vec<_> = disks
        .unwrap_or_default()
        .into_iter()
        .filter(|disk| is_drive(&disk.id))
        .filter_map(|disk| {
            let windows = disk.id.eq_ignore_ascii_case(windows);
            let name = match (windows, disk.name.as_str()) {
                (true, _) => format!("{} (Windows)", disk.id),
                (_, "") => disk.id.clone(),
                (_, name) => format!("{} {name}", disk.id),
            };
            Some(Choice {
                id: disk.id,
                name,
                free_gb: disk.free? / GB,
                windows,
            })
        })
        .collect();
    list.sort_by(|a, b| a.id.cmp(&b.id));
    if list.is_empty() {
        return Err(text!("hardware.noDrives"));
    }
    Ok(list)
}

pub fn drives() -> Result<Vec<Choice>, Stop> {
    let windows = std::env::var("SystemDrive").unwrap_or_default();
    Ok(choices(read::Windows.disks(), &windows)?)
}

pub fn set(drive: &str, ui: &dyn Ui, closing: &dyn Fn() -> bool) -> Done<Option<Text>> {
    set_on(&read::Windows, drive, ui, closing)
}

fn on_drive(files: Vec<PageFile>, drive: &str) -> Option<PageFile> {
    let here = |file: &PageFile| {
        file.name
            .get(..drive.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(drive))
    };
    files.into_iter().find(here)
}

/// Tells how it went. A cancelled job asks nothing any more: its end says it instead.
fn tell(ui: &dyn Ui, kind: Kind, text: Text) -> Done<Option<Text>> {
    if !ui.cancelled() {
        let read = ui.ask(Question {
            kind,
            lines: vec![text.clone()],
            buttons: vec![text!("app.ok")],
        });
        if read.is_some() || !ui.cancelled() {
            return Ok(None);
        }
    }
    match kind {
        Kind::Info => Ok(Some(text)),
        _ => Err(text.into()),
    }
}

/// `Set-Pagefile32`, after the drive was chosen. `closing`: the launcher closes.
pub fn set_on(
    pc: &dyn Pc,
    drive: &str,
    ui: &dyn Ui,
    closing: &dyn Fn() -> bool,
) -> Done<Option<Text>> {
    let warn = |text| tell(ui, Kind::Warning, text);
    // It becomes part of a script.
    if !is_drive(drive) {
        return Ok(None);
    }
    if let Some(now) = on_drive(pc.page_files(), drive).filter(|file| file.first >= WANT)
        && !pc.automatic()
    {
        let text = text!("hardware.pageAlready", drive, &now.first);
        return tell(ui, Kind::Info, text);
    }
    let disks = pc.disks().unwrap_or_default();
    let free = disks.iter().find(|disk| disk.id == drive);
    let Some(free) = free.and_then(|disk| disk.free) else {
        return warn(text!("hardware.pageGone", drive));
    };
    if free / GB < 40 {
        return warn(text!("hardware.pageFull", drive, &(free / GB)));
    }
    ui.step(text!("hardware.pageAsk"), None);
    // The last moment to give up.
    ui.check()?;
    let Some(mut elevated) = pc.elevated(&script(drive))? else {
        return warn(text!("hardware.pageRefused"));
    };
    // `-Wait`: Windows is being changed now, so Cancel ends nothing, and the player hears how it went in any case.
    ui.step(text!("hardware.pageStep"), None);
    let code = loop {
        if let Some(code) = elevated.wait(LOOK) {
            break code;
        }
        if closing() {
            return Err(Stop::Cancelled);
        }
    };
    let now = on_drive(pc.page_files(), drive);
    if code == 0 && now.is_some_and(|file| file.first == WANT && file.most == WANT) {
        tell(ui, Kind::Info, text!("hardware.pageDone", drive))
    } else {
        warn(text!("hardware.pageFailed"))
    }
}

/// The elevated part. It puts automatic management back when the change fails.
fn script(drive: &str) -> String {
    format!(
        r#"$ErrorActionPreference = 'Stop'
$disk = Get-CimInstance Win32_LogicalDisk -Filter "DeviceID = '{drive}' AND DriveType = 3"
if ($disk.FreeSpace -lt 40GB) {{ exit 1 }}
$cs = Get-CimInstance Win32_ComputerSystem
if ($cs.AutomaticManagedPagefile) {{ Set-CimInstance -InputObject $cs -Property @{{ AutomaticManagedPagefile = $false }} }}
try {{
    $pf = Get-CimInstance Win32_PageFileSetting | Where-Object {{ $_.Name -like '{drive}*' }} | Select-Object -First 1
    $sizes = @{{ InitialSize = [uint32]{WANT}; MaximumSize = [uint32]{WANT} }}
    if ($pf) {{
        Set-CimInstance -InputObject $pf -Property $sizes
    }} else {{
        $sizes.Name = '{drive}\pagefile.sys'
        New-CimInstance -ClassName Win32_PageFileSetting -Property $sizes | Out-Null
    }}
}} catch {{
    if ($cs.AutomaticManagedPagefile) {{ Set-CimInstance -InputObject $cs -Property @{{ AutomaticManagedPagefile = $true }} }}
    exit 1
}}"#
    )
}

/// Base64 of the text in UTF-16, as PowerShell's `-EncodedCommand` takes it.
pub fn encoded(text: &str) -> String {
    let bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64(&bytes)
}

pub fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        for i in 0..4 {
            let digit = DIGITS[(bits >> (18 - 6 * i) & 63) as usize];
            out.push(if i <= chunk.len() { digit.into() } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::ui::Script;

    fn disk(id: &str, name: &str, free: Option<u64>) -> Disk {
        Disk {
            id: id.into(),
            name: name.into(),
            free: free.map(|gb| gb * GB + GB / 2),
        }
    }

    #[test]
    fn drives_are_listed_by_letter_with_their_names_and_whole_gigabytes() {
        let disks = vec![
            disk("E:", "", Some(7)),
            disk("D:", "Games", Some(1204)),
            disk("F:", "Locked", None),
            disk("c:", "Not a letter Windows gives", Some(1)),
            disk("C:", "System", Some(212)),
        ];
        let list = choices(Some(disks), "c:").unwrap();
        let shown: Vec<_> = list
            .iter()
            .map(|drive| (drive.name.as_str(), drive.free_gb, drive.windows))
            .collect();
        assert_eq!(
            shown,
            [
                ("C: (Windows)", 212, true),
                ("D: Games", 1204, false),
                ("E:", 7, false)
            ]
        );
    }

    #[test]
    fn without_a_drive_to_choose_the_player_is_told() {
        let nothing = Err(text!("hardware.noDrives"));
        assert_eq!(choices(None, "C:"), nothing);
        assert_eq!(choices(Some(vec![disk("D:", "", None)]), "C:"), nothing);
    }

    #[test]
    fn scripts_are_encoded_as_powershell_reads_them() {
        // [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes('exit 1'))
        assert_eq!(encoded("exit 1"), "ZQB4AGkAdAAgADEA");
        for (bytes, text) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v")] {
            assert_eq!(base64(bytes.as_bytes()), text);
        }
    }

    /// A PC with 100 GB free, whose script takes some looks to finish.
    struct Slow {
        looks: Rc<Cell<u32>>,
        exit: u32,
        file: Rc<RefCell<Vec<PageFile>>>,
        started: Cell<u32>,
        /// Something that happens while the script runs, at this many looks before its end.
        during: Rc<dyn Fn(u32)>,
    }

    impl Slow {
        fn new(exit: u32, during: impl Fn(u32) + 'static) -> Self {
            Self {
                looks: Rc::new(Cell::new(3)),
                exit,
                file: Rc::default(),
                started: Cell::new(0),
                during: Rc::new(during),
            }
        }
    }

    struct Running(
        Rc<Cell<u32>>,
        u32,
        Rc<RefCell<Vec<PageFile>>>,
        Rc<dyn Fn(u32)>,
    );

    impl Elevated for Running {
        fn wait(&mut self, _: Duration) -> Option<u32> {
            let left = self.0.get();
            (self.3)(left);
            if left > 0 {
                self.0.set(left - 1);
                return None;
            }
            if self.1 == 0 {
                self.2.borrow_mut().push(PageFile {
                    name: r"D:\pagefile.sys".into(),
                    first: WANT,
                    most: WANT,
                });
            }
            Some(self.1)
        }
    }

    impl Pc for Slow {
        fn disks(&self) -> Option<Vec<Disk>> {
            Some(vec![disk("D:", "Games", Some(100))])
        }

        fn page_files(&self) -> Vec<PageFile> {
            self.file.borrow().clone()
        }

        fn automatic(&self) -> bool {
            true
        }

        fn elevated(&self, _: &str) -> Done<Option<Box<dyn Elevated>>> {
            self.started.set(self.started.get() + 1);
            let (looks, file) = (self.looks.clone(), self.file.clone());
            Ok(Some(Box::new(Running(
                looks,
                self.exit,
                file,
                self.during.clone(),
            ))))
        }
    }

    /// Asks as the window's job does: once cancelled, no question is answered.
    #[derive(Default)]
    struct Job(Script);

    impl Ui for Job {
        fn step(&self, text: Text, _: Option<f64>) {
            self.0.told.lock().unwrap().push(text.key);
        }

        fn ask(&self, question: Question) -> Option<usize> {
            assert!(!self.cancelled(), "a question that nobody sees");
            self.0.ask(question)
        }

        fn toast(&self, _: &'static str, _: Text) {}

        fn pick(&self, _: crate::ui::Pick) -> Option<std::path::PathBuf> {
            None
        }

        fn cancelled(&self) -> bool {
            self.0.cancelled()
        }
    }

    #[test]
    fn a_cancel_while_windows_changes_does_not_hide_how_it_went() {
        for (exit, expected) in [
            (0, Ok(Some(text!("hardware.pageDone", "D:")))),
            (1, Err(text!("hardware.pageFailed").into())),
        ] {
            let ui = Rc::new(Job::default());
            let job = ui.clone();
            let pc = Slow::new(exit, move |left| {
                job.0.stop.store(left <= 2, Ordering::Relaxed);
            });
            assert_eq!(set_on(&pc, "D:", &*ui, &|| false), expected);
            assert_eq!(pc.looks.get(), 0, "waited to the end");
            assert_eq!(ui.0.told(), ["hardware.pageAsk", "hardware.pageStep"]);
        }
    }

    #[test]
    fn a_cancel_before_windows_asks_changes_nothing() {
        let ui = Job::default();
        ui.0.stop.store(true, Ordering::Relaxed);
        let pc = Slow::new(0, |_| {});
        assert_eq!(set_on(&pc, "D:", &ui, &|| false), Err(Stop::Cancelled));
        assert_eq!(pc.started.get(), 0);
    }

    #[test]
    fn closing_the_launcher_ends_the_wait_and_not_the_script() {
        let ui = Job::default();
        let pc = Slow::new(0, |_| {});
        let looks = pc.looks.clone();
        let closing = || looks.get() < 2;
        assert_eq!(set_on(&pc, "D:", &ui, &closing), Err(Stop::Cancelled));
        assert_eq!((pc.started.get(), pc.looks.get()), (1, 1));
    }
}
