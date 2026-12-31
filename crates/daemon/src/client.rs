//! The host of one worker.
//!
//! Each process has two tasks: one owns its stdin, so that dropping a request future never leaves
//! a partial frame, and one reads its output and ends it.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::OsString;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::{Semaphore, SemaphorePermit, TryAcquireError, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::error::DaemonError;
use crate::framing::{LineSplitter, Overflow};
use crate::process::{kill_tree, spawn};
use crate::protocol::{
    DEFAULT_MAX_FRAME_BYTES, FrameError, Message, decode_frame, encode_payload, encode_request,
};
use crate::python::{build_environment, find_python, is_executable, meets_version, parse_version};

const STDERR_TAIL_LINES: usize = 50;
const STDERR_LINE_BYTES: usize = 8 * 1024;
/// How long after the exit of the worker its pipes may stay open, held by its descendants.
const DRAIN: Duration = Duration::from_secs(1);
/// The same bound as the Node.js host; it also keeps deadlines from overflowing.
const MAX_TIMEOUT: Duration = Duration::from_millis(i32::MAX as u64);

/// Called for each line the worker writes to stderr.
pub type StderrHandler = Arc<dyn Fn(&str) + Send + Sync>;
/// Called once for each worker process that ends.
pub type ExitHandler = Arc<dyn Fn(ExitInfo) + Send + Sync>;

/// How to run a worker. The values are trusted configuration.
#[derive(Clone)]
#[non_exhaustive]
pub struct WorkerOptions {
    /// Absolute path of the worker script.
    pub script: PathBuf,
    /// Arguments of the script.
    pub args: Vec<OsString>,
    /// Absolute path of the interpreter. Without it, `PATH` is searched.
    pub python: Option<PathBuf>,
    /// Working directory of the worker.
    pub cwd: Option<PathBuf>,
    /// Variables added to the worker's environment.
    pub env: BTreeMap<OsString, OsString>,
    /// Copy the whole environment of this process instead of the allow-list.
    pub inherit_env: bool,
    /// Oldest accepted Python. Default `3.11`.
    pub min_python_version: String,
    /// Time to become ready. Default 30 s.
    pub start_timeout: Duration,
    /// Time to answer a request. Default 60 s.
    pub request_timeout: Duration,
    /// Time to exit before the process tree is killed. Default 5 s.
    pub shutdown_timeout: Duration,
    /// Requests in flight at once. Default 1.
    pub max_concurrent: usize,
    /// Requests waiting for a free slot. Default 1000.
    pub max_queued: usize,
    /// Largest frame in bytes. Default 8 MiB.
    pub max_frame_bytes: usize,
    /// Kill the worker when a request times out. It restarts on the next request.
    pub kill_on_timeout: bool,
    /// Called for each stderr line, cut at 8 KiB. A blocking call delays the worker's replies.
    pub on_stderr: Option<StderrHandler>,
    /// Called once for each worker process that ends.
    pub on_exit: Option<ExitHandler>,
}

impl WorkerOptions {
    /// The defaults for the worker script at `script`.
    pub fn new(script: impl Into<PathBuf>) -> Self {
        Self {
            script: script.into(),
            args: Vec::new(),
            python: None,
            cwd: None,
            env: BTreeMap::new(),
            inherit_env: false,
            min_python_version: "3.11".to_owned(),
            start_timeout: Duration::from_secs(30),
            request_timeout: Duration::from_secs(60),
            shutdown_timeout: Duration::from_secs(5),
            max_concurrent: 1,
            max_queued: 1000,
            max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
            kill_on_timeout: false,
            on_stderr: None,
            on_exit: None,
        }
    }

    fn check(&self) -> Result<(), DaemonError> {
        let invalid = |option| Err(DaemonError::InvalidOptions(option));
        if !self.script.is_absolute() {
            return invalid("script");
        }
        if self.python.as_ref().is_some_and(|path| !path.is_absolute()) {
            return invalid("python");
        }
        if parse_version(&self.min_python_version).is_none() {
            return invalid("min_python_version");
        }
        check_timeout("start_timeout", self.start_timeout)?;
        check_timeout("request_timeout", self.request_timeout)?;
        if self.shutdown_timeout > MAX_TIMEOUT {
            return invalid("shutdown_timeout");
        }
        if !(1..=Semaphore::MAX_PERMITS).contains(&self.max_concurrent) {
            return invalid("max_concurrent");
        }
        if self.max_frame_bytes == 0 {
            return invalid("max_frame_bytes");
        }
        Ok(())
    }
}

