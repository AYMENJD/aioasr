//! The sound of a media file as mono samples at 16 kHz, read piece by piece.

use std::{
    fs::File,
    io::Read,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
};

use symphonia::{
    core::{
        codecs::{
            CodecParameters,
            audio::{
                AudioCodecParameters, AudioDecoder,
                well_known::{CODEC_ID_AAC, CODEC_ID_OPUS},
            },
        },
        errors::Error,
        formats::{FormatReader, Track, TrackType, probe::Hint},
        io::{MediaSourceStream, SeekBuffered},
    },
    default::{get_codecs, get_probe},
};

use crate::{
    audio::{RATE, Resampler},
    opus,
};

enum Decoder {
    Opus(Box<opus::Mixer>),
    Other(Box<dyn AudioDecoder>),
}

impl Decoder {
    fn new(track: &Track) -> Result<Self, String> {
        let Some(CodecParameters::Audio(params)) = &track.codec_params else {
            return Err("it has no sound".into());
        };
        if params.codec == CODEC_ID_OPUS {
            return opus::Mixer::new(params.extra_data.as_deref().unwrap_or_default())
                .map(|mixer| Self::Opus(Box::new(mixer)))
                .map_err(|_| "its Opus header is damaged".into());
        }
        let params = without_extension(params);
        get_codecs()
            .make_audio_decoder(&params, &Default::default())
            .map(Self::Other)
            .map_err(|err| format!("aioasr cannot decode its sound ({err})"))
    }

    /// Samples that come before the sound.
    fn delay(&self) -> usize {
        match self {
            Self::Opus(mixer) => mixer.delay,
            // The first frame only prepares the second one.
            Self::Other(decoder) if decoder.codec_params().codec == CODEC_ID_AAC => 1024,
            Self::Other(_) => 0,
        }
    }
}

/// HE-AAC is plain AAC at half the rate, and an extension that guesses the high tones from it.
/// Speech is in the plain part, so this leaves the extension out of the description.
fn without_extension(params: &AudioCodecParameters) -> AudioCodecParameters {
    let mut params = params.clone();
    if params.codec == CODEC_ID_AAC
        && let Some(data) = &params.extra_data
        && let Some(&bytes) = data.first_chunk::<4>()
    {
        const LC: u32 = 2;
        let bits = u32::from_be_bytes(bytes);
        let field = |at: u32, size: u32| bits << at >> (32 - size);
        let (kind, rate, channels) = (field(0, 5), field(5, 4), field(9, 4));
        let (other_rate, main) = (field(13, 4), field(17, 5));
        let plain = match kind {
            _ if rate == 15 => None, // the rate is written out, which is rare
            LC => Some(field(13, 3)),
            5 | 29 if other_rate != 15 && main == LC => Some(field(22, 3)),
            _ => None,
        };
        if let Some(options) = plain {
            let head = (LC << 11 | rate << 7 | channels << 3 | options) as u16;
            params.with_extra_data(Box::new(head.to_be_bytes()));
        }
    }
    params
}

pub struct Media {
    name: String,
    format: Box<dyn FormatReader>,
    track: u32,
    decoder: Decoder,
    /// Decoded samples at the start that are not part of the sound.
    skip: usize,
    /// Decoded samples at `rate` which are not in a piece yet.
    sound: Vec<f32>,
    rate: u32,
    converter: Option<Resampler>,
    /// Converted samples from before the rate changed, and the time that they end at.
    before: Vec<f32>,
    offset: f64,
    /// Of the first packet that was damaged.
    damage: Option<String>,
    ended: bool,
    scratch: Vec<f32>,
}

impl Media {
    pub fn open(path: &Path) -> Result<Self, String> {
        let name = path.display().to_string();
        let file = File::open(path).map_err(|err| format!("{name}: {err}"))?;
        let mut hint = Hint::new();
        if let Some(extension) = path.extension().and_then(|extension| extension.to_str()) {
            hint.with_extension(extension);
        }
        let mut source = MediaSourceStream::new(Box::new(file), Default::default());
        let format = guard(|| {
            let mut start = [0; 400];
            let size = source.read(&mut start).unwrap_or(0);
            source.seek_buffered(0);
            // The pieces of sound in a transport stream look like a damaged MP3 or AAC file.
            if [0, 4].iter().any(|&at| {
                start[..size]
                    .iter()
                    .skip(at)
                    .step_by(188 + at)
                    .take(3)
                    .eq(&[0x47; 3])
            }) {
                return Err("aioasr cannot read this kind of file".into());
            }
            get_probe()
                .probe(&hint, source, Default::default(), Default::default())
                .map_err(|_| "aioasr cannot read this kind of file".into())
        })
        .map_err(|err| format!("{name}: {err}"))?;
        let (track, decoder) = choose(format.as_ref()).map_err(|err| format!("{name}: {err}"))?;
        Ok(Self {
            name,
            format,
            track,
            skip: decoder.delay(),
            decoder,
            sound: Vec::new(),
            rate: 0,
            converter: None,
            before: Vec::new(),
            offset: 0.0,
            damage: None,
            ended: false,
            scratch: Vec::new(),
        })
    }

