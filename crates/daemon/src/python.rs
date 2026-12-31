//! Interpreter lookup, version comparison and the worker's environment.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::error::DaemonError;

const POSIX_ALLOWED: [&str; 8] = [
    "PATH", "HOME", "USER", "LOGNAME", "LANG", "TZ", "TMPDIR", "SHELL",
];
const WINDOWS_ALLOWED: [&str; 11] = [
    "SystemRoot",
    "ComSpec",
    "PATH",
    "PATHEXT",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "windir",
    "ProgramData",
];
// Never a batch file.
const NAMES: [&str; 2] = if cfg!(windows) {
    ["python.exe", "python3.exe"]
} else {
    ["python3", "python"]
};

/// Searches the absolute entries of `PATH` only, so never the current directory.
pub(crate) fn find_python(
    path: Option<&OsStr>,
    is_executable: impl Fn(&Path) -> bool,
) -> Result<PathBuf, DaemonError> {
    let directories: Vec<PathBuf> = std::env::split_paths(path.unwrap_or_default())
        .filter(|directory| directory.is_absolute())
        .collect();
    NAMES
        .iter()
        .flat_map(|name| {
            directories
                .iter()
                .map(move |directory| directory.join(name))
        })
        .find(|candidate| is_executable(candidate))
        .ok_or(DaemonError::PythonNotFound)
}

pub(crate) fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && has_execute_permission(&metadata))
}

#[cfg(unix)]
fn has_execute_permission(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;

    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn has_execute_permission(_: &std::fs::Metadata) -> bool {
    true
}

/// The numbers of `3`, `3.11` or `3.13.0rc1`, or `None` if it does not start with one.
pub(crate) fn parse_version(version: &str) -> Option<[u64; 3]> {
    let mut parts = [0; 3];
    let mut rest = version;
    for (index, part) in parts.iter_mut().enumerate() {
        let end = rest
            .find(|character: char| !character.is_ascii_digit())
            .unwrap_or(rest.len());
        let (digits, tail) = rest.split_at(end);
        match digits.parse() {
            Ok(number) => *part = number,
            Err(_) if index == 0 => return None,
            Err(_) => break,
        }
        let Some(next) = tail.strip_prefix('.') else {
            break;
        };
        rest = next;
    }
    Some(parts)
}

pub(crate) fn meets_version(found: &str, minimum: &str) -> bool {
    matches!(
        (parse_version(found), parse_version(minimum)),
        (Some(found), Some(minimum)) if found >= minimum
    )
}

/// Windows variable names ignore case.
fn normalize(name: &OsStr) -> OsString {
    if cfg!(windows) {
        name.to_string_lossy().to_uppercase().into()
    } else {
        name.to_owned()
    }
}

fn is_allowed(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    if cfg!(windows) {
        WINDOWS_ALLOWED
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(name))
    } else {
        POSIX_ALLOWED.contains(&name) || name.starts_with("LC_")
    }
}

