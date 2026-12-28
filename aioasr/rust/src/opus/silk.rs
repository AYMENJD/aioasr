//! The speech layer of Opus (SILK), RFC 6716, section 4.2.
//!
//! All of it is integer arithmetic, and the samples are the same as those of the reference
//! decoder at 16 kHz. Only the middle channel of a stereo stream is synthesized, since the
//! output is mono: the side channel is read from the packet and dropped.

use super::filter::{predict, synthesize, whiten};
use super::range::RangeDecoder;
use super::silk_tables::*;

const MAX_ORDER: usize = 16;
const MAX_SUBFRAMES: usize = 4;
/// 20 ms at 16 kHz.
pub const MAX_FRAME: usize = 320;
const TAPS: usize = 5;
const MAX_MEMORY: usize = 320;

const INACTIVE: u8 = 0;
const VOICED: u8 = 2;

#[derive(Clone, Copy, PartialEq)]
enum Coding {
    Independent,
    /// The first side frame after frames without one.
    IndependentNoScaling,
    Conditional,
}

// The arithmetic of the reference code. Broken packets can overflow it, and must not panic.

#[inline(always)]
fn mul_wb(a: i32, b: i32) -> i32 {
    ((i64::from(a) * i64::from(b as i16)) >> 16) as i32
}

#[inline(always)]
fn mul_ww(a: i32, b: i32) -> i32 {
    ((i64::from(a) * i64::from(b)) >> 16) as i32
}

#[inline(always)]
fn mul_high(a: i32, b: i32) -> i32 {
    ((i64::from(a) * i64::from(b)) >> 32) as i32
}

#[inline(always)]
fn round(value: i32, shift: u32) -> i32 {
    if shift == 1 {
        (value >> 1) + (value & 1)
    } else {
        ((value >> (shift - 1)) + 1) >> 1
    }
}

#[inline(always)]
fn round_wide(value: i64, shift: u32) -> i64 {
    ((value >> (shift - 1)) + 1) >> 1
}

#[inline(always)]
fn saturate(value: i32) -> i16 {
    value.clamp(-32768, 32767) as i16
}

#[inline(always)]
fn shift_left_saturated(value: i32, shift: u32) -> i32 {
    if shift > 31 {
        return 0;
    }
    value.clamp(i32::MIN >> shift, i32::MAX >> shift) << shift
}

#[inline(always)]
fn random(seed: i32) -> i32 {
    seed.wrapping_mul(196314165).wrapping_add(907633515)
}

fn leading_zeros_and_fraction(value: i32) -> (i32, i32) {
    let zeros = value.leading_zeros() as i32;
    let fraction = (value as u32).rotate_right((24 - zeros) as u32 & 31) & 0x7f;
    (zeros, fraction as i32)
}

fn square_root(value: i32) -> i32 {
    if value <= 0 {
        return 0;
    }
    let (zeros, fraction) = leading_zeros_and_fraction(value);
    let root = if zeros & 1 == 1 { 32768 } else { 46214 } >> (zeros >> 1);
    root + mul_wb(root, 213 * fraction)
}

fn divide(a: i32, b: i32, q: i32) -> i32 {
    let a_room = a.wrapping_abs().leading_zeros() as i32 - 1;
    let b_room = b.wrapping_abs().leading_zeros() as i32 - 1;
    let mut a = a.wrapping_shl(a_room as u32);
    let b = b.wrapping_shl(b_room as u32);
    let inverse = (i32::MAX >> 2) / (b >> 16);
    let first = mul_wb(a, inverse);
    a = a.wrapping_sub(mul_high(b, first).wrapping_shl(3));
    let result = first.wrapping_add(mul_wb(a, inverse));
    match 29 + a_room - b_room - q {
        shift @ ..0 => shift_left_saturated(result, -shift as u32),
        shift @ 0..32 => result >> shift,
        _ => 0,
    }
}

fn invert(b: i32, q: i32) -> i32 {
    let room = b.wrapping_abs().leading_zeros() as i32 - 1;
    let b = b.wrapping_shl(room as u32);
    let inverse = (i32::MAX >> 2) / (b >> 16);
    let error = (1i32 << 29)
        .wrapping_sub(mul_wb(b, inverse))
        .wrapping_shl(3);
    let result = inverse
        .wrapping_shl(16)
        .wrapping_add(mul_ww(error, inverse));
    match 61 - room - q {
        shift @ ..=0 => shift_left_saturated(result, -shift as u32),
        shift @ 1..32 => result >> shift,
        _ => 0,
    }
}

fn from_log(log_q7: i32) -> i32 {
    if log_q7 < 0 {
        return 0;
    }
    if log_q7 >= 3967 {
        return i32::MAX;
    }
    let out = 1i32 << (log_q7 >> 7);
    let fraction = log_q7 & 0x7f;
    let curve = fraction + mul_wb(fraction * (128 - fraction), -174);
    if log_q7 < 2048 {
        out + ((out * curve) >> 7)
    } else {
        out + (out >> 7) * curve
    }
}

/// The energy of a signal, and how many bits it was shifted down to fit.
fn energy(samples: &[i16]) -> (i32, i32) {
    let sum = |start: i32, shift: i32| {
        let mut sum = start as u32;
        for pair in samples.chunks(2) {
            let mut square = 0u32;
            for &sample in pair {
                square += (i32::from(sample) * i32::from(sample)) as u32;
            }
            sum = sum.wrapping_add(square >> shift);
        }
        sum as i32
    };
    let length = samples.len() as i32;
    let shift = 31 - length.leading_zeros() as i32;
    let rough = sum(length, shift);
    let shift = (shift + 3 - rough.leading_zeros() as i32).max(0);
    (sum(0, shift), shift)
}

struct Codebook {
    order: usize,
    step_q16: i32,
    base_q8: &'static [u8],
    weights_q9: &'static [i16],
    base_table: &'static [u8],
    predictors_q8: &'static [u8],
    select: &'static [u8],
    tables: &'static [u8],
    spacing_q15: &'static [i16],
}

static NARROW: Codebook = Codebook {
    order: 10,
    step_q16: 11796,
    base_q8: &NLSF_CB1_NB_MB_Q8,
    weights_q9: &NLSF_CB1_WGHT_Q9,
    base_table: &NLSF_CB1_ICDF_NB_MB,
    predictors_q8: &NLSF_PRED_NB_MB_Q8,
    select: &NLSF_CB2_SELECT_NB_MB,
    tables: &NLSF_CB2_ICDF_NB_MB,
    spacing_q15: &NLSF_DELTA_MIN_NB_MB_Q15,
};

