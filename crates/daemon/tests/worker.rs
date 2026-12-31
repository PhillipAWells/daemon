//! Drives the conformance worker built with the Python helper. The scenarios match the tests of
//! the Node.js host.

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use pawells_daemon::{
    DaemonError, ExitInfo, PythonWorker, RequestOptions, WorkerOptions, WorkerState,
};
use serde_json::{Value, json};

fn repository(path: &str) -> PathBuf {
    let crate_directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut result = crate_directory
        .ancestors()
        .nth(2)
        .expect("the crate is two levels below the root")
        .to_path_buf();
    result.extend(path.split('/'));
    result
}

/// The first candidate that runs: some systems have placeholder commands on PATH.
fn python() -> PathBuf {
    static PYTHON: OnceLock<PathBuf> = OnceLock::new();
    PYTHON
        .get_or_init(|| {
            let configured = std::env::var("PYTHON").ok();
            configured
                .as_deref()
                .into_iter()
                .chain(["python3", "python", "py"])
                .filter_map(|candidate| {
                    Command::new(candidate)
                        .args(["-c", "import sys; print(sys.executable)"])
                        .output()
                        .ok()
                        .filter(|output| output.status.success())
                })
                .map(|output| PathBuf::from(String::from_utf8_lossy(&output.stdout).trim()))
                .next()
                .expect("no Python found; set PYTHON")
        })
        .clone()
}

fn options(env: &[(&str, &str)]) -> WorkerOptions {
    let mut options = WorkerOptions::new(repository("testdata/workers/conformance_worker.py"));
    options.python = Some(python());
    options.env.insert(
        "PYTHONPATH".into(),
        repository("python/src").into_os_string(),
    );
    // The TypeScript and Python tests share the sources, so no bytecode is written beside them.
    options
        .env
        .insert("PYTHONDONTWRITEBYTECODE".into(), "1".into());
    for &(name, value) in env {
        options.env.insert(name.into(), value.into());
    }
    options
}

fn create(options: WorkerOptions) -> PythonWorker {
    PythonWorker::new(options).unwrap()
}

fn record_exits(options: &mut WorkerOptions) -> Arc<Mutex<Vec<ExitInfo>>> {
    let exits = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&exits);
    options.on_exit = Some(Arc::new(move |exit| sink.lock().unwrap().push(exit)));
    exits
}

async fn call(worker: &PythonWorker, method: &str, params: Value) -> Result<Value, DaemonError> {
    worker.request(method, &params).await
}

fn code<T: std::fmt::Debug>(outcome: Result<T, DaemonError>) -> &'static str {
    outcome.unwrap_err().code()
}

#[cfg(target_os = "linux")]
fn is_alive(pid: u32) -> bool {
    // A zombie waits for its parent but does not run.
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(')')
            .is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z'))
    })
}

#[cfg(all(unix, not(target_os = "linux")))]
fn is_alive(pid: u32) -> bool {
    Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(windows)]
fn is_alive(pid: u32) -> bool {
    let output = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\""))
}

fn kill(pid: u32) {
    let pid = pid.to_string();
    let status = if cfg!(windows) {
        Command::new("taskkill").args(["/pid", &pid, "/f"]).status()
    } else {
        Command::new("/bin/kill")
            .args(["-s", "KILL", &pid])
            .status()
    };
    status.unwrap();
}