/// The allow-listed part of `parent` (or all of it), then `env`, then the protocol variables.
pub(crate) fn build_environment(
    parent: impl IntoIterator<Item = (OsString, OsString)>,
    env: &BTreeMap<OsString, OsString>,
    inherit_env: bool,
    max_frame_bytes: usize,
) -> Vec<(OsString, OsString)> {
    // Keyed by the normalized name, so that one variable is not set twice under two spellings.
    let mut result = BTreeMap::new();
    for (name, value) in parent {
        if inherit_env || is_allowed(&name) {
            result.insert(normalize(&name), (name, value));
        }
    }
    for (name, value) in env {
        result.insert(normalize(name), (name.clone(), value.clone()));
    }
    let protocol = [
        ("PYTHONUTF8", "1".to_owned()),
        (
            "PAWELLS_DAEMON_MAX_FRAME_BYTES",
            max_frame_bytes.to_string(),
        ),
    ];
    for (name, value) in protocol {
        let name = OsString::from(name);
        result.insert(normalize(&name), (name, value.into()));
    }
    result.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn absolute(name: &str) -> PathBuf {
        PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" }).join(name)
    }

    fn path_of(entries: &[PathBuf]) -> OsString {
        std::env::join_paths(entries).unwrap()
    }

    #[test]
    fn prefers_the_first_name_on_any_entry() {
        let path = path_of(&[absolute("a"), absolute("b")]);
        let wanted = absolute("b").join(NAMES[0]);
        let other = absolute("a").join(NAMES[1]);
        let found = find_python(Some(&path), |candidate| {
            candidate == wanted || candidate == other
        });
        assert_eq!(found.unwrap(), wanted);
    }

    #[test]
    fn skips_empty_and_relative_entries() {
        let path = path_of(&[
            PathBuf::new(),
            PathBuf::from("."),
            PathBuf::from("bin"),
            absolute("a"),
        ]);
        let tried = std::cell::RefCell::new(Vec::new());
        let found = find_python(Some(&path), |candidate| {
            tried.borrow_mut().push(candidate.to_owned());
            false
        });
        assert_eq!(found.unwrap_err().code(), "python_not_found");
        assert_eq!(
            tried.into_inner(),
            NAMES.map(|name| absolute("a").join(name))
        );
    }

    #[test]
    fn fails_without_path() {
        assert!(find_python(None, |_| true).is_err());
    }

    #[test]
    fn compares_versions() {
        for (found, minimum, expected) in [
            ("3.11.0", "3.11", true),
            ("3.13.1", "3.11", true),
            ("3.15.0b1", "3.15", true),
            ("4.0.0", "3.11", true),
            ("3.10.9", "3.11", false),
            ("3.11.1", "3.11.2", false),
            ("unknown", "3.11", false),
        ] {
            assert_eq!(meets_version(found, minimum), expected, "{found} {minimum}");
        }
    }

    fn variables(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs
            .iter()
            .map(|&(name, value)| (name.into(), value.into()))
            .collect()
    }

    fn built(
        parent: &[(&str, &str)],
        env: &[(&str, &str)],
        inherit: bool,
    ) -> Vec<(String, String)> {
        let env = variables(env).into_iter().collect();
        let mut result: Vec<_> = build_environment(variables(parent), &env, inherit, 10)
            .into_iter()
            .map(|(name, value)| (name.into_string().unwrap(), value.into_string().unwrap()))
            .collect();
        result.sort();
        result
    }

    fn expected(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        let added = [
            ("PYTHONUTF8", "1"),
            ("PAWELLS_DAEMON_MAX_FRAME_BYTES", "10"),
        ];
        let mut result: Vec<_> = pairs
            .iter()
            .chain(&added)
            .map(|&(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        result.sort();
        result
    }

    #[cfg(unix)]
    #[test]
    fn keeps_the_posix_allow_list_only() {
        let parent = [
            ("PATH", "/bin"),
            ("HOME", "/h"),
            ("LC_ALL", "C"),
            ("SECRET", "s"),
            ("Path", "no"),
        ];
        assert_eq!(
            built(&parent, &[("EXTRA", "1")], false),
            expected(&[
                ("PATH", "/bin"),
                ("HOME", "/h"),
                ("LC_ALL", "C"),
                ("EXTRA", "1")
            ])
        );
    }

    #[cfg(windows)]
    #[test]
    fn keeps_the_windows_allow_list_only_ignoring_case() {
        let parent = [
            ("Path", "C:\\bin"),
            ("SYSTEMROOT", "C:\\Windows"),
            ("HOME", "no"),
            ("SECRET", "s"),
        ];
        assert_eq!(
            built(&parent, &[("PATH", "C:\\other")], false),
            expected(&[("PATH", "C:\\other"), ("SYSTEMROOT", "C:\\Windows")])
        );
    }

    #[test]
    fn copies_everything_with_inherit_env() {
        assert_eq!(
            built(&[("SECRET", "s")], &[], true),
            expected(&[("SECRET", "s")])
        );
    }
}