static WIDE: Codebook = Codebook {
    order: 16,
    step_q16: 9830,
    base_q8: &NLSF_CB1_WB_Q8,
    weights_q9: &NLSF_CB1_WB_WGHT_Q9,
    base_table: &NLSF_CB1_ICDF_WB,
    predictors_q8: &NLSF_PRED_WB_Q8,
    select: &NLSF_CB2_SELECT_WB,
    tables: &NLSF_CB2_ICDF_WB,
    spacing_q15: &NLSF_DELTA_MIN_WB_Q15,
};

impl Codebook {
    fn of(rate: usize) -> &'static Self {
        if rate == 16 { &WIDE } else { &NARROW }
    }

    /// Where the table of each coefficient starts, and its predictor.
    fn unpack(&self, base: usize) -> ([u8; MAX_ORDER], [u8; MAX_ORDER]) {
        let mut tables = [0; MAX_ORDER];
        let mut predictors = [0; MAX_ORDER];
        let select = &self.select[base * self.order / 2..][..self.order / 2];
        for (i, &entry) in select.iter().enumerate() {
            for (k, bits) in [entry, entry >> 4].into_iter().enumerate() {
                let at = 2 * i + k;
                tables[at] = (bits >> 1 & 7) * 9;
                predictors[at] = self.predictors_q8[at + usize::from(bits & 1) * (self.order - 1)];
            }
        }
        (tables, predictors)
    }

    fn decode(&self, indices: &[i8; MAX_ORDER + 1], out: &mut [i16; MAX_ORDER]) {
        let base = indices[0] as usize;
        let (_, predictors) = self.unpack(base);
        let mut residual = 0i32;
        for i in (0..self.order).rev() {
            let predicted = (i32::from(residual as i16) * i32::from(predictors[i])) >> 8;
            let index = i32::from(indices[i + 1]);
            let level = (index << 10) - index.signum() * 102;
            residual = predicted + ((i64::from(level) * i64::from(self.step_q16)) >> 16) as i32;
            let weight = i32::from(self.weights_q9[base * self.order + i]);
            let base_q15 = i32::from(self.base_q8[base * self.order + i]) << 7;
            let value = (i32::from(residual as i16) << 14) / weight + base_q15;
            out[i] = value.clamp(0, 32767) as i16;
        }
        self.stabilize(&mut out[..self.order]);
    }

    /// Keeps the frequencies apart, so that the filter is stable.
    fn stabilize(&self, freqs: &mut [i16]) {
        let count = freqs.len();
        let spacing = |i: usize| i32::from(self.spacing_q15[i]);
        for _ in 0..20 {
            let mut worst = i32::from(freqs[0]) - spacing(0);
            let mut at = 0;
            for i in 1..count {
                let room = i32::from(freqs[i]) - i32::from(freqs[i - 1]) - spacing(i);
                if room < worst {
                    worst = room;
                    at = i;
                }
            }
            let room = (1 << 15) - i32::from(freqs[count - 1]) - spacing(count);
            if room < worst {
                worst = room;
                at = count;
            }
            if worst >= 0 {
                return;
            }
            if at == 0 {
                freqs[0] = self.spacing_q15[0];
            } else if at == count {
                freqs[count - 1] = ((1 << 15) - spacing(count)) as i16;
            } else {
                let half = spacing(at) >> 1;
                let low = (0..at).map(spacing).sum::<i32>() + half;
                let high = (1 << 15) - (at + 1..=count).map(spacing).sum::<i32>() - half;
                let middle = round(i32::from(freqs[at - 1]) + i32::from(freqs[at]), 1);
                // The bounds can cross, and the lower one wins only when it is not above.
                let middle = if low > high {
                    middle.min(low).max(high)
                } else {
                    middle.clamp(low, high)
                };
                freqs[at - 1] = (i32::from(middle as i16) - half) as i16;
                freqs[at] = freqs[at - 1].wrapping_add(self.spacing_q15[at]);
            }
        }
        freqs.sort_unstable();
        freqs[0] = freqs[0].max(self.spacing_q15[0]);
        for i in 1..count {
            freqs[i] = freqs[i].max(freqs[i - 1].saturating_add(self.spacing_q15[i]));
        }
        let last = (1 << 15) - spacing(count);
        freqs[count - 1] = i32::from(freqs[count - 1]).min(last) as i16;
        for i in (0..count - 1).rev() {
            freqs[i] = i32::from(freqs[i]).min(i32::from(freqs[i + 1]) - spacing(i + 1)) as i16;
        }
    }
}

/// Shrinks the filter towards the center, each coefficient a bit more than the one before.
fn expand(coefficients: &mut [i32], mut chirp_q16: i32) {
    let step = chirp_q16 - 65536;
    for value in coefficients {
        *value = mul_ww(chirp_q16, *value);
        chirp_q16 += round(chirp_q16.wrapping_mul(step), 16);
    }
}

fn expand_short(coefficients: &mut [i16], mut chirp_q16: i32) {
    let step = chirp_q16 - 65536;
    for value in coefficients {
        *value = round(chirp_q16.wrapping_mul(i32::from(*value)), 16) as i16;
        chirp_q16 += round(chirp_q16.wrapping_mul(step), 16);
    }
}

/// The inverse of the gain of a prediction filter, or 0 if it is not stable.
fn inverse_gain(filter: &[i16]) -> i32 {
    const LIMIT: i32 = 16773022;
    const LEAST: i32 = 107374;
    let order = filter.len();
    let mut a = [0i32; MAX_ORDER];
    let mut sum = 0;
    for (to, &from) in a.iter_mut().zip(filter) {
        sum += i32::from(from);
        *to = i32::from(from) << 12;
    }
    if sum >= 4096 {
        return 0;
    }
    let mut gain = 1i32 << 30;
    for k in (0..order).rev() {
        if a[k] > LIMIT || a[k] < -LIMIT {
            return 0;
        }
        let reflection = -(a[k] << 7);
        let rest = (1 << 30) - mul_high(reflection, reflection);
        gain = mul_high(gain, rest) << 2;
        if gain < LEAST {
            return 0;
        }
        if k == 0 {
            break;
        }
        let shift = 32 - rest.leading_zeros() as i32;
        let inverse = i64::from(invert(rest, shift + 30));
        for n in 0..k.div_ceil(2) {
            let (first, second) = (a[n], a[k - n - 1]);
            let step = |x: i32, y: i32| {
                let part = round_wide(i64::from(y) * i64::from(reflection), 31) as i32;
                round_wide(i64::from(x.saturating_sub(part)) * inverse, shift as u32)
            };
            let (Ok(low), Ok(high)) = (
                i32::try_from(step(first, second)),
                i32::try_from(step(second, first)),
            ) else {
                return 0;
            };
            a[n] = low;
            a[k - n - 1] = high;
        }
    }
    gain
}

