//! An Opus decoder for speech recognition: any Opus packet to mono samples at 16 kHz.
//!
//! The model hears nothing above 8 kHz, so nothing above 8 kHz is computed. The speech layer
//! gives the same samples as the reference decoder at 16 kHz. The music layer is computed at
//! 16 kHz from the start, instead of at 48 kHz, and is as close as the test of the standard
//! asks for.
//!
//! Written after RFC 6716, RFC 8251 and the reference implementation, from which the tables
//! and the arithmetic come. See `LICENSE` next to this file.

// Most loops go through several arrays at once, as in the standard.
#![allow(clippy::needless_range_loop, clippy::too_many_arguments)]

mod bands;
mod celt;
#[rustfmt::skip]
mod celt_tables;
mod filter;
mod four;
mod range;
mod silk;
#[rustfmt::skip]
mod silk_tables;
mod transform;

use celt::Celt;
use range::RangeDecoder;
use silk::Silk;

/// 120 ms, the longest that a packet can be.
pub const MAX_PACKET: usize = 1920;
const MS_2_5: usize = 40;
const MS_5: usize = 80;
const MS_10: usize = 160;
const MS_20: usize = 320;

#[derive(Debug, PartialEq)]
pub struct Invalid;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Speech,
    /// Speech below 8 kHz, and music above it, which is not needed here.
    Hybrid,
    Music,
}

/// What the first byte of a packet says.
#[derive(Clone, Copy)]
struct Kind {
    mode: Mode,
    /// In kHz: how much of the sound the speech layer codes.
    rate: usize,
    /// The last band that the music layer codes.
    bands: usize,
    /// Samples in a frame.
    frame: usize,
    channels: usize,
}

impl Kind {
    fn new(first: u8) -> Self {
        let config = usize::from(first >> 3);
        let (mode, rate, bands, frame) = match config {
            0..12 => {
                let rate = [8, 12, 16][config / 4];
                (
                    Mode::Speech,
                    rate,
                    [13, 17, 17][config / 4],
                    [160, 320, 640, 960][config % 4],
                )
            }
            12..16 => {
                let bands = if config < 14 { 19 } else { 21 };
                (Mode::Hybrid, 16, bands, [160, 320][config % 2])
            }
            _ => {
                let bands = [13, 17, 19, 21][config / 4 - 4];
                (Mode::Music, 16, bands, MS_2_5 << (config % 4))
            }
        };
        let channels = 1 + usize::from(first >> 2 & 1);
        Self {
            mode,
            rate,
            bands,
            frame,
            channels,
        }
    }
}

/// The length of a frame, and the bytes that it takes to say so.
fn frame_length(data: &[u8]) -> Result<(usize, usize), Invalid> {
    match *data {
        [first @ ..252, ..] => Ok((usize::from(first), 1)),
        [first, second, ..] => Ok((usize::from(second) * 4 + usize::from(first), 2)),
        _ => Err(Invalid),
    }
}

/// Where the frames of a packet are.
struct Frames {
    kind: Kind,
    count: usize,
    lengths: [usize; 48],
    start: usize,
    /// Where the packet ends, which matters if another one follows in the same data.
    end: usize,
}

impl Frames {
    /// `followed`: more data follows, so that the packet says how long its last frame is.
    fn find(packet: &[u8], followed: bool) -> Result<Self, Invalid> {
        let (&first, mut rest) = packet.split_first().ok_or(Invalid)?;
        let kind = Kind::new(first);
        let mut lengths = [0; 48];
        let mut count = [1, 2, 2, 0][usize::from(first & 3)];
        let mut equal = first & 3 != 2;
        let mut padding = 0;
        if count == 0 {
            let (&header, next) = rest.split_first().ok_or(Invalid)?;
            rest = next;
            count = usize::from(header & 0x3f);
            if count == 0 || count * kind.frame > MAX_PACKET {
                return Err(Invalid);
            }
            equal = header & 0x80 == 0;
            let mut more = header & 0x40 != 0;
            while more {
                let (&size, next) = rest.split_first().ok_or(Invalid)?;
                rest = next;
                padding += usize::from(size.min(254));
                more = size == 255;
            }
        }
        // Frames of equal length need one length, and only if it is not clear from the rest.
        let given = match (equal, followed) {
            (true, false) => 0,
            (true, true) => 1,
            (false, _) => count - 1 + usize::from(followed),
        };
        for length in &mut lengths[..given] {
            let used;
            (*length, used) = frame_length(rest)?;
            rest = &rest[used..];
        }
        let left = rest.len().checked_sub(padding).ok_or(Invalid)?;
        if equal {
            if !followed && !left.is_multiple_of(count) {
                return Err(Invalid);
            }
            let length = if followed { lengths[0] } else { left / count };
            lengths[..count].fill(length);
        } else if !followed {
            let others = lengths[..given].iter().sum();
            lengths[given] = left.checked_sub(others).ok_or(Invalid)?;
        }
        let total: usize = lengths[..count].iter().sum();
        if total > left || lengths[..count].iter().any(|&length| length > 1275) {
            return Err(Invalid);
        }
        let start = packet.len() - rest.len();
        Ok(Self {
            kind,
            count,
            lengths,
            start,
            end: start + total + padding,
        })
    }
}

