//! The transform of the music layer: from bins to samples (an inverse MDCT).

use std::f64::consts::PI;
use std::sync::OnceLock;

/// The longest transform makes 320 samples from 320 bins, with 160 complex numbers.
const LONGEST: usize = 160;

pub struct Transform {
    /// For 40, 80, 160 and 320 bins.
    sizes: [Size; 4],
    /// The factors of the pass of two, which always has ten numbers left.
    ten: [[f32; 5]; 2],
}

struct Size {
    /// The cosine and the negative sine for each pair of bins, before and after the core.
    turn: Complex<LONGEST>,
    first: Factors,
    second: Factors,
}

type Complex<const N: usize> = [[f32; N]; 2];
/// For the outputs 1, 2 and 3 of a pass of four.
type Factors = [[[f32; LONGEST / 4]; 2]; 3];

fn point(part: usize, length: usize) -> [f32; 2] {
    let angle = -2.0 * PI * part as f64 / length as f64;
    [angle.cos() as f32, angle.sin() as f32]
}

fn factors(length: usize) -> Factors {
    let mut out: Factors = [[[0.0; LONGEST / 4]; 2]; 3];
    for (k, out) in out.iter_mut().enumerate() {
        for p in 0..length / 4 {
            [out[0][p], out[1][p]] = point((k + 1) * p, length);
        }
    }
    out
}

impl Transform {
    pub fn get() -> &'static Self {
        static TRANSFORM: OnceLock<Transform> = OnceLock::new();
        TRANSFORM.get_or_init(|| {
            let mut ten = [[0.0; 5]; 2];
            for p in 0..5 {
                [ten[0][p], ten[1][p]] = point(p, 10);
            }
            let sizes = [20, 40, 80, 160].map(|length| {
                let mut turn = [[0.0; LONGEST]; 2];
                for i in 0..length {
                    [turn[0][i], turn[1][i]] = point(8 * i + 1, 32 * length);
                }
                Size {
                    turn,
                    first: factors(length),
                    second: factors(length / 4),
                }
            });
            Self { sizes, ten }
        })
    }

    /// Transforms every `step`th bin, from `offset` on, to as many samples as there are bins.
    pub fn run(&self, bins: &[f32], offset: usize, step: usize, out: &mut [f32]) {
        match out.len() {
            40 => {
                let size = &self.sizes[0];
                let mut a = [[0.0; 20]; 2];
                let mut b = [[0.0; 20]; 2];
                before(size, bins, offset, step, &mut a);
                four_first::<5, _>(&a, &mut b, &size.first);
                five::<4, _>(&b, &mut a);
                after(size, &a, out);
            }
            80 => {
                let size = &self.sizes[1];
                let mut a = [[0.0; 40]; 2];
                let mut b = [[0.0; 40]; 2];
                before(size, bins, offset, step, &mut a);
                four_first::<10, _>(&a, &mut b, &size.first);
                two::<4, _>(&b, &mut a, &self.ten);
                five::<8, _>(&a, &mut b);
                after(size, &b, out);
            }
            160 => {
                let size = &self.sizes[2];
                let mut a = [[0.0; 80]; 2];
                let mut b = [[0.0; 80]; 2];
                before(size, bins, offset, step, &mut a);
                four_first::<20, _>(&a, &mut b, &size.first);
                four::<5, 4, _>(&b, &mut a, &size.second);
                five::<16, _>(&a, &mut b);
                after(size, &b, out);
            }
            _ => {
                let size = &self.sizes[3];
                let mut a = [[0.0; 160]; 2];
                let mut b = [[0.0; 160]; 2];
                before(size, bins, offset, step, &mut a);
                four_first::<40, _>(&a, &mut b, &size.first);
                four::<10, 4, _>(&b, &mut a, &size.second);
                two::<16, _>(&a, &mut b, &self.ten);
                five::<32, _>(&b, &mut a);
                after(size, &a, out);
            }
        }
    }
}