/// Turns line spectral frequencies into a prediction filter.
fn to_filter(freqs: &[i16], out: &mut [i16; MAX_ORDER]) {
    const ORDER16: [u8; 16] = [0, 15, 8, 7, 4, 11, 12, 3, 2, 13, 10, 5, 6, 9, 14, 1];
    const ORDER10: [u8; 10] = [0, 9, 6, 3, 4, 5, 8, 1, 2, 7];
    let order = freqs.len();
    let half = order / 2;
    let ordering: &[u8] = if order == 16 { &ORDER16 } else { &ORDER10 };
    let mut cosines = [0i32; MAX_ORDER];
    for (&freq, &at) in freqs.iter().zip(ordering) {
        let freq = i32::from(freq.max(0));
        let index = (freq >> 8) as usize;
        let from = i32::from(LSFCOSTAB_FIX_Q12[index]);
        let step = i32::from(LSFCOSTAB_FIX_Q12[index + 1]) - from;
        cosines[usize::from(at)] = round((from << 8) + step * (freq & 255), 4);
    }
    let polynomial = |offset: usize| {
        let mut out = [0i32; MAX_ORDER / 2 + 1];
        out[0] = 1 << 16;
        out[1] = -cosines[offset];
        for k in 1..half {
            let cosine = cosines[2 * k + offset];
            let part = |x: i32| round_wide(i64::from(cosine) * i64::from(x), 16) as i32;
            out[k + 1] = (out[k - 1] << 1).wrapping_sub(part(out[k]));
            for n in (2..=k).rev() {
                out[n] = out[n]
                    .wrapping_add(out[n - 2])
                    .wrapping_sub(part(out[n - 1]));
            }
            out[1] -= cosine;
        }
        out
    };
    let p = polynomial(0);
    let q = polynomial(1);
    let mut wide = [0i32; MAX_ORDER];
    for k in 0..half {
        let sum = p[k + 1].wrapping_add(p[k]);
        let difference = q[k + 1].wrapping_sub(q[k]);
        wide[k] = difference.wrapping_neg().wrapping_sub(sum);
        wide[order - k - 1] = difference.wrapping_sub(sum);
    }
    let wide = &mut wide[..order];
    let out = &mut out[..order];

    // Make the coefficients fit 16 bits.
    let mut fits = false;
    for _ in 0..10 {
        let mut largest = 0;
        let mut at = 0;
        for (k, value) in wide.iter().enumerate() {
            if value.wrapping_abs() > largest {
                largest = value.wrapping_abs();
                at = k as i32;
            }
        }
        let largest = round(largest, 5);
        if largest <= 32767 {
            fits = true;
            break;
        }
        let largest = largest.min(163838);
        let chirp = 65470 - ((largest - 32767) << 14) / ((largest * (at + 1)) >> 2);
        expand(wide, chirp);
    }
    for (to, from) in out.iter_mut().zip(wide.iter_mut()) {
        if fits {
            *to = round(*from, 5) as i16;
        } else {
            *to = saturate(round(*from, 5));
            *from = i32::from(*to) << 5;
        }
    }
    for i in 0..16 {
        if inverse_gain(out) != 0 {
            break;
        }
        expand(wide, 65536 - (2 << i));
        for (to, &from) in out.iter_mut().zip(wide.iter()) {
            *to = round(from, 5) as i16;
        }
    }
}

/// What one channel of a packet holds before its samples.
#[derive(Clone, Default)]
struct Indices {
    gains: [i8; MAX_SUBFRAMES],
    taps: [i8; MAX_SUBFRAMES],
    spectrum: [i8; MAX_ORDER + 1],
    lag: i16,
    contour: i8,
    kind: u8,
    high_offset: bool,
    interpolation: i8,
    periodicity: i8,
    scale: i8,
    seed: i8,
}

/// The part of a channel that is needed to read a packet.
#[derive(Clone, Default)]
struct Header {
    active: [bool; 3],
    redundant: [bool; 3],
    /// The kind and the lag of the frame before, on which the next ones build.
    kind: u8,
    lag: i16,
    indices: Indices,
}

#[derive(Clone, Copy, Default)]
struct Shape {
    /// In kHz.
    rate: usize,
    subframes: usize,
}

impl Shape {
    fn subframe(self) -> usize {
        5 * self.rate
    }

    fn frame(self) -> usize {
        self.subframes * self.subframe()
    }
}

impl Header {
    fn read(&mut self, range: &mut RangeDecoder, shape: Shape, active: bool, coding: Coding) {
        let indices = &mut self.indices;
        let kind = if active {
            range.symbol(&TYPE_OFFSET_VAD_ICDF) + 2
        } else {
            range.symbol(&TYPE_OFFSET_NO_VAD_ICDF)
        };
        indices.kind = (kind >> 1) as u8;
        indices.high_offset = kind & 1 == 1;

        indices.gains[0] = if coding == Coding::Conditional {
            range.symbol(&DELTA_GAIN_ICDF) as i8
        } else {
            let high = range.symbol(&GAIN_ICDF[usize::from(indices.kind)]) << 3;
            (high + range.symbol(&UNIFORM8_ICDF)) as i8
        };
        for gain in &mut indices.gains[1..shape.subframes] {
            *gain = range.symbol(&DELTA_GAIN_ICDF) as i8;
        }

        let book = Codebook::of(shape.rate);
        let base = range.symbol(&book.base_table[usize::from(indices.kind >> 1) * 32..][..32]);
        indices.spectrum[0] = base as i8;
        let (tables, _) = book.unpack(base as usize);
        for (index, &table) in indices.spectrum[1..=book.order].iter_mut().zip(&tables) {
            let mut value = range.symbol(&book.tables[usize::from(table)..][..9]);
            if value == 0 {
                value -= range.symbol(&NLSF_EXT_ICDF);
            } else if value == 8 {
                value += range.symbol(&NLSF_EXT_ICDF);
            }
            *index = (value - 4) as i8;
        }
        indices.interpolation = if shape.subframes == MAX_SUBFRAMES {
            range.symbol(&NLSF_INTERPOLATION_FACTOR_ICDF) as i8
        } else {
            4
        };

        if indices.kind == VOICED {
            let delta = if coding == Coding::Conditional && self.kind == VOICED {
                range.symbol(&PITCH_DELTA_ICDF)
            } else {
                0
            };
            indices.lag = if delta > 0 {
                self.lag + (delta - 9) as i16
            } else {
                let low: &[u8] = match shape.rate {
                    8 => &UNIFORM4_ICDF,
                    12 => &UNIFORM6_ICDF,
                    _ => &UNIFORM8_ICDF,
                };
                let high = range.symbol(&PITCH_LAG_ICDF) * (shape.rate / 2) as i32;
                (high + range.symbol(low)) as i16
            };
            self.lag = indices.lag;
            let contour: &[u8] = match (shape.rate, shape.subframes) {
                (8, MAX_SUBFRAMES) => &PITCH_CONTOUR_NB_ICDF,
                (8, _) => &PITCH_CONTOUR_10_MS_NB_ICDF,
                (_, MAX_SUBFRAMES) => &PITCH_CONTOUR_ICDF,
                _ => &PITCH_CONTOUR_10_MS_ICDF,
            };
            indices.contour = range.symbol(contour) as i8;
            indices.periodicity = range.symbol(&LTP_PER_INDEX_ICDF) as i8;
            let table: &[u8] = match indices.periodicity {
                0 => &LTP_GAIN_ICDF_0,
                1 => &LTP_GAIN_ICDF_1,
                _ => &LTP_GAIN_ICDF_2,
            };
            for taps in &mut indices.taps[..shape.subframes] {
                *taps = range.symbol(table) as i8;
            }
            indices.scale = if coding == Coding::Independent {
                range.symbol(&LTPSCALE_ICDF) as i8
            } else {
                0
            };
        }
        self.kind = indices.kind;
        indices.seed = range.symbol(&UNIFORM4_ICDF) as i8;
    }
}