/// Decodes the packets of a file with up to 255 channels, which are mixed into one.
///
/// More than two channels are several Opus streams, one after the other in every packet.
pub struct Mixer {
    /// The decoder of each stream, and how much of the mix is made of it.
    streams: Vec<(Decoder, f32)>,
    /// Samples at the start of the file that are not part of the sound.
    pub delay: usize,
}

impl Mixer {
    /// `head`: the identification header of the file, as Ogg, Matroska and MP4 store it.
    pub fn new(head: &[u8]) -> Result<Self, Invalid> {
        let Some(head) = head.strip_prefix(b"OpusHead") else {
            // Some containers have no header. Then there is only one stream.
            return Ok(Self {
                streams: vec![(Decoder::new(), 1.0)],
                delay: 0,
            });
        };
        let &[
            version,
            channels,
            a,
            b,
            _,
            _,
            _,
            _,
            c,
            d,
            family,
            ref layout @ ..,
        ] = head
        else {
            return Err(Invalid);
        };
        // MP4 has the same fields in the other byte order, and no version number.
        let number = if version == 0 {
            u16::from_be_bytes
        } else {
            u16::from_le_bytes
        };
        let gain = f32::from(number([c, d]) as i16) / 256.0;
        let gain = 10f32.powf(gain / 20.0);
        let mut parts = vec![0.0; 1];
        if family == 0 {
            parts[0] = gain;
        } else {
            let [streams, coupled, map @ ..] = layout else {
                return Err(Invalid);
            };
            let (streams, coupled) = (usize::from(*streams), usize::from(*coupled));
            let map = map.get(..usize::from(channels)).ok_or(Invalid)?;
            if streams == 0 || coupled > streams {
                return Err(Invalid);
            }
            parts.resize(streams, 0.0);
            for &channel in map.iter().filter(|&&channel| channel != 255) {
                let channel = usize::from(channel);
                let stream = if channel < 2 * coupled {
                    channel / 2
                } else {
                    channel - coupled
                };
                *parts.get_mut(stream).ok_or(Invalid)? += gain / map.len() as f32;
            }
        }
        let streams = parts.into_iter().map(|part| (Decoder::new(), part));
        Ok(Self {
            streams: streams.collect(),
            delay: usize::from(number([a, b])) / 3,
        })
    }

    /// Decodes a packet, and returns the number of samples.
    pub fn decode(
        &mut self,
        mut packet: &[u8],
        out: &mut [f32; MAX_PACKET],
    ) -> Result<usize, Invalid> {
        if let [(decoder, gain)] = &mut self.streams[..] {
            let size = decoder.decode(packet, out)?;
            if *gain != 1.0 {
                out[..size].iter_mut().for_each(|out| *out *= *gain);
            }
            return Ok(size);
        }
        let last = self.streams.len() - 1;
        let mut size = 0;
        out.fill(0.0);
        for (i, (decoder, part)) in self.streams.iter_mut().enumerate() {
            let mut own = [0.0; MAX_PACKET];
            let frames = Frames::find(packet, i < last)?;
            size = decoder.decode_frames(packet, &frames, &mut own);
            packet = &packet[frames.end..];
            for (out, own) in out[..size].iter_mut().zip(&own) {
                *out += own * *part;
            }
        }
        Ok(size)
    }
}

pub struct Decoder {
    kind: Kind,
    before: Option<Mode>,
    /// The frame before ended with a short piece of music, to lead over to the next one.
    led_over: bool,
    silk: Silk,
    celt: Celt,
    /// For the tests: what the reference calls the final range.
    pub last_range: u32,
}

impl Decoder {
    pub fn new() -> Self {
        Self {
            kind: Kind::new(0),
            before: None,
            led_over: false,
            silk: Silk::new(),
            celt: Celt::new(),
            last_range: 0,
        }
    }

    /// Decodes a packet, and returns the number of samples. Nothing changes if it is invalid.
    pub fn decode(&mut self, packet: &[u8], out: &mut [f32; MAX_PACKET]) -> Result<usize, Invalid> {
        let frames = Frames::find(packet, false)?;
        Ok(self.decode_frames(packet, &frames, out))
    }

    fn decode_frames(
        &mut self,
        packet: &[u8],
        frames: &Frames,
        out: &mut [f32; MAX_PACKET],
    ) -> usize {
        self.kind = frames.kind;
        let size = frames.kind.frame;
        let mut start = frames.start;
        for (&length, out) in frames.lengths[..frames.count]
            .iter()
            .zip(out.chunks_mut(size))
        {
            self.frame(&packet[start..start + length], out);
            start += length;
        }
        frames.count * size
    }

