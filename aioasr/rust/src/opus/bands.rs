//! The bands of a frame of the music layer: how many bits each one gets, and its shape.

use super::celt::HEARD;
use super::celt_tables::*;
use super::range::RangeDecoder;

const COUNT: usize = 21;
/// Bits are counted in eighths.
const BIT: i32 = 8;
/// 20 ms of all bands.
pub const MAX_BINS: usize = 800;
const WIDEST: usize = 176;

const AGGRESSIVE: usize = 3;

fn noise(seed: u32) -> u32 {
    seed.wrapping_mul(1664525).wrapping_add(1013904223)
}

/// Gives a part of the spectrum the energy of `gain`, squared.
pub fn normalize(bins: &mut [f32], gain: f32) {
    let energy: f32 = 1e-15 + bins.iter().map(|x| x * x).sum::<f32>();
    let by = gain / energy.sqrt();
    for bin in bins {
        *bin *= by;
    }
}

/// How many pulses fit in a number of bits, for each kind of band.
struct Counts {
    rows: [u8; 105],
    counts: [[u8; 256]; KINDS],
}

const KINDS: usize = 23;
static COUNTS: Counts = Counts::new();

impl Counts {
    const fn new() -> Self {
        let mut out = Self {
            rows: [0; 105],
            counts: [[0; 256]; KINDS],
        };
        let mut starts = [-1; KINDS];
        let mut used = 0;
        let mut i = 0;
        while i < out.rows.len() {
            let start = CACHE_INDEX[i] as i32;
            let mut row = 0;
            while row < used && starts[row] != start {
                row += 1;
            }
            if row == used && start >= 0 {
                starts[row] = start;
                used += 1;
                let most = CACHE_BITS[start as usize] as i32;
                let mut bits = 0;
                while bits < 256 {
                    // The first one that takes as many bits, or the one before it.
                    let mut high = 1;
                    while high < most && (CACHE_BITS[(start + high) as usize] as i32) < bits - 1 {
                        high += 1;
                    }
                    let above = CACHE_BITS[(start + high) as usize] as i32 - (bits - 1);
                    let below = if high == 1 {
                        bits
                    } else {
                        bits - 1 - CACHE_BITS[(start + high - 1) as usize] as i32
                    };
                    out.counts[row][bits as usize] = if below <= above {
                        high as u8 - 1
                    } else {
                        high as u8
                    };
                    bits += 1;
                }
            }
            out.rows[i] = row as u8;
            i += 1;
        }
        assert!(used == KINDS);
        out
    }
}

/// How a frame is coded.
pub struct Bands {
    pub channels: usize,
    end: usize,
    /// The length of the frame is `2.5 ms << size`.
    pub size: usize,
    blocks: usize,
    /// How much each band trades between time and frequency.
    change: [i32; COUNT],
    spread: usize,
    /// The bits for the shape of each band.
    pub pulses: [i32; COUNT],
    /// The bits for its level.
    pub fine: [i32; COUNT],
    /// It gets one of the last bits only when others did not want them.
    pub late: [bool; COUNT],
    coded: usize,
    intensity: usize,
    dual: bool,
    balance: i32,
    total: i32,
    /// Short blocks can end up empty, and noise can fill them.
    pub can_collapse: bool,
    /// Which blocks of a band are not empty.
    pub masks: [[u8; COUNT]; 2],
}

impl Bands {
    pub fn read(
        range: &mut RangeDecoder,
        channels: usize,
        end: usize,
        size: usize,
        short: bool,
    ) -> Self {
        let bits = 8 * range.len() as i32;
        let mut bands = Self {
            channels,
            end,
            size,
            blocks: if short { 1 << size } else { 1 },
            change: [0; COUNT],
            spread: 2,
            pulses: [0; COUNT],
            fine: [0; COUNT],
            late: [false; COUNT],
            coded: 0,
            intensity: 0,
            dual: false,
            balance: 0,
            total: 0,
            can_collapse: false,
            masks: [[0; COUNT]; 2],
        };
        bands.read_changes(range, short);
        if range.tell() + 4 <= bits {
            bands.spread = range.symbol_bits(&[25, 23, 2, 0], 5) as usize;
        }

        let mut caps = [0; COUNT];
        for (i, cap) in caps.iter_mut().enumerate() {
            let width = i32::from(BANDS[i + 1] - BANDS[i]) << size;
            let share = i32::from(CAPS[2 * size + channels - 1][i]) + 64;
            *cap = (share * channels as i32 * width) >> 2;
        }
        let mut left = bits * BIT;
        let mut chance = 6;
        let mut boosts = [0; COUNT];
        for i in 0..end {
            let width = (channels as i32 * i32::from(BANDS[i + 1] - BANDS[i])) << size;
            let step = (width * BIT).min(width.max(6 * BIT));
            let mut logp = chance;
            while range.tell_eighths() + logp * BIT < left && boosts[i] < caps[i] {
                if !range.bit(logp as u32) {
                    break;
                }
                boosts[i] += step;
                left -= step;
                logp = 1;
            }
            if boosts[i] > 0 {
                chance = (chance - 1).max(2);
            }
        }
        let trim = if range.tell_eighths() + 6 * BIT <= left {
            range.symbol_bits(&[126, 124, 119, 109, 87, 41, 19, 9, 4, 2, 0], 7)
        } else {
            5
        };
        let mut left = bits * BIT - range.tell_eighths() - 1;
        bands.can_collapse = short && size >= 2 && left >= (size as i32 + 2) * BIT;
        bands.total = bits * BIT;
        if bands.can_collapse {
            left -= BIT;
            bands.total -= BIT;
        }
        bands.allocate(range, &boosts, &caps, trim, left);
        bands
    }