/// Splits the pulses of a block over its two halves.
#[inline(always)]
fn split(range: &mut RangeDecoder, count: i32, table: &[u8; 152]) -> (i32, i32) {
    if count == 0 {
        return (0, 0);
    }
    let count = count & 31;
    let from = usize::from(SHELL_CODE_TABLE_OFFSETS[(count as usize).min(16)]);
    let left = range.likely_symbol(&table[from..]);
    (left, count - left)
}

fn read_pulses(
    range: &mut RangeDecoder,
    pulses: &mut [i16; MAX_FRAME],
    indices: &Indices,
    length: usize,
) {
    let kind = usize::from(indices.kind);
    let rate = range.symbol(&RATE_LEVELS_ICDF[kind >> 1]) as usize;
    // 10 ms at 12 kHz end in the middle of a block.
    let blocks = length.div_ceil(16);
    let mut sums = [(0i32, 0u32); MAX_FRAME / 16];
    for (sum, shift) in &mut sums[..blocks] {
        *sum = range.symbol(&PULSES_PER_BLOCK_ICDF[rate]);
        while *sum == 17 {
            *shift += 1;
            *sum = range.symbol(&PULSES_PER_BLOCK_ICDF[9][usize::from(*shift == 10)..]);
        }
    }
    let (chunks, _) = pulses.as_chunks_mut::<16>();
    for (block, &(sum, _)) in chunks.iter_mut().zip(&sums[..blocks]) {
        *block = [0; 16];
        if sum == 0 {
            continue;
        }
        let halves = split(range, sum, &SHELL_CODE_TABLE3);
        for (h, half) in [halves.0, halves.1].into_iter().enumerate() {
            if half == 0 {
                continue;
            }
            let quarters = split(range, half, &SHELL_CODE_TABLE2);
            for (q, quarter) in [quarters.0, quarters.1].into_iter().enumerate() {
                if quarter == 0 {
                    continue;
                }
                let eighths = split(range, quarter, &SHELL_CODE_TABLE1);
                for (e, eighth) in [eighths.0, eighths.1].into_iter().enumerate() {
                    if eighth == 0 {
                        continue;
                    }
                    let (left, right) = split(range, eighth, &SHELL_CODE_TABLE0);
                    let at = 8 * h + 4 * q + 2 * e;
                    block[at] = left as i16;
                    block[at + 1] = right as i16;
                }
            }
        }
    }
    for (block, &(_, shift)) in chunks.iter_mut().zip(&sums[..blocks]) {
        if shift > 0 {
            for pulse in block {
                let mut value = i32::from(*pulse);
                for _ in 0..shift {
                    value = value << 1 | range.symbol(&LSB_ICDF);
                }
                *pulse = value as i16;
            }
        }
    }
    let signs = &SIGN_ICDF[7 * (usize::from(indices.high_offset) + 2 * kind)..][..7];
    for (block, &(sum, shift)) in chunks.iter_mut().zip(&sums[..blocks]) {
        if sum == 0 && shift == 0 {
            continue;
        }
        let share = signs[(sum as usize).min(6)];
        let mut left = 0u32;
        for (i, &pulse) in block.iter().enumerate() {
            left |= u32::from(pulse > 0) << i;
        }
        while left > 0 {
            let pulse = &mut block[left.trailing_zeros() as usize & 15];
            left &= left - 1;
            let sign = -i16::from(!range.flip(share));
            *pulse = (*pulse ^ sign) - sign;
        }
    }
}

/// The filters and gains of one frame.
struct Parameters {
    lags: [usize; MAX_SUBFRAMES],
    gains_q16: [i32; MAX_SUBFRAMES],
    filters_q12: [[i16; MAX_ORDER]; 2],
    taps_q14: [[i16; TAPS]; MAX_SUBFRAMES],
    scale_q14: i32,
}

/// What is needed to fill in lost frames.
#[derive(Clone, Default)]
struct Concealment {
    rate: usize,
    lag_q8: i32,
    taps_q14: [i16; TAPS],
    filter_q12: [i16; MAX_ORDER],
    last_lost: bool,
    seed: i32,
    noise_q14: i16,
    energy: i32,
    energy_shift: i32,
    scale_q14: i32,
    gains_q16: [i32; 2],
    subframes: usize,
    subframe: usize,
}

/// The noise that is played while nobody speaks and nothing is sent.
#[derive(Clone)]
struct Comfort {
    rate: usize,
    excitation_q14: [i32; MAX_FRAME],
    spectrum_q15: [i16; MAX_ORDER],
    state_q14: [i32; MAX_ORDER],
    gain_q16: i32,
    seed: i32,
}

/// The synthesis of the channel that is heard.
#[derive(Clone)]
struct Voice {
    shape: Shape,
    memory: usize,
    order: usize,
    previous_gain_q16: i32,
    excitation_q14: [i32; MAX_FRAME],
    state_q14: [i32; MAX_ORDER],
    /// The last 20 ms, with room for the first half of the next frame.
    output: [i16; MAX_MEMORY + MAX_FRAME / 2],
    last_lag: usize,
    gain_index: i8,
    spectrum_q15: [i16; MAX_ORDER],
    first: bool,
    lost: i32,
    kind: u8,
    concealment: Concealment,
    comfort: Comfort,
}

impl Voice {
    fn new() -> Self {
        Self {
            shape: Shape::default(),
            memory: 0,
            order: 0,
            previous_gain_q16: 65536,
            excitation_q14: [0; MAX_FRAME],
            state_q14: [0; MAX_ORDER],
            output: [0; MAX_MEMORY + MAX_FRAME / 2],
            last_lag: 0,
            gain_index: 0,
            spectrum_q15: [0; MAX_ORDER],
            first: true,
            lost: 0,
            kind: 0,
            concealment: Concealment::default(),
            comfort: Comfort {
                rate: 0,
                excitation_q14: [0; MAX_FRAME],
                spectrum_q15: [0; MAX_ORDER],
                state_q14: [0; MAX_ORDER],
                gain_q16: 0,
                seed: 3176576,
            },
        }
    }

