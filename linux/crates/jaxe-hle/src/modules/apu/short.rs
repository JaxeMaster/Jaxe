use super::Voice;
use kodecs_opus::{Decoder, Error};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

const SLOTS: usize = 128;
const PROBES: usize = 8;
const PACKETS: usize = 8;
const MAX_FRAMES: usize = 960;

struct Packet {
    data: Box<[u8]>,
    pcm: Box<[f32]>,
}

pub(super) struct Clip {
    channels: usize,
    packets: Vec<Packet>,
}

#[derive(Default)]
enum Slot {
    #[default]
    Empty,
    Recording(Clip),
    Ready(Rc<Clip>),
}

#[derive(Default)]
pub(super) enum History {
    #[default]
    Start,
    Recording(usize),
    Playing(Rc<Clip>, usize),
    Live,
}

pub(super) struct Clips(Vec<Slot>);

impl Clips {
    pub(super) fn new() -> Self {
        Self((0..SLOTS).map(|_| Slot::Empty).collect())
    }

    pub(super) fn finish(&mut self, history: &mut History) {
        if let History::Recording(i) = std::mem::take(history)
            && let Slot::Recording(clip) = std::mem::take(&mut self.0[i])
        {
            self.0[i] = Slot::Ready(Rc::new(clip));
        }
    }

    fn start(&mut self, channels: usize, data: &[u8]) -> History {
        let mut h = DefaultHasher::new();
        (channels, data).hash(&mut h);
        let first = h.finish() as usize % SLOTS;
        let mut empty = None;
        let mut victim = None;
        for distance in 0..PROBES {
            let i = (first + distance) % SLOTS;
            match &self.0[i] {
                Slot::Ready(clip)
                    if clip.channels == channels && clip.packets[0].data.as_ref() == data =>
                {
                    return History::Playing(clip.clone(), 0);
                }
                Slot::Ready(clip) if victim.is_none() && Rc::strong_count(clip) == 1 => {
                    victim = Some(i);
                }
                Slot::Empty if empty.is_none() => empty = Some(i),
                _ => {}
            }
        }
        let Some(i) = empty.or(victim) else {
            return History::Live;
        };
        self.0[i] = Slot::Recording(Clip {
            channels,
            packets: Vec::with_capacity(PACKETS),
        });
        History::Recording(i)
    }

    pub(super) fn decode(
        &mut self,
        voice: &mut Voice,
        data: &[u8],
        out: &mut [f32],
    ) -> Result<usize, Error> {
        let history = &mut voice.history;
        let frames = out.len() / voice.channels;
        let eligible = frames <= MAX_FRAMES && data.len() <= 1276;
        if matches!(history, History::Start) {
            *history = if eligible {
                self.start(voice.channels, data)
            } else {
                History::Live
            };
        }
        if let History::Playing(clip, pos) = history {
            if let Some(p) = clip.packets.get(*pos)
                && p.pcm.len() == out.len()
                && p.data.as_ref() == data
            {
                out.copy_from_slice(&p.pcm);
                *pos += 1;
                return Ok(frames);
            }
            let clip = clip.clone();
            let count = *pos;
            *history = History::Live;
            restore(&mut voice.decoder, &clip.packets[..count])?;
        }
        let result = voice.decoder.decode_float(data, out);
        if let History::Recording(i) = *history {
            if eligible
                && result.as_ref().is_ok_and(|&n| n == frames)
                && let Slot::Recording(clip) = &mut self.0[i]
                && clip.packets.len() < PACKETS
            {
                clip.packets.push(Packet {
                    data: data.into(),
                    pcm: Box::from(&*out),
                });
            } else {
                self.0[i] = Slot::Empty;
                *history = History::Live;
            }
        }
        result
    }
}

#[inline(never)]
fn restore(decoder: &mut Decoder, packets: &[Packet]) -> Result<(), Error> {
    let mut scratch = [0.; MAX_FRAMES * 2];
    for packet in packets {
        decoder.decode_float(&packet.data, &mut scratch[..packet.pcm.len()])?;
    }
    Ok(())
}