    fn read_changes(&mut self, range: &mut RangeDecoder, short: bool) {
        let mut budget = 8 * range.len() as i32;
        let mut tell = range.tell();
        let mut logp = if short { 2 } else { 4 };
        let choice = self.size > 0 && tell + logp < budget;
        budget -= i32::from(choice);
        let mut now = false;
        let mut changed = false;
        for change in &mut self.change[..self.end] {
            if tell + logp <= budget {
                now ^= range.bit(logp as u32);
                tell = range.tell();
                changed |= now;
            }
            *change = i32::from(now);
            logp = if short { 4 } else { 5 };
        }
        let table = &TF_SELECT[self.size][4 * usize::from(short)..][..4];
        let mut from = 0;
        if choice && table[usize::from(changed)] != table[2 + usize::from(changed)] && range.bit(1)
        {
            from = 2;
        }
        for change in &mut self.change[..self.end] {
            *change = i32::from(table[from + *change as usize]);
        }
    }

    fn width(&self, band: usize) -> i32 {
        i32::from(BANDS[band + 1] - BANDS[band])
    }

    /// Shares out the bits as the encoder did.
    fn allocate(
        &mut self,
        range: &mut RangeDecoder,
        boosts: &[i32; COUNT],
        caps: &[i32; COUNT],
        trim: i32,
        total: i32,
    ) {
        let (end, size) = (self.end, self.size);
        let channels = self.channels as i32;
        let stereo = u32::from(channels == 2);
        let floor = channels * BIT;
        let mut total = total.max(0);
        let mut for_skip = if total >= BIT { BIT } else { 0 };
        total -= for_skip;
        let mut for_intensity = 0;
        let mut for_dual = 0;
        if channels == 2 {
            for_intensity = i32::from(LOG2_FRACTION[end]);
            if for_intensity > total {
                for_intensity = 0;
            } else {
                total -= for_intensity;
                for_dual = if total >= BIT { BIT } else { 0 };
                total -= for_dual;
            }
        }
        let mut least = [0; COUNT];
        let mut tilt = [0; COUNT];
        for j in 0..end {
            let width = self.width(j);
            least[j] = floor.max((((3 * width) << size) * BIT) >> 4);
            tilt[j] = (channels
                * width
                * (trim - 5 - size as i32)
                * (end - j - 1) as i32
                * (1 << (size + 3)))
                >> 6;
            if width << size == 1 {
                tilt[j] -= floor;
            }
        }
        let row = |row: usize| {
            let mut out = [0; COUNT];
            for j in 0..COUNT {
                let width = i32::from(BANDS[j + 1] - BANDS[j]);
                let bits = (channels * width * i32::from(ALLOCATION[row][j])) << size >> 2;
                out[j] = if bits > 0 { (bits + tilt[j]).max(0) } else { 0 };
            }
            out
        };
        // All bands up to the last one that has enough count in full.
        let sum = |bits: &[i32; COUNT]| {
            let enough = (0..end).rev().find(|&j| bits[j] >= least[j]);
            let full = enough.map_or(0, |j| j + 1);
            let mut sum = 0;
            for j in 0..full {
                sum += bits[j].min(caps[j]);
            }
            for &bits in &bits[full..end] {
                sum += if bits >= floor { floor } else { 0 };
            }
            sum
        };
        let (mut low, mut high) = (1, ALLOCATION.len() - 1);
        while low <= high {
            let middle = (low + high) / 2;
            let mut bits = row(middle);
            for j in 0..COUNT {
                bits[j] += boosts[j];
            }
            if sum(&bits) > total {
                high = middle - 1;
            } else {
                low = middle + 1;
            }
        }
        let (low, high) = (low - 1, low);
        let mut from = [0; COUNT];
        let mut step = [0; COUNT];
        let mut first_skip = 0;
        let low_row = row(low);
        let high_row = if high < ALLOCATION.len() {
            row(high)
        } else {
            std::array::from_fn(|j| (caps[j] + tilt[j]).max(0))
        };
        for j in 0..end {
            let mut to = high_row[j];
            from[j] = low_row[j];
            if low > 0 {
                from[j] += boosts[j];
            }
            to += boosts[j];
            if boosts[j] > 0 {
                first_skip = j;
            }
            step[j] = (to - from[j]).max(0);
        }
        let (mut low, mut high) = (0, 64);
        for _ in 0..6 {
            let middle = (low + high) / 2;
            let mut bits = [0; COUNT];
            for j in 0..COUNT {
                bits[j] = from[j] + ((middle * step[j]) >> 6);
            }
            if sum(&bits) > total {
                high = middle;
            } else {
                low = middle;
            }
        }
        let bits = &mut self.pulses;
        let mut used = 0;
        let mut done = false;
        for j in (0..end).rev() {
            let mut now = from[j] + ((low * step[j]) >> 6);
            if now < least[j] && !done {
                now = if now >= floor { floor } else { 0 };
            } else {
                done = true;
            }
            bits[j] = now.min(caps[j]);
            used += bits[j];
        }

        // The last bands can be left out.
        let mut coded = end;
        loop {
            let j = coded - 1;
            if j <= first_skip {
                total += std::mem::take(&mut for_skip);
                break;
            }
            let left = total - used;
            let all = i32::from(BANDS[coded]);
            let each = left / all;
            let rest = (left - all * each - i32::from(BANDS[j])).max(0);
            let width = i32::from(BANDS[coded] - BANDS[j]);
            let mut band = bits[j] + each * width + rest;
            if band >= least[j].max(floor + BIT) {
                if range.bit(1) {
                    break;
                }
                used += BIT;
                band -= BIT;
            }
            used -= bits[j] + for_intensity;
            if for_intensity > 0 {
                for_intensity = i32::from(LOG2_FRACTION[j]);
            }
            used += for_intensity;
            bits[j] = if band >= floor { floor } else { 0 };
            used += bits[j];
            coded -= 1;
        }
        self.coded = coded;
        if for_intensity > 0 {
            self.intensity = range.uniform(coded as u32 + 1) as usize;
        }
        if self.intensity == 0 {
            total += for_dual;
            for_dual = 0;
        }
        self.dual = for_dual > 0 && range.bit(1);

        let mut left = total - used;
        let all = i32::from(BANDS[coded]);
        let each = left / all;
        left -= all * each;
        for j in 0..coded {
            let width = i32::from(BANDS[j + 1] - BANDS[j]);
            let more = left.min(width);
            bits[j] += each * width + more;
            left -= more;
        }

        // Part of the bits of each band are for a finer level.
        let mut balance = 0;
        for j in 0..coded {
            let width = i32::from(BANDS[j + 1] - BANDS[j]) << size;
            let now = bits[j] + balance;
            let mut excess;
            if width > 1 {
                excess = (now - caps[j]).max(0);
                bits[j] = now - excess;
                let joint = channels == 2 && width > 2 && !self.dual && j < self.intensity;
                let share = channels * width + i32::from(joint);
                let log = share * (i32::from(LOG_N[j]) + size as i32 * BIT);
                let mut offset = (log >> 1) - share * 21;
                if width == 2 {
                    offset += (share * BIT) >> 2;
                }
                if bits[j] + offset < share * 2 * BIT {
                    offset += log >> 2;
                } else if bits[j] + offset < share * 3 * BIT {
                    offset += log >> 3;
                }
                let mut fine = ((bits[j] + offset + share * (BIT / 2)).max(0) / share) >> 3;
                if channels * fine > bits[j] >> 3 {
                    fine = bits[j] >> stereo >> 3;
                }
                fine = fine.min(8);
                self.late[j] = fine * share * BIT >= bits[j] + offset;
                bits[j] -= channels * fine * BIT;
                self.fine[j] = fine;
            } else {
                excess = (now - floor).max(0);
                bits[j] = now - excess;
                self.fine[j] = 0;
                self.late[j] = true;
            }
            if excess > 0 {
                let more = (excess >> (stereo + 3)).min(8 - self.fine[j]);
                self.fine[j] += more;
                let more = more * floor;
                self.late[j] = more >= excess - balance;
                excess -= more;
            }
            balance = excess;
        }
        self.balance = balance;
        for j in coded..end {
            self.fine[j] = bits[j] >> stereo >> 3;
            bits[j] = 0;
            self.late[j] = self.fine[j] < 1;
        }
    }

