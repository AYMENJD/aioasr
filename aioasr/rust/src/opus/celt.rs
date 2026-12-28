//! The music layer of Opus (CELT), RFC 6716, section 4.3, at 16 kHz.
//!
//! The reference decoder always works at 48 kHz, and drops samples at the end to get 16 kHz.
//! Here everything after the bitstream is at 16 kHz: a transform of a third of the size gives
//! every third sample of the big one, and the two filters after it are replaced by ones with
//! the same response. What a packet says about the bands above 8 kHz is read, since the rest
//! depends on it, but no sound is made from it.

use super::bands::{Bands, MAX_BINS, Recursion};
use super::celt_tables::*;
use super::range::RangeDecoder;
use super::transform::Transform;

/// The bands below 8 kHz.
pub const HEARD: usize = 17;
/// 2.5 ms.
pub const SHORT: usize = 40;
const OVERLAP: usize = SHORT;
const LONGEST: usize = 320;
/// Enough for the longest pitch, and for finding it.
const PAST: usize = 720;
const SILENT: f32 = -28.0;

type Levels = [[f32; HEARD]; 2];

pub fn window() -> &'static [f32; SHORT] {
    &WINDOW
}

fn noise(seed: u32) -> u32 {
    seed.wrapping_mul(1664525).wrapping_add(1013904223)
}

/// The filter that sharpens the pitch of a voice or an instrument.
#[derive(Clone, Copy, PartialEq)]
struct Pitch {
    /// In samples at 48 kHz.
    period: usize,
    gain: f32,
    shape: usize,
}

const NO_PITCH: Pitch = Pitch {
    period: 15,
    gain: 0.0,
    shape: 0,
};

impl Pitch {
    /// The taps, and how many samples back the first one is.
    fn taps(&self) -> ([f32; 12], usize) {
        let period = self.period.max(15);
        let (whole, third) = (period / 3, period % 3);
        let (table, back) = if whole > 5 {
            (&PITCH_TAPS, whole + 6)
        } else {
            (&PITCH_TAPS_SHORT, whole + 8)
        };
        (table[self.shape][third].map(|tap| tap * self.gain), back)
    }

    /// Filters `length` samples from `at` on, which start with `before` and fade to `self`.
    fn run(&self, samples: &mut [f32], at: usize, length: usize, before: &Self) {
        if self.gain == 0.0 && before.gain == 0.0 {
            return;
        }
        let mut start = at;
        let end = at + length;
        let (taps, back) = self.taps();
        if self != before {
            let (old, old_back) = before.taps();
            for &share in &WINDOW {
                let share = share * share;
                let now: &[f32; 12] = samples[start - back..].first_chunk().unwrap();
                let then: &[f32; 12] = samples[start - old_back..].first_chunk().unwrap();
                let mut sum = 0.0;
                for i in 0..12 {
                    sum += share * taps[i] * now[i] + (1.0 - share) * old[i] * then[i];
                }
                samples[start] += sum;
                start += 1;
            }
        }
        if self.gain == 0.0 {
            return;
        }
        // As many at once as do not depend on each other.
        if back >= 12 + 8 {
            while start + 8 <= end {
                let past: [f32; 8 + 11] = *samples[start - back..].first_chunk().unwrap();
                let out: &mut [f32; 8] = samples[start..].first_chunk_mut().unwrap();
                for (i, tap) in taps.iter().enumerate() {
                    for (k, out) in out.iter_mut().enumerate() {
                        *out += tap * past[i + k];
                    }
                }
                start += 8;
            }
        }
        for at in start..end {
            let past: &[f32; 12] = samples[at - back..].first_chunk().unwrap();
            let sum: f32 = past.iter().zip(&taps).map(|(a, b)| a * b).sum();
            samples[at] += sum;
        }
    }
}

#[derive(Clone)]
pub struct Celt {
    transform: &'static Transform,
    /// Only used within a frame, and kept to not clear them each time.
    work: Vec<[f32; MAX_BINS]>,
    /// The number of bands that are coded, and are below 8 kHz.
    heard: usize,
    levels: Levels,
    /// The levels of the frame before, and of the one before that.
    last: Levels,
    older: Levels,
    background: Levels,
    seed: u32,
    /// What was played, then the frame, then the start of the next one.
    samples: [f32; PAST + OVERLAP],
    pitch: Pitch,
    old_pitch: Pitch,
    emphasis: [f32; 3],
    /// How long the packets have been missing, in steps of 2.5 ms.
    lost: usize,
    made_up: usize,
    /// Something is left that can be heard after the last frame.
    ringing: bool,
    /// The start of the next frame was made up, and has to be folded first.
    unfolded: bool,
    noise_only: bool,
    voice: Option<Voice>,
}