impl fmt::Debug for WorkerOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The environment and the arguments can hold secrets.
        formatter
            .debug_struct("WorkerOptions")
            .field("script", &self.script)
            .finish_non_exhaustive()
    }
}

/// Settings of one request.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct RequestOptions {
    /// Replaces [`WorkerOptions::request_timeout`].
    pub timeout: Option<Duration>,
}

impl RequestOptions {
    /// Options with the given timeout.
    pub fn with_timeout(timeout: Duration) -> Self {
        Self {
            timeout: Some(timeout),
        }
    }
}

/// The state of a [`PythonWorker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerState {
    /// No process is in use.
    Idle,
    /// A process was spawned and has not sent `ready`.
    Starting,
    /// The process answers requests.
    Ready,
    /// Shutting down.
    Stopping,
    /// Shut down for good.
    Stopped,
}

/// How a worker process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitInfo {
    /// The exit code, unless a signal ended the process.
    pub code: Option<i32>,
    /// The signal that ended the process (Unix only).
    pub signal: Option<i32>,
    /// True if the exit followed [`PythonWorker::shutdown`].
    pub expected: bool,
}

type Reply = Result<Value, DaemonError>;
type Readiness = Option<Result<(), DaemonError>>;

enum Input {
    Frame(Vec<u8>),
    Close,
}

enum Control {
    Stop,
    Kill,
}

#[derive(Default)]
struct Pending {
    replies: HashMap<String, oneshot::Sender<Reply>>,
    /// Set once the process is given up.
    failure: Option<DaemonError>,
}

/// One worker process, as seen by the requests.
struct Session {
    serial: u64,
    input: mpsc::UnboundedSender<Input>,
    control: mpsc::UnboundedSender<Control>,
    pending: Mutex<Pending>,
    ready: watch::Sender<Readiness>,
}

impl Session {
    fn settle_ready(&self, outcome: Result<(), DaemonError>) {
        self.ready.send_if_modified(|ready| {
            let unsettled = ready.is_none();
            if unsettled {
                *ready = Some(outcome);
            }
            unsettled
        });
    }

    async fn wait_ready(&self) -> Result<(), DaemonError> {
        let mut ready = self.ready.subscribe();
        let exited = DaemonError::WorkerExited("The worker exited.");
        match ready.wait_for(Option::is_some).await {
            Ok(outcome) => outcome.clone().unwrap_or(Err(exited)),
            Err(_) => Err(exited),
        }
    }
}

/// A process that has not ended yet, including one already given up.
struct Live {
    session: Arc<Session>,
    /// Closed when the process has ended.
    done: watch::Receiver<()>,
}

#[derive(Default)]
struct State {
    stopping: bool,
    current: Option<Arc<Session>>,
    live: HashMap<u64, Live>,
    spawned: u64,
}

/// What the tasks of a process share with the [`PythonWorker`].
struct Shared {
    options: WorkerOptions,
    state: Mutex<State>,
    tail: Mutex<VecDeque<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // No code panics while it holds a lock, and callbacks run without one.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn check_timeout(name: &'static str, timeout: Duration) -> Result<(), DaemonError> {
    if timeout.is_zero() || timeout > MAX_TIMEOUT {
        return Err(DaemonError::InvalidOptions(name));
    }
    Ok(())
}

impl Shared {
    fn is_stopping(&self) -> bool {
        lock(&self.state).stopping
    }

    fn forget(&self, session: &Session) {
        let mut state = lock(&self.state);
        if state
            .current
            .as_ref()
            .is_some_and(|current| current.serial == session.serial)
        {
            state.current = None;
        }
    }

    /// Fails the start and every sent request, and forgets the session. False if done before.
    fn discard(&self, session: &Session, error: DaemonError) -> bool {
        // Forgotten first, so that whoever sees the failure finds the worker idle.
        self.forget(session);
        let replies = {
            let mut pending = lock(&session.pending);
            if pending.failure.is_some() {
                return false;
            }
            pending.failure = Some(error.clone());
            std::mem::take(&mut pending.replies)
        };
        session.settle_ready(Err(error.clone()));
        for reply in replies.into_values() {
            // The request may have been dropped.
            let _ = reply.send(Err(error.clone()));
        }
        true
    }