    /// Reads the shapes of the bands to `bins`. Bands above 8 kHz are read, but not written.
    ///
    /// `shapes` is for what the bands before looked like, to fill the ones without any bits.
    pub fn decode(
        &mut self,
        range: &mut RangeDecoder,
        bins: &mut [[f32; MAX_BINS]; 2],
        shapes: &mut [[f32; MAX_BINS]; 2],
        seed: &mut u32,
    ) {
        let size = self.size;
        let blocks = self.blocks;
        let edge = |band: usize| usize::from(BANDS[band]) << size;
        let mut dual = self.dual;
        let mut balance = self.balance;
        let mut fold = 0;
        let mut update = true;
        let [first, second] = bins;
        let mut reader = Reader {
            range,
            band: 0,
            intensity: self.intensity,
            spread: self.spread,
            change: 0,
            left: 0,
            seed: *seed,
            heard: true,
        };
        for i in 0..self.end {
            let (start, stop) = (edge(i), edge(i + 1));
            let width = stop - start;
            let last = i == self.end - 1;
            reader.band = i;
            // The noise in short blocks depends on how much of it there was in all bands.
            reader.heard = i < HEARD || self.can_collapse;
            let tell = reader.range.tell_eighths();
            if i > 0 {
                balance -= tell;
            }
            let left = self.total - tell - 1;
            reader.left = left;
            let bits = if i < self.coded {
                let share = balance / (self.coded - i).min(3) as i32;
                (self.pulses[i] + share).min(left + 1).clamp(0, 16383)
            } else {
                0
            };
            if (start >= width || i == 1) && (update || fold == 0) {
                fold = i;
            }
            let change = self.change[i];
            reader.change = change;
            let mut from = None;
            let all = (1u32 << blocks) - 1;
            let mut masks = [all; 2];
            if fold != 0 && (self.spread != AGGRESSIVE || blocks > 1 || change < 0) {
                let low = edge(fold).saturating_sub(width);
                from = Some(low);
                let mut first = fold - 1;
                while edge(first) > low {
                    first -= 1;
                }
                let mut end = fold;
                while end < i && edge(end) < low + width {
                    end += 1;
                }
                masks = [0; 2];
                for (mask, masks) in masks.iter_mut().zip(&self.masks) {
                    for &band in &masks[first..end] {
                        *mask |= u32::from(band);
                    }
                }
            }
            if dual && i == self.intensity {
                dual = false;
                let (a, b) = shapes.split_at_mut(1);
                for (a, b) in a[0][..start].iter_mut().zip(&b[0]) {
                    *a = 0.5 * (*a + b);
                }
            }
            let keep = !last && (i + 1 < HEARD || self.can_collapse);
            let x = &mut first[start..stop];
            let y = &mut second[start..stop];
            let [shape_x, shape_y] = &mut *shapes;
            let (past_x, now_x) = shape_x.split_at_mut(start);
            let past = from.map(|from| &past_x[from..from + width]);
            let now = keep.then(|| &mut now_x[..width]);
            let shape = Shape {
                blocks,
                size: size as i32,
                gain: 1.0,
            };

            let out = if dual {
                let a = reader.band(x, bits / 2, past, now, masks[0], shape);
                let (past_y, now_y) = shape_y.split_at_mut(start);
                let past = from.map(|from| &past_y[from..from + width]);
                let now = keep.then(|| &mut now_y[..width]);
                let b = reader.band(y, bits / 2, past, now, masks[1], shape);
                [a, b]
            } else {
                let mask = masks[0] | masks[1];
                let mask = if self.channels == 2 {
                    reader.pair(x, y, bits, past, now, mask, shape)
                } else {
                    reader.band(x, bits, past, now, mask, shape)
                };
                [mask; 2]
            };
            for (masks, out) in self.masks.iter_mut().zip(out) {
                masks[i] = out as u8;
            }
            balance += self.pulses[i] + tell;
            update = bits > width as i32 * BIT;
        }
        *seed = reader.seed;
    }
}

#[derive(Clone, Copy)]
struct Shape {
    blocks: usize,
    size: i32,
    gain: f32,
}