/// How to continue the sound when packets are missing.
#[derive(Clone)]
struct Voice {
    period: usize,
    filter: [f32; ORDER],
}

const ORDER: usize = 16;

impl Celt {
    pub fn new() -> Self {
        Self {
            transform: Transform::get(),
            work: vec![[0.0; MAX_BINS]; 4],
            heard: HEARD,
            levels: [[0.0; HEARD]; 2],
            last: [[SILENT; HEARD]; 2],
            older: [[SILENT; HEARD]; 2],
            background: [[0.0; HEARD]; 2],
            seed: 0,
            samples: [0.0; PAST + OVERLAP],
            pitch: NO_PITCH,
            old_pitch: NO_PITCH,
            emphasis: [0.0; 3],
            lost: 0,
            made_up: 0,
            ringing: false,
            unfolded: false,
            noise_only: true,
            voice: None,
        }
    }

    pub fn reset(&mut self) {
        let work = std::mem::take(&mut self.work);
        *self = Self {
            work,
            ..Self::new()
        };
    }

    /// Decodes a frame, and returns the state of the range decoder.
    pub fn decode(&mut self, data: &[u8], channels: usize, end: usize, out: &mut [f32]) -> u32 {
        if data.len() <= 1 {
            self.conceal(out);
            return 0;
        }
        if self.lost == 0 {
            self.noise_only = false;
        }
        let size = (out.len() / SHORT).ilog2() as usize;
        let heard = end.min(HEARD);
        self.heard = heard;
        let range = &mut RangeDecoder::new(data);
        if channels == 1 {
            for i in 0..HEARD {
                self.levels[0][i] = self.levels[0][i].max(self.levels[1][i]);
            }
        }

        let bits = 8 * data.len() as i32;
        let silence = match range.tell() {
            tell if tell >= bits => true,
            1 => range.bit(15),
            _ => false,
        };
        if silence {
            range.skip_to(bits);
        }
        let mut pitch = Pitch {
            period: 0,
            ..NO_PITCH
        };
        if range.tell() + 16 <= bits && range.bit(1) {
            let octave = range.uniform(6);
            pitch.period = ((16 << octave) + range.bits(4 + octave) - 1) as usize;
            let gain = range.bits(3);
            if range.tell() + 2 <= bits {
                pitch.shape = range.symbol_bits(&[2, 1, 0], 2) as usize;
            }
            pitch.gain = 0.09375 * (gain + 1) as f32;
        }
        let short = size > 0 && range.tell() + 3 <= bits && range.bit(3);
        let alone = range.tell() + 3 <= bits && range.bit(3);
        if !alone && self.lost > 0 {
            self.be_careful(size, heard);
        }
        self.read_levels(range, channels, end, size, alone);
        let mut bands = Bands::read(range, channels, end, size, short);
        for i in 0..end {
            let fine = bands.fine[i];
            if fine > 0 && range.tell() + channels as i32 * fine <= bits {
                for levels in &mut self.levels[..channels] {
                    let step = (range.bits(fine as u32) as f32 + 0.5) / (1 << fine) as f32 - 0.5;
                    if i < HEARD {
                        levels[i] += step;
                    }
                }
            }
        }

        let mut work = std::mem::take(&mut self.work);
        let (bins, shapes) = work.split_at_mut(2);
        let bins: &mut [[f32; MAX_BINS]; 2] = bins.try_into().unwrap();
        let shapes: &mut [[f32; MAX_BINS]; 2] = shapes.try_into().unwrap();
        bands.decode(range, bins, shapes, &mut self.seed);
        let refill = bands.can_collapse && range.bits(1) == 1;
        let mut left = bits - range.tell();
        for late in [false, true] {
            for i in 0..end {
                if left < channels as i32 {
                    break;
                }
                let fine = bands.fine[i];
                if fine >= 8 || bands.late[i] != late {
                    continue;
                }
                for levels in &mut self.levels[..channels] {
                    let step = (range.bits(1) as f32 - 0.5) / (2 << fine) as f32;
                    if i < HEARD {
                        levels[i] += step;
                    }
                    left -= 1;
                }
            }
        }
        if refill {
            self.refill(&bands, bins, heard);
        }
        if silence {
            for levels in &mut self.levels[..channels] {
                levels.fill(SILENT);
            }
        }

        let sound = if silence {
            None
        } else {
            for (bins, levels) in bins[..channels].iter_mut().zip(&self.levels) {
                scale(bins, &levels[..heard], size);
            }
            let (first, second) = bins.split_at_mut(1);
            if channels == 2 {
                for (a, b) in first[0][..out.len()].iter_mut().zip(&second[0]) {
                    *a = 0.5 * (*a + b);
                }
            }
            Some(&first[0][..out.len()])
        };
        self.synthesize(sound, short, pitch, out.len());
        self.work = work;
        self.play(out);
        self.ringing = true;

        if channels == 1 {
            self.levels[1] = self.levels[0];
        }
        if short {
            for c in 0..2 {
                for i in 0..HEARD {
                    self.last[c][i] = self.last[c][i].min(self.levels[c][i]);
                }
            }
        } else {
            self.older = self.last;
            self.last = self.levels;
        }
        let rise = 0.001 * (self.lost + (1 << size)).min(160) as f32;
        for c in 0..2 {
            for i in 0..HEARD {
                let level = self.background[c][i] + rise;
                self.background[c][i] = level.min(self.levels[c][i]);
            }
            for i in heard..HEARD {
                self.levels[c][i] = 0.0;
                self.last[c][i] = SILENT;
                self.older[c][i] = SILENT;
            }
        }
        self.seed = range.range();
        self.lost = 0;
        self.made_up = 0;
        self.voice = None;
        range.range()
    }

