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
    let now = local_time();
    if let Ok(mut file) = file.lock() {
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
            message.as_ref()
        );
        let _ = file.flush();
    }
}

pub fn build_log_path() -> io::Result<PathBuf> {
    let now = local_time();
    Ok(executable_directory()?.join(format!(
        "Build-{:04}{:02}{:02}-{:02}{:02}{:02}-{}.log",
        now.wYear,
        now.wMonth,
        now.wDay,
        now.wHour,
        now.wMinute,
        now.wSecond,
        std::process::id()
    )))
}

fn local_time() -> SYSTEMTIME {
    let mut value = SYSTEMTIME::default();
    // SAFETY: `value` is a valid writable SYSTEMTIME for the duration of the call.
    unsafe { GetLocalTime(&mut value) };
    value
}