struct Reader<'a, 'b> {
    range: &'a mut RangeDecoder<'b>,
    band: usize,
    intensity: usize,
    spread: usize,
    change: i32,
    left: i32,
    seed: u32,
    heard: bool,
}

/// How a band is split in two halves, or in the middle and the side.
struct Split {
    /// From 0, all in the first part, to 16384, all in the second one.
    angle: i32,
    first: f32,
    second: f32,
    delta: i32,
    used: i32,
}

fn multiply(a: i32, b: i32) -> i32 {
    (16384 + i32::from(a as i16) * i32::from(b as i16)) >> 15
}

fn cosine(x: i32) -> i32 {
    let square = (4096 + x * x) >> 13;
    let inner = multiply(square, 8277 + multiply(-626, square));
    1 + (32767 - square) + multiply(square, -7651 + inner)
}

fn log_tangent(sin: i32, cos: i32) -> i32 {
    let log_cos = 32 - cos.leading_zeros() as i32;
    let log_sin = 32 - sin.leading_zeros() as i32;
    let cos = cos << (15 - log_cos);
    let sin = sin << (15 - log_sin);
    let curve = |x: i32| multiply(x, multiply(x, -2597) + 7932);
    (log_sin - log_cos) * (1 << 11) + curve(sin) - curve(cos)
}

fn root(value: u32) -> i32 {
    f64::from(value).sqrt() as i32
}

impl Reader<'_, '_> {
    fn split(
        &mut self,
        width: usize,
        bits: &mut i32,
        blocks: usize,
        uniform: bool,
        size: i32,
        stereo: bool,
        fill: &mut u32,
    ) -> Split {
        const POWERS: [i32; 8] = [16384, 17866, 19483, 21247, 23170, 25267, 27554, 30048];
        let width = width as i32;
        let cap = i32::from(LOG_N[self.band]) + size * BIT;
        let offset = (cap >> 1) - if stereo && width == 2 { 16 } else { 4 };
        let mut steps = 1;
        if !(stereo && self.band >= self.intensity) {
            let freedom = 2 * width - 1 - i32::from(stereo && width == 2);
            let share = ((*bits + freedom * offset) / freedom)
                .min(*bits - cap - 4 * BIT)
                .min(8 * BIT);
            if share >= BIT / 2 {
                steps = ((POWERS[(share & 7) as usize] >> (14 - (share >> 3))) + 1) >> 1 << 1;
            }
        }
        let tell = self.range.tell_eighths();
        let mut angle = 0;
        if steps != 1 {
            let range = &mut *self.range;
            let half = steps >> 1;
            if stereo && width > 2 {
                let total = 3 * (half + 1) + half;
                let (at, unit) = range.decode(total as u32);
                let at = at as i32;
                let (low, high);
                if at < 3 * (half + 1) {
                    angle = at / 3;
                    (low, high) = (3 * angle, 3 * angle + 3);
                } else {
                    angle = half + 1 + (at - 3 * (half + 1));
                    (low, high) = (at, at + 1);
                }
                range.update(unit, low as u32, high as u32, total as u32);
            } else if uniform || stereo {
                angle = range.uniform(steps as u32 + 1) as i32;
            } else {
                let total = (half + 1) * (half + 1);
                let (at, unit) = range.decode(total as u32);
                let at = at as i32;
                let (low, share);
                if at < (half * (half + 1)) >> 1 {
                    angle = (root(8 * at as u32 + 1) - 1) >> 1;
                    share = angle + 1;
                    low = (angle * (angle + 1)) >> 1;
                } else {
                    angle = (2 * (steps + 1) - root(8 * (total - at - 1) as u32 + 1)) >> 1;
                    share = steps + 1 - angle;
                    low = total - (((steps + 1 - angle) * (steps + 2 - angle)) >> 1);
                }
                range.update(unit, low as u32, (low + share) as u32, total as u32);
            }
            angle = angle * 16384 / steps;
        } else if stereo && *bits > 2 * BIT && self.left > 2 * BIT {
            // One of the channels is turned over, which is not done for mono output.
            self.range.bit(2);
        }
        let used = self.range.tell_eighths() - tell;
        *bits -= used;
        let low = (1u32 << blocks) - 1;
        let (first, second, delta) = match angle {
            0 => {
                *fill &= low;
                (32767, 0, -16384)
            }
            16384 => {
                *fill &= low << blocks;
                (0, 32767, 16384)
            }
            _ => {
                let (first, second) = (cosine(angle), cosine(16384 - angle));
                let delta = multiply((width - 1) << 7, log_tangent(second, first));
                (first, second, delta)
            }
        };
        Split {
            angle,
            first: first as f32 / 32768.0,
            second: second as f32 / 32768.0,
            delta,
            used,
        }
    }

    /// A band with a single bin has only a sign.
    fn single(&mut self, bins: &mut [f32]) {
        let mut negative = false;
        if self.left >= BIT {
            negative = self.range.bits(1) == 1;
            self.left -= BIT;
        }
        bins[0] = if negative { -1.0 } else { 1.0 };
    }