    /// Keeps the levels low after a loss, since the next ones are relative to them.
    fn be_careful(&mut self, size: usize, heard: usize) {
        let missing = (self.lost >> size).min(10) as f32;
        let safety = [1.5, 0.5, 0.0, 0.0][size];
        for c in 0..2 {
            for i in 0..heard {
                let level = &mut self.levels[c][i];
                let (last, older) = (self.last[c][i], self.older[c][i]);
                if *level < last.max(older) {
                    let slope = (last - *level).max(0.5 * (older - *level)).min(2.0);
                    *level = (*level - ((1.0 + missing) * slope).max(0.0)).max(-20.0);
                } else {
                    *level = level.min(last).min(older);
                }
                *level -= safety;
            }
        }
    }

    fn read_levels(
        &mut self,
        range: &mut RangeDecoder,
        channels: usize,
        end: usize,
        size: usize,
        alone: bool,
    ) {
        let (keep, spread) = if alone {
            (0.0, 4915.0 / 32768.0)
        } else {
            const KEEP: [f32; 4] = [29440.0, 26112.0, 21248.0, 16384.0];
            const SPREAD: [f32; 4] = [30147.0, 22282.0, 12124.0, 6554.0];
            (KEEP[size] / 32768.0, SPREAD[size] / 32768.0)
        };
        let model = &ENERGY_MODEL[size][usize::from(alone)];
        let mut below = [0.0f32; 2];
        for i in 0..end {
            for c in 0..channels {
                let step = match 8 * range.len() as i32 - range.tell() {
                    15.. => {
                        let at = 2 * i.min(20);
                        read_laplace(
                            range,
                            u32::from(model[at]) << 7,
                            u32::from(model[at + 1]) << 6,
                        )
                    }
                    2.. => {
                        let value = range.symbol_bits(&[2, 1, 0], 2);
                        value >> 1 ^ -(value & 1)
                    }
                    1 => -i32::from(range.bit(1)),
                    _ => -1,
                } as f32;
                if i < HEARD {
                    let level = &mut self.levels[c][i];
                    *level = keep * level.max(-9.0) + below[c] + step;
                    below[c] += step - spread * step;
                }
            }
        }
    }

