use super::drive::DriveMapping;
use super::job::JobObject;
use crate::logging;
use crate::model::{ApplicationProfile, DevelopmentEnvironment};
use crate::win::{OwnedHandle, quote_argument, wide};
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, WAIT_OBJECT_0};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_APPEND_DATA, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, OPEN_ALWAYS,
};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, CreateProcessWithLogonW,
    GetExitCodeProcess, LOGON_NETCREDENTIALS_ONLY, PROCESS_INFORMATION, ResumeThread,
    STARTF_USESTDHANDLES, STARTUPINFOW, TerminateProcess, WaitForSingleObject,
};

type AnyResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct HostRequest {
    #[serde(default)]
    pub exclusive_guard: Option<PathBuf>,
    pub drive_letter: char,
    pub target_path: PathBuf,
    pub executable_path: PathBuf,
    pub arguments: String,
    pub working_directory: String,
    pub output_path: Option<PathBuf>,
    pub control_directory: PathBuf,
}

pub struct ProcessLauncher {
    host_executable: PathBuf,
}

impl ProcessLauncher {
    pub fn current_executable() -> io::Result<Self> {
        Ok(Self {
            host_executable: std::env::current_exe()?,
        })
    }

    pub fn launch(
        &self,
        environment: &DevelopmentEnvironment,
        application: &ApplicationProfile,
        output_path: Option<PathBuf>,
    ) -> AnyResult<ControlledProcess> {
        self.launch_guarded(environment, application, output_path, None)
    }

    pub fn launch_guarded(
        &self,
        environment: &DevelopmentEnvironment,
        application: &ApplicationProfile,
        output_path: Option<PathBuf>,
        exclusive_guard: Option<PathBuf>,
    ) -> AnyResult<ControlledProcess> {
        let control_directory = runtime_directory()?;
        fs::create_dir_all(&control_directory)?;
        let request_path = control_directory.join("request.json");
        let request = HostRequest {
            exclusive_guard,
            drive_letter: environment.virtual_drive_letter,
            target_path: environment.worktree_path.canonicalize()?,
            executable_path: application.executable_path.clone(),
            arguments: application.arguments.clone(),
            working_directory: application.working_directory.clone(),
            output_path,
            control_directory: control_directory.clone(),
        };
        fs::write(&request_path, serde_json::to_vec(&request)?)?;

        let mut command_line = OsString::new();
        command_line.push(quote_argument(&self.host_executable));
        command_line.push(" --process-host ");
        command_line.push(quote_argument(&request_path));
        let mut command_line = wide(command_line);
        let username = wide(std::env::var_os("USERNAME").ok_or("USERNAME is not defined")?);
        let domain = wide(std::env::var_os("USERDOMAIN").unwrap_or_default());
        let password = wide("");
        let current_directory = wide(&request.target_path);
        let mut startup: STARTUPINFOW = unsafe { zeroed() };
        startup.cb = size_of::<STARTUPINFOW>() as u32;
        let mut process: PROCESS_INFORMATION = unsafe { zeroed() };
        let environment_block = inherited_environment()?;
        // SAFETY: all pointers refer to live, nul-terminated buffers and output structs.
        let created = unsafe {
            CreateProcessWithLogonW(
                username.as_ptr(),
                domain.as_ptr(),
                password.as_ptr(),
                LOGON_NETCREDENTIALS_ONLY,
                std::ptr::null(),
                command_line.as_mut_ptr(),
                CREATE_UNICODE_ENVIRONMENT,
                environment_block.as_ptr().cast(),
                current_directory.as_ptr(),
                &startup,
                &mut process,
            )
        };
        if created == 0 {
            let error = io::Error::last_os_error();
            let _ = fs::remove_dir_all(&control_directory);
            return Err(format!("could not create isolated logon session: {error}").into());
        }
        let process_handle = OwnedHandle::new(process.hProcess)?;
        drop(OwnedHandle::new(process.hThread)?);
        logging::write(
            "Information",
            "Environment",
            format!(
                "Started process host {} for {}",
                process.dwProcessId,
                request.target_path.display()
            ),
        );
        Ok(ControlledProcess {
            process_id: process.dwProcessId,
            process: process_handle,
            control_directory,
        })
    }
}

pub struct ControlledProcess {
    process_id: u32,
    process: OwnedHandle,
    control_directory: PathBuf,
}

impl ControlledProcess {
    pub fn process_id(&self) -> u32 {
        self.process_id
    }

    pub fn has_exited(&self) -> io::Result<bool> {
        Ok(unsafe { WaitForSingleObject(self.process.raw(), 0) } == WAIT_OBJECT_0)
    }