    fn frame(&mut self, data: &[u8], out: &mut [f32]) {
        // This is how a silent part is sent.
        if data.len() <= 1 {
            self.last_range = 0;
            for out in out.chunks_mut(MS_20) {
                self.conceal(out);
            }
            return;
        }
        let kind = self.kind;
        let mode = kind.mode;
        let mut lead = [0f32; MS_5];
        let lead_length = out.len().min(MS_5);
        // Without a lead from the encoder, continue the old mode for a moment.
        let mut made_up = match self.before {
            Some(before) if mode == Mode::Music => before != Mode::Music && !self.led_over,
            Some(before) => before == Mode::Music,
            None => false,
        };
        if made_up && mode == Mode::Music {
            self.conceal(&mut lead[..lead_length]);
        }

        let mut range = RangeDecoder::new(data);
        let mut lead_from = None;
        let mut leads_out = false;
        if mode != Mode::Music {
            if self.before == Some(Mode::Music) {
                self.silk.reset();
            }
            let milliseconds = out.len() / 16;
            self.silk
                .start(milliseconds, Some((kind.channels, kind.rate)));
            self.speak(Some(&mut range), out);

            let bits = 8 * data.len() as i32;
            let hybrid = mode == Mode::Hybrid;
            if range.tell() + if hybrid { 37 } else { 17 } <= bits && (!hybrid || range.bit(12)) {
                leads_out = !range.bit(1);
                let size = if hybrid {
                    range.uniform(256) as usize + 2
                } else {
                    data.len() - (range.tell() as usize).div_ceil(8)
                };
                let from = data.len().saturating_sub(size);
                if from as i32 * 8 >= range.tell() {
                    lead_from = Some(from);
                }
            }
        }
        if lead_from.is_some() {
            made_up = false;
        } else {
            leads_out = false;
        }
        if made_up && mode != Mode::Music {
            self.conceal(&mut lead[..lead_length]);
        }

        let mut leads_in = false;
        if let Some(from) = lead_from
            && !leads_out
        {
            self.celt
                .decode(&data[from..], kind.channels, kind.bands, &mut lead);
            leads_in = self.before != Some(Mode::Speech) || self.led_over;
        }

        let mut music = range.range();
        let changed = self.before.is_some_and(|before| before != mode);
        if mode != Mode::Speech {
            if changed && !self.led_over {
                self.celt.reset();
            }
            if mode == Mode::Music {
                music = self.celt.decode(data, kind.channels, kind.bands, out);
            } else {
                self.celt.fade_out(out);
            }
        } else if self.before == Some(Mode::Hybrid) && !(leads_in && self.led_over) {
            self.celt.fade_out(&mut out[..MS_2_5]);
        }

        let window = celt::window();
        if let Some(from) = lead_from
            && leads_out
        {
            self.celt.reset();
            self.celt
                .decode(&data[from..], kind.channels, kind.bands, &mut lead);
            let end = out.len() - MS_2_5;
            for (i, out) in out[end..].iter_mut().enumerate() {
                let share = window[i] * window[i];
                *out += share * (lead[MS_2_5 + i] - *out);
            }
        }
        if leads_in || made_up {
            let whole = out.len() >= MS_5;
            let from = if whole { MS_2_5 } else { 0 };
            out[..from].copy_from_slice(&lead[..from]);
            for (i, out) in out[from..from + MS_2_5].iter_mut().enumerate() {
                let share = window[i] * window[i];
                *out = lead[from + i] + share * (*out - lead[from + i]);
            }
        }
        self.last_range = music;
        self.before = Some(mode);
        self.led_over = leads_out;
    }

    /// Runs the speech layer over `out`.
    fn speak(&mut self, mut range: Option<&mut RangeDecoder>, out: &mut [f32]) {
        let mut done = 0;
        while done < out.len() {
            let mut samples = [0i16; MS_20];
            let size = self.silk.frame(range.as_deref_mut(), &mut samples);
            for (out, &sample) in out[done..].iter_mut().zip(&samples[..size]) {
                *out = f32::from(sample) / 32768.0;
            }
            done += size;
        }
    }

    /// Continues the sound without a packet, for up to 20 ms.
    fn conceal(&mut self, out: &mut [f32]) {
        let mode = match self.before {
            None => return out.fill(0.0),
            Some(_) if self.led_over => Mode::Music,
            Some(mode) => mode,
        };
        if mode == Mode::Music {
            self.celt.conceal(out);
        } else {
            if self.before == Some(Mode::Music) {
                self.silk.reset();
            }
            self.silk
                .start(if out.len() > MS_10 { 20 } else { 10 }, None);
            self.speak(None, out);
            if mode == Mode::Hybrid {
                self.celt.fade_out(out);
            }
        }
        self.before = Some(mode);
        self.led_over = false;
    }
}
