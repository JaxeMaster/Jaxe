//! The shader archive (`.jaxeshaders`): the translated shaders of the cache in one file, for the same title, engine,
//! graphics card and driver. `JaxeShaderTransfer` in `jaxe.ps1` reads and writes the same bytes.
//!
//! The file: `JaxeShaders1`, a line with the tag, and for each shader its length, its name of 64 digits, its bytes and
//! a SHA-256 of both; then a length of 0 and the number of shaders. Numbers are 32 bits, the low byte first.

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::ctx::Ctx;
use crate::files;
use crate::text;
use crate::title;
use crate::transfer::{Way, new_name, way};
use crate::ui::{Done, Kind, Stop, Ui};

const LARGEST_SHADER: u64 = 32 << 20;
const SMALLEST_SHADER: u64 = 44;
const MOST_SHADERS: u32 = 2_000_000;
const LARGEST_ARCHIVE: u64 = 64 << 30;

/// `Invoke-PortableTransfer -Shaders`.
pub(super) fn transfer(ctx: &Ctx, ui: &dyn Ui) -> Done {
    let label = text!("tool.Shader Archive");
    let about = text!("tooldesc.Shader Archive");
    let way = way(ui, &label, about, ("Shader Archive", &["jaxeshaders"]))?;
    ui.step(label.clone(), None);
    let tag = tag(ctx)?;
    let shaders = ctx.install.cache(&ctx.settings()).join("shaders");
    let count = match way {
        Way::Out(file) => write(&shaders, &file, &tag, ui),
        Way::In(file) => read(&shaders, &file, &tag, ui),
    }?;
    ui.say(Kind::Info, vec![text!("shaders.archived", label, &count)]);
    Ok(())
}

/// What an archive is for: the title, the graphics card, its driver and the engine.
pub fn tag(ctx: &Ctx) -> Done<String> {
    let title = title::current(&ctx.install, &ctx.settings()).map(|(_, title)| title.id);
    let title = title.unwrap_or_default();
    let hardware = ctx.machine.get();
    if title.is_empty() || hardware.gpu.is_empty() || hardware.driver.is_empty() {
        return Err(text!("shaders.unknownPc").into());
    }
    let engine = files::sha256(&ctx.install.engine())?;
    Ok([&title, &hardware.gpu, &hardware.driver, &engine]
        .map(String::as_str)
        .join("|"))
}

fn invalid() -> Stop {
    text!("shaders.badArchive").into()
}

fn check(is_right: bool) -> Done {
    is_right.then_some(()).ok_or_else(invalid)
}

fn header(tag: &str) -> Done<Vec<u8>> {
    check((1..1024).contains(&tag.encode_utf16().count()))?;
    Ok(format!("JaxeShaders1\n{tag}\n").into_bytes())
}

/// Whether these are the bytes of a translated shader, and not of something else in the folder.
fn is_translated(bytes: &[u8]) -> bool {
    let number = |at: usize| {
        let four = bytes.get(at..at + 4)?;
        Some(u32::from_le_bytes(four.try_into().ok()?))
    };
    bytes.len() as u64 >= SMALLEST_SHADER
        && bytes.starts_with(b"VSH1")
        && bytes[12..].starts_with(b"DXBC")
        && number(8).is_some_and(|size| size as usize <= bytes.len() - 12)
}

fn is_key(name: &[u8]) -> bool {
    let is_digit = |b: &u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    name.len() == 64 && name.iter().all(is_digit)
}

fn hash(key: &[u8], shader: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(key);
    hash.update(shader);
    hash.finalize().into()
}

