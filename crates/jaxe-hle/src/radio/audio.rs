//! Streaming decode and shared-mode output. No media URLs, subprocesses,
//! plugin codecs or file access on the game's audio or render threads.
use super::{Lease, SIGNAL, STATION, STOP, display, ordinary};
use jaxe_gpu::overlay::Notice;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use symphonia::core::{
    codecs::audio::AudioDecoder,
    common::Limit,
    formats::{FormatReader, TrackType, probe::Hint},
    io::MediaSourceStream,
    meta::{MetadataOptions, StandardTag},
};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVEFORMATEX, eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};

struct Song {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    id: u32,
    title: String,
    samples: Vec<f32>,
    pos: usize,
    channels: usize,
    rate: u32,
}

// The current WAV reader parses INFO but exposes only external tags.
// Read bounded, word-aligned RIFF chunks up to the start of sample data.
fn wave_info(file: &mut std::fs::File) -> Option<(String, String)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut header = [0; 12];
    file.read_exact(&mut header).ok()?;
    if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" {
        return None;
    }
    let mut artist = String::new();
    let mut title = String::new();
    let mut end = 0;
    for _ in 0..128 {
        let mut chunk = [0; 8];
        file.read_exact(&mut chunk).ok()?;
        let size = u32::from_le_bytes(chunk[4..].try_into().ok()?) as u64;
        let next = file.stream_position().ok()? + size + size % 2;
        if next > 1024 * 1024 || (end != 0 && next > end) {
            break;
        }
        match &chunk[..4] {
            b"data" => break,
            b"LIST" if end == 0 && size >= 4 => {
                let mut form = [0; 4];
                file.read_exact(&mut form).ok()?;
                if &form == b"INFO" {
                    end = next;
                    continue;
                }
            }
            key @ (b"IART" | b"INAM") if end != 0 && size <= 4096 => {
                let mut bytes = vec![0; size as usize];
                file.read_exact(&mut bytes).ok()?;
                let tag = String::from_utf8_lossy(&bytes);
                if key == b"IART" {
                    artist = display(&tag, 40);
                } else {
                    title = display(&tag, 64);
                }
            }
            _ => {}
        }
        if next == end {
            break;
        }
        file.seek(SeekFrom::Start(next)).ok()?;
    }
    Some((artist, title))
}

impl Song {
    fn open(path: &Path) -> Option<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        let mut file = std::fs::File::options()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || !ordinary(&meta) {
            return None;
        }
        let wav = if path.extension()?.eq_ignore_ascii_case("wav") {
            use std::io::Seek;
            let info = wave_info(&mut file);
            file.rewind().ok()?;
            info
        } else {
            None
        };
        let source = MediaSourceStream::new(Box::new(file), Default::default());
        let meta = MetadataOptions::default()
            .limit_visual_bytes(Limit::Maximum(0))
            .limit_tag_bytes(Limit::Maximum(4096));
        let mut format = symphonia::default::get_probe()
            .probe(&Hint::new(), source, Default::default(), meta)
            .ok()?;
        let track = format.default_track(TrackType::Audio)?;
        let id = track.id;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(track.codec_params.as_ref()?.audio()?, &Default::default())
            .ok()?;
        let (mut artist, mut title) = wav.unwrap_or_default();
        if let Some(tags) = format.metadata().current() {
            for tag in &tags.media.tags {
                match &tag.std {
                    Some(StandardTag::Artist(s)) => artist = display(s, 40),
                    Some(StandardTag::TrackTitle(s)) => title = display(s, 64),
                    _ => {}
                }
            }
        }
        if title.is_empty() {
            title = display(&path.file_stem()?.to_string_lossy(), 64);
        }
        if !artist.is_empty() {
            title = format!("{artist} - {title}");
        }
        let mut song = Self {
            format,
            decoder,
            id,
            title,
            samples: vec![],
            pos: 0,
            channels: 0,
            rate: 0,
        };
        song.refill().then_some(song)
    }

    fn refill(&mut self) -> bool {
        // Bound retries even on a broken container with no usable audio.
        for _ in 0..64 {
            let Ok(Some(packet)) = self.format.next_packet() else {
                return false;
            };
            if packet.track_id != self.id {
                continue;
            }
            let Ok(buf) = self.decoder.decode(&packet) else {
                continue;
            };
            let channels = buf.spec().channels().count();
            let rate = buf.spec().rate();
            if !(1..=2).contains(&channels)
                || !(8000..=192000).contains(&rate)
                || (self.rate != 0 && (rate != self.rate || channels != self.channels))
            {
                return false;
            }
            let count = buf.samples_interleaved();
            if count == 0 {
                continue;
            }
            if count > 2 * 192000 {
                return false;
            }
            self.samples.resize(count, 0.);
            buf.copy_to_slice_interleaved(&mut self.samples);
            self.pos = 0;
            self.rate = rate;
            self.channels = channels;
            return true;
        }
        false
    }

    fn fill(&mut self, out: &mut [f32], gain: f32) -> usize {
        let mut written = 0;
        for frame in out.chunks_exact_mut(2) {
            if self.pos >= self.samples.len() && !self.refill() {
                break;
            }
            for (i, s) in frame.iter_mut().enumerate() {
                let v = self.samples[self.pos + i.min(self.channels - 1)];
                *s = if v.is_finite() {
                    v.clamp(-1., 1.) * gain
                } else {
                    0.
                };
            }
            self.pos += self.channels;
            written += 1;
        }
        written
    }
}

struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    size: u32,
    started: bool,
    buffer: Vec<f32>,
}
impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: all COM calls stay on the worker that opened the stream.
        if self.started {
            let _ = unsafe { self.client.Stop() };
        }
    }
}

impl Output {
    fn open(rate: u32) -> windows::core::Result<Self> {
        let format = WAVEFORMATEX {
            wFormatTag: 3,
            nChannels: 2,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        // SAFETY: COM is initialized; the format describes interleaved stereo
        // float samples. Let the shared engine convert to the endpoint rate.
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                600_000,
                0,
                &format,
                None,
            )?;
            let render = client.GetService()?;
            let size = client.GetBufferSize()?;
            Ok(Self {
                client,
                render,
                size,
                started: false,
                buffer: vec![0.; size as usize * 2],
            })
        }
    }

    /// False after the last queued frames have actually played.
    fn pump(&mut self, song: &mut Song, gain: u8) -> windows::core::Result<bool> {
        // SAFETY: GetCurrentPadding and GetBuffer use frames; every stereo
        // frame copied between GetBuffer and ReleaseBuffer is exactly 8 bytes.
        unsafe {
            let queued = self.client.GetCurrentPadding()?;
            let free = self.size.saturating_sub(queued);
            if free == 0 {
                return Ok(true);
            }
            let count = song.fill(
                &mut self.buffer[..free as usize * 2],
                f32::from(gain) / 100.,
            );
            if count == 0 {
                return Ok(queued != 0);
            }
            let out = self.render.GetBuffer(count as u32)?;
            std::ptr::copy_nonoverlapping(self.buffer.as_ptr().cast::<u8>(), out, count * 8);
            self.render.ReleaseBuffer(count as u32, 0)?;
            if !self.started {
                self.client.Start()?;
                tracing::info!(rate = song.rate, "local radio: audio started");
                self.started = true;
            }
            Ok(true)
        }
    }
}

#[derive(Default)]
struct Playlist {
    index: usize,
    shuffle: bool,
    seed: u32,
}

impl Playlist {
    fn step(&mut self, len: usize, backwards: bool) {
        let step = if backwards {
            len - 1
        } else if self.shuffle && len > 1 {
            self.seed = self.seed.wrapping_mul(1664525).wrapping_add(1013904223);
            1 + self.seed as usize % (len - 1)
        } else {
            1
        };
        self.index = (self.index + step) % len;
    }

    fn open(&mut self, tracks: &[PathBuf], mut active: impl FnMut() -> bool) -> Option<Song> {
        for _ in 0..tracks.len() {
            if STOP.load(Ordering::Acquire) || !active() {
                break;
            }
            if let Some(song) = Song::open(&tracks[self.index]) {
                return Some(song);
            }
            self.index = (self.index + 1) % tracks.len();
        }
        None
    }
}

fn keys() -> u8 {
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_DOWN, VK_END, VK_HOME, VK_MENU, VK_NEXT, VK_PRIOR, VK_UP,
        },
        WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    };
    let mut pid = 0;
    // SAFETY: read only the radio shortcuts while the title is foreground.
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
        if pid != std::process::id() || GetAsyncKeyState(VK_MENU.into()) >= 0 {
            return 0;
        }
        [VK_PRIOR, VK_NEXT, VK_HOME, VK_END, VK_UP, VK_DOWN]
            .iter()
            .enumerate()
            .fold(0, |bits, (i, &k)| {
                bits | (u8::from(GetAsyncKeyState(k.into()) < 0) << i)
            })
    }
}