    pub fn wait(&self) -> io::Result<u32> {
        unsafe { WaitForSingleObject(self.process.raw(), u32::MAX) };
        let mut code = 0;
        if unsafe { GetExitCodeProcess(self.process.raw(), &mut code) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(code)
        }
    }

    pub fn request_stop(&self, timeout: Duration) -> io::Result<bool> {
        let command = format!("stop {}", timeout.as_millis());
        Ok(matches!(
            self.send_command(&command, timeout + Duration::from_secs(5))?
                .as_str(),
            "stopped" | "already-exited"
        ))
    }

    pub fn force_stop(&self) -> io::Result<()> {
        let response = self.send_command("force", Duration::from_secs(10))?;
        if response == "stopped" || response == "already-exited" {
            Ok(())
        } else {
            Err(io::Error::other(response))
        }
    }

    fn send_command(&self, command: &str, timeout: Duration) -> io::Result<String> {
        if self.has_exited()? {
            return Ok("already-exited".to_owned());
        }
        let id = unique_id();
        let request = self.control_directory.join(format!("{id}.request"));
        let temporary = self.control_directory.join(format!("{id}.request.tmp"));
        let response = self.control_directory.join(format!("{id}.response"));
        fs::write(&temporary, command)?;
        fs::rename(temporary, request)?;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if response.exists() {
                let value = fs::read_to_string(&response)?;
                let _ = fs::remove_file(response);
                return Ok(value);
            }
            if self.has_exited()? {
                return Ok("already-exited".to_owned());
            }
            thread::sleep(Duration::from_millis(100));
        }
        Ok("processes-remain".to_owned())
    }
}

