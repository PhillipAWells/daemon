//! Starting a worker and killing it with its descendants.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::{Child, Command};

const KILL_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// No shell. On Unix the worker leads its own process group; on Windows its window is hidden.
pub(crate) fn spawn(
    python: &Path,
    script: &Path,
    args: &[OsString],
    cwd: Option<&PathBuf>,
    environment: Vec<(OsString, OsString)>,
) -> io::Result<Child> {
    let mut command = Command::new(python);
    command
        .arg(script)
        .args(args)
        .env_clear()
        .envs(environment)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command.spawn()
}

/// Kills the worker and its descendants. Does nothing once the child has been reaped.
pub(crate) async fn kill_tree(child: &mut Child) {
    // `None` once reaped, when the process id may belong to another process.
    let Some(pid) = child.id() else {
        return;
    };
    let killed = match kill_command(pid) {
        Some(mut command) => {
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            matches!(
                tokio::time::timeout(KILL_TIMEOUT, command.status()).await,
                Ok(Ok(status)) if status.success()
            )
        }
        None => false,
    };
    if !killed && matches!(child.try_wait(), Ok(None)) {
        // Nothing more can be done if this fails too.
        let _ = child.start_kill();
    }
}

/// Signals the process group, whose id is that of its leader.
#[cfg(unix)]
fn kill_command(pid: u32) -> Option<Command> {
    let tool = ["/bin/kill", "/usr/bin/kill"]
        .into_iter()
        .find(|tool| Path::new(tool).is_file())?;
    let mut command = Command::new(tool);
    command.args(["-s", "KILL", "--"]).arg(format!("-{pid}"));
    Some(command)
}

#[cfg(windows)]
fn kill_command(pid: u32) -> Option<Command> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let mut command = Command::new(PathBuf::from(root).join("System32").join("taskkill.exe"));
    command
        .args(["/pid", &pid.to_string(), "/t", "/f"])
        .creation_flags(CREATE_NO_WINDOW);
    Some(command)
}
