mod audio;
mod decode;
mod memory;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex, Once,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
};

use pyo3::{exceptions::PyRuntimeError, prelude::*};
use pyo3_async_runtimes::tokio::future_into_py;
use tinyasr::Models;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};

use crate::{
    audio::{BLOCK, Format, RATE, Resampler, Wav},
    decode::{Action, JobState, Reply, Settings, Start},
};

static MODEL_LOADS: Semaphore = Semaphore::const_new(2);

fn error(reason: impl Into<String>) -> PyErr {
    PyRuntimeError::new_err(reason.into())
}

struct Slot {
    id: u64,
    closed: AtomicBool,
}

enum Message {
    Run {
        slot: Arc<Slot>,
        action: Action,
        reply: oneshot::Sender<Result<Reply, String>>,
        _permit: OwnedSemaphorePermit,
    },
    Release(oneshot::Sender<()>),
    Wake,
}

/// One decoder thread: its queue and how many open jobs it holds.
#[derive(Clone)]
struct Lane {
    queue: mpsc::Sender<Message>,
    jobs: Arc<AtomicUsize>,
}

struct Pool {
    lanes: Vec<Lane>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    stop: Arc<AtomicBool>,
    pending: Arc<Semaphore>,
    next_lane: AtomicUsize,
    next_id: AtomicU64,
}

impl Pool {
    fn new(model: Arc<Models>, workers: usize, max_pending: usize) -> Result<Self, String> {
        let mut lanes = Vec::with_capacity(workers);
        let mut threads = Vec::with_capacity(workers);
        let stop = Arc::new(AtomicBool::new(false));
        for index in 0..workers {
            let (tx, rx) = mpsc::channel(max_pending);
            let stop_worker = stop.clone();
            let model = model.clone();
            let thread = thread::Builder::new()
                .name(format!("aioasr-{index}"))
                .spawn(move || work(model, rx, stop_worker))
                .map_err(|err| format!("worker:cannot start decoder: {err}"))?;
            lanes.push(Lane {
                queue: tx,
                jobs: Arc::new(AtomicUsize::new(0)),
            });
            threads.push(thread);
        }
        Ok(Self {
            lanes,
            threads: Mutex::new(threads),
            stop,
            pending: Arc::new(Semaphore::new(max_pending)),
            next_lane: AtomicUsize::new(0),
            next_id: AtomicU64::new(0),
        })
    }

    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.pending.close();
        for lane in &self.lanes {
            let _ = lane.queue.try_send(Message::Wake);
        }
    }

    /// The lane with the fewest open jobs, taking turns among equals.
    fn lane(&self) -> Lane {
        let n = self.lanes.len();
        let first = self.next_lane.fetch_add(1, Ordering::Relaxed);
        let lane = (0..n)
            .map(|i| &self.lanes[first.wrapping_add(i) % n])
            .min_by_key(|lane| lane.jobs.load(Ordering::Relaxed))
            .expect("a pool has at least one worker");
        lane.jobs.fetch_add(1, Ordering::Relaxed);
        lane.clone()
    }

    fn join(&self) {
        self.stop();
        for thread in self.threads.lock().unwrap().drain(..) {
            let _ = thread.join();
        }
    }
}

fn work(model: Arc<Models>, mut queue: mpsc::Receiver<Message>, stop: Arc<AtomicBool>) {
    let mut jobs = HashMap::<u64, (Arc<Slot>, JobState<'_>)>::new();
    while let Some(command) = queue.blocking_recv() {
        if stop.load(Ordering::Acquire) {
            break;
        }
        jobs.retain(|_, (slot, _)| !slot.closed.load(Ordering::Acquire));
        let (slot, action, reply, _permit) = match command {
            Message::Run {
                slot,
                action,
                reply,
                _permit,
            } => (slot, action, reply, _permit),
            Message::Release(reply) => {
                let _ = reply.send(());
                continue;
            }
            Message::Wake => continue,
        };
        if slot.closed.load(Ordering::Acquire) {
            let _ = reply.send(Err("closed:decoder closed".into()));
            continue;
        }
        if reply.is_closed() {
            continue;
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match action {
            Action::Start(start) => {
                let state = JobState::new(&model, start)?;
                let status = state.reply();
                jobs.insert(slot.id, (slot.clone(), state));
                Ok(status)
            }
            action => jobs
                .get_mut(&slot.id)
                .ok_or_else(|| "closed:decoder closed".to_owned())?
                .1
                .run(action, &slot.closed),
        }));
        match result {
            Ok(result) => {
                let _ = reply.send(result);
            }
            Err(_) => {
                // Only this job is lost: the weights are read-only and every other job has its own state.
                jobs.remove(&slot.id);
                let _ = reply.send(Err("worker:decoder panicked".into()));
            }
        }
    }
}

#[pyclass(module = "aioasr._native")]
struct Engine {
    pool: Arc<Pool>,
    languages: Vec<String>,
    chunk_ms: u32,
    threads: usize,
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.pool.stop();
    }
}

#[pymethods]
impl Engine {
    #[getter]
    fn languages(&self) -> Vec<String> {
        self.languages.clone()
    }