pub(super) fn run(tracks: Vec<PathBuf>, gain: u8) {
    // SAFETY: dedicated worker with all COM objects dropped by play on return.
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        tracing::warn!("local radio: COM unavailable");
        return;
    }
    play(&tracks, gain);
    unsafe { CoUninitialize() };
}

#[derive(Default)]
struct Banner(Option<(Notice, Instant)>);

impl Banner {
    fn show(&mut self, text: &str) {
        self.0 = Some((Notice::show(text), Instant::now() + Duration::from_secs(2)));
    }

    fn update(&mut self, now: Instant, selected: bool) {
        if !selected || self.0.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.0 = None;
        }
    }
}

fn play(tracks: &[PathBuf], mut gain: u8) {
    let mut lease = Lease {
        signal: 0,
        refreshed: Instant::now(),
    };
    let mut list = Playlist::default();
    let mut tuned = false;
    let mut banner = Banner::default();
    let mut playing: Option<Song> = None;
    let mut output: Option<Output> = None;
    let mut pressed = 0;
    let mut paused = false;
    let mut retry = Instant::now();
    while !STOP.load(Ordering::Acquire) {
        std::thread::park_timeout(Duration::from_millis(if output.is_some() { 8 } else { 40 }));
        let now = Instant::now();
        let selected = lease.selected(now, SIGNAL.load(Ordering::Acquire));
        banner.update(now, selected);
        if !selected {
            if tuned {
                tuned = false;
                tracing::info!("local radio: deselected");
            }
            output = None;
            playing = None;
            pressed = 0;
            continue;
        };
        if !tuned {
            tuned = true;
            output = None;
            playing = None;
            paused = false;
            retry = now;
            tracing::info!("local radio: tuned");
        }
        let held = keys();
        let edge = held & !pressed;
        pressed = held;
        if edge & 3 != 0 {
            list.step(tracks.len(), edge & 1 != 0);
            playing = None;
            output = None;
            retry = now;
            paused = false;
        }
        if edge & 4 != 0 {
            paused = !paused;
        }
        if edge & 8 != 0 {
            list.shuffle = !list.shuffle;
            banner.show(if list.shuffle {
                "Radio shuffle on"
            } else {
                "Radio shuffle off"
            });
        }
        if edge & 48 != 0 {
            gain = if edge & 16 != 0 {
                (gain + 5).min(100)
            } else {
                gain.saturating_sub(5)
            };
            banner.show(&format!("Radio {gain}%"));
        }
        if paused || now < retry {
            output = None;
            continue;
        }
        if playing.is_none() {
            playing = list.open(tracks, || {
                lease.selected(Instant::now(), SIGNAL.load(Ordering::Acquire))
            });
            // Recheck the selection after filesystem and decoder work.
            if playing.is_none() && lease.selected(Instant::now(), SIGNAL.load(Ordering::Acquire)) {
                tracing::warn!("local radio: no decodable tracks");
                retry = Instant::now() + Duration::from_secs(30);
            }
            continue;
        }
        let Some(song) = playing.as_mut() else {
            continue;
        };
        if output.is_none() {
            output = Output::open(song.rate).ok();
            if output.is_none() {
                tracing::warn!("local radio: cannot open audio output");
                retry = now + Duration::from_secs(3);
            } else if lease.selected(Instant::now(), SIGNAL.load(Ordering::Acquire)) {
                banner.show(&format!("{STATION}  /  {}", song.title));
            }
            continue;
        }
        if let Some(stream) = &mut output {
            match stream.pump(song, gain) {
                Ok(true) => {}
                Ok(false) => {
                    list.step(tracks.len(), false);
                    playing = None;
                    output = None;
                }
                Err(_) => {
                    output = None;
                    retry = now + Duration::from_secs(2);
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::radio::tests::Music;

    #[test]
    fn stock_station_and_retune_clear_the_local_banner_before_timeout() {
        let mut banner = Banner::default();
        banner.show("Test / sample");
        let now = Instant::now();
        banner.update(now, true);
        assert!(banner.0.is_some());
        banner.update(now, false);
        assert!(banner.0.is_none());
        banner.show("Test / sample");
        banner.update(Instant::now() + Duration::from_secs(3), true);
        assert!(banner.0.is_none());
    }

    #[test]
    fn corrupt_track_skips_to_mono_pcm_and_stereo_gain_reaches_output() {
        let dir = Music::temp("pcm");
        std::fs::write(dir.0.join("a.mp3"), b"broken file").unwrap();
        let mut list = Playlist::default();
        assert!(list.open(&dir.tracks(), || true).is_none());
        dir.wav("b.wav");
        assert!(list.open(&dir.tracks(), || false).is_none());
        let mut song = list.open(&dir.tracks(), || true).unwrap();
        assert_eq!(song.title, "b");
        assert_eq!(song.rate, 8000);
        assert_eq!(list.index, 1);
        let mut buffer = vec![1.; 16008];
        assert_eq!(song.fill(&mut buffer, 0.5), 8000);
        assert_eq!(&buffer[..4], &[0.25, 0.25, 0., 0.]);
        assert_eq!(song.fill(&mut buffer, 1.), 0);
    }

    #[test]
    fn skip_wraps_and_shuffle_avoids_repeating_the_current_track() {
        let mut list = Playlist::default();
        list.step(4, true);
        assert_eq!(list.index, 3);
        list.step(4, false);
        assert_eq!(list.index, 0);
        list.shuffle = true;
        for _ in 0..32 {
            let from = list.index;
            list.step(4, false);
            assert!(list.index < 4 && list.index != from);
        }
        list.step(1, false);
        assert_eq!(list.index, 0);
    }

    #[test]
    #[ignore = "requires a Windows playback endpoint"]
    fn silent_stream_drains_on_the_default_device() {
        let dir = Music::temp("device");
        dir.wav("silent.wav");
        let mut song = Song::open(&dir.0.join("silent.wav")).unwrap();
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
        let mut stream = Output::open(song.rate).unwrap();
        let start = Instant::now();
        while stream.pump(&mut song, 0).unwrap() {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(start.elapsed() > Duration::from_millis(800));
        drop(stream);
        unsafe { CoUninitialize() };
    }
}

// Run tools/test_local_radio.ps1 to create synthetic tones. No media in Git.
#[test]
#[ignore = "set RADIO_TEST_FILES to the generated test signal directory"]
fn mixed_library_decodes_the_same_stereo_signal_and_drains_in_order() {
    let dir = PathBuf::from(std::env::var_os("RADIO_TEST_FILES").unwrap());
    let tracks = super::tracks(&dir);
    assert_eq!(tracks.len(), 11);
    let mut list = Playlist::default();
    // SAFETY: this test owns a single thread and drops all clients before uninitializing.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
    for (index, path) in tracks.iter().enumerate() {
        let ext = path.extension().unwrap().to_str().unwrap();
        let mut song = list.open(&tracks, || true).unwrap();
        assert_eq!(list.index, index, "skipped {path:?}");
        assert_eq!((song.rate, song.channels), (44100, 2), "{path:?}");
        let mut stereo = vec![0.; 100000];
        let n = song.fill(&mut stereo, 1.);
        assert!((43000..48000).contains(&n), "{path:?} {n}");
        for (channel, hz) in [440_i32, 660].into_iter().enumerate() {
            let samples = stereo[8000..80000].chunks_exact(2);
            let mut last = 0.;
            let mut crossings = 0_i32;
            let mut peak = 0.0_f32;
            for frame in samples {
                let v = frame[channel];
                peak = peak.max(v.abs());
                if last <= 0. && v > 0. {
                    crossings += 1;
                }
                last = v;
            }
            assert!(
                peak > 0.05 && (crossings * 44100 / 36000_i32 - hz).abs() < 5,
                "{path:?} channel {channel}"
            );
        }
        if matches!(ext, "mp3" | "flac" | "ogg" | "wav") {
            assert_eq!(song.title, "Probe - Signal", "{ext}");
        }
        // Confirm actual shared-mode playback including final drain. The
        // generated tones are deliberately quiet at 2% of their input level.
        let mut song = Song::open(path).unwrap();
        let mut stream = Output::open(song.rate).unwrap();
        let start = Instant::now();
        while stream.pump(&mut song, 2).unwrap() {
            assert!(start.elapsed() < Duration::from_secs(5), "{path:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(start.elapsed() > Duration::from_millis(800), "{path:?}");
        eprintln!(
            "{}: {n} stereo frames, drained",
            path.file_name().unwrap().to_string_lossy()
        );
        list.step(tracks.len(), false);
    }
    assert_eq!(list.index, 0);
    unsafe { CoUninitialize() };
}
