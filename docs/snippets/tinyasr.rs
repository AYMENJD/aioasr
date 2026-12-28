//! The original tinyasr on the same recordings as aioasr. `speed.py` builds and runs it.

use std::{
    env, fs,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::Instant,
};

use tinyasr::{Models, Transcription};

/// Words of a 16 kHz mono 16-bit WAV, read in the pieces and with the beam that aioasr uses.
fn words(models: &Models, path: &str) -> usize {
    let file = fs::read(path).unwrap();
    let pcm: Vec<f32> = file[44..]
        .chunks_exact(2)
        .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
        .collect();
    let mut decoder = Transcription::new(models, "en", 4).unwrap();
    let mut count = 0;
    for piece in pcm.chunks(4000) {
        decoder.push(piece);
        count += decoder.by_ref().map(|piece| piece.len()).sum::<usize>();
    }
    decoder.finish();
    count + decoder.map(|piece| piece.len()).sum::<usize>()
}

/// ASR VAD WORKERS THREADS WAV...
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let (workers, files) = (args[2].parse().unwrap(), &args[4..]);
    let mut models = Models::load_file(&args[0], &args[1]).unwrap();
    models.set_threads(args[3].parse().unwrap());
    let (next, count) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let start = Instant::now();
    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    count.fetch_add(words(&models, path), Ordering::Relaxed);
                }
            });
        }
    });
    let seconds = start.elapsed().as_secs_f64();
    println!("{{\"seconds\": {seconds}, \"words\": {}}}", count.into_inner());
}