    /// The time in seconds of the sound that `read` has returned.
    pub fn position(&self) -> f64 {
        self.offset + self.converter.as_ref().map_or(0.0, Resampler::duration)
    }

    /// The length of the rest in seconds. It is decoded for that, as few files say it exactly.
    pub fn length(mut self) -> Result<f64, String> {
        let mut seconds = 0.0;
        while !self.ended {
            self.fill()?;
            if self.rate != 0 {
                seconds += self.sound.len() as f64 / f64::from(self.rate);
            }
            self.sound.clear();
        }
        Ok(seconds)
    }

    /// The next 250 ms or so of sound, or `None` at the end.
    pub fn read(&mut self) -> Result<Option<Vec<f32>>, String> {
        loop {
            if !self.before.is_empty() {
                return Ok(Some(std::mem::take(&mut self.before)));
            }
            let size = self.rate as usize / 4;
            if size > 0 && (self.sound.len() >= size || self.ended && !self.sound.is_empty()) {
                let piece = self.sound.drain(..size.min(self.sound.len())).collect();
                return Ok(self
                    .converter
                    .as_mut()
                    .map(|converter| converter.push(piece)));
            }
            if self.ended {
                let Some(mut converter) = self.converter.take() else {
                    return Ok(None);
                };
                self.offset += converter.duration();
                return Ok(Some(converter.finish()));
            }
            self.fill()?;
        }
    }

    /// Decodes the next packet to `sound`.
    fn fill(&mut self) -> Result<(), String> {
        guard(|| self.decode()).map_err(|err| format!("{}: {err}", self.name))
    }

    fn decode(&mut self) -> Result<(), String> {
        let packet = match self.format.next_packet() {
            Ok(Some(packet)) => packet,
            // Another recording follows in the same file.
            Err(Error::ResetRequired) => {
                (self.track, self.decoder) = choose(self.format.as_ref())?;
                self.skip = self.decoder.delay();
                return Ok(());
            }
            // The rest of a file that was cut is missing, but what is there can be heard.
            Ok(None) | Err(_) => {
                self.ended = true;
                return match self.damage.take() {
                    Some(damage) if self.rate == 0 => Err(damage),
                    _ => Ok(()),
                };
            }
        };
        if packet.track_id != self.track {
            return Ok(());
        }
        let mut samples = [0.0; opus::MAX_PACKET];
        let (rate, sound) = match &mut self.decoder {
            Decoder::Opus(mixer) => {
                let Ok(size) = mixer.decode(&packet.data, &mut samples) else {
                    self.damage
                        .get_or_insert("its Opus packets are damaged".into());
                    return Ok(());
                };
                let size = size.saturating_sub(packet.trim_end.get() as usize / 3);
                (RATE, &samples[..size])
            }
            Decoder::Other(decoder) => {
                let buffer = match decoder.decode(&packet) {
                    Ok(buffer) => buffer,
                    Err(Error::ResetRequired) => {
                        decoder.reset();
                        return Ok(());
                    }
                    Err(err) => {
                        self.damage.get_or_insert(err.to_string());
                        return Ok(());
                    }
                };
                let (rate, channels) = (buffer.spec().rate(), buffer.num_planes().max(1));
                buffer.copy_to_vec_interleaved(&mut self.scratch);
                if channels > 1 {
                    mix(&mut self.scratch, channels);
                }
                (rate, &self.scratch[..])
            }
        };
        let skip = self.skip.min(sound.len());
        let sound = &sound[skip..];
        self.skip -= skip;
        if sound.is_empty() {
            return Ok(());
        }
        if sound.iter().any(|x| !x.is_finite()) {
            return Err("its samples must be finite".into());
        }
        if rate != self.rate {
            if !(8_000..=192_000).contains(&rate) {
                return Err(format!(
                    "its sample rate must be 8000–192000 Hz, not {rate}"
                ));
            }
            if let Some(mut old) = self.converter.replace(Resampler::new(rate)) {
                self.before
                    .extend(old.push(std::mem::take(&mut self.sound)));
                self.before.extend(old.finish());
                self.offset += old.duration();
            }
            self.rate = rate;
        }
        self.sound.extend(sound.iter().map(|x| x.clamp(-1.0, 1.0)));
        Ok(())
    }
}

