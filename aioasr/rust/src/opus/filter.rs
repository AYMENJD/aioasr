//! The three filters in which the speech decoder spends its time.

use super::four::{Factor, Four, scale};

/// The synthesis filter: turns the residual into the voice.
pub fn synthesize(
    residual: &[i32],
    filter: &[i16; 16],
    order: usize,
    state: &mut [i32; 16],
    gain_q10: i32,
    out: &mut [i16],
) {
    if order == 10 {
        synthesize_with::<10>(residual, filter, state, gain_q10, out);
    } else {
        synthesize_with::<16>(residual, filter, state, gain_q10, out);
    }
}

fn synthesize_with<const ORDER: usize>(
    residual: &[i32],
    filter: &[i16; 16],
    state: &mut [i32; 16],
    gain_q10: i32,
    out: &mut [i16],
) {
    let mut history = [0i32; 16 + 320];
    history[..16].copy_from_slice(state);
    // For four samples at a time: each earlier sample, times the coefficients that it has for
    // those four. A vector of samples, times one coefficient, would have to wait until the
    // samples just computed are in memory.
    let mut padded = [0i32; 16 + 3];
    for (to, &from) in padded.iter_mut().zip(&filter[..ORDER]) {
        *to = i32::from(from);
    }
    // The oldest sample first, since everything after the newest one has to wait for it.
    let factors: [Factor; ORDER] =
        std::array::from_fn(|j| Factor::new(padded[ORDER - 1 - j..].first_chunk().unwrap()));
    let start = Four::all(ORDER as i32 >> 1);
    let residuals = residual.as_chunks::<4>().0;
    let outs = out.as_chunks_mut::<4>().0;
    for (i, (residual, out)) in residuals.iter().zip(outs).enumerate() {
        let window: &mut [i32; 20] = history[4 * i..].first_chunk_mut().unwrap();
        let past: &[i32; ORDER] = window[16 - ORDER..].first_chunk().unwrap();
        let mut sums = start;
        let pairs = past.as_chunks::<2>().0;
        for ([a, b], [by_a, by_b]) in pairs.iter().zip(factors.as_chunks::<2>().0) {
            sums = sums
                .add_scaled(Four::all(*a), by_a)
                .add_scaled(Four::all(*b), by_b);
        }
        let sums = sums.array();
        let (mut values, large) = finish::<false>(&sums, residual, filter);
        if large {
            values = finish::<true>(&sums, residual, filter).0;
        }
        window[16..].copy_from_slice(&values);
        *out = values.map(|value| {
            let scaled = ((i64::from(value) * i64::from(gain_q10)) >> 16) as i32;
            (((scaled >> 7) + 1) >> 1).clamp(-32768, 32767) as i16
        });
    }
    state.copy_from_slice(&history[residual.len()..residual.len() + 16]);
}

/// The part of the synthesis that depends on the samples just before. Without `CAREFUL`,
/// it only tells whether a number got too large.
#[inline(always)]
fn finish<const CAREFUL: bool>(
    sums: &[i32; 4],
    residual: &[i32; 4],
    filter: &[i16; 16],
) -> ([i32; 4], bool) {
    let mut large = 0;
    let mut next = |sum: i32, residual: i32| {
        if CAREFUL {
            let predicted = sum.clamp(i32::MIN >> 4, i32::MAX >> 4) << 4;
            return residual.saturating_add(predicted);
        }
        let predicted = sum << 4;
        let value = residual.wrapping_add(predicted);
        large |= (predicted >> 4) ^ sum;
        large |= ((value ^ predicted) & (value ^ residual)) >> 31;
        value
    };
    let a = next(sums[0], residual[0]);
    let b = next(sums[1].wrapping_add(scale(a, filter[0])), residual[1]);
    let c = scale(a, filter[1]).wrapping_add(scale(b, filter[0]));
    let c = next(sums[2].wrapping_add(c), residual[2]);
    let d = scale(a, filter[2])
        .wrapping_add(scale(b, filter[1]))
        .wrapping_add(scale(c, filter[0]));
    let d = next(sums[3].wrapping_add(d), residual[3]);
    ([a, b, c, d], large != 0)
}

/// Adds the voice of one pitch period ago to the excitation.
pub fn predict(
    history: &mut [i32],
    end: usize,
    lag: usize,
    taps: &[i16; 5],
    excitation: &[i32],
    residual: &mut [i32],
) {
    let factors = taps.map(|tap| Factor::new(&[i32::from(tap); 4]));
    let excitations = excitation.as_chunks::<4>().0;
    let residuals = residual.as_chunks_mut::<4>().0;
    // The shortest period is far longer than the four samples that are computed at a time.
    for (i, (excitation, residual)) in excitations.iter().zip(residuals).enumerate() {
        let at = end + 4 * i;
        let past: &[i32; 8] = history[at - lag - 2..].first_chunk().unwrap();
        let mut sums = Four::all(2);
        for (j, factor) in factors.iter().enumerate() {
            sums = sums.add_scaled(Four::load(past[4 - j..].first_chunk().unwrap()), factor);
        }
        let sums = sums.array();
        let out: &mut [i32; 4] = history[at..].first_chunk_mut().unwrap();
        for k in 0..4 {
            residual[k] = excitation[k].wrapping_add(sums[k].wrapping_shl(1));
            out[k] = residual[k].wrapping_shl(1);
        }
    }
}

/// The opposite of [`synthesize`]: the residual of earlier output, times `gain`. The input
/// starts with as many samples of history as the filter has coefficients.
pub fn whiten(input: &[i16], filter: &[i16], gain: i32, out: &mut [i32]) {
    if filter.len() == 10 {
        whiten_with::<10>(input, filter, gain, out);
    } else {
        whiten_with::<16>(input, filter, gain, out);
    }
}

fn whiten_with<const ORDER: usize>(input: &[i16], filter: &[i16], gain: i32, out: &mut [i32]) {
    let filter: [i16; ORDER] = std::array::from_fn(|j| filter[ORDER - 1 - j]);
    for (i, out) in out.iter_mut().enumerate() {
        let past: &[i16; ORDER] = input[i..].first_chunk().unwrap();
        let mut sum = 0i32;
        for j in 0..ORDER {
            sum = sum.wrapping_add(i32::from(past[j]) * i32::from(filter[j]));
        }
        let rest = (i32::from(input[i + ORDER]) << 12).wrapping_sub(sum);
        let value = (((rest >> 11) + 1) >> 1).clamp(-32768, 32767);
        *out = scale(gain, value as i16);
    }
}