    /// A band of one channel, or a part of it. Returns which blocks are not empty.
    fn part(
        &mut self,
        bins: &mut [f32],
        mut bits: i32,
        past: Option<&[f32]>,
        shape: Shape,
        mut fill: u32,
    ) -> u32 {
        let width = bins.len();
        let from = CACHE_INDEX[(shape.size + 1) as usize * COUNT + self.band] as usize;
        let cache = &CACHE_BITS[from..];
        let most = usize::from(cache[0]);
        if shape.size != -1 && bits > i32::from(cache[most]) + 12 && width > 2 {
            let half = width / 2;
            let (x, y) = bins.split_at_mut(half);
            let size = shape.size - 1;
            if shape.blocks == 1 {
                fill = fill & 1 | fill << 1;
            }
            let blocks = shape.blocks.div_ceil(2);
            let several = shape.blocks > 1;
            let split = self.split(half, &mut bits, blocks, several, size, false, &mut fill);
            let mut delta = split.delta;
            if several && split.angle & 0x3fff != 0 {
                if split.angle > 8192 {
                    delta -= delta >> (4 - size);
                } else {
                    delta = (delta + ((half as i32 * BIT) >> (5 - size))).min(0);
                }
            }
            let mut first = ((bits - delta) / 2).min(bits).max(0);
            let mut second = bits - first;
            self.left -= split.used;
            let (past_x, past_y) = match past {
                Some(past) => {
                    let (x, y) = past.split_at(half);
                    (Some(x), Some(y))
                }
                None => (None, None),
            };
            let of = |gain: f32| Shape {
                blocks,
                size,
                gain: shape.gain * gain,
            };
            let before = self.left;
            let shift = shape.blocks >> 1;
            if first >= second {
                let low = self.part(x, first, past_x, of(split.first), fill);
                let rest = first - (before - self.left);
                if rest > 3 * BIT && split.angle != 0 {
                    second += rest - 3 * BIT;
                }
                low | self.part(y, second, past_y, of(split.second), fill >> blocks) << shift
            } else {
                let high = self.part(y, second, past_y, of(split.second), fill >> blocks) << shift;
                let rest = second - (before - self.left);
                if rest > 3 * BIT && split.angle != 16384 {
                    first += rest - 3 * BIT;
                }
                high | self.part(x, first, past_x, of(split.first), fill)
            }
        } else {
            let row = usize::from(COUNTS.rows[(shape.size + 1) as usize * COUNT + self.band]);
            let mut count = usize::from(COUNTS.counts[row][bits.clamp(0, 255) as usize]);
            let cost = |count: usize| {
                if count == 0 {
                    0
                } else {
                    i32::from(cache[count]) + 1
                }
            };
            self.left -= cost(count);
            while self.left < 0 && count > 0 {
                self.left += cost(count);
                count -= 1;
                self.left -= cost(count);
            }
            if count > 0 {
                let pulses = if count < 8 {
                    count
                } else {
                    (8 + (count & 7)) << ((count >> 3) - 1)
                };
                return self.pulses(bins, pulses, shape);
            }
            if !self.heard {
                return 0;
            }
            let all = (1u32 << shape.blocks) - 1;
            fill &= all;
            if fill == 0 {
                bins.fill(0.0);
                return 0;
            }
            let mask;
            if let Some(past) = past {
                for (bin, past) in bins.iter_mut().zip(past) {
                    self.seed = noise(self.seed);
                    let sign = (!self.seed & 0x8000) << 16;
                    *bin = past + f32::from_bits((1.0f32 / 256.0).to_bits() | sign);
                }
                mask = fill;
            } else {
                for bin in bins.iter_mut() {
                    self.seed = noise(self.seed);
                    *bin = (self.seed as i32 >> 20) as f32;
                }
                mask = all;
            }
            normalize(bins, shape.gain);
            mask
        }
    }

    /// Reads where the pulses of a part of a band are.
    fn pulses(&mut self, bins: &mut [f32], count: usize, shape: Shape) -> u32 {
        let width = bins.len();
        let ways = ways(width, count) + ways(width, count + 1);
        let index = self.range.uniform(ways);
        if !self.heard {
            return 0;
        }
        let energy = place(bins, count, index);
        let blocks = shape.blocks;
        let mask = if blocks > 1 {
            let mut mask = 0;
            for (i, block) in bins.chunks_exact(width / blocks).enumerate() {
                let any = block.iter().fold(0, |any, x| any | x.to_bits() << 1);
                mask |= u32::from(any != 0) << i;
            }
            mask
        } else {
            1
        };
        let gain = shape.gain / energy.sqrt();
        for bin in bins.iter_mut() {
            *bin *= gain;
        }
        spread(bins, blocks, count, self.spread);
        mask
    }

    fn band(
        &mut self,
        bins: &mut [f32],
        bits: i32,
        past: Option<&[f32]>,
        keep: Option<&mut [f32]>,
        mut fill: u32,
        shape: Shape,
    ) -> u32 {
        let width = bins.len();
        if width == 1 {
            self.single(bins);
            if let Some(keep) = keep {
                keep[0] = bins[0];
            }
            return 1;
        }
        let long = shape.blocks == 1;
        let mut change = self.change;
        let recombine = change.max(0) as usize;
        let mut blocks = shape.blocks;
        let mut length = width / blocks;
        let mut scratch = [0.0f32; WIDEST];
        let mut past = past;
        if let Some(from) = past
            && self.heard
            && (recombine > 0 || (length & 1 == 0 && change < 0) || blocks > 1)
        {
            let scratch = &mut scratch[..width];
            scratch.copy_from_slice(from);
            for k in 0..recombine {
                haar(scratch, width >> k, 1 << k);
            }
        }
        for _ in 0..recombine {
            const JOIN: [u32; 16] = [0, 1, 1, 1, 2, 3, 3, 3, 2, 3, 3, 3, 2, 3, 3, 3];
            fill = JOIN[(fill & 15) as usize] | JOIN[(fill >> 4) as usize] << 2;
        }
        blocks >>= recombine;
        length <<= recombine;
        let changed = recombine > 0 || (length & 1 == 0 && change < 0) || shape.blocks > 1;
        let mut divided = 0;
        while length & 1 == 0 && change < 0 {
            if past.is_some() && self.heard {
                haar(&mut scratch[..width], length, blocks);
            }
            fill |= fill << blocks;
            blocks <<= 1;
            length >>= 1;
            divided += 1;
            change += 1;
        }
        let stride = blocks << recombine;
        if past.is_some() && self.heard && changed {
            if blocks > 1 {
                deinterleave(&mut scratch[..width], stride, long);
            }
            past = Some(&scratch[..width]);
        }
        let mut mask = self.part(bins, bits, past, Shape { blocks, ..shape }, fill);
        if !self.heard {
            return 0;
        }
        if blocks > 1 {
            interleave(bins, stride, long);
        }
        for _ in 0..divided {
            blocks >>= 1;
            length <<= 1;
            mask |= mask >> blocks;
            haar(bins, length, blocks);
        }
        for k in 0..recombine {
            const PART: [u32; 16] = [
                0x00, 0x03, 0x0C, 0x0F, 0x30, 0x33, 0x3C, 0x3F, 0xC0, 0xC3, 0xCC, 0xCF, 0xF0, 0xF3,
                0xFC, 0xFF,
            ];
            mask = PART[(mask & 15) as usize];
            haar(bins, width >> k, 1 << k);
        }
        blocks <<= recombine;
        if let Some(keep) = keep {
            let scale = (width as f32).sqrt();
            for (keep, bin) in keep.iter_mut().zip(bins.iter()) {
                *keep = scale * bin;
            }
        }
        mask & ((1 << blocks) - 1)
    }