pub fn run_process_host(request_path: &Path) -> AnyResult<i32> {
    let request: HostRequest = serde_json::from_slice(&fs::read(request_path)?)?;
    // Keep an optional exclusive lock for the full descendant-process lifetime,
    // including when the UI that requested this process has already exited.
    let _guard = request
        .exclusive_guard
        .as_ref()
        .map(|path| {
            fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .share_mode(0)
                .open(path)
        })
        .transpose()?;
    let mapping = DriveMapping::create(request.drive_letter, &request.target_path)?;
    logging::write(
        "Information",
        "ProcessHost",
        format!(
            "Mapped {} to {}",
            mapping.root(),
            mapping.target().display()
        ),
    );
    let working_directory = if request.working_directory.trim().is_empty() {
        mapping.root()
    } else {
        request.working_directory.clone()
    };
    let mut command_line = OsString::new();
    command_line.push(quote_argument(&request.executable_path));
    if !request.arguments.trim().is_empty() {
        command_line.push(" ");
        command_line.push(&request.arguments);
    }
    let mut command_line = wide(command_line);
    // Null application name lets Windows resolve bare executable names using its
    // normal executable search. Explicit paths remain quoted in the command line.
    let executable = wide(&request.executable_path);
    let application_name = if request.executable_path.components().count() == 1 {
        std::ptr::null()
    } else {
        executable.as_ptr()
    };
    let working_directory = wide(working_directory);
    let output_handle = request
        .output_path
        .as_deref()
        .map(open_output)
        .transpose()?;
    let mut startup: STARTUPINFOW = unsafe { zeroed() };
    startup.cb = size_of::<STARTUPINFOW>() as u32;
    if let Some(output) = &output_handle {
        startup.dwFlags = STARTF_USESTDHANDLES;
        startup.hStdOutput = output.raw();
        startup.hStdError = output.raw();
        startup.hStdInput = std::ptr::null_mut();
    }
    let mut process: PROCESS_INFORMATION = unsafe { zeroed() };
    // SAFETY: buffers and structs are live, and inherited output handle was explicitly created inheritable.
    if unsafe {
        CreateProcessW(
            application_name,
            command_line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            output_handle.is_some() as i32,
            CREATE_SUSPENDED,
            std::ptr::null(),
            working_directory.as_ptr(),
            &startup,
            &mut process,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let process_handle = OwnedHandle::new(process.hProcess)?;
    let thread_handle = OwnedHandle::new(process.hThread)?;
    let job = JobObject::create()?;
    let job = if let Err(error) = job.assign(process_handle.raw()) {
        if error.raw_os_error() != Some(ERROR_ACCESS_DENIED as i32) {
            unsafe { TerminateProcess(process_handle.raw(), 1) };
            return Err(error.into());
        }
        logging::write(
            "Warning",
            "ProcessHost",
            "Process is already in a non-breakaway job; descendant accounting is unavailable",
        );
        None
    } else {
        Some(job)
    };
    if unsafe { ResumeThread(thread_handle.raw()) } == u32::MAX {
        unsafe { TerminateProcess(process_handle.raw(), 1) };
        return Err(io::Error::last_os_error().into());
    }
    drop(thread_handle);
    logging::write(
        "Information",
        "ProcessHost",
        format!("Started application process {}", process.dwProcessId),
    );
    let code = wait_for_control(&request.control_directory, &process_handle, job.as_ref())?;
    let _ = fs::remove_file(request_path);
    Ok(code as i32)
}

fn wait_for_control(
    directory: &Path,
    process: &OwnedHandle,
    job: Option<&JobObject>,
) -> io::Result<u32> {
    loop {
        if !has_active_processes(process, job)? {
            return exit_code(process);
        }
        let request = fs::read_dir(directory)?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension() == Some(OsStr::new("request")))
            .min();
        let Some(request) = request else {
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        let command = fs::read_to_string(&request)?;
        fs::remove_file(&request)?;
        let response_path = request.with_extension("response");
        let response = if command == "force" {
            if let Some(job) = job {
                job.terminate(1)?;
            } else {
                unsafe { TerminateProcess(process.raw(), 1) };
            }
            wait_until_stopped(process, job, Duration::from_secs(10))?;
            "stopped"
        } else if let Some(value) = command.strip_prefix("stop ") {
            let timeout = Duration::from_millis(value.parse().unwrap_or(0));
            if job.is_none_or(|job| !job.request_close().unwrap_or(false)) {
                "processes-remain"
            } else if wait_until_stopped(process, job, timeout)? {
                "stopped"
            } else {
                "processes-remain"
            }
        } else {
            "invalid-command"
        };
        write_response(&response_path, response)?;
        if response == "stopped" {
            return exit_code(process);
        }
    }
}

fn wait_until_stopped(
    process: &OwnedHandle,
    job: Option<&JobObject>,
    timeout: Duration,
) -> io::Result<bool> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !has_active_processes(process, job)? {
            return Ok(true);
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(!has_active_processes(process, job)?)
}

fn has_active_processes(process: &OwnedHandle, job: Option<&JobObject>) -> io::Result<bool> {
    match job {
        Some(job) => job.has_active_processes(),
        None => Ok(unsafe { WaitForSingleObject(process.raw(), 0) } != WAIT_OBJECT_0),
    }
}

fn write_response(path: &Path, value: &str) -> io::Result<()> {
    let temporary = path.with_extension("response.tmp");
    fs::write(&temporary, value)?;
    if path.exists() {
        fs::remove_file(path)?;
    }
    fs::rename(temporary, path)
}

fn exit_code(process: &OwnedHandle) -> io::Result<u32> {
    let mut code = 0;
    if unsafe { GetExitCodeProcess(process.raw(), &mut code) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(code)
    }
}

fn open_output(path: &Path) -> io::Result<OwnedHandle> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let path = wide(path);
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: 1,
    };
    // SAFETY: path is nul terminated and security points to a valid inheritable descriptor.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_APPEND_DATA,
            FILE_SHARE_READ,
            &security,
            OPEN_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };
    OwnedHandle::new(handle)
}

fn runtime_directory() -> io::Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is not defined"))?;
    Ok(PathBuf::from(local)
        .join("ParallelDev")
        .join("Runtime")
        .join(unique_id()))
}

fn unique_id() -> String {
    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{}-{nanos}-{}",
        std::process::id(),
        NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

fn inherited_environment() -> io::Result<Vec<u16>> {
    use windows_sys::Win32::System::Environment::{
        FreeEnvironmentStringsW, GetEnvironmentStringsW,
    };
    // SAFETY: Windows returns a block terminated by two UTF-16 nul characters.
    // Copy it before freeing the OS allocation, preserving hidden drive entries
    // and Unicode values without logging any environment contents.
    unsafe {
        let block = GetEnvironmentStringsW();
        if block.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut length = 0;
        while *block.add(length) != 0 || *block.add(length + 1) != 0 {
            length += 1;
        }
        let result = std::slice::from_raw_parts(block, length + 2).to_vec();
        FreeEnvironmentStringsW(block);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn process_environment_is_unicode_and_double_nul_terminated() {
        let block = super::inherited_environment().unwrap();
        assert!(block.ends_with(&[0, 0]));
        let values = String::from_utf16_lossy(&block);
        assert!(
            values
                .split('\0')
                .any(|entry| entry.to_ascii_lowercase().starts_with("path="))
        );
    }
}
