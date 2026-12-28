use std::{fs::File, io::BufReader, path::Path};

use hound::{SampleFormat, WavReader};

pub const RATE: u32 = tinyasr::SAMPLE_RATE;
pub const BLOCK: usize = (RATE / 4) as usize;

#[derive(Clone, Copy)]
pub struct Format {
    pub rate: u32,
    pub channels: usize,
    pub float: bool,
}

impl Format {
    pub fn new(rate: u32, channels: usize, encoding: &str) -> Result<Self, String> {
        if !(8_000..=192_000).contains(&rate) || !(1..=32).contains(&channels) {
            return Err("sample rate must be 8000–192000 Hz and channels must be 1–32".into());
        }
        let float = match encoding {
            "s16le" => false,
            "f32le" => true,
            _ => return Err("expected s16le or f32le PCM".into()),
        };
        Ok(Self {
            rate,
            channels,
            float,
        })
    }

    pub fn mono(self, bytes: &[u8]) -> Result<Vec<f32>, String> {
        let width = if self.float { 4 } else { 2 };
        let frame_size = width * self.channels;
        if !bytes.len().is_multiple_of(frame_size) {
            return Err("PCM data ends with an incomplete frame".into());
        }
        bytes
            .chunks_exact(frame_size)
            .map(|frame| {
                if self.float {
                    let mut sum = 0.0;
                    for &sample in frame.as_chunks::<4>().0 {
                        let value = f32::from_le_bytes(sample);
                        if !value.is_finite() {
                            return Err("PCM samples must be finite".into());
                        }
                        sum += value.clamp(-1.0, 1.0);
                    }
                    Ok(sum / self.channels as f32)
                } else {
                    let sum: i32 = frame
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|&sample| i32::from(i16::from_le_bytes(sample)))
                        .sum();
                    Ok(sum as f32 / (self.channels as f32 * 32768.0))
                }
            })
            .collect()
    }
}

pub struct Wav {
    reader: WavReader<BufReader<File>>,
    format: Format,
    bits: u16,
}

impl Wav {
    pub fn open(path: &Path) -> Result<Self, String> {
        let reader = WavReader::open(path).map_err(|err| format!("{}: {err}", path.display()))?;
        let spec = reader.spec();
        let encoding = if spec.sample_format == SampleFormat::Float {
            "f32le"
        } else {
            "s16le"
        };
        let format = Format::new(spec.sample_rate, spec.channels.into(), encoding)?;
        Ok(Self {
            reader,
            format,
            bits: spec.bits_per_sample,
        })
    }

    pub fn rate(&self) -> u32 {
        self.format.rate
    }

    pub fn duration(&self) -> f64 {
        f64::from(self.reader.duration()) / f64::from(self.format.rate)
    }

    pub fn read(&mut self) -> Result<Vec<f32>, String> {
        let channels = self.format.channels;
        let frames = self.format.rate as usize / 4;
        let samples = frames * channels;
        let mut pcm = Vec::with_capacity(frames);
        if self.format.float {
            mix(
                self.reader.samples::<f32>().take(samples),
                channels,
                &mut pcm,
                |x| x.is_finite().then_some(x.clamp(-1.0, 1.0)),
            )?;
        } else {
            let scale = (1_u64 << (self.bits - 1)) as f32;
            mix(
                self.reader.samples::<i32>().take(samples),
                channels,
                &mut pcm,
                |x| Some(x as f32 / scale),
            )?;
        }
        Ok(pcm)
    }
}

fn mix<T>(
    source: impl Iterator<Item = hound::Result<T>>,
    channels: usize,
    output: &mut Vec<f32>,
    convert: impl Fn(T) -> Option<f32>,
) -> Result<(), String> {
    let mut sum = 0.0;
    let mut n = 0;
    for item in source {
        sum += convert(item.map_err(|err| err.to_string())?).ok_or("WAV samples must be finite")?;
        n += 1;
        if n == channels {
            output.push(sum / channels as f32);
            n = 0;
            sum = 0.0;
        }
    }
    if n != 0 {
        return Err("WAV data ends with an incomplete frame".into());
    }
    Ok(())
}

/// Zero crossings of the low-pass filter on each side of an output sample.
const CROSSINGS: f64 = 24.0;
/// Filter positions tabulated between two input samples when the exact ones would be too many.
const PHASES: u64 = 640;

/// A windowed-sinc polyphase filter. The usual rates (8, 11.025, 22.05, 24, 32, 44.1, 48, 96, 192 kHz) get the exact
/// position of every output sample; its length follows the rate, so high rates are cut below 8 kHz as sharply.
struct Filter {
    taps: usize,
    phases: u64,
    weights: Vec<f32>, // phases x taps
    input: Vec<f32>,   // starts `taps / 2 - 1` samples before `base`
    base: u64,
    position: u64, // of the next output sample, in 1 / RATE input samples
}