    /// A band of two channels that are coded together.
    fn pair(
        &mut self,
        x: &mut [f32],
        y: &mut [f32],
        mut bits: i32,
        past: Option<&[f32]>,
        keep: Option<&mut [f32]>,
        mut fill: u32,
        shape: Shape,
    ) -> u32 {
        let width = x.len();
        if width == 1 {
            self.single(x);
            self.single(y);
            if let Some(keep) = keep {
                keep[0] = x[0];
            }
            return 1;
        }
        let all = fill;
        let blocks = shape.blocks;
        let split = self.split(width, &mut bits, blocks, true, shape.size, true, &mut fill);
        if width == 2 {
            let side = if split.angle & 0x3fff != 0 { BIT } else { 0 };
            self.left -= split.used + side;
            let negative = side > 0 && self.range.bits(1) == 1;
            let swapped = split.angle > 8192;
            let (a, b) = if swapped {
                (&mut *y, &mut *x)
            } else {
                (&mut *x, &mut *y)
            };
            // The side is at a right angle to the middle, so that only its sign is left.
            let mask = self.band(a, bits - side, past, keep, all, shape);
            let sign = if negative { -1.0 } else { 1.0 };
            b[0] = -sign * a[1];
            b[1] = sign * a[0];
            for i in 0..2 {
                let (middle, side) = (split.first * x[i], split.second * y[i]);
                x[i] = middle - side;
                y[i] = middle + side;
            }
            return mask;
        }
        let mut middle = ((bits - split.delta) / 2).min(bits).max(0);
        let mut side = bits - middle;
        self.left -= split.used;
        let before = self.left;
        let of_side = Shape {
            gain: split.second,
            ..shape
        };

        let mask = if middle >= side {
            let low = self.band(x, middle, past, keep, fill, shape);
            let rest = middle - (before - self.left);
            if rest > 3 * BIT && split.angle != 0 {
                side += rest - 3 * BIT;
            }
            low | self.band(y, side, None, None, fill >> blocks, of_side)
        } else {
            let high = self.band(y, side, None, None, fill >> blocks, of_side);
            let rest = side - (before - self.left);
            if rest > 3 * BIT && split.angle != 16384 {
                middle += rest - 3 * BIT;
            }
            high | self.band(x, middle, past, keep, fill, shape)
        };
        if self.heard {
            merge(x, y, split.first);
        }
        mask
    }
}

/// Turns the middle and the side into the left and the right.
fn merge(x: &mut [f32], y: &mut [f32], middle: f32) {
    let mut both = 0.0;
    let mut side = 0.0;
    for (x, y) in x.iter().zip(y.iter()) {
        both += x * y;
        side += y * y;
    }
    both *= middle;
    let left = middle * middle + side - 2.0 * both;
    let right = middle * middle + side + 2.0 * both;
    if left < 6e-4 || right < 6e-4 {
        y.copy_from_slice(x);
        return;
    }
    let (left, right) = (1.0 / left.sqrt(), 1.0 / right.sqrt());
    for (x, y) in x.iter_mut().zip(y) {
        let (m, s) = (middle * *x, *y);
        *x = left * (m - s);
        *y = right * (m + s);
    }
}

/// The ways to place at most `count - 1` pulses, among others: `U(n, k)` in the standard.
#[inline(always)]
fn ways(width: usize, count: usize) -> u32 {
    let (row, at) = (width.min(count), width.max(count));
    PULSE_WAYS[usize::from(PULSE_ROWS[row]) + at]
}

/// Places the pulses, and returns the sum of their squares.
fn place(bins: &mut [f32], mut count: usize, mut index: u32) -> f32 {
    let row = |row: usize| &PULSE_WAYS[usize::from(PULSE_ROWS[row])..];
    let mut energy = 0;
    let mut put = |pulses: usize, negative: bool| {
        energy += (pulses * pulses) as i32;
        let pulses = pulses as f32;
        if negative { -pulses } else { pulses }
    };
    let width = bins.len();
    bins.fill(0.0);
    let mut at = 0;
    while at < width - 2 && count > 2 {
        let left = width - at;
        let before = count;
        if count >= left {
            let row = row(left);
            let half = row[count + 1];
            let negative = index >= half;
            if negative {
                index -= half;
            }
            let mut below;
            if row[left] > index {
                count = left;
                loop {
                    count -= 1;
                    below = ways(count, left);
                    if below <= index {
                        break;
                    }
                }
            } else {
                below = row[count];
                while below > index {
                    count -= 1;
                    below = row[count];
                }
            }
            index -= below;
            bins[at] = put(before - count, negative);
        } else {
            // Most bins have no pulses.
            let end = width - 2.max(count);
            let (now, next) = (row(count), row(count + 1));
            let (now, next) = (&now[..=left], &next[..=left]);
            let mut half = 0;
            while at < end {
                let left = width - at;
                half = next[left];
                if index < now[left] || index >= half {
                    break;
                }
                index -= now[left];
                at += 1;
            }
            if at == end {
                continue;
            }
            let left = width - at;
            let negative = index >= half;
            if negative {
                index -= half;
            }
            loop {
                count -= 1;
                let below = ways(count, left);
                if below <= index {
                    index -= below;
                    break;
                }
            }
            bins[at] = put(before - count, negative);
        }
        at += 1;
    }
    if count == 2 {
        // There are `left^2` ways to have the next pulse be positive, and as many for negative
        // ones. Skipping bins takes the difference of two squares, so what is left is a root.
        let left = (width - at) as i32;
        let rest = left * left - index as i32;
        let negative = rest <= 0;
        let next = root(rest.unsigned_abs() - u32::from(!negative));
        at += (left - 1 - next) as usize;
        let more = if negative {
            -rest - next * next
        } else {
            (next + 1) * (next + 1) - rest
        };
        count = usize::from(more > 0);
        bins[at] = put(2 - count, negative);
        index = (more - 1).max(0) as u32;
        at += 1;
    }
    if count == 1 {
        let last = 2 * (width - at) as u32 - 1;
        let negative = index > last - index;
        at += index.min(last - index) as usize;
        bins[at] = put(1, negative);
        return energy as f32;
    }
    if count == 0 {
        return energy as f32;
    }
    let half = 2 * count as u32 + 1;
    let negative = index >= half;
    if negative {
        index -= half;
    }
    let rest = index.div_ceil(2);
    if rest > 0 {
        index -= 2 * rest - 1;
    }
    bins[at] = put(count - rest as usize, negative);
    bins[at + 1] = put(rest as usize, index != 0);
    energy as f32
}