    /// The current process, spawned if there is none.
    fn session(self: &Arc<Self>) -> Result<Arc<Session>, DaemonError> {
        let mut state = lock(&self.state);
        if state.stopping {
            return Err(DaemonError::Stopped);
        }
        if let Some(current) = &state.current {
            return Ok(Arc::clone(current));
        }
        state.spawned += 1;
        let live = self.launch(state.spawned)?;
        let session = Arc::clone(&live.session);
        state.current = Some(Arc::clone(&session));
        state.live.insert(session.serial, live);
        Ok(session)
    }

    fn launch(self: &Arc<Self>, serial: u64) -> Result<Live, DaemonError> {
        let options = &self.options;
        // System messages quote paths and values, so only the fact is reported.
        let failed = DaemonError::SpawnFailed("The worker could not be started.");
        if !std::fs::metadata(&options.script).is_ok_and(|metadata| metadata.is_file()) {
            return Err(DaemonError::SpawnFailed("The script is not a file."));
        }
        let environment = build_environment(
            std::env::vars_os(),
            &options.env,
            options.inherit_env,
            options.max_frame_bytes,
        );
        let python = match &options.python {
            Some(python) => python.clone(),
            None => find_python(std::env::var_os("PATH").as_deref(), is_executable)?,
        };
        let mut child = spawn(
            &python,
            &options.script,
            &options.args,
            options.cwd.as_ref(),
            environment,
        )
        .map_err(|_| failed.clone())?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(failed);
        };

        let (input, frames) = mpsc::unbounded_channel();
        let (control, commands) = mpsc::unbounded_channel();
        let (finished, done) = watch::channel(());
        let session = Arc::new(Session {
            serial,
            input,
            control,
            pending: Mutex::default(),
            ready: watch::Sender::new(None),
        });
        let supervisor = Supervisor {
            shared: Arc::clone(self),
            session: Arc::clone(&session),
            child,
            writer: tokio::spawn(write_frames(stdin, frames)),
            got_ready: false,
            expected: false,
            start_deadline: Some(Instant::now() + options.start_timeout),
            shutdown_deadline: None,
        };
        tokio::spawn(supervisor.run(stdout, stderr, commands, finished));
        Ok(Live { session, done })
    }
}

async fn write_frames(mut stdin: ChildStdin, mut frames: mpsc::UnboundedReceiver<Input>) {
    // Dropping stdin at the end closes it.
    while let Some(Input::Frame(frame)) = frames.recv().await {
        // A broken pipe is reported by the end of the process.
        if stdin.write_all(&frame).await.is_err() || stdin.flush().await.is_err() {
            break;
        }
    }
}

/// Reads once; 0 means that the stream has ended. Never completes without a stream.
async fn read<S: AsyncRead + Unpin>(stream: &mut Option<S>, buffer: &mut [u8]) -> usize {
    match stream {
        Some(stream) => stream.read(buffer).await.unwrap_or(0),
        None => std::future::pending().await,
    }
}

async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

fn exit_info(status: Option<ExitStatus>, expected: bool) -> ExitInfo {
    #[cfg(unix)]
    let signal = {
        use std::os::unix::process::ExitStatusExt;

        status.and_then(|status| status.signal())
    };
    #[cfg(not(unix))]
    let signal = None;
    ExitInfo {
        code: status.and_then(|status| status.code()),
        signal,
        expected,
    }
}

fn protocol_error(detail: String) -> DaemonError {
    DaemonError::Protocol {
        detail,
        remote: None,
    }
}

fn invalid_frame(error: FrameError) -> DaemonError {
    protocol_error(format!(
        "The worker sent an invalid frame ({}).",
        error.code()
    ))
}

struct Supervisor {
    shared: Arc<Shared>,
    session: Arc<Session>,
    child: Child,
    writer: JoinHandle<()>,
    got_ready: bool,
    expected: bool,
    start_deadline: Option<Instant>,
    shutdown_deadline: Option<Instant>,
}

