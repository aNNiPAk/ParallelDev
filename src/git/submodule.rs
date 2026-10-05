use super::{GitError, GitRunner};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SubmoduleState {
    #[default]
    Absent,
    Checking,
    Initializing,
    Ready(usize),
    Pending(usize),
    Error(String),
}

impl SubmoduleState {
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Absent | Self::Ready(_))
    }
    pub fn description(&self) -> String {
        match self {
            Self::Absent => "Ready".into(),
            Self::Checking => "Checking submodules…".into(),
            Self::Initializing => "Preparing · initializing submodules…".into(),
            Self::Ready(count) => format!("Submodules ready · {count}"),
            Self::Pending(count) => format!("Submodules need initialization/update · {count}"),
            Self::Error(_) => {
                "Submodule preparation failed · retry from More; details in log".into()
            }
        }
    }
}

pub fn parse_submodule_status(output: &str) -> Result<SubmoduleState, String> {
    let mut count = 0;
    let mut pending = 0;
    for line in output.lines().filter(|line| !line.is_empty()) {
        match line.as_bytes()[0] {
            b' ' => {}
            b'-' | b'+' | b'U' => pending += 1,
            _ => return Err("Unexpected git submodule status output".into()),
        }
        count += 1;
    }
    Ok(if pending > 0 {
        SubmoduleState::Pending(pending)
    } else {
        SubmoduleState::Ready(count)
    })
}

impl GitRunner {
    pub fn submodule_paths(&self, worktree: &Path) -> Result<Vec<PathBuf>, GitError> {
        if !worktree.join(".gitmodules").is_file() {
            return Ok(Vec::new());
        }
        let output = match self.run(
            Some(worktree),
            [
                "config",
                "-z",
                "--file",
                ".gitmodules",
                "--get-regexp",
                "^submodule\\..*\\.path$",
            ],
        ) {
            Ok(output) => output,
            Err(error) if error.exit_code == Some(1) && error.stderr.is_empty() => {
                return Ok(Vec::new());
            }
            Err(error) => return Err(error),
        };
        output
            .split('\0')
            .filter(|record| !record.is_empty())
            .map(|record| {
                let (_, path) = record
                    .split_once('\n')
                    .ok_or_else(|| submodule_error("Malformed .gitmodules paths"))?;
                crate::settings::editor_relative_directory(path)
                    .map_err(|error| submodule_error(&error.to_string()))
            })
            .collect()
    }

    pub fn submodule_state(&self, worktree: &Path) -> Result<SubmoduleState, GitError> {
        if !worktree.join(".gitmodules").is_file() {
            return Ok(SubmoduleState::Absent);
        }
        // Git 2.24 may reuse the primary worktree's registration and report a
        // missing linked-worktree checkout as initialized, then fail recursion.
        self.reject_nested_links(worktree)?;
        let missing = self.missing_submodules(worktree)?;
        if missing > 0 {
            return Ok(SubmoduleState::Pending(missing));
        }
        let output = self.run(Some(worktree), ["submodule", "status", "--recursive"])?;
        parse_submodule_status(&output).map_err(|error| submodule_error(&error))
    }

    fn missing_submodules(&self, worktree: &Path) -> Result<usize, GitError> {
        let mut missing = 0;
        for relative in self.submodule_paths(worktree)? {
            let path = worktree.join(relative);
            if !path.join(".git").exists() {
                missing += 1;
            } else if path.join(".gitmodules").is_file() {
                missing += self.missing_submodules(&path)?;
            }
        }
        Ok(missing)
    }

    pub fn initialize_submodules(&self, worktree: &Path) -> Result<SubmoduleState, GitError> {
        self.reject_nested_links(worktree)?;
        if !worktree.join(".gitmodules").is_file() {
            return Ok(SubmoduleState::Absent);
        }
        self.run(
            None,
            [
                std::ffi::OsStr::new("-C"),
                worktree.as_os_str(),
                std::ffi::OsStr::new("submodule"),
                std::ffi::OsStr::new("update"),
                std::ffi::OsStr::new("--init"),
                std::ffi::OsStr::new("--recursive"),
            ],
        )?;
        let state = self.submodule_state(worktree)?;
        if !state.is_ready() {
            return Err(submodule_error(
                "Submodules still differ from the commits recorded in this worktree",
            ));
        }
        Ok(state)
    }

    fn reject_nested_links(&self, worktree: &Path) -> Result<(), GitError> {
        for relative in self.submodule_paths(worktree)? {
            let mut path = worktree.to_path_buf();
            for part in relative.components() {
                path.push(part);
                match std::fs::symlink_metadata(&path) {
                    Ok(metadata)
                        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 =>
                    {
                        return Err(submodule_error(
                            "Refusing a junction/symlink in submodule paths",
                        ));
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                    Err(error) => return Err(submodule_error(&error.to_string())),
                }
            }
            if path.join(".gitmodules").is_file() {
                self.reject_nested_links(&path)?;
            }
        }
        Ok(())
    }

    pub fn protect_submodules(
        &self,
        primary: &Path,
        worktree: &Path,
        shared: &[String],
    ) -> Result<(), GitError> {
        let mut modules = self.submodule_paths(primary)?;
        modules.extend(self.submodule_paths(worktree)?);
        for relative in shared {
            let path = crate::settings::editor_relative_directory(relative)
                .map_err(|error| submodule_error(&error.to_string()))?;
            if modules.iter().any(|module| paths_overlap(&path, module)) {
                return Err(submodule_error(&format!(
                    "Shared path {relative} overlaps a submodule; submodules must have independent checkouts"
                )));
            }
        }
        Ok(())
    }
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    let normalize = |path: &Path| path.to_string_lossy().replace('/', "\\").to_lowercase();
    let left = normalize(left);
    let right = normalize(right);
    left == right
        || left.starts_with(&format!("{right}\\"))
        || right.starts_with(&format!("{left}\\"))
}

fn submodule_error(message: &str) -> GitError {
    GitError {
        command: "submodule preparation".into(),
        exit_code: None,
        stdout: String::new(),
        stderr: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_uninitialized_nested_mismatched_and_conflicted_submodules() {
        assert_eq!(
            parse_submodule_status(" abc path\n def path/nested\n").unwrap(),
            SubmoduleState::Ready(2)
        );
        for prefix in ['-', '+', 'U'] {
            assert_eq!(
                parse_submodule_status(&format!(" abc module\n{prefix}def module/nested\n"))
                    .unwrap(),
                SubmoduleState::Pending(1)
            );
        }
        assert!(parse_submodule_status("invalid").is_err());
        assert!(!SubmoduleState::Initializing.is_ready());
        assert!(!SubmoduleState::Checking.is_ready());
        assert!(!SubmoduleState::Error("failure".into()).is_ready());
        assert!(paths_overlap(
            Path::new("Dependencies"),
            Path::new("dependencies/library")
        ));
        assert!(paths_overlap(
            Path::new("dependencies/library/file.dll"),
            Path::new("Dependencies/Library")
        ));
        assert!(!paths_overlap(
            Path::new("Dependencies2"),
            Path::new("Dependencies/library")
        ));
    }
}
