//! Direct tinyasr file benchmark using the same chunking and sample format as aioasr.

use std::{env, fs, time::Instant};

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
        let file = fs::read(path)?;
        // Python's wave module writes this header: mono, 16 kHz, 16 bits, then the samples.
        let (head, samples) = file.split_at_checked(44).ok_or("expected a WAV file")?;
        if head[22..28] != [1, 0, 0x80, 0x3E, 0, 0] || head[34..40] != *b"\x10\0data" {
            return Err("expected mono 16 kHz signed 16-bit WAV".into());
        }
        let mut decoder = Transcription::new(&models, language, beam)?;
        let mut words = 0;
        for piece in samples.chunks(8000) {
            let pcm: Vec<_> = piece
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&sample| f32::from(i16::from_le_bytes(sample)) / 32768.0)
                .collect();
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