impl Supervisor {
    /// Runs until the process has exited and its output is read: not only until the exit,
    /// because stdout can still hold responses then.
    async fn run(
        mut self,
        stdout: ChildStdout,
        stderr: ChildStderr,
        mut commands: mpsc::UnboundedReceiver<Control>,
        finished: watch::Sender<()>,
    ) {
        let mut stdout = Some(stdout);
        let mut stderr = Some(stderr);
        let mut frames = LineSplitter::new(self.shared.options.max_frame_bytes, Overflow::Fail);
        let mut log = LineSplitter::new(STDERR_LINE_BYTES, Overflow::Truncate);
        let mut output = vec![0; 64 * 1024];
        let mut errors = vec![0; STDERR_LINE_BYTES];
        let mut exit: Option<Option<ExitStatus>> = None;
        let mut drain_deadline = None;
        let mut listening = true;

        while exit.is_none() || stdout.is_some() || stderr.is_some() {
            let deadline = [self.start_deadline, self.shutdown_deadline, drain_deadline]
                .into_iter()
                .flatten()
                .min();
            tokio::select! {
                count = read(&mut stdout, &mut output) => {
                    if count == 0 {
                        stdout = None;
                    } else {
                        self.receive(&mut frames, output.get(..count).unwrap_or_default()).await;
                    }
                }
                count = read(&mut stderr, &mut errors) => {
                    if count == 0 {
                        stderr = None;
                    } else {
                        let mut rest = errors.get(..count).unwrap_or_default();
                        // A truncating splitter does not fail.
                        while let Ok(Some(line)) = log.next_line(&mut rest) {
                            self.log(&line);
                        }
                    }
                }
                status = self.child.wait(), if exit.is_none() => {
                    exit = Some(status.ok());
                    drain_deadline = Some(Instant::now() + DRAIN);
                }
                command = commands.recv(), if listening => match command {
                    Some(Control::Stop) => self.stop(),
                    Some(Control::Kill) => kill_tree(&mut self.child).await,
                    None => listening = false,
                },
                () = sleep_until(deadline) => {
                    let now = Instant::now();
                    if drain_deadline.is_some_and(|at| at <= now) {
                        drain_deadline = None;
                        stdout = None;
                        stderr = None;
                    }
                    if self.start_deadline.is_some_and(|at| at <= now) {
                        self.start_deadline = None;
                        self.fail(DaemonError::StartTimeout).await;
                    }
                    if self.shutdown_deadline.is_some_and(|at| at <= now) {
                        self.shutdown_deadline = None;
                        kill_tree(&mut self.child).await;
                    }
                }
            }
        }

        self.writer.abort();
        if let Some(line) = log.flush() {
            self.log(&line);
        }
        let expected = self.expected || self.shared.is_stopping();
        let error = if expected {
            DaemonError::Stopped
        } else {
            DaemonError::WorkerExited("The worker exited.")
        };
        self.shared.forget(&self.session);
        // Called before the requests fail, so that their callers have already been told.
        if let Some(on_exit) = &self.shared.options.on_exit {
            let info = exit_info(exit.flatten(), expected);
            // A panic of the application must not leave the requests waiting.
            let _ = catch_unwind(AssertUnwindSafe(|| on_exit(info)));
        }
        self.shared.discard(&self.session, error);
        lock(&self.shared.state).live.remove(&self.session.serial);
        drop(finished);
    }

    /// Ends the start, closes stdin and lets replies arrive until the shutdown deadline.
    fn stop(&mut self) {
        if self.expected {
            return;
        }
        self.expected = true;
        self.start_deadline = None;
        self.session.settle_ready(Err(DaemonError::Stopped));
        // The writer has ended if the pipe is broken.
        let _ = self.session.input.send(Input::Close);
        self.shutdown_deadline = Some(Instant::now() + self.shared.options.shutdown_timeout);
    }

    fn is_failed(&self) -> bool {
        lock(&self.session.pending).failure.is_some()
    }

    async fn fail(&mut self, error: DaemonError) {
        if self.shared.discard(&self.session, error) {
            kill_tree(&mut self.child).await;
        }
    }

    async fn receive(&mut self, frames: &mut LineSplitter, mut chunk: &[u8]) {
        while !self.is_failed() {
            let outcome = match frames.next_line(&mut chunk) {
                Ok(Some(line)) => self.handle(&line),
                Ok(None) => break,
                Err(error) => Err(invalid_frame(error)),
            };
            if let Err(error) = outcome {
                self.fail(error).await;
            }
        }
    }