    #[getter]
    fn chunk_ms(&self) -> u32 {
        self.chunk_ms
    }

    #[getter]
    fn threads(&self) -> usize {
        self.threads
    }

    fn job(&self) -> PyResult<Job> {
        if self.pool.stop.load(Ordering::Acquire) {
            return Err(error("closed:recognizer closed"));
        }
        let id = self.pool.next_id.fetch_add(1, Ordering::Relaxed);
        Ok(Job {
            pool: self.pool.clone(),
            lane: self.pool.lane(),
            slot: Arc::new(Slot {
                id,
                closed: AtomicBool::new(false),
            }),
        })
    }

    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let pool = self.pool.clone();
        pool.stop();
        future_into_py(py, async move {
            tokio::task::spawn_blocking(move || {
                pool.join();
                drop(pool);
                memory::trim();
            })
            .await
            .map_err(|err| error(err.to_string()))
        })
    }
}

#[pyclass(module = "aioasr._native")]
struct Job {
    pool: Arc<Pool>,
    lane: Lane,
    slot: Arc<Slot>,
}

impl Job {
    fn request<'py>(&self, py: Python<'py>, action: Action) -> PyResult<Bound<'py, PyAny>> {
        let pool = self.pool.clone();
        let lane = self.lane.queue.clone();
        let slot = self.slot.clone();
        future_into_py(py, async move {
            if slot.closed.load(Ordering::Acquire) {
                return Err(error("closed:decoder closed"));
            }
            let permit = pool
                .pending
                .clone()
                .acquire_owned()
                .await
                .map_err(|_| error("closed:recognizer closed"))?;
            let (reply, rx) = oneshot::channel();
            lane.send(Message::Run {
                action,
                reply,
                slot,
                _permit: permit,
            })
            .await
            .map_err(|_| error("closed:decoder worker stopped"))?;
            rx.await
                .map_err(|_| error("closed:decoder worker stopped"))?
                .map_err(error)
        })
    }

    fn stop(&self) {
        if !self.slot.closed.swap(true, Ordering::AcqRel) {
            self.lane.jobs.fetch_sub(1, Ordering::Relaxed);
            let _ = self.lane.queue.try_send(Message::Wake);
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop();
    }
}

#[pymethods]
impl Job {
    #[expect(clippy::too_many_arguments, reason = "Flat private Python binding")]
    fn start<'py>(
        &self,
        py: Python<'py>,
        live: bool,
        wav: Option<PathBuf>,
        rate: u32,
        channels: usize,
        encoding: &str,
        language: String,
        beam: usize,
        low_cpu: bool,
        hotwords: Vec<String>,
        context: Vec<(String, f32)>,
        score: f32,
    ) -> PyResult<Bound<'py, PyAny>> {
        let format =
            Format::new(rate, channels, encoding).map_err(|err| error(format!("audio:{err}")))?;
        self.request(
            py,
            Action::Start(Start {
                live,
                wav,
                format,
                settings: Settings {
                    language,
                    beam,
                    low_cpu,
                    hotwords,
                    context,
                    score,
                },
            }),
        )
    }

    fn push<'py>(&self, py: Python<'py>, bytes: &[u8]) -> PyResult<Bound<'py, PyAny>> {
        self.request(py, Action::Push(bytes.to_vec()))
    }

    fn step<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.request(py, Action::Step)
    }

    fn finish<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.request(py, Action::Finish)
    }

    fn abort(&self) {
        self.stop();
    }

    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        self.stop();
        let lane = self.lane.queue.clone();
        future_into_py(py, async move {
            let (done, rx) = oneshot::channel();
            if lane.send(Message::Release(done)).await.is_ok() {
                let _ = rx.await;
            }
            Ok(())
        })
    }
}

/// Threads for one decoding: up to 4 of the cores each worker can have. More than 4 did not speed up a decoding, and
/// `available_parallelism` counts the CPUs this process may use (affinity and container quotas included).
fn auto_threads(workers: usize) -> usize {
    let cores = thread::available_parallelism().map_or(1, usize::from);
    (cores / workers).clamp(1, 4)
}

#[pyfunction]
fn load<'py>(
    py: Python<'py>,
    asr: PathBuf,
    vad: PathBuf,
    paragraphs: Option<PathBuf>,
    workers: usize,
    threads: Option<usize>,
    max_pending: usize,
) -> PyResult<Bound<'py, PyAny>> {
    let threads = threads.unwrap_or_else(|| auto_threads(workers.max(1)));
    if !(1..=64).contains(&workers)
        || !(1..=128).contains(&threads)
        || !(1..=4096).contains(&max_pending)
    {
        return Err(error("invalid worker, thread or command limit"));
    }
    future_into_py(py, async move {
        let permit = MODEL_LOADS
            .acquire()
            .await
            .map_err(|err| error(err.to_string()))?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut model = Models::load_file(&asr, &vad)
                .map_err(|err| error(format!("model:{}: {err}", asr.display())))?;
            model
                .set_para_file(paragraphs.as_deref())
                .map_err(|err| error(format!("model:{err}")))?;
            model.set_threads(threads);
            let languages = model.langs().into_iter().map(str::to_owned).collect();
            let chunk_ms = model.chunk_ms();
            memory::trim(); // the file's bytes and what building the model freed
            let pool = Pool::new(Arc::new(model), workers, max_pending).map_err(error)?;
            Ok(Engine {
                pool: Arc::new(pool),
                chunk_ms,
                languages,
                threads,
            })
        })
        .await
        .map_err(|err| error(err.to_string()))?
    })
}

