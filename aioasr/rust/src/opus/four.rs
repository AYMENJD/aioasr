//! Four whole numbers at a time, with the one product that the speech layer is made of.
//!
//! SSE2 and NEON are part of every x86-64 and ARM64 processor, so there is nothing to detect.
//! All three versions give the same numbers.

pub use inner::{Factor, Four};

/// The product of the reference code: `value * by / 65536`, rounded down.
#[inline(always)]
pub fn scale(value: i32, by: i16) -> i32 {
    ((i64::from(value) * i64::from(by)) >> 16) as i32
}

#[cfg(target_arch = "x86_64")]
mod inner {
    use std::arch::x86_64::*;

    #[derive(Clone, Copy)]
    pub struct Four(__m128i);

    /// Four numbers to multiply with, of 16 bits each.
    #[derive(Clone, Copy)]
    pub struct Factor {
        high: __m128i,
        low: __m128i,
        negative: __m128i,
    }

    impl Factor {
        #[inline(always)]
        pub fn new(by: &[i32; 4]) -> Self {
            // SAFETY: SSE2 is part of x86-64, and `by` has 16 bytes.
            unsafe {
                let high = _mm_slli_epi32(_mm_loadu_si128(by.as_ptr().cast()), 16);
                Self {
                    high,
                    low: _mm_srli_epi32(high, 16),
                    negative: _mm_srli_epi32(_mm_srai_epi32(high, 16), 16),
                }
            }
        }
    }

    impl Four {
        #[inline(always)]
        pub fn all(value: i32) -> Self {
            // SAFETY: SSE2 is part of x86-64.
            unsafe { Self(_mm_set1_epi32(value)) }
        }

        #[inline(always)]
        pub fn load(from: &[i32; 4]) -> Self {
            // SAFETY: SSE2 is part of x86-64, and `from` has 16 bytes.
            unsafe { Self(_mm_loadu_si128(from.as_ptr().cast())) }
        }

        #[inline(always)]
        pub fn array(self) -> [i32; 4] {
            let mut out = [0; 4];
            // SAFETY: SSE2 is part of x86-64, and `out` has 16 bytes.
            unsafe { _mm_storeu_si128(out.as_mut_ptr().cast(), self.0) };
            out
        }

        /// `self + scale(value, by)`, for each of the four.
        #[inline(always)]
        pub fn add_scaled(self, value: Self, by: &Factor) -> Self {
            // The upper halves times `by`, and the upper half of the lower halves times `by`.
            // That one is without signs, so a negative `by` is 65536 too much.
            // SAFETY: SSE2 is part of x86-64.
            unsafe {
                let high = _mm_madd_epi16(value.0, by.high);
                let low = _mm_mulhi_epu16(value.0, by.low);
                let extra = _mm_and_si128(value.0, by.negative);
                let sum = _mm_add_epi32(self.0, high);
                Self(_mm_sub_epi32(_mm_add_epi32(sum, low), extra))
            }
        }
    }
}

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod inner {
    use std::arch::aarch64::*;

    #[derive(Clone, Copy)]
    pub struct Four(int32x4_t);

    /// Four numbers to multiply with, of 16 bits each.
    #[derive(Clone, Copy)]
    pub struct Factor(int32x4_t);

    impl Factor {
        #[inline(always)]
        pub fn new(by: &[i32; 4]) -> Self {
            // SAFETY: NEON is part of ARM64, and `by` has 16 bytes.
            unsafe { Self(vshlq_n_s32(vld1q_s32(by.as_ptr()), 15)) }
        }
    }

    impl Four {
        #[inline(always)]
        pub fn all(value: i32) -> Self {
            // SAFETY: NEON is part of ARM64.
            unsafe { Self(vdupq_n_s32(value)) }
        }

        #[inline(always)]
        pub fn load(from: &[i32; 4]) -> Self {
            // SAFETY: NEON is part of ARM64, and `from` has 16 bytes.
            unsafe { Self(vld1q_s32(from.as_ptr())) }
        }

        #[inline(always)]
        pub fn array(self) -> [i32; 4] {
            let mut out = [0; 4];
            // SAFETY: NEON is part of ARM64, and `out` has 16 bytes.
            unsafe { vst1q_s32(out.as_mut_ptr(), self.0) };
            out
        }

        /// `self + scale(value, by)`, for each of the four.
        #[inline(always)]
        pub fn add_scaled(self, value: Self, by: &Factor) -> Self {
            // This gives the upper half of twice the product.
            // SAFETY: NEON is part of ARM64.
            unsafe { Self(vaddq_s32(self.0, vqdmulhq_s32(value.0, by.0))) }
        }
    }
}

#[cfg(not(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
)))]
mod inner {
    #[derive(Clone, Copy)]
    pub struct Four([i32; 4]);

    /// Four numbers to multiply with, of 16 bits each.
    #[derive(Clone, Copy)]
    pub struct Factor([i32; 4]);

    impl Factor {
        #[inline(always)]
        pub fn new(by: &[i32; 4]) -> Self {
            Self(*by)
        }
    }

    impl Four {
        #[inline(always)]
        pub fn all(value: i32) -> Self {
            Self([value; 4])
        }

        #[inline(always)]
        pub fn load(from: &[i32; 4]) -> Self {
            Self(*from)
        }

        #[inline(always)]
        pub fn array(self) -> [i32; 4] {
            self.0
        }

        /// `self + scale(value, by)`, for each of the four.
        #[inline(always)]
        pub fn add_scaled(mut self, value: Self, by: &Factor) -> Self {
            for (i, sum) in self.0.iter_mut().enumerate() {
                *sum = sum.wrapping_add(super::scale(value.0[i], by.0[i] as i16));
            }
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn products_are_exact() {
        let mut seed = 1u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed
        };
        let edges = [
            0,
            1,
            -1,
            i32::MAX,
            i32::MIN,
            0xffff,
            0x8000,
            -0x8000,
            -0x10000,
        ];
        for round in 0..20000 {
            let mut values = [0; 4].map(|_| next() as i32 >> (next() >> 27));
            let mut by = (next() >> 16) as i16;
            if round < 81 {
                values[0] = edges[round % 9];
                by = [0, 1, -1, i16::MAX, i16::MIN, 255, 256, -256, -255][round / 9];
            }
            let sum =
                Four::all(5).add_scaled(Four::load(&values), &Factor::new(&[i32::from(by); 4]));
            let expected = values.map(|value| 5i32.wrapping_add(scale(value, by)));
            assert_eq!(sum.array(), expected, "{values:?} {by}");
        }
    }
}