    /// Fills the holes of short blocks with noise.
    fn refill(&mut self, bands: &Bands, bins: &mut [[f32; MAX_BINS]; 2], heard: usize) {
        let size = bands.size;
        let mut seed = self.seed;
        for i in 0..heard {
            let first = usize::from(BANDS[i]);
            let width = usize::from(BANDS[i + 1]) - first;
            let depth = ((1 + bands.pulses[i]) / width as i32) >> size;
            let limit = 0.5 * power(-0.125 * depth as f32);
            let even = 1.0 / ((width << size) as f32).sqrt();
            for c in 0..bands.channels {
                let (mut last, mut older) = (self.last[c][i], self.older[c][i]);
                if bands.channels == 1 {
                    last = last.max(self.last[1][i]);
                    older = older.max(self.older[1][i]);
                }
                let fall = (self.levels[c][i] - last.min(older)).max(0.0);
                let mut level = 2.0 * power(-fall);
                if size == 3 {
                    level *= std::f32::consts::SQRT_2;
                }
                let level = level.min(limit) * even;
                let band = &mut bins[c][first << size..(first + width) << size];
                let mut changed = false;
                for k in 0..1 << size {
                    if bands.masks[c][i] >> k & 1 == 0 {
                        for bin in band[k..].iter_mut().step_by(1 << size) {
                            seed = noise(seed);
                            *bin = if seed & 0x8000 != 0 { level } else { -level };
                        }
                        changed = true;
                    }
                }
                if changed {
                    super::bands::normalize(band, 1.0);
                }
            }
        }
    }

    /// Turns the bins into samples, after those of the frame before.
    fn synthesize(&mut self, bins: Option<&[f32]>, short: bool, pitch: Pitch, length: usize) {
        self.samples.copy_within(length.., 0);
        if std::mem::take(&mut self.unfolded) {
            self.fold(length);
        }
        let start = PAST - length;
        let block = if short { SHORT } else { length };
        let count = length / block;
        for k in 0..count {
            let out = &mut self.samples[start + k * block..][..block + OVERLAP / 2];
            let (tail, fresh) = out.split_at_mut(OVERLAP / 2);
            match bins {
                Some(bins) => self.transform.run(bins, k, count, fresh),
                None => fresh.fill(0.0),
            }
            for i in 0..OVERLAP / 2 {
                let (old, new) = (tail[i], fresh[OVERLAP / 2 - 1 - i]);
                let (rising, falling) = (WINDOW[i], WINDOW[OVERLAP - 1 - i]);
                tail[i] = old * falling - new * rising;
                fresh[OVERLAP / 2 - 1 - i] = old * rising + new * falling;
            }
        }
        self.pitch
            .run(&mut self.samples, start, SHORT, &self.old_pitch);
        if length > SHORT {
            pitch.run(
                &mut self.samples,
                start + SHORT,
                length - SHORT,
                &self.pitch,
            );
            self.old_pitch = pitch;
        } else {
            self.old_pitch = self.pitch;
        }
        self.pitch = pitch;
    }

    /// Makes the made up samples after the last frame look like the end of a transform.
    fn fold(&mut self, length: usize) {
        let start = PAST - length;
        let mut plain = [0.0; OVERLAP];
        let (taps, back) = self.pitch.taps();
        for (i, out) in plain.iter_mut().enumerate() {
            let at = start + i;
            let past = &self.samples[at - back..][..12];
            let sum: f32 = past.iter().zip(&taps).map(|(a, b)| a * b).sum();
            *out = self.samples[at] - sum;
        }
        for i in 0..OVERLAP / 2 {
            self.samples[start + i] =
                WINDOW[i] * plain[OVERLAP - 1 - i] + WINDOW[OVERLAP - 1 - i] * plain[i];
        }
    }