    /// Acts on one frame; an error is fatal for the process.
    fn handle(&mut self, line: &[u8]) -> Result<(), DaemonError> {
        match decode_frame(line).map_err(invalid_frame)? {
            Message::Fatal { error } if error.code == "dependency_missing" => {
                Err(DaemonError::DependencyMissing(Box::new(error)))
            }
            Message::Fatal { error } => Err(DaemonError::Protocol {
                detail: format!("The worker reported a fatal error ({}).", error.code),
                remote: Some(Box::new(error)),
            }),
            Message::Ready { python, .. } if !self.got_ready => {
                let minimum = &self.shared.options.min_python_version;
                if !meets_version(&python, minimum) {
                    return Err(DaemonError::PythonVersion {
                        minimum: minimum.clone(),
                    });
                }
                self.got_ready = true;
                self.start_deadline = None;
                self.session.settle_ready(Ok(()));
                Ok(())
            }
            Message::Response { id, outcome } if self.got_ready => {
                // Without a pending request this is a late reply.
                let reply = lock(&self.session.pending).replies.remove(&id);
                if let Some(reply) = reply {
                    let outcome = outcome.map_err(|error| DaemonError::Remote(Box::new(error)));
                    let _ = reply.send(outcome);
                }
                Ok(())
            }
            _ => Err(protocol_error(
                "The worker sent an unexpected frame.".to_owned(),
            )),
        }
    }

    fn log(&self, line: &[u8]) {
        let text = String::from_utf8_lossy(line);
        {
            let mut tail = lock(&self.shared.tail);
            tail.push_back(text.clone().into_owned());
            if tail.len() > STDERR_TAIL_LINES {
                tail.pop_front();
            }
        }
        if let Some(on_stderr) = &self.shared.options.on_stderr {
            // A panic of the application must not stop the reading of the worker's output.
            let _ = catch_unwind(AssertUnwindSafe(|| on_stderr(&text)));
        }
    }
}

/// Counts a request that waits for a slot, until it is dropped.
struct Waiting<'a>(&'a AtomicUsize);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Removes a sent request when its future ends or is dropped.
struct SentRequest<'a> {
    session: &'a Session,
    id: &'a str,
}

impl Drop for SentRequest<'_> {
    fn drop(&mut self) {
        lock(&self.session.pending).replies.remove(self.id);
    }
}

/// A Python process that answers requests. It starts on first use and again after a crash.
///
/// Dropping it starts a shutdown without waiting for it; call [`PythonWorker::shutdown`] to wait.
pub struct PythonWorker {
    shared: Arc<Shared>,
    slots: Semaphore,
    queued: AtomicUsize,
    requests: AtomicU64,
}

impl PythonWorker {
    /// Checks the options. No process is started yet.
    ///
    /// # Errors
    ///
    /// [`DaemonError::InvalidOptions`] if an option is invalid.
    pub fn new(options: WorkerOptions) -> Result<Self, DaemonError> {
        options.check()?;
        Ok(Self {
            slots: Semaphore::new(options.max_concurrent),
            queued: AtomicUsize::new(0),
            requests: AtomicU64::new(0),
            shared: Arc::new(Shared {
                options,
                state: Mutex::default(),
                tail: Mutex::default(),
            }),
        })
    }

    /// The current state.
    pub fn state(&self) -> WorkerState {
        let state = lock(&self.shared.state);
        if state.stopping {
            return if state.live.is_empty() {
                WorkerState::Stopped
            } else {
                WorkerState::Stopping
            };
        }
        match &state.current {
            None => WorkerState::Idle,
            Some(session) if matches!(*session.ready.borrow(), Some(Ok(()))) => WorkerState::Ready,
            Some(_) => WorkerState::Starting,
        }
    }

    /// The last 50 lines of the workers' stderr. It can contain secrets.
    pub fn stderr_tail(&self) -> Vec<String> {
        lock(&self.shared.tail).iter().cloned().collect()
    }

    /// Starts the worker unless it is running, and waits until it is ready.
    ///
    /// # Errors
    ///
    /// Why the worker could not be started, or [`DaemonError::Stopped`] after a shutdown.
    pub async fn start(&self) -> Result<(), DaemonError> {
        self.shared.session()?.wait_ready().await
    }

    /// Calls a method of the worker, starting it if needed.
    ///
    /// Dropping the future stops waiting; the worker is not told and finishes the work.
    /// `serde_json` writes a non-finite float in `params` as `null`.
    ///
    /// # Errors
    ///
    /// See [`DaemonError`].
    pub async fn request<P, R>(&self, method: &str, params: &P) -> Result<R, DaemonError>
    where
        P: Serialize + ?Sized,
        R: DeserializeOwned,
    {
        self.request_with(method, params, RequestOptions::default())
            .await
    }

