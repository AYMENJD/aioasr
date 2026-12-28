//! Reads the sound of files as aioasr does, to compare it with other programs.

use std::{env, path::Path, time::Instant};

#[allow(dead_code)]
#[path = "../src/audio.rs"]
mod audio;
#[allow(dead_code)]
#[path = "../src/media.rs"]
mod media;
#[allow(dead_code)]
#[path = "../src/opus/mod.rs"]
mod opus;

fn main() -> Result<(), String> {
    for path in env::args().skip(1) {
        let start = Instant::now();
        let mut media = media::Media::open(Path::new(&path))?;
        let mut samples = 0;
        while let Some(piece) = media.read()? {
            samples += piece.len();
        }
        let spent = start.elapsed().as_secs_f64();
        let seconds = samples as f64 / f64::from(audio::RATE);
        println!("{path}: {seconds:.1} s in {:.1} ms", spent * 1000.0);
    }
    Ok(())
}