    /// Undoes the emphasis, and gives the newest samples.
    fn play(&mut self, out: &mut [f32]) {
        const BACK: Recursion = Recursion::new(0.614_138_2);
        const SCALE: f32 = 1.0 / 32768.0;
        // Keeps silence away from numbers so small that processors are slow with them.
        const TINY: f32 = 1e-30;
        let [mut last, before, before2] = self.emphasis;
        let mut input = [0.0; LONGEST + 2];
        let input = &mut input[..out.len() + 2];
        input[..2].copy_from_slice(&[before2, before]);
        input[2..].copy_from_slice(&self.samples[PAST - out.len()..PAST]);
        for (at, out) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x: &[f32; 6] = input[4 * at..].first_chunk().unwrap();
            let mut sums = [0.0; 4];
            for i in 0..4 {
                sums[i] =
                    EMPHASIS[0] * x[i + 2] + EMPHASIS[1] * x[i + 1] + EMPHASIS[2] * x[i] + TINY;
            }
            let y = BACK.run(sums, last);
            last = y[3];
            *out = y.map(|y| y * SCALE);
        }
        self.emphasis = [last, input[input.len() - 1], input[input.len() - 2]];
    }

    /// Adds what is left of the last frame to `out`, when something else follows.
    pub fn fade_out(&mut self, out: &mut [f32]) {
        if !self.ringing {
            return;
        }
        let mut rest = [0.0; LONGEST];
        let rest = &mut rest[..out.len()];
        self.synthesize(None, false, NO_PITCH, rest.len());
        self.play(rest);
        for (out, rest) in out.iter_mut().zip(rest) {
            *out += *rest;
        }
        self.ringing = self.pitch.gain != 0.0 || self.old_pitch.gain != 0.0;
        self.lost = 0;
        self.made_up = 0;
        self.voice = None;
    }

    /// Makes up a frame.
    pub fn conceal(&mut self, out: &mut [f32]) {
        let steps = out.len() / SHORT;
        if self.made_up >= 40 || self.noise_only {
            self.hiss(out.len());
        } else {
            self.extend(out.len());
        }
        self.lost = (self.lost + steps).min(10000);
        self.made_up = (self.made_up + steps).min(10000);
        self.ringing = true;
        self.play(out);
    }

    /// Continues with noise of the same color.
    fn hiss(&mut self, length: usize) {
        let size = (length / SHORT).ilog2() as usize;
        let fall = if self.lost == 0 { 1.5 } else { 0.5 };
        let mut bins = [0.0; MAX_BINS];
        for i in 0..self.heard {
            let level = &mut self.levels[0][i];
            *level = (*level - fall).max(self.background[0][i]);
            let band = &mut bins[usize::from(BANDS[i]) << size..usize::from(BANDS[i + 1]) << size];
            for bin in band.iter_mut() {
                self.seed = noise(self.seed);
                *bin = (self.seed as i32 >> 20) as f32;
            }
            super::bands::normalize(band, 1.0);
        }
        scale(&mut bins, &self.levels[0][..self.heard], size);
        self.synthesize(Some(&bins[..length]), false, self.pitch, length);
        self.noise_only = true;
        self.voice = None;
    }

    /// Repeats the last pitch period, fading.
    fn extend(&mut self, length: usize) {
        const WINDOWED: usize = 341;
        let first = self.voice.is_none();
        let past: &[f32; PAST] = self.samples.first_chunk().unwrap();
        let recent = &past[PAST - WINDOWED - ORDER..];
        let voice = self.voice.get_or_insert_with(|| Voice {
            period: find_period(past),
            filter: predict(&recent[ORDER..]),
        });
        let (period, filter) = (voice.period, voice.filter);
        let fade = if first { 1.0 } else { 0.8 };

        // What excites the voice, once its own sound is taken out.
        let span = (2 * period).min(WINDOWED);
        let mut excitation = [0.0; WINDOWED];
        for (at, out) in excitation.iter_mut().enumerate().skip(WINDOWED - span) {
            let mut sum = recent[ORDER + at];
            for (j, by) in filter.iter().enumerate() {
                sum += by * recent[ORDER + at - 1 - j];
            }
            *out = sum;
        }
        let half = span / 2;
        let square = |part: &[f32]| 1.0 + part.iter().map(|x| x * x).sum::<f32>();
        let now = square(&excitation[WINDOWED - half..]);
        let before = square(&excitation[WINDOWED - 2 * half..WINDOWED - half]);
        let decay = (now.min(before) / before).sqrt();

        self.samples.copy_within(length.., 0);
        let start = PAST - length;
        let count = length + OVERLAP;
        let mut level = fade * decay;
        let mut j = 0;
        let mut expected = 0.0;
        for i in 0..count {
            if j >= period {
                j -= period;
                level *= decay;
            }
            let at = WINDOWED - period + j;
            let copied = self.samples[start - WINDOWED + at];
            expected += copied * copied;
            let mut sum = level * excitation[at];
            for (j, by) in filter.iter().enumerate() {
                sum -= by * self.samples[start + i - 1 - j];
            }
            self.samples[start + i] = sum;
            j += 1;
        }
        let made = &mut self.samples[start..start + count];
        let loud: f32 = made.iter().map(|x| x * x).sum();
        let safe = expected > 0.2 * loud; // not so when they are not finite
        if !safe {
            made.fill(0.0);
        } else if expected < loud {
            let ratio = ((expected + 1.0) / (loud + 1.0)).sqrt();
            for (i, sample) in made.iter_mut().enumerate() {
                let share = WINDOW.get(i).copied().unwrap_or(1.0);
                *sample *= 1.0 - share * (1.0 - ratio);
            }
        }
        self.unfolded = true;
    }
}