/// Puts the shaders of the folder into a new file and returns how many. The file gets its name when it is complete.
pub fn write(folder: &Path, file: &Path, tag: &str, ui: &dyn Ui) -> Done<u32> {
    let header = header(tag)?;
    check(!files::is_link(folder))?;
    let mut part = file.as_os_str().to_owned();
    part.push(format!(".{}.partial", new_name()));
    let part = PathBuf::from(part);
    let result = (|| {
        let mut out = BufWriter::new(File::create_new(&part)?);
        out.write_all(&header)?;
        let count = write_shaders(folder, &mut out, ui)?;
        check(count > 0)?;
        out.write_all(&0i32.to_le_bytes())?;
        out.write_all(&count.to_le_bytes())?;
        out.into_inner()
            .map_err(io::IntoInnerError::into_error)?
            .sync_all()?;
        files::move_new(&part, file)?;
        Ok(count)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

fn write_shaders(folder: &Path, out: &mut impl Write, ui: &dyn Ui) -> Done<u32> {
    let (mut count, mut size) = (0, 0);
    for number in 0..=255u8 {
        ui.step(
            text!("tool.Shader Archive"),
            Some(f64::from(number) / 256.0),
        );
        let prefix = format!("{number:02x}");
        let folder = folder.join(&prefix);
        if !folder.is_dir() {
            continue;
        }
        check(!files::is_link(&folder))?;
        for entry in fs::read_dir(&folder)? {
            ui.check()?;
            let entry = entry?;
            let key = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if !is_key(key.as_bytes()) {
                continue;
            }
            let meta = entry.metadata()?;
            check(!meta.is_symlink())?;
            if !meta.is_file() || meta.len() > LARGEST_SHADER {
                continue;
            }
            let shader = fs::read(entry.path())?;
            if !is_translated(&shader) {
                continue;
            }
            out.write_all(&(shader.len() as i32).to_le_bytes())?;
            out.write_all(key.as_bytes())?;
            out.write_all(&shader)?;
            out.write_all(&hash(key.as_bytes(), &shader))?;
            count += 1;
            size += shader.len() as u64;
            check(count <= MOST_SHADERS && size < LARGEST_ARCHIVE)?;
        }
    }
    Ok(count)
}

/// Adds the shaders that the folder does not have yet and returns how many. The whole file is checked before the first
/// one is written, and a shader that is there is never replaced.
pub fn read(folder: &Path, file: &Path, tag: &str, ui: &dyn Ui) -> Done<u32> {
    let header = header(tag)?;
    let mut input = BufReader::new(open_alone(file)?);
    let size = input.get_ref().metadata()?.len();
    check(size < LARGEST_ARCHIVE + 8)?;
    let mut start = vec![0; header.len()];
    fill(&mut input, &mut start)?;
    check(start == header)?;
    let mut archive = Archive {
        input,
        start: header.len() as u64,
        size,
    };
    archive.each(ui, 0.0, |_, _| Ok(()))?;
    fs::create_dir_all(folder)?;
    check(!files::is_link(folder))?;
    let mut added = 0;
    archive.each(ui, 0.5, |key, shader| {
        let (prefix, name) = key.split_at(2);
        let folder = folder.join(prefix);
        fs::create_dir_all(&folder)?;
        check(!files::is_link(&folder))?;
        if add(&folder.join(name), shader)? {
            added += 1;
        }
        Ok(())
    })?;
    Ok(added)
}

/// Opened so that nobody can change it between the check and the reading.
fn open_alone(file: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    options.open(file)
}

/// Fills the buffer; a file that ends before is not a whole archive.
fn fill(input: &mut impl Read, buffer: &mut [u8]) -> Done {
    input.read_exact(buffer).map_err(|e| match e.kind() {
        ErrorKind::UnexpectedEof => invalid(),
        _ => e.into(),
    })
}

struct Archive {
    input: BufReader<File>,
    /// Where the first shader begins.
    start: u64,
    size: u64,
}

impl Archive {
    fn number(&mut self) -> Done<i32> {
        let mut bytes = [0; 4];
        fill(&mut self.input, &mut bytes)?;
        Ok(i32::from_le_bytes(bytes))
    }

    /// Checks every shader and hands it on. `begin`: where this half of the progress starts.
    fn each(&mut self, ui: &dyn Ui, begin: f64, mut take: impl FnMut(&str, &[u8]) -> Done) -> Done {
        let mut at = self.input.seek(SeekFrom::Start(self.start))?;
        let mut shader = vec![];
        let mut count = 0;
        let mut told = -1;
        loop {
            let length = self.number()?;
            at += 4;
            if length == 0 {
                break;
            }
            ui.check()?;
            let length = u64::try_from(length).map_err(|_| invalid())?;
            check((SMALLEST_SHADER..=LARGEST_SHADER).contains(&length))?;
            count += 1;
            check(count <= MOST_SHADERS as i32)?;
            let mut key = [0; 64];
            fill(&mut self.input, &mut key)?;
            check(is_key(&key))?;
            shader.resize(length as usize, 0);
            fill(&mut self.input, &mut shader)?;
            let mut sum = [0; 32];
            fill(&mut self.input, &mut sum)?;
            check(is_translated(&shader) && sum == hash(&key, &shader))?;
            take(&String::from_utf8_lossy(&key), &shader)?;
            at += 64 + length + 32;
            let percent = (at * 100 / self.size.max(1)) as i32;
            if percent != told {
                told = percent;
                let part = begin + f64::from(percent) / 200.0;
                ui.step(text!("tool.Shader Archive"), Some(part));
            }
        }
        let is_end = self.number()? == count && at + 4 == self.size;
        check(count > 0 && is_end)
    }
}

/// Writes a shader that is not there yet, whole or not at all. False when there is one.
fn add(path: &Path, shader: &[u8]) -> io::Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    let mut part = path.as_os_str().to_owned();
    part.push(format!(".{}.partial", new_name()));
    let part = PathBuf::from(part);
    // Not `write_new`: waiting for the drive after each of 100,000 shaders would take minutes.
    let result = fs::write(&part, shader).and_then(|()| files::move_new(&part, path));
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    match result {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(false),
        other => other.map(|()| true),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::hardware::Hardware;
    use crate::testing::{self, Test};
    use crate::ui::Script;

    const TAG: &str = "1A2B3C4D|Sample GPU|32.0.1|ABC";

    fn shader(fill: u8, size: usize) -> Vec<u8> {
        let mut bytes = vec![fill; size];
        bytes[..4].copy_from_slice(b"VSH1");
        bytes[8..12].copy_from_slice(&(size as u32 - 12).to_le_bytes());
        bytes[12..16].copy_from_slice(b"DXBC");
        bytes
    }

    /// A cache with two shaders and other things, and an archive of it.
    fn archive(name: &str) -> (Test, PathBuf, PathBuf) {
        let t = testing::ctx(name);
        let name = |c: &str| c.repeat(62);
        t.file(&format!("cache/00/{}", name("a")), shader(1, 44));
        t.file(&format!("cache/ff/{}", name("0")), shader(2, 5000));
        t.file(&format!("cache/ff/{}", name("1")), vec![0; 100]);
        t.file("cache/ff/notes.txt", "mine");
        t.file(&format!("cache/list/{}", name("a")), shader(3, 44));
        let (cache, file) = (t.dir().join("cache"), t.dir().join("mine.jaxeshaders"));
        assert_eq!(write(&cache, &file, TAG, &Script::default()), Ok(2));
        (t, cache, file)
    }

    fn files_in(folder: &Path) -> usize {
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        entries
            .map(|e| match e.path().is_dir() {
                true => files_in(&e.path()),
                false => 1,
            })
            .sum()
    }

    #[test]
    fn an_archive_names_the_title_the_card_its_driver_and_the_engine_in_this_order() {
        let t = testing::ctx("archive-tag");
        let config = "<Executable Name=\"Game.exe\"/><TitleId>1A2B3C4D</TitleId>";
        t.file("game/MicrosoftGame.Config", config);
        t.file("jaxe/bin/jaxe.exe", "abc");
        t.file(
            &format!("local/jaxe/cache/shaders/00/{}", "a".repeat(62)),
            shader(1, 44),
        );
        let game = t.dir().join("game");
        t.ctx
            .change(&[("GameDir", game.to_str().unwrap())])
            .unwrap();
        let hardware = |gpu: &str, driver: &str| Hardware {
            gpu: gpu.to_owned(),
            driver: driver.to_owned(),
            ..Hardware::default()
        };
        let export = |name: &str| {
            let ui = Script::answering(&[Some(0)]);
            let file = t.dir().join(name);
            ui.files.lock().unwrap().push(file.clone());
            transfer(&t, &ui).map(|()| fs::read(file).unwrap())
        };
        for unknown in [hardware("", "32.0.1"), hardware("Sample GPU", "")] {
            t.machine.set(unknown);
            assert_eq!(export("x"), Err(text!("shaders.unknownPc").into()));
        }
        t.machine.set(hardware("Sample GPU", "32.0.1"));
        let header = "JaxeShaders1\n1A2B3C4D|Sample GPU|32.0.1|\
                      BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD\n";
        assert!(export("mine").unwrap().starts_with(header.as_bytes()));
    }

    #[test]
    fn missing_shaders_come_back_and_those_there_are_not_replaced() {
        let (t, cache, file) = archive("archive");
        let new = t.dir().join("new");
        let own = t.file(&format!("new/00/{}", "a".repeat(62)), "the player's own");
        assert_eq!(read(&new, &file, TAG, &Script::default()), Ok(1));
        assert_eq!(fs::read_to_string(own).unwrap(), "the player's own");
        let path = format!("ff/{}", "0".repeat(62));
        assert_eq!(
            fs::read(new.join(&path)).unwrap(),
            fs::read(cache.join(&path)).unwrap()
        );
        assert_eq!(read(&new, &file, TAG, &Script::default()), Ok(0));
        assert_eq!(files_in(&new), 2);
    }

    #[test]
    fn an_archive_of_another_pc_or_with_one_wrong_byte_adds_nothing() {
        let (t, _, file) = archive("archive-bad");
        let new = t.dir().join("new");
        let bad = || Err(invalid());
        assert_eq!(read(&new, &file, "another", &Script::default()), bad());
        let good = fs::read(&file).unwrap();
        // The header, a length, a name, a shader, a hash, the end, and a cut or longer file.
        let start = 13 + TAG.len() + 1;
        for at in [
            0,
            20,
            start,
            start + 10,
            start + 100,
            start + 130,
            good.len() - 6,
            good.len() - 1,
        ] {
            let mut bytes = good.clone();
            bytes[at] ^= 1;
            fs::write(&file, bytes).unwrap();
            assert_eq!(read(&new, &file, TAG, &Script::default()), bad(), "{at}");
        }
        for bytes in [
            &good[..good.len() - 4],
            &good[..200],
            &[&good[..], &[0]].concat(),
            &[],
        ] {
            fs::write(&file, bytes).unwrap();
            assert_eq!(read(&new, &file, TAG, &Script::default()), bad());
        }
        assert_eq!(files_in(&new), 0);
    }

    #[test]
    fn a_name_that_leads_out_of_the_cache_is_refused() {
        let t = testing::ctx("archive-path");
        let shader = shader(1, 44);
        for key in [
            "../".repeat(21) + "a",
            "A".repeat(64),
            "00/../../".to_owned() + &"a".repeat(55),
        ] {
            let mut bytes = header(TAG).unwrap();
            bytes.extend(44i32.to_le_bytes());
            bytes.extend(key.as_bytes());
            bytes.extend(&shader);
            bytes.extend(hash(key.as_bytes(), &shader));
            bytes.extend([0i32.to_le_bytes(), 1i32.to_le_bytes()].concat());
            let file = t.file("odd.jaxeshaders", bytes);
            let new = t.dir().join("new");
            assert_eq!(read(&new, &file, TAG, &Script::default()), Err(invalid()));
            assert_eq!(files_in(&new), 0);
        }
    }

    #[test]
    fn an_export_leaves_no_file_when_it_is_stopped_or_has_nothing() {
        let (t, cache, file) = archive("archive-stop");
        let other = t.dir().join("other.jaxeshaders");
        let ui = Script::default();
        ui.stop.store(true, Ordering::Relaxed);
        assert_eq!(write(&cache, &other, TAG, &ui), Err(Stop::Cancelled));
        let empty = t.dir().join("empty");
        assert_eq!(
            write(&empty, &other, TAG, &Script::default()),
            Err(invalid())
        );
        let before = fs::read(&file).unwrap();
        assert!(write(&cache, &file, TAG, &Script::default()).is_err());
        assert_eq!(fs::read(&file).unwrap(), before);
        let left = fs::read_dir(t.dir()).unwrap().flatten();
        let partial = |e: &fs::DirEntry| e.file_name().to_string_lossy().contains("shaders");
        assert_eq!(left.filter(partial).count(), 1);
    }

    #[test]
    fn a_shader_that_cannot_be_written_leaves_no_half_of_one() {
        let (t, _, file) = archive("archive-half");
        t.file("new/ff", "a file in the way");
        let new = t.dir().join("new");
        assert!(read(&new, &file, TAG, &Script::default()).is_err());
        assert_eq!(files_in(&new), 2);
        fs::remove_file(new.join("ff")).unwrap();
        assert_eq!(read(&new, &file, TAG, &Script::default()), Ok(1));
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_folder_is_not_written_through() {
        let (t, _, file) = archive("archive-link");
        let other = t.dir().join("elsewhere");
        fs::create_dir_all(&other).unwrap();
        fs::create_dir_all(t.dir().join("new")).unwrap();
        std::os::unix::fs::symlink(&other, t.dir().join("new/00")).unwrap();
        let end = read(&t.dir().join("new"), &file, TAG, &Script::default());
        assert_eq!(end, Err(invalid()));
        assert_eq!(files_in(&other), 0);
    }
}
