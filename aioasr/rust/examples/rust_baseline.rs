//! Direct tinyasr file benchmark using the same chunking and sample format as aioasr.

use std::{env, fs::File, io::BufReader, time::Instant};

use hound::WavReader;
use tinyasr::{Models, Transcription};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.len() != 7 {
        return Err("usage: rust_baseline ASR VAD WAV LANGUAGE THREADS BEAM RUNS".into());
    }
    let (asr, vad, path, language) = (&args[0], &args[1], &args[2], &args[3]);
    let threads: usize = args[4].parse()?;
    let beam: usize = args[5].parse()?;
    let runs: usize = args[6].parse()?;
    let mut models = Models::load_file(asr, vad)?;
    models.set_threads(threads);
    for index in 0..=runs {
        let start = Instant::now();
        let mut file = WavReader::new(BufReader::new(File::open(path)?))?;
        let spec = file.spec();
        if spec.channels != 1 || spec.sample_rate != 16000 || spec.bits_per_sample != 16 {
            return Err("expected mono 16 kHz signed 16-bit WAV".into());
        }
        let mut decoder = Transcription::new(&models, language, beam)?;
        let mut words = 0;
        let mut samples = file.samples::<i16>();
        loop {
            let pcm = samples
                .by_ref()
                .take(4000)
                .map(|sample| sample.map(|x| f32::from(x) / 32768.0))
                .collect::<Result<Vec<_>, _>>()?;
            if pcm.is_empty() {
                break;
            }
            decoder.push(&pcm);
            words += decoder.by_ref().map(|piece| piece.len()).sum::<usize>();
        }
        decoder.finish();
        words += decoder.map(|piece| piece.len()).sum::<usize>();
        if index > 0 {
            println!("{} {}", start.elapsed().as_secs_f64(), words);
        }
    }
    Ok(())
}