/// Packs `2 * N` bins into `N` complex numbers.
#[inline(always)]
fn before<const N: usize>(
    size: &Size,
    bins: &[f32],
    offset: usize,
    step: usize,
    out: &mut Complex<N>,
) {
    // Bins from the front go with bins from the back.
    let mut front = [0.0f32; N];
    let mut back = [0.0f32; N];
    if step == 1 {
        let pairs = bins[..2 * N].as_chunks::<2>().0;
        for i in 0..N {
            front[i] = pairs[i][0];
            back[i] = pairs[N - 1 - i][1];
        }
    } else {
        for i in 0..N {
            front[i] = bins[offset + 2 * i * step];
            back[i] = bins[offset + (2 * (N - 1 - i) + 1) * step];
        }
    }
    let [cos, sin] = &size.turn;
    for i in 0..N {
        out[0][i] = front[i] * cos[i] - back[i] * sin[i];
        out[1][i] = back[i] * cos[i] + front[i] * sin[i];
    }
}

/// The opposite, for samples.
#[inline(always)]
fn after<const N: usize>(size: &Size, input: &Complex<N>, out: &mut [f32]) {
    let [cos, sin] = &size.turn;
    let mut even = [0.0f32; N];
    let mut odd = [0.0f32; N];
    for i in 0..N {
        let (re, im) = (input[1][i], input[0][i]);
        even[i] = re * cos[i] + im * sin[i];
        odd[i] = re * sin[i] - im * cos[i];
    }
    let pairs = out[..2 * N].as_chunks_mut::<2>().0;
    for (i, pair) in pairs.iter_mut().enumerate() {
        *pair = [even[i], odd[N - 1 - i]];
    }
}

/// The transform of four numbers, before the factors.
#[inline(always)]
fn cross(re: [f32; 4], im: [f32; 4]) -> ([f32; 4], [f32; 4]) {
    let (re_ac, im_ac) = (re[0] + re[2], im[0] + im[2]);
    let (re_a, im_a) = (re[0] - re[2], im[0] - im[2]);
    let (re_bd, im_bd) = (re[1] + re[3], im[1] + im[3]);
    let (re_b, im_b) = (re[1] - re[3], im[1] - im[3]);
    (
        [re_ac + re_bd, re_a + im_b, re_ac - re_bd, re_a - im_b],
        [im_ac + im_bd, im_a - re_b, im_ac - im_bd, im_a + re_b],
    )
}

/// The first pass, over `4 * M` numbers. Its outputs are next to each other.
#[inline(always)]
fn four_first<const M: usize, const N: usize>(
    input: &Complex<N>,
    out: &mut Complex<N>,
    factors: &Factors,
) {
    let mut turned = [[[0.0f32; M]; 4]; 2];
    let [re, im] = input;
    for p in 0..M {
        let (x, y) = cross(
            [re[p], re[p + M], re[p + 2 * M], re[p + 3 * M]],
            [im[p], im[p + M], im[p + 2 * M], im[p + 3 * M]],
        );
        turned[0][0][p] = x[0];
        turned[1][0][p] = y[0];
        for k in 1..4 {
            let [cos, sin] = &factors[k - 1];
            turned[0][k][p] = x[k] * cos[p] - y[k] * sin[p];
            turned[1][k][p] = x[k] * sin[p] + y[k] * cos[p];
        }
    }
    for (turned, out) in turned.iter().zip(out) {
        for (p, out) in out.as_chunks_mut::<4>().0[..M].iter_mut().enumerate() {
            *out = [turned[0][p], turned[1][p], turned[2][p], turned[3][p]];
        }
    }
}

/// A later pass of four, over `M` groups that are `S` wide.
#[inline(always)]
fn four<const M: usize, const S: usize, const N: usize>(
    input: &Complex<N>,
    out: &mut Complex<N>,
    factors: &Factors,
) {
    let re = input[0].as_chunks::<S>().0;
    let im = input[1].as_chunks::<S>().0;
    let [out_re, out_im] = out;
    let out_re = out_re.as_chunks_mut::<S>().0;
    let out_im = out_im.as_chunks_mut::<S>().0;
    for p in 0..M {
        for q in 0..S {
            let at = |k: usize| p + k * M;
            let (x, y) = cross(
                [re[at(0)][q], re[at(1)][q], re[at(2)][q], re[at(3)][q]],
                [im[at(0)][q], im[at(1)][q], im[at(2)][q], im[at(3)][q]],
            );
            out_re[4 * p][q] = x[0];
            out_im[4 * p][q] = y[0];
            for k in 1..4 {
                let (cos, sin) = (factors[k - 1][0][p], factors[k - 1][1][p]);
                out_re[4 * p + k][q] = x[k] * cos - y[k] * sin;
                out_im[4 * p + k][q] = x[k] * sin + y[k] * cos;
            }
        }
    }
}