#[pyclass(module = "aioasr._native")]
struct Identifier(Arc<tinyasr::lid::Model>);

type Guess = Option<(String, f32)>;

fn identify_wav(
    model: &tinyasr::lid::Model,
    path: &std::path::Path,
    candidates: &[&str],
) -> Result<Guess, String> {
    let mut wav = Wav::open(path)?;
    let mut resampler = Resampler::new(wav.rate());
    let slice = RATE as usize * 5;
    let limit = RATE as usize * 30;
    let mut window = Vec::with_capacity(slice + BLOCK);
    let mut speech = Vec::new();
    loop {
        let mono = wav.read()?;
        let eof = mono.is_empty();
        let mono = if eof {
            resampler.finish()
        } else {
            resampler.push(mono)
        };
        window.extend(mono);
        if window.len() >= slice || eof {
            if let Some(heard) = model.speech(&window) {
                speech.extend(heard);
            }
            window.clear();
        }
        if eof || speech.len() >= limit {
            break;
        }
    }
    speech.truncate(limit);
    Ok(find_language(model, &speech, candidates))
}

fn find_language(model: &tinyasr::lid::Model, speech: &[f32], candidates: &[&str]) -> Guess {
    if speech.len() < RATE as usize / 4 {
        return None;
    }
    model.detect_speech(speech, candidates)
}

#[pymethods]
impl Identifier {
    #[expect(clippy::too_many_arguments, reason = "Flat private Python binding")]
    fn detect<'py>(
        &self,
        py: Python<'py>,
        wav: Option<PathBuf>,
        pcm: Option<Vec<u8>>,
        rate: u32,
        channels: usize,
        encoding: &str,
        candidates: Vec<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let model = self.0.clone();
        let format =
            Format::new(rate, channels, encoding).map_err(|err| error(format!("audio:{err}")))?;
        future_into_py(py, async move {
            let permit = MODEL_LOADS
                .acquire()
                .await
                .map_err(|err| error(err.to_string()))?;
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let candidates: Vec<_> = candidates.iter().map(String::as_str).collect();
                if let Some(path) = wav {
                    return identify_wav(&model, &path, &candidates)
                        .map_err(|err| error(format!("audio:{err}")));
                }
                let mut resampler = Resampler::new(rate);
                let mono = format
                    .mono(&pcm.unwrap_or_default())
                    .map_err(|err| error(format!("audio:{err}")))?;
                let mut audio = resampler.push(mono);
                audio.extend(resampler.finish());
                Ok(model.detect(&audio, &candidates))
            })
            .await
            .map_err(|err| error(err.to_string()))?
        })
    }
}

#[pyfunction]
fn load_identifier<'py>(
    py: Python<'py>,
    path: PathBuf,
    vad: PathBuf,
) -> PyResult<Bound<'py, PyAny>> {
    future_into_py(py, async move {
        let permit = MODEL_LOADS
            .acquire()
            .await
            .map_err(|err| error(err.to_string()))?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut model = tinyasr::lid::Model::from_file(path)
                .map_err(|err| error(format!("model:{err}")))?;
            let bytes = std::fs::read(vad).map_err(|err| error(format!("model:{err}")))?;
            model
                .set_vad(&bytes)
                .map_err(|err| error(format!("model:{err}")))?;
            memory::trim();
            Ok(Identifier(Arc::new(model)))
        })
        .await
        .map_err(|err| error(err.to_string()))?
    })
}

#[pyfunction]
fn wav_duration(py: Python<'_>, path: PathBuf) -> PyResult<Bound<'_, PyAny>> {
    future_into_py(py, async move {
        tokio::task::spawn_blocking(move || {
            Wav::open(&path)
                .map(|wav| wav.duration())
                .map_err(|err| error(format!("audio:{err}")))
        })
        .await
        .map_err(|err| error(err.to_string()))?
    })
}

#[pymodule]
fn _native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let mut builder = tokio::runtime::Builder::new_multi_thread();
        builder
            .worker_threads(1)
            .thread_name("aioasr-async")
            .enable_all();
        pyo3_async_runtimes::tokio::init(builder);
    });
    module.add("ENGINE_VERSION", tinyasr::version())?;
    module.add("KERNELS", tinyasr::kernels())?;
    module.add_class::<Engine>()?;
    module.add_class::<Job>()?;
    module.add_class::<Identifier>()?;
    module.add_function(wrap_pyfunction!(load, module)?)?;
    module.add_function(wrap_pyfunction!(load_identifier, module)?)?;
    module.add_function(wrap_pyfunction!(wav_duration, module)?)?;
    Ok(())
}