/// Spreads the pulses over their neighbors, so that a few pulses do not sound like tones.
fn spread(bins: &mut [f32], blocks: usize, count: usize, spread: usize) {
    let width = bins.len();
    if 2 * count >= width || spread == 0 {
        return;
    }
    let factor = [15, 10, 5][spread - 1];
    let gain = width as f32 / (width + factor * count) as f32;
    // At most 45 degrees, for which a few terms are exact.
    let angle = std::f32::consts::FRAC_PI_4 * gain * gain;
    let x = angle * angle;
    let sin = angle * (1.0 + x * (-1.0 / 6.0 + x * (1.0 / 120.0 - x * (1.0 / 5040.0))));
    let cos = 1.0 + x * (-0.5 + x * (1.0 / 24.0 + x * (-1.0 / 720.0 + x * (1.0 / 40320.0))));
    let mut stride = 0;
    if width >= 8 * blocks {
        stride = 1;
        while (stride * stride + stride) * blocks + (blocks >> 2) < width {
            stride += 1;
        }
    }
    for block in bins.chunks_exact_mut(width / blocks) {
        if stride > 0 {
            rotate(block, stride, sin, cos);
        }
        rotate(block, 1, cos, sin);
    }
}

fn rotate(bins: &mut [f32], stride: usize, cos: f32, sin: f32) {
    let width = bins.len();
    if stride == 1 {
        return rotate_next(bins, cos, sin);
    }
    let mut at = 0;
    let end = width - stride;
    if stride >= 4 {
        while at + 4 <= end {
            rotate_four(&mut bins[at..], stride, cos, sin);
            at += 4;
        }
    }
    let mut turn = |i: usize| {
        let (a, b) = (bins[i], bins[i + stride]);
        bins[i + stride] = cos * b + sin * a;
        bins[i] = cos * a - sin * b;
    };
    for i in at..end {
        turn(i);
    }
    let mut end = end.saturating_sub(stride);
    if stride >= 4 {
        while end >= 4 {
            end -= 4;
            rotate_four(&mut bins[end..], stride, cos, sin);
        }
    }
    let mut turn = |i: usize| {
        let (a, b) = (bins[i], bins[i + stride]);
        bins[i + stride] = cos * b + sin * a;
        bins[i] = cos * a - sin * b;
    };
    for i in (0..end).rev() {
        turn(i);
    }
}

#[inline(always)]
fn rotate_four(bins: &mut [f32], stride: usize, cos: f32, sin: f32) {
    let a: [f32; 4] = *bins.first_chunk().unwrap();
    let b: [f32; 4] = *bins[stride..].first_chunk().unwrap();
    let mut x = [0.0; 4];
    let mut y = [0.0; 4];
    for i in 0..4 {
        x[i] = cos * a[i] - sin * b[i];
        y[i] = cos * b[i] + sin * a[i];
    }
    *bins[stride..].first_chunk_mut().unwrap() = y;
    *bins.first_chunk_mut().unwrap() = x;
}

/// Each bin with the next one, to the end and back.
fn rotate_next(bins: &mut [f32], cos: f32, sin: f32) {
    let width = bins.len();
    let forth = Recursion::new(sin);
    let mut carry = bins[0];
    let mut at = 0;
    while at + 5 <= width {
        let next: [f32; 4] = *bins[at + 1..].first_chunk().unwrap();
        let after = forth.run(next.map(|x| cos * x), carry);
        let before = [carry, after[0], after[1], after[2]];
        let out: &mut [f32; 4] = bins[at..].first_chunk_mut().unwrap();
        for i in 0..4 {
            out[i] = cos * before[i] - sin * next[i];
        }
        carry = after[3];
        at += 4;
    }
    while at + 1 < width {
        let next = bins[at + 1];
        bins[at] = cos * carry - sin * next;
        carry = cos * next + sin * carry;
        at += 1;
    }
    bins[at] = carry;
    if width < 3 {
        return;
    }

    let back = Recursion::new(-sin);
    let mut at = width - 2;
    let mut carry = bins[at];
    while at >= 4 {
        let [d, c, b, a]: [f32; 4] = *bins[at - 4..].first_chunk().unwrap();
        let next = [a, b, c, d];
        let after = back.run(next.map(|x| cos * x), carry);
        let before = [carry, after[0], after[1], after[2]];
        let mut out = [0.0; 4];
        for i in 0..4 {
            out[i] = cos * before[i] + sin * next[i];
        }
        let [a, b, c, d] = out;
        *bins[at - 3..].first_chunk_mut().unwrap() = [d, c, b, a];
        carry = after[3];
        at -= 4;
    }
    while at > 0 {
        let next = bins[at - 1];
        bins[at] = cos * carry + sin * next;
        carry = cos * next - sin * carry;
        at -= 1;
    }
    bins[0] = carry;
}

/// `y[i] = x[i] + by * y[i - 1]`, four at a time.
pub struct Recursion {
    by: f32,
    square: f32,
    powers: [f32; 4],
}