    fn set_shape(&mut self, shape: Shape) {
        if self.shape.rate != shape.rate {
            self.memory = 20 * shape.rate;
            self.order = Codebook::of(shape.rate).order;
            self.first = true;
            self.last_lag = 100;
            self.gain_index = 10;
            self.kind = INACTIVE;
            self.output.fill(0);
            self.state_q14.fill(0);
        }
        self.shape = shape;
    }

    fn parameters(&mut self, indices: &mut Indices, coding: Coding) -> Parameters {
        let subframes = self.shape.subframes;
        let mut out = Parameters {
            lags: [0; MAX_SUBFRAMES],
            gains_q16: [0; MAX_SUBFRAMES],
            filters_q12: [[0; MAX_ORDER]; 2],
            taps_q14: [[0; TAPS]; MAX_SUBFRAMES],
            scale_q14: 0,
        };

        let mut level = i32::from(self.gain_index);
        for (k, gain) in out.gains_q16[..subframes].iter_mut().enumerate() {
            let index = i32::from(indices.gains[k]);
            if k == 0 && coding != Coding::Conditional {
                level = index.max(level - 16);
            } else {
                let step = index - 4;
                let double_from = 2 * 36 - 64 + level;
                level += if step > double_from {
                    2 * step - double_from
                } else {
                    step
                };
            }
            level = level.clamp(0, 63);
            // The steps are 86 dB / 63, and the first one is at 2 dB.
            *gain = from_log((mul_ww(1907825, level) + 2090).min(3967));
        }
        self.gain_index = level as i8;

        let order = self.order;
        let mut spectrum = [0; MAX_ORDER];
        Codebook::of(self.shape.rate).decode(&indices.spectrum, &mut spectrum);
        to_filter(&spectrum[..order], &mut out.filters_q12[1]);
        if self.first {
            indices.interpolation = 4;
        }
        if indices.interpolation < 4 {
            let mut middle = [0; MAX_ORDER];
            for i in 0..order {
                let from = i32::from(self.spectrum_q15[i]);
                let step = i32::from(spectrum[i]) - from;
                middle[i] = (from + ((i32::from(indices.interpolation) * step) >> 2)) as i16;
            }
            to_filter(&middle[..order], &mut out.filters_q12[0]);
        } else {
            out.filters_q12[0] = out.filters_q12[1];
        }
        self.spectrum_q15 = spectrum;
        if self.lost > 0 {
            for filter in &mut out.filters_q12 {
                expand_short(&mut filter[..order], 63570);
            }
        }

        if indices.kind == VOICED {
            let rate = self.shape.rate as i32;
            let contour = indices.contour as usize;
            for k in 0..subframes {
                let shift = match (rate, subframes) {
                    (8, MAX_SUBFRAMES) => CB_LAGS_STAGE2[k][contour],
                    (8, _) => CB_LAGS_STAGE2_10_MS[k][contour],
                    (_, MAX_SUBFRAMES) => CB_LAGS_STAGE3[k][contour],
                    _ => CB_LAGS_STAGE3_10_MS[k][contour],
                };
                let lag = 2 * rate + i32::from(indices.lag) + i32::from(shift);
                out.lags[k] = lag.clamp(2 * rate, 18 * rate) as usize;
                let index = indices.taps[k] as usize;
                let taps = match indices.periodicity {
                    0 => LTP_GAIN_VQ_0[index],
                    1 => LTP_GAIN_VQ_1[index],
                    _ => LTP_GAIN_VQ_2[index],
                };
                out.taps_q14[k] = taps.map(|tap| i16::from(tap) << 7);
            }
            out.scale_q14 = i32::from(LTPSCALES_TABLE_Q14[indices.scale as usize]);
        }
        out
    }

    fn excite(&mut self, indices: &Indices, pulses: &[i16; MAX_FRAME]) {
        let table = &QUANTIZATION_OFFSETS_Q10[usize::from(indices.kind >> 1)];
        let offset = i32::from(table[usize::from(indices.high_offset)]) << 4;
        let mut seed = i32::from(indices.seed);
        let length = self.shape.frame();
        for (out, &pulse) in self.excitation_q14[..length].iter_mut().zip(pulses) {
            let pulse = i32::from(pulse);
            seed = random(seed);
            let value = (pulse << 14) - pulse.signum() * (80 << 4) + offset;
            // Negated when the seed is negative.
            let sign = seed >> 31;
            *out = (value ^ sign) - sign;
            seed = seed.wrapping_add(pulse);
        }
    }

    fn synthesize(&mut self, indices: &Indices, parameters: &mut Parameters, out: &mut [i16]) {
        let Shape { subframes, .. } = self.shape;
        let (subframe, memory, order) = (self.shape.subframe(), self.memory, self.order);
        let interpolated = indices.interpolation < 4;
        let mut history = [0i32; MAX_MEMORY + MAX_FRAME];
        let mut residual = [0i32; 80];
        for k in 0..subframes {
            let filter = &parameters.filters_q12[k >> 1];
            let gain = parameters.gains_q16[k];
            let mut inverse = invert(gain, 47);
            let mut adjust = 1 << 16;
            if gain != self.previous_gain_q16 {
                adjust = divide(self.previous_gain_q16, gain, 16);
                for value in &mut self.state_q14 {
                    *value = mul_ww(adjust, *value);
                }
            }
            self.previous_gain_q16 = gain;

            let mut voiced = indices.kind == VOICED;
            if self.lost > 0 && self.kind == VOICED && !voiced && k < 2 {
                // Do not end a voice at once after a loss.
                parameters.taps_q14[k] = [0, 0, 1 << 12, 0, 0];
                parameters.lags[k] = self.last_lag;
                voiced = true;
            }
            let start = k * subframe;
            let excitation = &self.excitation_q14[start..start + subframe];
            let end = memory + start;
            if voiced {
                let lag = parameters.lags[k];
                let reach = lag + TAPS / 2;
                if k == 0 || (k == 2 && interpolated) {
                    if k == 2 {
                        self.output[memory..memory + start].copy_from_slice(&out[..start]);
                    }
                    if k == 0 {
                        inverse = mul_wb(inverse, parameters.scale_q14) << 2;
                    }
                    let from = memory - reach + start;
                    whiten(
                        &self.output[from - order..memory + start],
                        &filter[..order],
                        inverse,
                        &mut history[end - reach..end],
                    );
                } else if adjust != 1 << 16 {
                    for value in &mut history[end - reach..end] {
                        *value = mul_ww(adjust, *value);
                    }
                }
                predict(
                    &mut history,
                    end,
                    lag,
                    &parameters.taps_q14[k],
                    excitation,
                    &mut residual[..subframe],
                );
            } else {
                residual[..subframe].copy_from_slice(excitation);
            }
            synthesize(
                &residual[..subframe],
                filter,
                order,
                &mut self.state_q14,
                gain >> 6,
                &mut out[start..start + subframe],
            );
        }
    }

