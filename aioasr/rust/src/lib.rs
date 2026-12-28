mod audio;
mod decode;
mod media;
mod memory;
mod opus;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex, Once,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
};

use pyo3::{exceptions::PyRuntimeError, prelude::*};
use pyo3_async_runtimes::tokio::future_into_py;
use tinyasr::Models;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};

use crate::{
    audio::{BLOCK, Format, RATE, Resampler},
    decode::{Action, JobState, Reply, Settings, Start},
    media::Media,
};

static MODEL_LOADS: Semaphore = Semaphore::const_new(2);

fn error(reason: impl Into<String>) -> PyErr {
    PyRuntimeError::new_err(reason.into())
}

/// One open recording or live session.
struct Slot {
    id: u64,
    closed: AtomicBool,
    /// Held by the action that is queued or running, so the actions of one job never overlap.
    turn: Arc<Semaphore>,
}

enum Message {
    Run {
        slot: Arc<Slot>,
        action: Action,
        reply: oneshot::Sender<Result<Reply, String>>,
        _turn: OwnedSemaphorePermit,
        _permit: OwnedSemaphorePermit,
    },
    /// Forget a closed job.
    Release(Arc<Slot>, Option<oneshot::Sender<()>>),
    Wake,
}

/// Decoder threads that share one queue: whichever is free takes the next action, of any job.
struct Pool {
    queue: mpsc::UnboundedSender<Message>,
    workers: usize,
    threads: Mutex<Vec<JoinHandle<()>>>,
    stop: Arc<AtomicBool>,
    /// Bounds the actions in the queue.
    pending: Arc<Semaphore>,
    next_id: AtomicU64,
}

impl Pool {
    fn new(model: Arc<Models>, workers: usize, max_pending: usize) -> Result<Self, String> {
        let (queue, receiver) = mpsc::unbounded_channel();
        let stop = Arc::new(AtomicBool::new(false));
        let pool = Self {
            queue,
            workers,
            threads: Mutex::new(Vec::with_capacity(workers)),
            stop: stop.clone(),
            pending: Arc::new(Semaphore::new(max_pending)),
            next_id: AtomicU64::new(0),
        };
        // The first worker owns the jobs, which borrow the model. The others borrow both from it.
        let (started, ready) = std::sync::mpsc::channel();
        let first = thread::Builder::new()
            .name("aioasr-0".into())
            .spawn(move || {
                let shared = Shared {
                    model: &model,
                    queue: Mutex::new(receiver),
                    jobs: Mutex::new(HashMap::new()),
                    stop: &stop,
                };
                thread::scope(|scope| {
                    for index in 1..workers {
                        let spawned = thread::Builder::new()
                            .name(format!("aioasr-{index}"))
                            .spawn_scoped(scope, || shared.work());
                        if let Err(err) = spawned {
                            // Every worker that did start ends when the queue closes.
                            shared.queue.lock().unwrap().close();
                            let _ = started.send(Err(err));
                            return;
                        }
                    }
                    let _ = started.send(Ok(()));
                    shared.work();
                });
            });
        match first.and_then(|thread| {
            pool.threads.lock().unwrap().push(thread);
            ready.recv().unwrap_or(Ok(()))
        }) {
            Ok(()) => Ok(pool),
            Err(err) => Err(format!("worker:cannot start decoder: {err}")),
        }
    }

    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.pending.close();
        for _ in 0..self.workers {
            let _ = self.queue.send(Message::Wake);
        }
    }

    fn join(&self) {
        self.stop();
        for thread in self.threads.lock().unwrap().drain(..) {
            let _ = thread.join();
        }
    }
}

/// What the workers of one pool have in common.
struct Shared<'a> {
    model: &'a Models,
    queue: Mutex<mpsc::UnboundedReceiver<Message>>,
    /// Jobs that no worker is busy with.
    jobs: Mutex<HashMap<u64, JobState<'a>>>,
    stop: &'a AtomicBool,
}