impl Recursion {
    #[inline(always)]
    pub const fn new(by: f32) -> Self {
        let square = by * by;
        Self {
            by,
            square,
            powers: [by, square, square * by, square * square],
        }
    }

    #[inline(always)]
    pub fn run(&self, x: [f32; 4], last: f32) -> [f32; 4] {
        let shifted = [0.0, x[0], x[1], x[2]];
        let mut pairs = [0.0; 4];
        for i in 0..4 {
            pairs[i] = x[i] + self.by * shifted[i];
        }
        let shifted = [0.0, 0.0, pairs[0], pairs[1]];
        let mut out = [0.0; 4];
        for i in 0..4 {
            out[i] = pairs[i] + self.square * shifted[i] + self.powers[i] * last;
        }
        out
    }
}

fn haar(bins: &mut [f32], length: usize, stride: usize) {
    let bins = &mut bins[..length / 2 * 2 * stride];
    match stride {
        1 => {
            let (groups, rest) = bins.as_chunks_mut::<8>();
            for x in groups {
                let a = [x[0], x[2], x[4], x[6]];
                let b = [x[1], x[3], x[5], x[7]];
                let (a, b) = both(a, b);
                *x = [a[0], b[0], a[1], b[1], a[2], b[2], a[3], b[3]];
            }
            haar_by::<1>(rest);
        }
        2 => {
            let (groups, rest) = bins.as_chunks_mut::<8>();
            for x in groups {
                let a = [x[0], x[1], x[4], x[5]];
                let b = [x[2], x[3], x[6], x[7]];
                let (a, b) = both(a, b);
                *x = [a[0], a[1], b[0], b[1], a[2], a[3], b[2], b[3]];
            }
            haar_by::<2>(rest);
        }
        4 => haar_by::<4>(bins),
        8 => haar_by::<8>(bins),
        _ => haar_by::<16>(bins),
    }
}

/// The sum and the difference.
#[inline(always)]
fn both<const N: usize>(a: [f32; N], b: [f32; N]) -> ([f32; N], [f32; N]) {
    use std::f32::consts::FRAC_1_SQRT_2 as HALF;
    let mut sum = [0.0; N];
    let mut difference = [0.0; N];
    for i in 0..N {
        sum[i] = HALF * a[i] + HALF * b[i];
        difference[i] = HALF * a[i] - HALF * b[i];
    }
    (sum, difference)
}

fn haar_by<const N: usize>(bins: &mut [f32]) {
    for pair in bins.as_chunks_mut::<N>().0.as_chunks_mut::<2>().0 {
        let (a, b) = both(pair[0], pair[1]);
        *pair = [a, b];
    }
}

/// The order of blocks that the encoder uses for 2, 4, 8 and 16 of them, all in one table.
static ORDER: [u8; 30] = [
    1, 0, 3, 0, 2, 1, 7, 0, 4, 3, 6, 1, 5, 2, 15, 0, 8, 7, 12, 3, 11, 4, 14, 1, 9, 6, 13, 2, 10, 5,
];

fn place_of(block: usize, stride: usize, ordered: bool) -> usize {
    if ordered {
        usize::from(ORDER[stride - 2 + block])
    } else {
        block
    }
}

/// Puts the bins of each of `stride` blocks next to each other.
fn deinterleave(bins: &mut [f32], stride: usize, ordered: bool) {
    match stride {
        2 => split_by::<2>(bins, ordered),
        4 => split_by::<4>(bins, ordered),
        8 => split_by::<8>(bins, ordered),
        _ => split_by::<16>(bins, ordered),
    }
}

fn split_by<const N: usize>(bins: &mut [f32], ordered: bool) {
    let mut out = [0.0f32; WIDEST];
    let length = bins.len() / N;
    for i in 0..N {
        let to = &mut out[place_of(i, N, ordered) * length..][..length];
        for (to, group) in to.iter_mut().zip(bins.as_chunks::<N>().0) {
            *to = group[i];
        }
    }
    bins.copy_from_slice(&out[..bins.len()]);
}

/// The opposite.
fn interleave(bins: &mut [f32], stride: usize, ordered: bool) {
    match stride {
        2 => join_by::<2>(bins, ordered),
        4 => join_by::<4>(bins, ordered),
        8 => join_by::<8>(bins, ordered),
        _ => join_by::<16>(bins, ordered),
    }
}

fn join_by<const N: usize>(bins: &mut [f32], ordered: bool) {
    let mut out = [0.0f32; WIDEST];
    let length = bins.len() / N;
    for i in 0..N {
        let from = &bins[place_of(i, N, ordered) * length..][..length];
        for (from, group) in from.iter().zip(out.as_chunks_mut::<N>().0) {
            group[i] = *from;
        }
    }
    bins.copy_from_slice(&out[..bins.len()]);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All ways to place the pulses, in their order in the standard.
    fn all(width: usize, count: i32) -> Vec<Vec<i32>> {
        if width == 0 {
            return if count == 0 { vec![vec![]] } else { vec![] };
        }
        let mut out = Vec::new();
        let mut add = |first: i32| {
            for mut rest in all(width - 1, count - first.abs()) {
                rest.insert(0, first);
                out.push(rest);
            }
        };
        (1..=count).rev().for_each(&mut add);
        (0..=count).for_each(|first| add(-first));
        out
    }

    #[test]
    fn places_pulses_in_order() {
        for width in 2..=7 {
            for count in 1..=5 {
                let mut found = std::collections::HashSet::new();
                let total = ways(width, count) + ways(width, count + 1);
                assert_eq!(total as usize, all(width, count as i32).len());
                for index in 0..total {
                    let mut bins = vec![9.0; width];
                    let energy = place(&mut bins, count, index);
                    let pulses: Vec<i32> = bins.iter().map(|&x| x as i32).collect();
                    assert_eq!(pulses.iter().map(|x| x.abs()).sum::<i32>(), count as i32);
                    assert_eq!(pulses.iter().map(|x| x * x).sum::<i32>(), energy as i32);
                    assert!(found.insert(pulses));
                }
            }
        }
    }
}