    /// Decodes a frame, or makes one up when there are no `pulses`.
    fn frame(&mut self, coded: Option<(&mut Indices, &[i16; MAX_FRAME], Coding)>, out: &mut [i16]) {
        let length = self.shape.frame();
        let mut gains = None;
        if self.concealment.rate != self.shape.rate && coded.is_none() {
            self.reset_concealment();
        }
        let last_lag;
        if let Some((indices, pulses, coding)) = coded {
            let mut parameters = self.parameters(indices, coding);
            self.excite(indices, pulses);
            self.synthesize(indices, &mut parameters, out);
            if self.concealment.rate != self.shape.rate {
                self.reset_concealment();
            }
            self.remember(indices, &parameters);
            self.lost = 0;
            self.kind = indices.kind;
            self.first = false;
            last_lag = parameters.lags[self.shape.subframes - 1];
            gains = Some(parameters.gains_q16);
        } else {
            last_lag = self.conceal(out);
            self.lost += 1;
        }
        let keep = self.memory - length;
        self.output.copy_within(length..length + keep, 0);
        self.output[keep..keep + length].copy_from_slice(out);
        self.comfort(gains, out);
        self.glue(out);
        self.last_lag = last_lag;
    }

    fn reset_concealment(&mut self) {
        let state = &mut self.concealment;
        state.lag_q8 = (self.shape.frame() as i32) << 7;
        state.gains_q16 = [65536; 2];
        state.subframe = 20;
        state.subframes = 2;
        state.rate = self.shape.rate;
    }

    /// Keeps what is needed in case that the next frame is lost.
    fn remember(&mut self, indices: &Indices, parameters: &Parameters) {
        let subframes = self.shape.subframes;
        let state = &mut self.concealment;
        state.taps_q14 = [0; TAPS];
        if indices.kind == VOICED {
            let last = parameters.lags[subframes - 1];
            let mut best = 0i32;
            for j in 0..subframes {
                if j * self.shape.subframe() >= last {
                    break;
                }
                let at = subframes - 1 - j;
                let gain = parameters.taps_q14[at].iter().map(|&x| i32::from(x)).sum();
                if gain > best {
                    best = gain;
                    state.lag_q8 = (parameters.lags[at] as i32) << 8;
                }
            }
            const LOW: i32 = 11469;
            const HIGH: i32 = 15565;
            let middle = i32::from(best as i16);
            state.taps_q14[TAPS / 2] = if best < LOW {
                let scale = (LOW << 10) / best.max(1);
                ((middle * i32::from(scale as i16)) >> 10) as i16
            } else if best > HIGH {
                let scale = (HIGH << 14) / best.max(1);
                ((middle * i32::from(scale as i16)) >> 14) as i16
            } else {
                best as i16
            };
        } else {
            state.lag_q8 = (self.shape.rate as i32 * 18) << 8;
        }
        state.filter_q12 = parameters.filters_q12[1];
        state.scale_q14 = parameters.scale_q14;
        state.gains_q16 = [
            parameters.gains_q16[subframes - 2],
            parameters.gains_q16[subframes - 1],
        ];
        state.subframe = self.shape.subframe();
        state.subframes = subframes;
    }

    /// Continues the voice of the frames before, and returns its lag.
    fn conceal(&mut self, out: &mut [i16]) -> usize {
        let Shape { subframes, .. } = self.shape;
        let (subframe, memory, order) = (self.shape.subframe(), self.memory, self.order);
        let state = &mut self.concealment;
        let gains = state.gains_q16.map(|gain| gain >> 6);
        if self.first {
            state.filter_q12 = [0; MAX_ORDER];
        }

        // Take the noise from the quieter one of the last two subframes.
        let mut loudness = [(0, 0); 2];
        for (k, loudness) in loudness.iter_mut().enumerate() {
            let mut scaled = [0i16; 80];
            let from = (k + subframes - 2) * subframe;
            let excitation = &self.excitation_q14[from..from + subframe];
            for (to, &value) in scaled.iter_mut().zip(excitation) {
                *to = saturate(mul_ww(value, gains[k]) >> 8);
            }
            *loudness = energy(&scaled[..subframe]);
        }
        let quieter = loudness[0].0 >> loudness[1].1 < loudness[1].0 >> loudness[0].1;
        let blocks = state.subframes - usize::from(quieter);
        let from = (blocks * state.subframe).saturating_sub(128);
        let noise: &[i32; 128] = self.excitation_q14[from..].first_chunk().unwrap();

        let later = usize::from(self.lost > 0);
        let harmonic_q15 = [32440, 31130][later];
        let mut noise_gain_q15 = if self.kind == VOICED {
            [31130, 26214][later]
        } else {
            [32440, 29491][later]
        };
        expand_short(&mut state.filter_q12[..order], 64881);
        let filter = state.filter_q12;
        let mut noise_q14 = i32::from(state.noise_q14);
        if self.lost == 0 {
            noise_q14 = 1 << 14;
            if self.kind == VOICED {
                for tap in state.taps_q14 {
                    noise_q14 = i32::from((noise_q14 - i32::from(tap)) as i16);
                }
                noise_q14 = (noise_q14.max(3277) * i32::from(state.scale_q14 as i16)) >> 14;
            } else {
                let gain = inverse_gain(&filter[..order]);
                let gain = gain.clamp(1 << 22, 1 << 27) << 3;
                noise_gain_q15 = mul_wb(gain, noise_gain_q15) >> 14;
            }
        }

        let mut seed = state.seed;
        let mut lag = round(state.lag_q8, 8) as usize;
        let mut history = [0i32; MAX_MEMORY + MAX_FRAME];
        let inverse = invert(state.gains_q16[1], 46).min(i32::MAX >> 1);
        let reach = lag + TAPS / 2;
        whiten(
            &self.output[memory - reach - order..memory],
            &filter[..order],
            inverse,
            &mut history[memory - reach..memory],
        );
        let taps = &mut state.taps_q14;
        let mut end = memory;
        for _ in 0..subframes {
            for _ in 0..subframe {
                let mut sum = 2i32;
                for (j, &tap) in taps.iter().enumerate() {
                    let value = history[end - lag + TAPS / 2 - j];
                    sum = sum.wrapping_add(mul_wb(value, i32::from(tap)));
                }
                seed = random(seed);
                let value = noise[(seed >> 25) as usize & 127];
                sum = sum.wrapping_add(mul_wb(value, noise_q14));
                history[end] = sum.wrapping_shl(2);
                end += 1;
            }
            for tap in taps.iter_mut() {
                *tap = ((harmonic_q15 * i32::from(*tap)) >> 15) as i16;
            }
            noise_q14 = i32::from(((noise_q14 * i32::from(noise_gain_q15 as i16)) >> 15) as i16);
            state.lag_q8 += mul_wb(state.lag_q8, 655);
            state.lag_q8 = state.lag_q8.min((18 * self.shape.rate as i32) << 8);
            lag = round(state.lag_q8, 8) as usize;
        }
        state.seed = seed;
        state.noise_q14 = noise_q14 as i16;
        synthesize(
            &history[memory..memory + subframes * subframe],
            &filter,
            order,
            &mut self.state_q14,
            gains[1],
            out,
        );
        lag
    }