/// A pass of two over the last ten groups.
#[inline(always)]
fn two<const S: usize, const N: usize>(
    input: &Complex<N>,
    out: &mut Complex<N>,
    factors: &[[f32; 5]; 2],
) {
    let re = input[0].as_chunks::<S>().0;
    let im = input[1].as_chunks::<S>().0;
    let [out_re, out_im] = out;
    let out_re = out_re.as_chunks_mut::<S>().0;
    let out_im = out_im.as_chunks_mut::<S>().0;
    for p in 0..5 {
        let (cos, sin) = (factors[0][p], factors[1][p]);
        for q in 0..S {
            let (x, y) = (re[p][q] - re[p + 5][q], im[p][q] - im[p + 5][q]);
            out_re[2 * p][q] = re[p][q] + re[p + 5][q];
            out_im[2 * p][q] = im[p][q] + im[p + 5][q];
            out_re[2 * p + 1][q] = x * cos - y * sin;
            out_im[2 * p + 1][q] = x * sin + y * cos;
        }
    }
}

/// The last pass, over five groups.
#[inline(always)]
fn five<const S: usize, const N: usize>(input: &Complex<N>, out: &mut Complex<N>) {
    const COS1: f32 = 0.309_017;
    const SIN1: f32 = 0.951_056_5;
    const COS2: f32 = -0.809_017;
    const SIN2: f32 = 0.587_785_25;
    let re = input[0].as_chunks::<S>().0;
    let im = input[1].as_chunks::<S>().0;
    let [out_re, out_im] = out;
    let out_re = out_re.as_chunks_mut::<S>().0;
    let out_im = out_im.as_chunks_mut::<S>().0;
    for q in 0..S {
        let (re0, im0) = (re[0][q], im[0][q]);
        let (re14, im14) = (re[1][q] + re[4][q], im[1][q] + im[4][q]);
        let (re1, im1) = (re[1][q] - re[4][q], im[1][q] - im[4][q]);
        let (re23, im23) = (re[2][q] + re[3][q], im[2][q] + im[3][q]);
        let (re2, im2) = (re[2][q] - re[3][q], im[2][q] - im[3][q]);
        out_re[0][q] = re0 + re14 + re23;
        out_im[0][q] = im0 + im14 + im23;
        let (x, y) = (
            re0 + COS1 * re14 + COS2 * re23,
            im0 + COS1 * im14 + COS2 * im23,
        );
        let (u, v) = (SIN1 * im1 + SIN2 * im2, SIN1 * re1 + SIN2 * re2);
        out_re[1][q] = x + u;
        out_im[1][q] = y - v;
        out_re[4][q] = x - u;
        out_im[4][q] = y + v;
        let (x, y) = (
            re0 + COS2 * re14 + COS1 * re23,
            im0 + COS2 * im14 + COS1 * im23,
        );
        let (u, v) = (SIN2 * im1 - SIN1 * im2, SIN2 * re1 - SIN1 * re2);
        out_re[2][q] = x + u;
        out_im[2][q] = y - v;
        out_re[3][q] = x - u;
        out_im[3][q] = y + v;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_definition() {
        for (length, step) in [(40, 1), (80, 1), (160, 1), (320, 1), (40, 8), (40, 2)] {
            let bins: Vec<f32> = (0..length * step)
                .map(|i| ((i * 7919 % 211) as f32 - 105.0) / 105.0)
                .collect();
            let offset = step - 1;
            let mut out = vec![0.0; length];
            Transform::get().run(&bins, offset, step, &mut out);
            for (n, &out) in out.iter().enumerate() {
                let time = (n + length / 2) as f64 + 0.5 + length as f64 / 2.0;
                let expected: f64 = (0..length)
                    .map(|k| {
                        let angle = PI / length as f64 * time * (k as f64 + 0.5);
                        f64::from(bins[offset + k * step]) * angle.cos()
                    })
                    .sum();
                assert!(
                    (expected - f64::from(out)).abs() < 1e-3,
                    "{length} {n}: {out} {expected}"
                );
            }
        }
    }
}
