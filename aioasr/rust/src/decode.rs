use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use tinyasr::{Event, Models, Options, Session, Transcription, Word};

use crate::audio::{Format, Resampler, Wav};

pub type RawWord = (String, f32, f32, bool);
pub type RawEvent = (u8, Vec<RawWord>, Vec<RawWord>, f32, f32);
pub type Reply = (String, f64, bool, Vec<Vec<RawWord>>, Vec<RawEvent>);

#[derive(Clone)]
pub struct Settings {
    pub language: String,
    pub beam: usize,
    pub low_cpu: bool,
    pub hotwords: Vec<String>,
    pub context: Vec<(String, f32)>,
    pub score: f32,
}

pub struct Start {
    pub live: bool,
    pub format: Format,
    pub wav: Option<PathBuf>,
    pub settings: Settings,
}

/// How long one file step may hold a worker other jobs share before it reports back.
const STEP: Duration = Duration::from_millis(50);

pub enum Action {
    Start(Start),
    Push(Vec<u8>),
    Step,
    Finish,
}

enum Decoder<'a> {
    Live(Box<Session<'a>>),
    File(Box<Transcription<'a>>),
}

pub struct JobState<'a> {
    decoder: Decoder<'a>,
    converter: Resampler,
    format: Format,
    wav: Option<Wav>,
    finished: bool,
}

fn words(input: Vec<Word>) -> Vec<RawWord> {
    input
        .into_iter()
        .map(|w| (w.text, w.start, w.end, w.join))
        .collect()
}

fn events(input: Vec<Event>) -> Vec<RawEvent> {
    input
        .into_iter()
        .map(|event| match event {
            Event::Partial { open, tail } => (0, words(open), words(tail), 0.0, 0.0),
            Event::Commit(ws) => (1, words(ws), Vec::new(), 0.0, 0.0),
            Event::Replace(ws) => (2, words(ws), Vec::new(), 0.0, 0.0),
            Event::Eou { at, p } => (3, Vec::new(), Vec::new(), at, p),
        })
        .collect()
}

impl<'a> JobState<'a> {
    pub fn new(model: &'a Models, start: Start) -> Result<Self, String> {
        let Start {
            live,
            format,
            wav,
            settings,
        } = start;
        let Settings {
            language,
            beam,
            low_cpu,
            hotwords,
            context,
            score,
        } = settings;
        let wav = wav
            .as_deref()
            .map(Wav::open)
            .transpose()
            .map_err(|e| format!("audio:{e}"))?;
        let language = if language.is_empty() && model.langs().len() == 1 {
            model.langs()[0]
        } else {
            &language
        };
        let phrases: Vec<_> = hotwords.iter().map(String::as_str).collect();
        let sources: Vec<_> = context
            .iter()
            .map(|(text, weight)| (text.as_str(), *weight))
            .collect();
        let decoder = if live {
            let options = Options {
                beam,
                low_cpu,
                ..Options::default()
            };
            let mut session =
                Session::new(model, language, options).map_err(|e| format!("language:{e}"))?;
            if phrases.is_empty() {
                session.set_context(&sources, score);
            } else {
                session.set_context_phrases(&phrases, score);
            }
            Decoder::Live(Box::new(session))
        } else {
            let mut file =
                Transcription::new(model, language, beam).map_err(|e| format!("language:{e}"))?;
            if phrases.is_empty() {
                file.set_context(&sources, score);
            } else {
                file.set_context_phrases(&phrases, score);
            }
            Decoder::File(Box::new(file))
        };
        let converter = Resampler::new(wav.as_ref().map_or(format.rate, Wav::rate));
        Ok(Self {
            decoder,
            converter,
            format,
            wav,
            finished: false,
        })
    }

    pub fn reply(&self) -> Reply {
        let language = match &self.decoder {
            Decoder::File(file) => file.lang(),
            Decoder::Live(session) => session.lang(),
        };
        (
            language.to_owned(),
            self.converter.duration(),
            self.finished,
            Vec::new(),
            Vec::new(),
        )
    }

    pub fn run(&mut self, action: Action, closed: &AtomicBool) -> Result<Reply, String> {
        if self.finished {
            return self.finished_reply(action);
        }
        match action {
            Action::Step => {
                let started = Instant::now();
                loop {
                    let wav = self.wav.as_mut().ok_or("audio:expected WAV input")?;
                    let pcm = wav.read().map_err(|err| format!("audio:{err}"))?;
                    if pcm.is_empty() {
                        return Ok(self.finish());
                    }
                    let pcm = self.converter.push(pcm);
                    let reply = self.push(pcm);
                    if !reply.3.is_empty()
                        || started.elapsed() >= STEP
                        || closed.load(Ordering::Acquire)
                    {
                        return Ok(reply);
                    }
                }
            }
            Action::Push(bytes) => {
                let mono = self
                    .format
                    .mono(&bytes)
                    .map_err(|err| format!("audio:{err}"))?;
                // In the pieces `Wav::read` gives: the decoder's results depend a little on them.
                let mut reply = self.reply();
                for piece in mono.chunks(self.format.rate as usize / 4) {
                    let pcm = self.converter.push(piece.to_vec());
                    let next = self.push(pcm);
                    (reply.0, reply.1) = (next.0, next.1);
                    reply.3.extend(next.3);
                    reply.4.extend(next.4);
                    if closed.load(Ordering::Acquire) {
                        break;
                    }
                }
                Ok(reply)
            }
            Action::Finish => Ok(self.finish()),
            _ => Err("unexpected decoder command".into()),
        }
    }

    fn finished_reply(&self, action: Action) -> Result<Reply, String> {
        match action {
            Action::Finish | Action::Step => Ok(self.reply()),
            _ => Err("closed:decoder finished".into()),
        }
    }

    fn push(&mut self, pcm: Vec<f32>) -> Reply {
        let mut result = self.reply();
        match &mut self.decoder {
            Decoder::Live(session) => result.4 = events(session.push(&pcm)),
            Decoder::File(file) => {
                file.push(&pcm);
                result.3 = file.by_ref().map(words).collect();
            }
        }
        result
    }

    fn finish(&mut self) -> Reply {
        let tail = self.converter.finish();
        let mut result = self.push(tail);
        match &mut self.decoder {
            Decoder::Live(session) => result.4.extend(events(session.finish())),
            Decoder::File(file) => {
                file.finish();
                result.3.extend(file.by_ref().map(words));
            }
        }
        self.finished = true;
        result.2 = true;
        result
    }
}