    /// Learns the noise between the words, and plays it when frames are missing.
    fn comfort(&mut self, gains: Option<[i32; MAX_SUBFRAMES]>, out: &mut [i16]) {
        let (subframe, order) = (self.shape.subframe(), self.order);
        let state = &mut self.comfort;
        if state.rate != self.shape.rate {
            let step = (32767 / (order as i32 + 1)) as i16;
            for (i, value) in state.spectrum_q15[..order].iter_mut().enumerate() {
                *value = step * (i as i16 + 1);
            }
            state.gain_q16 = 0;
            state.seed = 3176576;
            state.rate = self.shape.rate;
        }
        if let Some(gains) = gains {
            if self.kind == INACTIVE {
                for (smooth, &now) in state.spectrum_q15.iter_mut().zip(&self.spectrum_q15) {
                    let step = i32::from(now) - i32::from(*smooth);
                    *smooth = (i32::from(*smooth) + mul_wb(step, 16348)) as i16;
                }
                let gains = &gains[..self.shape.subframes];
                let mut loudest = 0;
                let mut at = 0;
                for (i, &gain) in gains.iter().enumerate() {
                    if gain > loudest {
                        loudest = gain;
                        at = i;
                    }
                }
                state
                    .excitation_q14
                    .copy_within(..(gains.len() - 1) * subframe, subframe);
                state.excitation_q14[..subframe]
                    .copy_from_slice(&self.excitation_q14[at * subframe..][..subframe]);
                for &gain in gains {
                    state.gain_q16 += mul_wb(gain.wrapping_sub(state.gain_q16), 4634);
                    if mul_ww(state.gain_q16, 46396) > gain {
                        state.gain_q16 = gain;
                    }
                }
            }
            // Like the reference, which leaves the rest of it alone.
            state.state_q14[..order].fill(0);
            return;
        }

        let lost = mul_ww(
            i32::from(self.concealment.noise_q14),
            self.concealment.gains_q16[1],
        );
        let gain = if lost >= 1 << 21 || state.gain_q16 > 1 << 23 {
            let (lost, noise) = (lost >> 16, state.gain_q16 >> 16);
            let rest = (noise * noise).wrapping_sub((lost * lost).wrapping_shl(5));
            square_root(rest).wrapping_shl(16)
        } else {
            let rest = mul_ww(state.gain_q16, state.gain_q16).wrapping_sub(mul_ww(lost, lost) << 5);
            square_root(rest).wrapping_shl(8)
        };
        let mut noise = [0i32; MAX_FRAME];
        let mut mask = 255;
        while mask > out.len() {
            mask >>= 1;
        }
        for value in &mut noise[..out.len()] {
            state.seed = random(state.seed);
            *value = state.excitation_q14[(state.seed >> 24) as usize & mask];
        }
        let mut filter = [0; MAX_ORDER];
        to_filter(&state.spectrum_q15[..order], &mut filter);
        let mut samples = [0i16; MAX_FRAME];
        let samples = &mut samples[..out.len()];
        synthesize(
            &noise[..out.len()],
            &filter,
            order,
            &mut state.state_q14,
            gain >> 6,
            samples,
        );
        for (to, &from) in out.iter_mut().zip(samples.iter()) {
            *to = to.saturating_add(from);
        }
    }

    /// Fades in the first frame after a loss.
    fn glue(&mut self, out: &mut [i16]) {
        let state = &mut self.concealment;
        if self.lost > 0 {
            (state.energy, state.energy_shift) = energy(out);
            state.last_lost = true;
            return;
        }
        if !std::mem::take(&mut state.last_lost) {
            return;
        }
        let (mut now, shift) = energy(out);
        if shift > state.energy_shift {
            state.energy >>= shift - state.energy_shift;
        } else {
            now >>= state.energy_shift - shift;
        }
        if now <= state.energy {
            return;
        }
        let zeros = state.energy.leading_zeros() as i32 - 1;
        state.energy = state.energy.wrapping_shl(zeros as u32);
        now >>= (24 - zeros).max(0);
        let mut gain = square_root(state.energy / now.max(1)) << 4;
        let slope = ((1 << 16) - gain) / out.len() as i32 * 4;
        for sample in out {
            *sample = mul_wb(gain, i32::from(*sample)) as i16;
            gain += slope;
            if gain > 1 << 16 {
                break;
            }
        }
    }
}

/// Brings 8, 12 and 16 kHz to 16 kHz, all with the same delay.
#[derive(Clone, Default)]
struct Upsampler {
    rate: usize,
    late: [i16; 12],
    allpass: [i32; 6],
    fir: [i16; 8],
}

impl Upsampler {
    fn run(&mut self, input: &[i16], out: &mut [i16]) {
        let delay = match self.rate {
            8 => 2,
            12 => 4,
            _ => 12,
        };
        let mut joined = [0i16; 12 + MAX_FRAME];
        joined[..delay].copy_from_slice(&self.late[..delay]);
        joined[delay..delay + input.len()].copy_from_slice(input);
        self.late[..delay].copy_from_slice(&joined[input.len()..input.len() + delay]);
        let input = &joined[..input.len()];
        match self.rate {
            8 => self.double(input, out),
            12 => {
                let mut doubled = [0i16; 8 + 480];
                doubled[..8].copy_from_slice(&self.fir);
                self.double(input, &mut doubled[8..8 + 2 * input.len()]);
                // Every third sample of the doubled signal gives two.
                for (k, out) in out.iter_mut().enumerate() {
                    let at = 3 * k / 2;
                    let phase = if k % 2 == 0 { 0 } else { 6 };
                    let window: &[i16; 8] = doubled[at..].first_chunk().unwrap();
                    let left = &RESAMPLER_FRAC_FIR_12[phase];
                    let right = &RESAMPLER_FRAC_FIR_12[11 - phase];
                    let mut sum = 0i32;
                    for i in 0..4 {
                        sum += i32::from(window[i]) * i32::from(left[i]);
                        sum += i32::from(window[7 - i]) * i32::from(right[i]);
                    }
                    *out = saturate(round(sum, 15));
                }
                self.fir
                    .copy_from_slice(&doubled[2 * input.len()..2 * input.len() + 8]);
            }
            _ => out.copy_from_slice(input),
        }
    }