async fn spawn_grandchild(worker: &PythonWorker) -> u32 {
    worker.request("spawn_child", &()).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn starts_lazily_and_only_once() {
    let worker = create(options(&[]));
    assert_eq!(worker.state(), WorkerState::Idle);
    let (first, started, ()) =
        tokio::join!(call(&worker, "echo", json!(1)), worker.start(), async {
            assert_eq!(worker.state(), WorkerState::Starting)
        },);
    started.unwrap();
    assert_eq!(first.unwrap(), json!(1));
    assert_eq!(worker.state(), WorkerState::Ready);
    worker.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn correlates_concurrent_requests() {
    for max_concurrent in [1, 4] {
        let mut options = options(&[("CONFORMANCE_MAX_WORKERS", "4")]);
        options.max_concurrent = max_concurrent;
        let worker = Arc::new(create(options));
        let calls: Vec<_> = (0..12)
            .map(|index| {
                let worker = Arc::clone(&worker);
                tokio::spawn(async move { call(&worker, "echo", json!(index)).await })
            })
            .collect();
        for (index, call) in calls.into_iter().enumerate() {
            assert_eq!(call.await.unwrap().unwrap(), json!(index));
        }
        worker.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn limits_running_and_queued_requests() {
    let mut options = options(&[("CONFORMANCE_MAX_WORKERS", "4")]);
    options.max_concurrent = 2;
    options.max_queued = 2;
    let worker = create(options);
    worker.start().await.unwrap();
    let started = Instant::now();
    let sleep = || call(&worker, "sleep", json!({ "ms": 200 }));
    let (a, b, c, d, full) = tokio::join!(
        sleep(),
        sleep(),
        sleep(),
        sleep(),
        call(&worker, "echo", json!(null)),
    );
    assert_eq!(code(full), "queue_full");
    for outcome in [a, b, c, d] {
        outcome.unwrap();
    }
    assert!(started.elapsed() > Duration::from_millis(300));
    worker.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn round_trips_separators_and_escape_heavy_text() {
    let worker = create(options(&[]));
    for text in [
        "a\u{2028}b\u{2029}c \u{1F600}".repeat(20_000),
        "\\\"[{\n".repeat(500_000),
    ] {
        let reply: String = worker.request("echo", text.as_str()).await.unwrap();
        assert!(reply == text);
    }
    worker.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn is_not_corrupted_by_output_of_the_worker() {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&lines);
    let mut options = options(&[]);
    options.on_stderr = Some(Arc::new(move |line: &str| {
        sink.lock().unwrap().push(line.to_owned());
    }));
    let worker = create(options);
    assert_eq!(
        call(&worker, "print_noise", json!([1])).await.unwrap(),
        json!([1])
    );
    assert_eq!(call(&worker, "echo", json!(2)).await.unwrap(), json!(2));
    worker.shutdown().await;
    let lines = lines.lock().unwrap().clone();
    for source in [
        "print",
        "sys.stdout",
        "sys.__stdout__",
        "fd 1",
        "a child process",
    ] {
        let expected = format!("noise from {source}");
        assert!(lines.contains(&expected), "{expected}");
    }
    let tail = worker.stderr_tail();
    assert!(lines.ends_with(&tail));
}

#[tokio::test(flavor = "multi_thread")]
async fn reports_errors_without_quoting_them() {
    let worker = create(options(&[]));
    let raised = call(&worker, "raise", json!({ "message": "secret-value" }))
        .await
        .unwrap_err();
    assert_eq!(
        raised.to_string(),
        "The worker returned an error (internal)."
    );
    assert!(!format!("{raised:?}").contains("secret-value"));
    assert_eq!(raised.remote().unwrap().message, "ValueError: secret-value");

    let refused = call(&worker, "raise_request_error", json!({ "a": 1 }))
        .await
        .unwrap_err();
    let remote = refused.remote().unwrap();
    assert_eq!(remote.code, "not_allowed");
    assert_eq!(remote.data, Some(json!({ "a": 1 })));

    for (method, expected) in [
        ("missing", "unknown_method"),
        ("bad_result", "encode_error"),
    ] {
        let error = call(&worker, method, json!(null)).await.unwrap_err();
        assert_eq!(error.remote().unwrap().code, expected);
    }
    let wrong_type: Result<String, _> = worker.request("echo", &1).await;
    assert_eq!(code(wrong_type), "decode");
    assert_eq!(worker.state(), WorkerState::Ready);
    worker.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn fails_only_the_request_that_is_too_large() {
    let mut options = options(&[]);
    options.max_frame_bytes = 4096;
    let worker = create(options);
    let large = json!("x".repeat(5000));
    assert_eq!(code(call(&worker, "echo", large).await), "frame_too_large");
    let error = call(&worker, "big", json!({ "size": 5000 }))
        .await
        .unwrap_err();
    assert_eq!(error.remote().unwrap().code, "frame_too_large");
    let unsafe_integer = call(&worker, "echo", json!(1_u64 << 53)).await;
    assert_eq!(code(unsafe_integer), "encode");
    assert_eq!(
        code(call(&worker, "not a method", json!(null)).await),
        "encode"
    );
    assert_eq!(
        call(&worker, "big", json!({ "size": 10 })).await.unwrap(),
        json!("x".repeat(10))
    );
    worker.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn frees_the_slot_of_a_dropped_request() {
    let worker = create(options(&[]));
    worker.start().await.unwrap();
    let dropped = tokio::time::timeout(
        Duration::from_millis(50),
        call(&worker, "sleep", json!({ "ms": 300 })),
    )
    .await;
    assert!(dropped.is_err());
    assert_eq!(call(&worker, "echo", json!(3)).await.unwrap(), json!(3));

    // Dropped while its large frame is being written: the next frame is still whole.
    let large = json!("x".repeat(4 * 1024 * 1024));
    let dropped =
        tokio::time::timeout(Duration::from_millis(1), call(&worker, "echo", large)).await;
    drop(dropped);
    assert_eq!(call(&worker, "echo", json!(4)).await.unwrap(), json!(4));
    worker.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ignores_the_late_reply_after_a_timeout() {
    let mut options = options(&[]);
    let exits = record_exits(&mut options);
    let worker = create(options);
    worker.start().await.unwrap();
    let slow: Result<Value, _> = worker
        .request_with(
            "sleep",
            &json!({ "ms": 400 }),
            RequestOptions::with_timeout(Duration::from_millis(50)),
        )
        .await;
    assert_eq!(code(slow), "request_timeout");
    assert_eq!(call(&worker, "echo", json!(1)).await.unwrap(), json!(1));
    assert!(exits.lock().unwrap().is_empty());
    worker.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn kills_the_worker_on_timeout_if_asked_to() {
    let mut options = options(&[]);
    options.kill_on_timeout = true;
    options.max_concurrent = 2;
    let exits = record_exits(&mut options);
    let worker = create(options);
    worker.start().await.unwrap();
    let params = json!({ "ms": 30_000 });
    let (slow, other) = tokio::join!(
        worker.request_with::<_, Value>(
            "sleep",
            &params,
            RequestOptions::with_timeout(Duration::from_millis(100)),
        ),
        call(&worker, "echo", json!(1)),
    );
    assert_eq!(code(slow), "request_timeout");
    assert_eq!(code(other), "worker_exited");
    assert_eq!(call(&worker, "echo", json!(2)).await.unwrap(), json!(2));
    for _ in 0..500 {
        if !exits.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let seen = exits.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert!(!seen[0].expected);
    worker.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restarts_after_a_crash() {
    let mut options = options(&[]);
    let exits = record_exits(&mut options);
    let worker = create(options);
    let (crash, queued) = tokio::join!(
        call(&worker, "exit", json!({ "code": 3 })),
        call(&worker, "echo", json!("queued")),
    );
    assert_eq!(code(crash), "worker_exited");
    assert_eq!(queued.unwrap(), json!("queued"));
    assert_eq!(
        *exits.lock().unwrap(),
        [ExitInfo {
            code: Some(3),
            signal: None,
            expected: false
        }]
    );
    worker.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn times_out_at_start() {
    let mut options = options(&[("CONFORMANCE_START_DELAY_MS", "30000")]);
    options.start_timeout = Duration::from_millis(200);
    let worker = create(options);
    assert_eq!(code(worker.start().await), "start_timeout");
    assert_eq!(worker.state(), WorkerState::Idle);
    worker.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reports_a_missing_dependency() {
    let worker = create(options(&[(
        "CONFORMANCE_REQUIRES",
        "no-such-distribution-xyz",
    )]));
    let error = worker.start().await.unwrap_err();
    assert_eq!(error.code(), "dependency_missing");
    assert_eq!(error.remote().unwrap().code, "dependency_missing");
    worker.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rejects_an_old_python() {
    let mut options = options(&[]);
    options.min_python_version = "99.0".to_owned();
    let worker = create(options);
    assert_eq!(code(worker.start().await), "python_version");
    worker.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn fails_on_stray_output_on_stdout() {
    let worker = create(options(&[("CONFORMANCE_GARBAGE", "1")]));
    let error = call(&worker, "echo", json!(1)).await.unwrap_err();
    assert_eq!(error.code(), "protocol");
    assert!(!error.to_string().contains("garbage"));
    worker.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn fails_for_a_missing_script_or_interpreter() {
    let mut missing_script = options(&[]);
    missing_script.script.set_extension("missing");
    let error = create(missing_script).start().await.unwrap_err();
    assert_eq!(error.code(), "spawn_failed");
    assert!(!error.to_string().contains("conformance"));

    let mut missing_python = options(&[]);
    missing_python.python = Some(repository("testdata/no-such-python"));
    assert_eq!(code(create(missing_python).start().await), "spawn_failed");
}

#[test]
fn rejects_invalid_options() {
    let changes: [fn(&mut WorkerOptions); 6] = [
        |options| options.script = "worker.py".into(),
        |options| options.python = Some("python3".into()),
        |options| options.min_python_version = "new".to_owned(),
        |options| options.max_concurrent = 0,
        |options| options.request_timeout = Duration::ZERO,
        |options| options.start_timeout = Duration::MAX,
    ];
    for change in changes {
        let mut options = WorkerOptions::new(repository("testdata/workers/conformance_worker.py"));
        change(&mut options);
        assert_eq!(code(PythonWorker::new(options)), "invalid_options");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn passes_the_allow_list_and_env_only_unless_inheriting() {
    // Cargo sets this for the test process, and it is not on the allow-list.
    let outside = "CARGO_PKG_NAME";
    let worker = create(options(&[("MINE", "1")]));
    let limited = call(&worker, "env", json!(null)).await.unwrap();
    assert_eq!(limited.get(outside), None);
    assert_eq!(limited["MINE"], "1");
    assert_eq!(limited["PYTHONUTF8"], "1");
    worker.shutdown().await;

    let mut inheriting = options(&[]);
    inheriting.inherit_env = true;
    let worker = create(inheriting);
    let inherited = call(&worker, "env", json!(null)).await.unwrap();
    assert_eq!(inherited[outside], "pawells-daemon");
    worker.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_ends_a_ready_worker_and_is_terminal() {
    let mut options = options(&[]);
    let exits = record_exits(&mut options);
    let worker = create(options);
    worker.start().await.unwrap();
    worker.shutdown().await;
    worker.shutdown().await;
    assert_eq!(worker.state(), WorkerState::Stopped);
    assert_eq!(
        *exits.lock().unwrap(),
        [ExitInfo {
            code: Some(0),
            signal: None,
            expected: true
        }]
    );
    assert_eq!(code(call(&worker, "echo", json!(null)).await), "stopped");
    assert_eq!(code(worker.start().await), "stopped");
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_delivers_a_late_reply_and_fails_the_queue() {
    let worker = create(options(&[]));
    worker.start().await.unwrap();
    let (sent, queued, ()) = tokio::join!(
        call(&worker, "sleep", json!({ "ms": 200 })),
        call(&worker, "echo", json!(null)),
        async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            worker.shutdown().await;
        },
    );
    assert_eq!(sent.unwrap(), json!(200));
    assert_eq!(code(queued), "stopped");
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_interrupts_a_start() {
    let mut options = options(&[("CONFORMANCE_START_DELAY_MS", "30000")]);
    options.shutdown_timeout = Duration::from_millis(100);
    let worker = create(options);
    let (request, started, ()) = tokio::join!(
        call(&worker, "echo", json!(null)),
        worker.start(),
        worker.shutdown(),
    );
    assert_eq!(code(request), "stopped");
    assert_eq!(code(started), "stopped");
    assert_eq!(worker.state(), WorkerState::Stopped);
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_kills_the_whole_tree_of_a_hung_worker() {
    let mut options = options(&[]);
    options.shutdown_timeout = Duration::from_millis(100);
    options.max_concurrent = 2;
    let worker = create(options);
    let grandchild = spawn_grandchild(&worker).await;
    assert!(is_alive(grandchild));
    let (hung, ()) = tokio::join!(call(&worker, "sleep", json!({ "ms": 30_000 })), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        worker.shutdown().await;
    });
    assert_eq!(code(hung), "stopped");
    for _ in 0..500 {
        if !is_alive(grandchild) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!is_alive(grandchild));
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_does_not_wait_for_a_descendant_that_holds_stderr() {
    let worker = create(options(&[]));
    let grandchild = spawn_grandchild(&worker).await;
    let started = Instant::now();
    worker.shutdown().await;
    let elapsed = started.elapsed();
    if is_alive(grandchild) {
        kill(grandchild);
    }
    assert!(elapsed < Duration::from_secs(5));
}