    /// [`PythonWorker::request`] with settings for this request.
    ///
    /// # Errors
    ///
    /// See [`DaemonError`].
    pub async fn request_with<P, R>(
        &self,
        method: &str,
        params: &P,
        options: RequestOptions,
    ) -> Result<R, DaemonError>
    where
        P: Serialize + ?Sized,
        R: DeserializeOwned,
    {
        if self.shared.is_stopping() {
            return Err(DaemonError::Stopped);
        }
        let timeout = options
            .timeout
            .unwrap_or(self.shared.options.request_timeout);
        check_timeout("timeout", timeout)?;
        let id = (self.requests.fetch_add(1, Ordering::Relaxed) + 1).to_string();
        // Encoded before waiting, so that bad params fail at once.
        let mut frame = encode_payload(params)
            .and_then(|params| {
                encode_request(
                    &id,
                    method,
                    Some(&params),
                    self.shared.options.max_frame_bytes,
                )
            })
            .map_err(|error| match error {
                FrameError::FrameTooLarge => DaemonError::FrameTooLarge,
                _ => DaemonError::Encode,
            })?;
        frame.push(b'\n');

        let _slot = self.acquire().await?;
        let session = self.shared.session()?;
        session.wait_ready().await?;
        let result = self.send(&session, &id, frame, timeout).await?;
        serde_json::from_value(result).map_err(|_| DaemonError::Decode)
    }

    /// Ends the worker and waits for it. Waiting requests fail at once; sent requests can still
    /// be answered. The object cannot be used again.
    pub async fn shutdown(&self) {
        for mut done in self.begin_shutdown() {
            // Fails once the sender is dropped, at the end of the process.
            while done.changed().await.is_ok() {}
        }
    }

    fn begin_shutdown(&self) -> Vec<watch::Receiver<()>> {
        let mut state = lock(&self.shared.state);
        state.stopping = true;
        self.slots.close();
        state
            .live
            .values()
            .map(|live| {
                // A start in progress is over.
                live.session.settle_ready(Err(DaemonError::Stopped));
                // The process may just have ended.
                let _ = live.session.control.send(Control::Stop);
                live.done.clone()
            })
            .collect()
    }

    /// Takes a concurrency slot, waiting in order for a free one.
    async fn acquire(&self) -> Result<SemaphorePermit<'_>, DaemonError> {
        match self.slots.try_acquire() {
            Ok(slot) => return Ok(slot),
            Err(TryAcquireError::Closed) => return Err(DaemonError::Stopped),
            Err(TryAcquireError::NoPermits) => {}
        }
        let ahead = self.queued.fetch_add(1, Ordering::SeqCst);
        let _waiting = Waiting(&self.queued);
        if ahead >= self.shared.options.max_queued {
            return Err(DaemonError::QueueFull);
        }
        self.slots.acquire().await.map_err(|_| DaemonError::Stopped)
    }

    async fn send(&self, session: &Session, id: &str, frame: Vec<u8>, timeout: Duration) -> Reply {
        if self.shared.is_stopping() {
            return Err(DaemonError::Stopped);
        }
        let (reply, response) = oneshot::channel();
        {
            let mut pending = lock(&session.pending);
            if pending.failure.is_some() {
                return Err(DaemonError::WorkerExited(
                    "The worker ended before the request was sent.",
                ));
            }
            pending.replies.insert(id.to_owned(), reply);
        }
        let sent = SentRequest { session, id };
        // If the writer has ended, so is the process about to.
        let _ = session.input.send(Input::Frame(frame));
        match tokio::time::timeout(timeout, response).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => Err(DaemonError::WorkerExited("The worker exited.")),
            Err(_) => {
                drop(sent);
                if self.shared.options.kill_on_timeout
                    && self.shared.discard(
                        session,
                        DaemonError::WorkerExited(
                            "The worker was killed because another request timed out.",
                        ),
                    )
                {
                    let _ = session.control.send(Control::Kill);
                }
                Err(DaemonError::RequestTimeout)
            }
        }
    }
}

impl Drop for PythonWorker {
    fn drop(&mut self) {
        // The tasks of the processes finish the shutdown.
        drop(self.begin_shutdown());
    }
}

impl fmt::Debug for PythonWorker {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PythonWorker")
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}
