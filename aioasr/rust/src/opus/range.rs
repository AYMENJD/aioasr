//! The range decoder of RFC 6716, section 4.1.
//!
//! `range` follows the reference bit for bit, a byte at a time. The value is kept in a 64-bit
//! window with bytes read ahead, so that most symbols do not touch the packet at all.

pub struct RangeDecoder<'a> {
    data: &'a [u8],
    /// The next byte to read from the front.
    front: usize,
    /// The value is in the high half, and `ahead` valid bits follow it.
    window: u64,
    ahead: u32,
    range: u32,
    /// Bits used, before the part of `range` that is still free.
    total: i32,
    /// Raw bits, which are read from the end of the packet.
    raw: u64,
    raw_bits: u32,
    back: usize,
}

impl<'a> RangeDecoder<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        let mut first = [0; 8];
        let size = data.len().min(7);
        first[..size].copy_from_slice(&data[..size]);
        Self {
            data,
            front: 7,
            // The value has 31 bits. That leaves 25 of the 7 bytes, and room below them.
            window: !u64::from_be_bytes(first) >> 1 & !0x7f,
            ahead: 25,
            range: 1 << 31,
            total: 33,
            raw: 0,
            raw_bits: 0,
            back: 0,
        }
    }

    #[cold]
    fn refill(&mut self) {
        while self.ahead <= 24 {
            let byte = self.data.get(self.front).copied().unwrap_or(0);
            self.front += 1;
            self.window |= u64::from(!byte) << (24 - self.ahead);
            self.ahead += 8;
        }
    }

    #[inline(always)]
    fn normalize(&mut self) {
        let shift = ((self.range.wrapping_sub(1)).leading_zeros() - 1) & !7;
        if shift > self.ahead {
            self.refill();
        }
        self.window <<= shift;
        self.ahead -= shift;
        self.range <<= shift;
        self.total += shift as i32;
    }

    /// Takes the symbol that lies from `low`, with the size `range`.
    #[inline(always)]
    fn take(&mut self, low: u32, range: u32) {
        self.window -= u64::from(low) << 32;
        self.range = range;
        self.normalize();
    }

    #[inline(always)]
    fn value(&self) -> u32 {
        (self.window >> 32) as u32
    }

    /// A symbol from an inverse distribution of 8 bits that ends with a zero.
    #[inline(always)]
    pub fn symbol(&mut self, table: &[u8]) -> i32 {
        self.symbol_bits(table, 8)
    }

    #[inline(always)]
    pub fn symbol_bits(&mut self, table: &[u8], bits: u32) -> i32 {
        let unit = self.range >> bits;
        let value = self.value();
        let mut top = self.range;
        for (symbol, &share) in table.iter().enumerate() {
            let low = unit * u32::from(share);
            if value >= low {
                self.take(low, top - low);
                return symbol as i32;
            }
            top = low;
        }
        0
    }

    /// The same for tables with at least four entries, or with others after them. Which of the
    /// first symbols it is cannot be predicted, so there is no branch for them.
    #[inline(always)]
    pub fn likely_symbol(&mut self, table: &[u8]) -> i32 {
        let unit = self.range >> 8;
        let value = self.value();
        let first: &[u8; 4] = table.first_chunk().unwrap();
        let below = first.map(|share| value < unit * u32::from(share));
        let one = below[0];
        let two = one & below[1];
        let three = two & below[2];
        if three & below[3] {
            let mut top = unit * u32::from(first[3]);
            for (symbol, &share) in table.iter().enumerate().skip(4) {
                let low = unit * u32::from(share);
                if value >= low {
                    self.take(low, top - low);
                    return symbol as i32;
                }
                top = low;
            }
            return 0;
        }
        let symbol = usize::from(one) + usize::from(two) + usize::from(three);
        let edges = [0, first[0], first[1], first[2], first[3]];
        let top = unit * u32::from(edges[symbol]);
        let top = if symbol == 0 { self.range } else { top };
        let low = unit * u32::from(edges[symbol + 1]);
        self.take(low, top - low);
        symbol as i32
    }

    /// One of two symbols that cannot be predicted: false with a probability of
    /// `1 - share / 256`.
    #[inline(always)]
    pub fn flip(&mut self, share: u8) -> bool {
        let part = (self.range >> 8) * u32::from(share);
        let one = self.value() < part;
        let low = if one { 0 } else { part };
        let range = if one { part } else { self.range - part };
        self.take(low, range);
        one
    }

    /// A bit that is one with a probability of `1 / 2^logp`.
    #[inline(always)]
    pub fn bit(&mut self, logp: u32) -> bool {
        let part = self.range >> logp;
        let one = self.value() < part;
        if one {
            self.take(0, part);
        } else {
            self.take(part, self.range - part);
        }
        one
    }

    /// Finds where in `total` the next symbol lies. [`Self::update`] must follow.
    #[inline(always)]
    pub fn decode(&mut self, total: u32) -> (u32, u32) {
        let unit = self.range / total;
        (total - (self.value() / unit + 1).min(total), unit)
    }

    #[inline(always)]
    pub fn decode_bits(&mut self, bits: u32) -> (u32, u32) {
        let unit = self.range >> bits;
        let total = 1 << bits;
        (total - (self.value() / unit + 1).min(total), unit)
    }

    #[inline(always)]
    pub fn update(&mut self, unit: u32, low: u32, high: u32, total: u32) {
        let skip = unit.wrapping_mul(total - high);
        let range = if low > 0 {
            unit.wrapping_mul(high - low)
        } else {
            self.range - skip
        };
        self.take(skip, range);
    }

    /// One of `total` equally likely numbers.
    #[inline(always)]
    pub fn uniform(&mut self, total: u32) -> u32 {
        let last = total - 1;
        let bits = 32 - last.leading_zeros();
        if bits > 8 {
            let low = bits - 8;
            let count = (last >> low) + 1;
            let (value, unit) = self.decode(count);
            self.update(unit, value, value + 1, count);
            (value << low | self.bits(low)).min(last)
        } else {
            let (value, unit) = self.decode(total);
            self.update(unit, value, value + 1, total);
            value
        }
    }

    /// Up to 25 raw bits.
    #[inline(always)]
    pub fn bits(&mut self, count: u32) -> u32 {
        while self.raw_bits < count {
            self.back += 1;
            let byte = if self.back <= self.data.len() {
                self.data[self.data.len() - self.back]
            } else {
                0
            };
            self.raw |= u64::from(byte) << self.raw_bits;
            self.raw_bits += 8;
        }
        let value = self.raw & ((1 << count) - 1);
        self.raw >>= count;
        self.raw_bits -= count;
        self.total += count as i32;
        value as u32
    }

    /// Bits used so far, rounded up.
    #[inline(always)]
    pub fn tell(&self) -> i32 {
        self.total - (32 - self.range.leading_zeros() as i32)
    }

    /// Bits used so far, in eighths.
    #[inline(always)]
    pub fn tell_eighths(&self) -> i32 {
        const STEPS: [u32; 8] = [35733, 38967, 42495, 46340, 50535, 55109, 60097, 65535];
        let bits = 32 - self.range.leading_zeros();
        let high = self.range >> (bits - 16);
        let step = (high >> 12) - 8;
        let step = step + u32::from(high > STEPS[step as usize & 7]);
        (self.total << 3) - ((bits << 3) + step) as i32
    }

    /// Counts everything up to `bits` as used.
    pub fn skip_to(&mut self, bits: i32) {
        self.total += bits - self.tell();
    }

    pub fn range(&self) -> u32 {
        self.range
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }
}