impl Shared<'_> {
    fn work(&self) {
        loop {
            // One idle worker waits for the queue, the others wait for the lock.
            let message = self.queue.lock().unwrap().blocking_recv();
            let Some(message) = message else { break };
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            match message {
                Message::Run {
                    slot,
                    action,
                    reply,
                    _turn,
                    _permit,
                } => {
                    if slot.closed.load(Ordering::Acquire) {
                        let _ = reply.send(Err("closed:decoder closed".into()));
                    } else if !reply.is_closed() {
                        let result = self.run(&slot, action);
                        // First, because the answer brings the next action of this job.
                        drop(_turn);
                        let _ = reply.send(result);
                    }
                }
                Message::Release(slot, done) => {
                    let state = self.jobs.lock().unwrap().remove(&slot.id);
                    drop(state);
                    if let Some(done) = done {
                        let _ = done.send(());
                    }
                }
                Message::Wake => {}
            }
        }
    }

    fn run(&self, slot: &Slot, action: Action) -> Result<Reply, String> {
        let state = self.jobs.lock().unwrap().remove(&slot.id);
        // A panic loses only this job: the weights are read-only and every other job has its own state.
        let (state, result) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let Action::Start(start) = action {
                let state = JobState::new(self.model, start)?;
                let status = state.reply();
                return Ok((state, Ok(status)));
            }
            let mut state = state.ok_or("closed:decoder closed")?;
            let result = state.run(action, &slot.closed);
            Ok((state, result))
        }))
        .unwrap_or_else(|_| Err("worker:decoder panicked".to_owned()))?;
        let mut jobs = self.jobs.lock().unwrap();
        // Closed meanwhile: its `Release` may already be done.
        if !slot.closed.load(Ordering::Acquire) {
            jobs.insert(slot.id, state);
        }
        result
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
            slot: Arc::new(Slot {
                id,
                closed: AtomicBool::new(false),
                turn: Arc::new(Semaphore::new(1)),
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
    slot: Arc<Slot>,
}

impl Job {
    fn request<'py>(&self, py: Python<'py>, action: Action) -> PyResult<Bound<'py, PyAny>> {
        let pool = self.pool.clone();
        let slot = self.slot.clone();
        future_into_py(py, async move {
            if slot.closed.load(Ordering::Acquire) {
                return Err(error("closed:decoder closed"));
            }
            let stopped = |_| error("closed:recognizer closed");
            let turn = slot.turn.clone().acquire_owned().await.map_err(stopped)?;
            let permit = pool
                .pending
                .clone()
                .acquire_owned()
                .await
                .map_err(stopped)?;
            let (reply, rx) = oneshot::channel();
            pool.queue
                .send(Message::Run {
                    action,
                    reply,
                    slot,
                    _turn: turn,
                    _permit: permit,
                })
                .map_err(|_| error("closed:decoder worker stopped"))?;
            rx.await
                .map_err(|_| error("closed:decoder worker stopped"))?
                .map_err(error)
        })
    }

    fn stop(&self) {
        if !self.slot.closed.swap(true, Ordering::AcqRel) {
            let _ = self
                .pool
                .queue
                .send(Message::Release(self.slot.clone(), None));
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
        path: Option<PathBuf>,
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
                path,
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
        let pool = self.pool.clone();
        let slot = self.slot.clone();
        future_into_py(py, async move {
            // After the action that still runs.
            let _turn = slot.turn.clone().acquire_owned().await;
            let (done, rx) = oneshot::channel();
            if pool.queue.send(Message::Release(slot, Some(done))).is_ok() {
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

fn identify_file(
    model: &tinyasr::lid::Model,
    path: &std::path::Path,
    candidates: &[&str],
) -> Result<Guess, String> {
    let mut media = Media::open(path)?;
    let slice = RATE as usize * 5;
    let limit = RATE as usize * 30;
    let mut window = Vec::with_capacity(slice + BLOCK);
    let mut speech = Vec::new();
    loop {
        let piece = media.read()?;
        let eof = piece.is_none();
        window.extend(piece.unwrap_or_default());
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
        path: Option<PathBuf>,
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
                if let Some(path) = path {
                    return identify_file(&model, &path, &candidates)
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
fn duration(py: Python<'_>, path: PathBuf) -> PyResult<Bound<'_, PyAny>> {
    future_into_py(py, async move {
        tokio::task::spawn_blocking(move || {
            Media::open(&path)
                .and_then(Media::length)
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
    module.add_function(wrap_pyfunction!(duration, module)?)?;
    Ok(())
}