    fn double(&mut self, input: &[i16], out: &mut [i16]) {
        const EVEN: [i32; 3] = [1746, 14986, 39083 - 65536];
        const ODD: [i32; 3] = [6854, 25769, 55542 - 65536];
        let (even, odd) = self.allpass.split_at_mut(3);
        for (&sample, out) in input.iter().zip(out.as_chunks_mut::<2>().0) {
            let sample = i32::from(sample) << 10;
            *out = [allpass(sample, even, &EVEN), allpass(sample, odd, &ODD)];
        }
    }
}

#[inline(always)]
fn allpass(sample: i32, states: &mut [i32], filter: &[i32; 3]) -> i16 {
    let mut value = sample;
    for (i, (state, &by)) in states.iter_mut().zip(filter).enumerate() {
        let difference = value.wrapping_sub(*state);
        let mut step = mul_wb(difference, by);
        if i == 2 {
            step = step.wrapping_add(difference);
        }
        let next = state.wrapping_add(step);
        *state = value.wrapping_add(step);
        value = next;
    }
    saturate(round(value, 10))
}

/// Both channels of the speech layer. The output is always the middle one.
#[derive(Clone)]
pub struct Silk {
    channels: usize,
    frames: usize,
    done: usize,
    headers: [Header; 2],
    middle_only: bool,
    voice: Voice,
    upsampler: Upsampler,
    /// The last sample of the frame before: the stereo filter of the reference has this delay.
    last: i16,
    shape: Shape,
}

impl Silk {
    pub fn new() -> Self {
        Self {
            channels: 0,
            frames: 0,
            done: 0,
            headers: Default::default(),
            middle_only: false,
            voice: Voice::new(),
            upsampler: Upsampler::default(),
            last: 0,
            shape: Shape::default(),
        }
    }

    /// Starts over, as after a part without speech.
    pub fn reset(&mut self) {
        *self = Self {
            channels: self.channels,
            ..Self::new()
        };
    }

    /// Prepares for a packet of `milliseconds`: 10, 20, 40 or 60. The rate is in kHz, and it
    /// stays the same when the packet is lost.
    pub fn start(&mut self, milliseconds: usize, coded: Option<(usize, usize)>) {
        if let Some((channels, rate)) = coded {
            if channels > self.channels {
                self.headers[1] = Header::default();
            }
            self.channels = channels;
            self.shape.rate = rate;
        }
        self.frames = milliseconds.div_ceil(20);
        self.done = 0;
        self.shape.subframes = if milliseconds == 10 { 2 } else { 4 };
        self.voice.set_shape(self.shape);
        if self.upsampler.rate != self.shape.rate {
            self.upsampler = Upsampler {
                rate: self.shape.rate,
                ..Upsampler::default()
            };
        }
    }

    fn read_headers(&mut self, range: &mut RangeDecoder) {
        let headers = &mut self.headers[..self.channels];
        let mut any = [false; 2];
        for (header, any) in headers.iter_mut().zip(&mut any) {
            for active in &mut header.active[..self.frames] {
                *active = range.bit(1);
            }
            *any = range.bit(1);
        }
        for (header, any) in headers.iter_mut().zip(any) {
            header.redundant = [false; 3];
            if any {
                let flags = match self.frames {
                    1 => 1,
                    2 => range.symbol(&LBRR_FLAGS_2_ICDF) + 1,
                    _ => range.symbol(&LBRR_FLAGS_3_ICDF) + 1,
                };
                for (i, redundant) in header.redundant[..self.frames].iter_mut().enumerate() {
                    *redundant = flags >> i & 1 == 1;
                }
            }
        }
        // The copies of earlier frames, for when those were lost, are only skipped.
        let mut pulses = [0; MAX_FRAME];
        for i in 0..self.frames {
            for n in 0..self.channels {
                if !self.headers[n].redundant[i] {
                    continue;
                }
                if self.channels == 2 && n == 0 {
                    skip_prediction(range);
                    if !self.headers[1].redundant[i] {
                        range.symbol(&STEREO_ONLY_CODE_MID_ICDF);
                    }
                }
                let header = &mut self.headers[n];
                let coding = if i > 0 && header.redundant[i - 1] {
                    Coding::Conditional
                } else {
                    Coding::Independent
                };
                header.read(range, self.shape, true, coding);
                read_pulses(range, &mut pulses, &header.indices, self.shape.frame());
            }
        }
    }

    /// Decodes the next frame of the packet, or makes one up if there is no packet. Returns
    /// the number of samples.
    pub fn frame(&mut self, range: Option<&mut RangeDecoder>, out: &mut [i16; MAX_FRAME]) -> usize {
        let length = self.shape.frame();
        let mut samples = [0i16; 1 + MAX_FRAME];
        samples[0] = self.last;
        let voice = &mut samples[1..=length];
        if let Some(range) = range {
            if self.done == 0 {
                self.read_headers(range);
            }
            let mut middle_only = false;
            if self.channels == 2 {
                skip_prediction(range);
                if !self.headers[1].active[self.done] {
                    middle_only = range.symbol(&STEREO_ONLY_CODE_MID_ICDF) == 1;
                }
            }
            for n in 0..self.channels {
                if n == 1 && middle_only {
                    break;
                }
                let coding = if self.done == 0 {
                    Coding::Independent
                } else if n == 1 && self.middle_only {
                    Coding::IndependentNoScaling
                } else {
                    Coding::Conditional
                };
                let header = &mut self.headers[n];
                header.read(range, self.shape, header.active[self.done], coding);
                let mut pulses = [0; MAX_FRAME];
                read_pulses(range, &mut pulses, &header.indices, length);
                if n == 0 {
                    self.voice
                        .frame(Some((&mut header.indices, &pulses, coding)), voice);
                }
            }
            self.middle_only = middle_only;
        } else {
            self.voice.frame(None, voice);
            // Do not hold back the volume after a loss.
            self.voice.gain_index = 10;
        }
        self.done += 1;
        self.last = samples[length];
        let size = length * 16 / self.shape.rate;
        self.upsampler.run(&samples[..length], &mut out[..size]);
        size
    }
}

fn skip_prediction(range: &mut RangeDecoder) {
    range.symbol(&STEREO_PRED_JOINT_ICDF);
    for _ in 0..2 {
        range.symbol(&UNIFORM3_ICDF);
        range.symbol(&UNIFORM5_ICDF);
    }
}