impl Filter {
    fn new(rate: u32) -> Self {
        let ratio = f64::from(rate) / f64::from(RATE);
        let half = ((CROSSINGS * ratio.max(1.0)) as usize)
            .max(32)
            .next_multiple_of(4);
        let taps = 2 * half;
        let phases = u64::from(RATE / gcd(rate, RATE)).min(PHASES);
        let cutoff = 0.94 / ratio.max(1.0);
        let mut weights = Vec::with_capacity(phases as usize * taps);
        for phase in 0..phases {
            let phase = phase as f64 / phases as f64;
            let row = (0..taps).map(|i| {
                let x = i as f64 - (half - 1) as f64 - phase;
                let window = 0.5 + 0.5 * (std::f64::consts::PI * x / half as f64).cos();
                let rad = std::f64::consts::PI * cutoff * x;
                window * if rad == 0.0 { 1.0 } else { rad.sin() / rad }
            });
            let scale = 1.0 / row.clone().sum::<f64>();
            weights.extend(row.map(|weight| (weight * scale) as f32));
        }
        Self {
            taps,
            phases,
            weights,
            input: Vec::new(),
            base: 0,
            position: 0,
        }
    }

    /// Output samples whose whole window has arrived. `samples`: input samples so far.
    fn run(&mut self, rate: u32, samples: u64, output: &mut Vec<f32>) {
        let unit = u64::from(RATE);
        while self.position < samples * unit {
            let first = (self.position / unit - self.base) as usize;
            let Some(window) = self.input.get(first..first + self.taps) else {
                break;
            };
            let phase = (self.position % unit * self.phases / unit) as usize;
            let weights = &self.weights[phase * self.taps..][..self.taps];
            output.push(dot(window, weights).clamp(-1.0, 1.0));
            self.position += u64::from(rate);
        }
        let done = ((self.position / unit - self.base) as usize).min(self.input.len());
        self.input.drain(..done);
        self.base += done as u64;
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut sum = [0.0_f32; 8];
    for (a, b) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
        for i in 0..8 {
            sum[i] += a[i] * b[i];
        }
    }
    sum.iter().sum()
}

/// Mono audio of any rate to 16 kHz, in pieces of any size: the same samples however it is cut.
pub struct Resampler {
    rate: u32,
    samples: u64,
    last: f32,
    filter: Option<Filter>,
}

impl Resampler {
    pub fn new(rate: u32) -> Self {
        Self {
            rate,
            samples: 0,
            last: 0.0,
            filter: (rate != RATE).then(|| Filter::new(rate)),
        }
    }

    pub fn duration(&self) -> f64 {
        self.samples as f64 / f64::from(self.rate)
    }

    pub fn push(&mut self, pcm: Vec<f32>) -> Vec<f32> {
        let Some(filter) = &mut self.filter else {
            self.samples += pcm.len() as u64;
            return pcm;
        };
        let (Some(&first), Some(&last)) = (pcm.first(), pcm.last()) else {
            return Vec::new();
        };
        if self.samples == 0 {
            // the audio starts and ends (`finish`) as if its first and last samples went on
            filter.input.resize(filter.taps / 2 - 1, first);
        }
        self.samples += pcm.len() as u64;
        self.last = last;
        filter.input.extend(&pcm);
        let mut output =
            Vec::with_capacity(pcm.len() * RATE as usize / self.rate as usize + filter.taps);
        filter.run(self.rate, self.samples, &mut output);
        output
    }

    pub fn finish(&mut self) -> Vec<f32> {
        let mut output = Vec::new();
        if let Some(filter) = &mut self.filter {
            let padded = filter.input.len() + filter.taps;
            filter.input.resize(padded, self.last);
            filter.run(self.rate, self.samples, &mut output);
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::{RATE, Resampler};

    fn tone(rate: u32, frequency: f32) -> Vec<f32> {
        (0..rate)
            .map(|sample| (std::f32::consts::TAU * frequency * sample as f32 / rate as f32).sin())
            .collect()
    }

    #[test]
    fn arbitrary_chunks_have_the_same_samples_and_duration() {
        for rate in [8_000, 11_025, RATE, 16_001, 44_100, 48_000, 192_000] {
            let input = tone(rate, 440.0);
            let mut streamed = Resampler::new(rate);
            let mut parts: Vec<_> = input
                .chunks(137)
                .flat_map(|chunk| streamed.push(chunk.to_vec()))
                .collect();
            parts.extend(streamed.finish());
            let mut full = Resampler::new(rate);
            let mut whole = full.push(input);
            whole.extend(full.finish());
            assert_eq!(parts, whole);
            assert_eq!(parts.len(), RATE as usize);
            assert_eq!(streamed.duration(), 1.0);
        }
    }

    #[test]
    fn speech_band_is_kept_and_the_rest_removed() {
        for rate in [22_050, 44_100, 48_000, 96_000, 192_000] {
            for (frequency, kept) in [(440.0, true), (6_500.0, true), (9_000.0, false)] {
                let mut resampler = Resampler::new(rate);
                let output = resampler.push(tone(rate, frequency));
                let peak = output[100..]
                    .iter()
                    .fold(0.0_f32, |peak, x| peak.max(x.abs()));
                let ok = if kept {
                    (0.97..=1.0).contains(&peak)
                } else {
                    peak < 0.01
                };
                assert!(ok, "{frequency} Hz at {rate} Hz: peak {peak}");
            }
        }
    }

    #[test]
    fn samples_keep_their_time() {
        for rate in [8_000, 44_100, 48_000] {
            let mut resampler = Resampler::new(rate);
            let output = resampler.push(tone(rate, 440.0));
            for (value, want) in output.iter().zip(tone(RATE, 440.0)).skip(200) {
                assert!((value - want).abs() < 2e-3, "{rate} Hz: {value} for {want}");
            }
        }
    }
}
