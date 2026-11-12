use super::parse_worktree_porcelain;
use crate::logging;
use crate::model::{GitBranch, GitWorktree};
use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

#[derive(Debug)]
pub struct GitError {
    pub command: String,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Display for GitError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(formatter, "Git command failed: {}", self.command)?;
        if let Some(code) = self.exit_code {
            write!(formatter, " (exit {code})")?;
        }
        let detail = if self.stderr.trim().is_empty() {
            self.stdout.trim()
        } else {
            self.stderr.trim()
        };
        if !detail.is_empty() {
            write!(formatter, ": {detail}")?;
        }
        Ok(())
    }
}

impl Error for GitError {}

#[derive(Clone, Debug)]
pub struct GitRunner {
    executable: PathBuf,
    repository: PathBuf,
}

impl GitRunner {
    pub fn new(executable: impl Into<PathBuf>, repository: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
            repository: repository.into(),
        }
    }

    pub fn run<I, S>(&self, directory: Option<&Path>, arguments: I) -> Result<String, GitError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        let arguments: Vec<_> = arguments
            .into_iter()
            .map(|value| value.as_ref().to_os_string())
            .collect();
        let display = format!(
            "{} {}",
            self.executable.display(),
            arguments
                .iter()
                .map(|value| value.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" ")
        );
        static NEXT_COMMAND: AtomicU64 = AtomicU64::new(1);
        let id = format!(
            "{}-{}",
            std::process::id(),
            NEXT_COMMAND.fetch_add(1, Ordering::Relaxed)
        );
        let cwd = directory.unwrap_or(&self.repository);
        let started = Instant::now();
        logging::write(
            "Debug",
            "Git",
            format!("command={id} cwd={} Running {display}", cwd.display()),
        );
        let output = Command::new(&self.executable)
            .args(&arguments)
            .current_dir(cwd)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|error| {
                logging::write(
                    "Error",
                    "Git",
                    format!(
                        "command={id} cwd={} spawn failed after {} ms: {error}",
                        cwd.display(),
                        started.elapsed().as_millis()
                    ),
                );
                GitError {
                    command: display.clone(),
                    exit_code: None,
                    stdout: String::new(),
                    stderr: error.to_string(),
                }
            })?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        logging::write(
            "Debug",
            "Git",
            format!(
                "command={id} completed exit={} duration_ms={} stdout_bytes={} stderr_bytes={}",
                output
                    .status
                    .code()
                    .map_or_else(|| "unknown".into(), |code| code.to_string()),
                started.elapsed().as_millis(),
                output.stdout.len(),
                output.stderr.len()
            ),
        );
        // Never dump index/manifests or file contents. Only expose concise metadata
        // useful to distinguish blockers from successful background polling.
        let first = arguments
            .first()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        if !output.status.success()
            || matches!(first, "status" | "rev-list" | "--version") && !stdout.trim().is_empty()
        {
            logging::write(
                "Debug",
                "Git",
                format!(
                    "command={id} output={} stderr={}",
                    logging::diagnostic_preview(&stdout),
                    logging::diagnostic_preview(&stderr)
                ),
            );
        }
        if !output.status.success() {
            return Err(GitError {
                command: display,
                exit_code: output.status.code(),
                stdout,
                stderr,
            });
        }
        Ok(stdout)
    }

    pub fn version(&self) -> Result<String, GitError> {
        self.run(None, ["--version"])
            .map(|value| value.trim().to_owned())
    }

    pub fn repository_root(&self) -> Result<PathBuf, GitError> {
        self.run(None, ["rev-parse", "--show-toplevel"])
            .map(|value| PathBuf::from(value.trim()))
    }

    pub fn worktrees(&self) -> Result<Vec<GitWorktree>, GitError> {
        let output = self.run(
            None,
            [
                "-c",
                "core.quotePath=false",
                "worktree",
                "list",
                "--porcelain",
            ],
        )?;
        parse_worktree_porcelain(&output).map_err(|error| GitError {
            command: "git worktree list --porcelain".to_owned(),
            exit_code: None,
            stdout: output,
            stderr: error,
        })
    }

    pub fn local_branches(&self) -> Result<Vec<GitBranch>, GitError> {
        let output = self.run(
            None,
            [
                "for-each-ref",
                "--format=%(refname)%00%(refname:short)%00%(HEAD)",
                "refs/heads",
            ],
        )?;
        Ok(output
            .lines()
            .filter_map(|line| {
                let mut values = line.split('\0');
                Some(GitBranch {
                    reference_name: values.next()?.to_owned(),
                    name: values.next()?.to_owned(),
                    is_current: values.next()? == "*",
                })
            })
            .collect())
    }

    pub fn remote_branches(&self) -> Result<Vec<String>, GitError> {
        let output = self.run(
            None,
            [
                "for-each-ref",
                "--format=%(refname:short)%00%(symref)",
                "refs/remotes",
            ],
        )?;
        Ok(output
            .lines()
            .filter_map(|line| {
                let (name, symbolic_target) = line.split_once('\0')?;
                symbolic_target.is_empty().then(|| name.to_owned())
            })
            .collect())
    }

    pub fn change_count(&self, worktree: &Path) -> Result<usize, GitError> {
        self.run(Some(worktree), ["status", "--porcelain"])
            .map(|value| value.lines().filter(|line| !line.is_empty()).count())
    }
}