/// Gives the bins of each band their level.
fn scale(bins: &mut [f32; MAX_BINS], levels: &[f32], size: usize) {
    for (i, level) in levels.iter().enumerate() {
        let gain = power(level + MEANS[i]);
        for bin in &mut bins[usize::from(BANDS[i]) << size..usize::from(BANDS[i + 1]) << size] {
            *bin *= gain;
        }
    }
    bins[usize::from(BANDS[levels.len()]) << size..].fill(0.0);
}

/// `2^x`, the same on all platforms, for up to `2^32`.
fn power(x: f32) -> f32 {
    const TERMS: [f32; 5] = [
        0.693_151_7,
        0.240_159_69,
        0.055_816_72,
        0.008993916,
        0.001877941,
    ];
    let x = x.clamp(-100.0, 32.0);
    let whole = x.floor();
    let part = x - whole;
    let curve = TERMS
        .iter()
        .rev()
        .fold(0.0, |sum, term| (sum + term) * part)
        + 1.0;
    curve * f32::from_bits(((whole as i32 + 127) << 23) as u32)
}

fn read_laplace(range: &mut RangeDecoder, zero: u32, decay: u32) -> i32 {
    let mut value = 0;
    let mut low = 0;
    let mut share = zero;
    let (at, unit) = range.decode_bits(15);
    if at >= share {
        value = 1;
        low = share;
        share = (((32768 - 32 - share) * (16384 - decay)) >> 15) + 1;
        while share > 1 && at >= low + 2 * share {
            share *= 2;
            low += share;
            share = (((share - 2) * decay) >> 15) + 1;
            value += 1;
        }
        if share <= 1 {
            let more = (at - low) >> 1;
            value += more as i32;
            low += 2 * more;
        }
        if at < low + share {
            value = -value;
        } else {
            low += share;
        }
    }
    range.update(unit, low, (low + share).min(32768), 32768);
    value
}

/// Finds the pitch period of the end of `past`, in samples.
fn find_period(past: &[f32; PAST]) -> usize {
    const SHORTEST: usize = 34;
    const LONGEST: usize = 240;
    const LENGTH: usize = 400;
    // First with every second sample, then around the best one.
    let mut half = [0.0f32; PAST / 2];
    for (i, out) in half.iter_mut().enumerate().skip(1) {
        *out = 0.25 * past[2 * i - 1] + 0.5 * past[2 * i] + 0.25 * past[2 * i + 1];
    }
    fn best(signal: &[f32], length: usize, lags: std::ops::RangeInclusive<usize>) -> usize {
        let end = signal.len();
        let now = &signal[end - length..];
        let mut best = (0.0, *lags.end());
        for lag in lags {
            let then = &signal[end - length - lag..end - lag];
            let mut both = 0.0;
            let mut power = 1.0;
            for (a, b) in now.iter().zip(then) {
                both += a * b;
                power += b * b;
            }
            let score = if both > 0.0 { both * both / power } else { 0.0 };
            if score > best.0 {
                best = (score, lag);
            }
        }
        best.1
    }
    let rough = 2 * best(&half, LENGTH / 2, SHORTEST / 2..=LONGEST / 2);
    let from = rough.saturating_sub(2).max(SHORTEST);
    best(past, LENGTH, from..=(rough + 2).min(LONGEST))
}

/// The filter that takes the resonances out of a sound.
fn predict(samples: &[f32]) -> [f32; ORDER] {
    let mut faded = [0.0f32; 341];
    faded.copy_from_slice(samples);
    for (i, &share) in WINDOW.iter().enumerate() {
        faded[i] *= share;
        faded[340 - i] *= share;
    }
    let mut similar = [0.0f32; ORDER + 1];
    for (lag, out) in similar.iter_mut().enumerate() {
        *out = faded.iter().zip(&faded[lag..]).map(|(a, b)| a * b).sum();
        let slow = 0.024 * lag as f32;
        *out *= 1.0 - slow * slow;
    }
    similar[0] *= 1.0001;
    let mut filter = [0.0f32; ORDER];
    let mut error = similar[0];
    if error <= 1e-10 {
        return filter;
    }
    for i in 0..ORDER {
        let mut sum = similar[i + 1];
        for j in 0..i {
            sum += filter[j] * similar[i - j];
        }
        let by = -sum / error;
        filter[i] = by;
        for j in 0..i.div_ceil(2) {
            let (a, b) = (filter[j], filter[i - 1 - j]);
            filter[j] = a + by * b;
            filter[i - 1 - j] = b + by * a;
        }
        error -= by * by * error;
        if error <= 0.001 * similar[0] {
            break;
        }
    }
    filter
}
