use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

static LOG_FILE: OnceLock<Mutex<File>> = OnceLock::new();

pub fn executable_directory() -> io::Result<PathBuf> {
    let executable = std::env::current_exe()?;
    executable
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| io::Error::other("the executable path has no parent directory"))
}

pub fn initialize() -> io::Result<PathBuf> {
    let now = local_time();
    let path = executable_directory()?.join(format!(
        "ParallelDev-{:04}{:02}{:02}.log",
        now.wYear, now.wMonth, now.wDay
    ));
    let file = OpenOptions::new().create(true).append(true).open(&path)?;
    let _ = LOG_FILE.set(Mutex::new(file));
    Ok(path)
}

pub fn write(level: &str, category: &str, message: impl AsRef<str>) {
    let Some(file) = LOG_FILE.get() else {
        return;
    };
    if let Ok(mut file) = file.lock() {
        write_entry(&mut file, level, category, message.as_ref());
    }
}

/// Keep diagnostics bounded and on a single line, including NUL-delimited Git output.
pub fn diagnostic_preview(value: &str) -> String {
    const LIMIT: usize = 1200;
    let mut characters = value.chars();
    let prefix: String = characters.by_ref().take(LIMIT).collect();
    let truncated = characters.next().is_some();
    format!("{prefix:?}{}", if truncated { " [truncated]" } else { "" })
}

pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let trace = std::backtrace::Backtrace::force_capture();
        if let Some(file) = LOG_FILE.get() {
            // A panic inside logging must not deadlock on the same mutex.
            if let Ok(mut file) = file.try_lock() {
                write_entry(&mut file, "Critical", "Panic", &format!("{info}\n{trace}"));
            }
        }
        previous(info);
    }));
}

fn write_entry(file: &mut File, level: &str, category: &str, message: &str) {
    let now = local_time();
    let _ = writeln!(
        file,
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03} [{level}] {category}: {}",
        now.wYear,
        now.wMonth,
        now.wDay,
        now.wHour,
        now.wMinute,
        now.wSecond,
        now.wMilliseconds,
        message
    );
    let _ = file.flush();
}

pub fn action_log_path(name: &str) -> io::Result<PathBuf> {
    static NEXT_LOG_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let now = local_time();
    let log_id = NEXT_LOG_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let safe_name: String = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '-'
            }
        })
        .take(48)
        .collect();
    Ok(executable_directory()?.join(format!(
        "{}-{:04}{:02}{:02}-{:02}{:02}{:02}.{:03}-{}-{log_id}.log",
        if safe_name.is_empty() {
            "Action"
        } else {
            &safe_name
        },
        now.wYear,
        now.wMonth,
        now.wDay,
        now.wHour,
        now.wMinute,
        now.wSecond,
        now.wMilliseconds,
        std::process::id()
    )))
}

fn local_time() -> SYSTEMTIME {
    let mut value = SYSTEMTIME::default();
    // SAFETY: `value` is a valid writable SYSTEMTIME for the duration of the call.
    unsafe { GetLocalTime(&mut value) };
    value
}

#[cfg(test)]
mod tests {
    #[test]
    fn diagnostic_previews_escape_controls_and_bound_unicode_output() {
        let preview = super::diagnostic_preview(" M Client/file.ts\n?? другой.txt\0");
        assert!(preview.contains("\\n"));
        assert!(preview.contains("\\0"));
        assert!(!preview.contains(['\n', '\0']));
        assert!(preview.contains("другой.txt"));
        let long = super::diagnostic_preview(&"🙂".repeat(1500));
        assert!(long.ends_with("[truncated]"));
        assert_eq!(long.matches('🙂').count(), 1200);
    }

    #[test]
    fn git_commands_log_context_and_completion() {
        const CHILD_FLAG: &str = "PARALLELDEV_GIT_LOG_TEST";
        if std::env::var_os(CHILD_FLAG).is_some() {
            super::initialize().unwrap();
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
            let executable = root.join(".tools/git-2.24/portable/cmd/git.exe");
            let git = crate::git::GitRunner::new(&executable, root);
            assert_eq!(git.version().unwrap(), "git version 2.24.0.windows.1");
            assert!(
                git.run(
                    None,
                    [
                        "rev-parse",
                        "--verify",
                        "refs/heads/paralleldev-nonexistent-log-test"
                    ]
                )
                .is_err()
            );
            let missing = root.join(format!("nonexistent-log-cwd-{}", std::process::id()));
            assert!(!missing.exists());
            assert!(git.run(Some(&missing), ["--version"]).is_err());
            return;
        }
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "logging::tests::git_commands_log_context_and_completion",
                "--nocapture",
            ])
            .env(CHILD_FLAG, "1")
            .spawn()
            .unwrap();
        let pid = child.id();
        assert!(child.wait().unwrap().success());
        let now = super::local_time();
        let log = std::fs::read_to_string(super::executable_directory().unwrap().join(format!(
            "ParallelDev-{:04}{:02}{:02}.log",
            now.wYear, now.wMonth, now.wDay
        )))
        .unwrap();
        assert!(log.contains(&format!("command={pid}-1 cwd=")));
        assert!(log.contains(&format!("command={pid}-1 completed exit=0 duration_ms=")));
        assert!(log.contains(&format!("command={pid}-2 completed exit=128 duration_ms=")));
        assert!(log.contains(&format!("command={pid}-2 output=")));
        assert!(log.contains(&format!("command={pid}-3 cwd=")));
        assert!(log.contains("spawn failed after"));
    }

    #[test]
    fn panic_hook_flushes_message_and_location_to_log() {
        const CHILD_FLAG: &str = "PARALLELDEV_PANIC_HOOK_TEST";
        if std::env::var_os(CHILD_FLAG).is_some() {
            super::initialize().unwrap();
            super::install_panic_hook();
            panic!("panic-hook-regression-{}", std::process::id());
        }
        // Test the global hook in a child so it cannot interfere with parallel tests.
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "logging::tests::panic_hook_flushes_message_and_location_to_log",
                "--nocapture",
            ])
            .env(CHILD_FLAG, "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let marker = format!("panic-hook-regression-{}", child.id());
        assert!(!child.wait().unwrap().success());
        let now = super::local_time();
        let path = super::executable_directory().unwrap().join(format!(
            "ParallelDev-{:04}{:02}{:02}.log",
            now.wYear, now.wMonth, now.wDay
        ));
        let log = std::fs::read_to_string(path).unwrap();
        assert!(log.contains(&marker));
        assert!(log.contains("[Critical] Panic: panicked at"));
        assert!(log.contains("logging.rs:"));
    }
}