/// The main sound of the file, or else the first that can be decoded.
fn choose(format: &dyn FormatReader) -> Result<(u32, Decoder), String> {
    let main = format.default_track(TrackType::Audio);
    let mut problem = "it has no sound".into();
    for track in main.into_iter().chain(format.tracks()) {
        if !matches!(track.codec_params, Some(CodecParameters::Audio(_))) {
            continue;
        }
        match Decoder::new(track) {
            Ok(decoder) => return Ok((track.id, decoder)),
            Err(err) => problem = err,
        }
    }
    Err(problem)
}

/// Turns interleaved channels into one, in place.
fn mix(samples: &mut Vec<f32>, channels: usize) {
    let share = 1.0 / channels as f32;
    let frames = samples.len() / channels;
    for i in 0..frames {
        let frame = &samples[i * channels..][..channels];
        samples[i] = frame.iter().sum::<f32>() * share;
    }
    samples.truncate(frames);
}

/// A file can be broken in ways that nobody thought of. That is an error like others.
fn guard<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| Err("the file is damaged".into()))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{AudioCodecParameters, CODEC_ID_AAC, Media, without_extension};

    fn file(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures")
            .join(name)
    }

    fn sound(name: &str) -> Vec<f32> {
        let mut media = Media::open(&file(name)).unwrap();
        let mut sound = Vec::new();
        while let Some(piece) = media.read().unwrap() {
            sound.extend(piece);
        }
        assert!((media.position() - sound.len() as f64 / 16_000.0).abs() < 1e-3);
        sound
    }

    /// How alike two recordings are, from 0 to 1, when the second is moved by `shift` samples.
    fn likeness(a: &[f32], b: &[f32], shift: usize) -> f64 {
        let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
        for (&a, &b) in a.iter().zip(&b[shift..]) {
            let (a, b) = (f64::from(a), f64::from(b));
            ab += a * b;
            aa += a * a;
            bb += b * b;
        }
        ab / (aa * bb).sqrt()
    }

    #[test]
    fn every_format_sounds_like_the_original() {
        let original = sound("speech.wav");
        assert_eq!(original.len(), 84_800);
        for (name, least) in [
            ("speech.ogg", 0.91),
            ("speech.mp3", 0.99),
            ("speech.m4a", 0.99),
            ("speech.webm", 0.99),
        ] {
            let decoded = sound(name);
            let extra = decoded.len() as f64 - original.len() as f64;
            assert!(
                (0.0..2_000.0).contains(&extra),
                "{name} is {extra} samples longer"
            );
            let seconds = Media::open(&file(name)).unwrap().length().unwrap();
            assert!((seconds - decoded.len() as f64 / 16_000.0).abs() < 1e-3);
            // At the same time as in the original, to 5 ms.
            let (shift, best) = (0..160)
                .map(|shift| (shift, likeness(&original[80..], &decoded, shift)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            assert!(best > least, "{name}: {best} at {shift}");
        }
    }

    #[test]
    fn other_files_are_errors() {
        for (path, want) in [
            (file("make_speech.py"), "cannot read this kind of file"),
            (file("missing.ogg"), "missing.ogg: "),
        ] {
            let error = Media::open(&path).err().unwrap();
            assert!(error.contains(want), "{error}");
        }
    }

    #[test]
    fn high_efficiency_aac_is_read_as_its_plain_part() {
        for (data, plain) in [
            (&[0x13, 0x88, 0x56, 0xE5, 0x00][..], [0x13, 0x88]), // plain already
            (&[0x2B, 0x8A, 0x08, 0x00], [0x13, 0x88]),           // SBR, 22.05 kHz mono
            (&[0xEB, 0x8A, 0x08, 0x00], [0x13, 0x88]),           // SBR and parametric stereo
        ] {
            let mut params = AudioCodecParameters::new();
            params.for_codec(CODEC_ID_AAC).with_extra_data(data.into());
            assert_eq!(*without_extension(&params).extra_data.unwrap(), plain);
        }
    }
}
