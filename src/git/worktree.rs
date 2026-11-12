use crate::git::{GitError, GitRunner};
use crate::model::GitWorktree;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub fn parse_worktree_porcelain(output: &str) -> Result<Vec<GitWorktree>, String> {
    let mut result = Vec::new();
    let mut current: Option<GitWorktree> = None;
    for line in output.lines().chain(std::iter::once("")) {
        if line.is_empty() {
            if let Some(record) = current.take() {
                if record.path.as_os_str().is_empty() {
                    return Err("worktree record is missing its path".to_owned());
                }
                result.push(record);
            }
            continue;
        }
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        if key == "worktree" {
            if let Some(record) = current.take() {
                result.push(record);
            }
            current = Some(GitWorktree {
                path: PathBuf::from(value),
                ..GitWorktree::default()
            });
            continue;
        }
        let record = current
            .as_mut()
            .ok_or_else(|| format!("unexpected field before worktree: {key}"))?;
        match key {
            "HEAD" => record.head = value.to_owned(),
            "branch" => record.branch_reference = Some(value.to_owned()),
            "bare" => record.is_bare = true,
            "detached" => record.is_detached = true,
            "locked" => {
                record.is_locked = true;
                record.lock_reason = (!value.is_empty()).then(|| value.to_owned());
            }
            "prunable" => record.prunable_reason = (!value.is_empty()).then(|| value.to_owned()),
            _ => {}
        }
    }
    Ok(result)
}

pub fn default_worktree_path(root: &Path, branch: &str) -> Result<PathBuf, String> {
    if branch.trim().is_empty() {
        return Err("branch name is required".to_owned());
    }
    let invalid: HashSet<char> = ['<', '>', ':', '"', '/', '\\', '|', '?', '*']
        .into_iter()
        .collect();
    let mut name: String = branch
        .chars()
        .map(|character| {
            if invalid.contains(&character) {
                '-'
            } else {
                character
            }
        })
        .collect();
    name = name.trim_matches([' ', '.', '-']).to_owned();
    while name.contains("--") {
        name = name.replace("--", "-");
    }
    if name.is_empty() {
        name = "worktree".to_owned();
    }
    let reserved = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if reserved
        .iter()
        .any(|value| value.eq_ignore_ascii_case(&name))
    {
        name.insert(0, '_');
    }
    Ok(root.join(name))
}

pub struct WorktreeService {
    git: GitRunner,
}

impl WorktreeService {
    pub fn new(git: GitRunner) -> Self {
        Self { git }
    }

    pub fn create_new(
        &self,
        branch: &str,
        base: &str,
        path: &Path,
    ) -> Result<GitWorktree, GitError> {
        if base.trim().is_empty() || base.starts_with('-') {
            return Err(GitError {
                command: "validate base branch".into(),
                exit_code: None,
                stdout: String::new(),
                stderr: "Select an existing base branch (local or remote, e.g. origin/master)."
                    .into(),
            });
        }
        self.git.run(None, ["rev-parse", "--verify", &format!("{base}^{{commit}}")])
            .map_err(|mut error| {
                error.stderr = format!("Base branch '{base}' is not available locally. Select an existing local or remote branch; if needed, fetch it in your Git client and Refresh. {}", error.stderr);
                error
            })?;
        let path_text = path.to_string_lossy().into_owned();
        self.git
            .run(None, ["worktree", "add", "-b", branch, &path_text, base])?;
        self.find(path)
    }

    pub fn create_existing(&self, branch: &str, path: &Path) -> Result<GitWorktree, GitError> {
        let path_text = path.to_string_lossy().into_owned();
        self.git
            .run(None, ["worktree", "add", &path_text, branch])?;
        self.find(path)
    }

    pub fn remove(&self, path: &Path) -> Result<(), GitError> {
        let worktrees = self.git.worktrees()?;
        if worktrees
            .first()
            .is_some_and(|item| paths_equal(&item.path, path))
        {
            return Err(GitError {
                command: "git worktree remove".to_owned(),
                exit_code: None,
                stdout: String::new(),
                stderr: "the primary worktree cannot be removed".to_owned(),
            });
        }
        let target = worktrees
            .iter()
            .find(|item| paths_equal(&item.path, path))
            .ok_or_else(|| removal_error(path, "Path is not a registered worktree"))?;
        if target.is_locked {
            return Err(removal_error(
                path,
                "Unlock this worktree before removing it",
            ));
        }
        let has_submodules = self.check_removal(path)?;
        let path_text = path.to_string_lossy().into_owned();
        if has_submodules {
            // Git 2.24 refuses even clean initialized submodules without --force.
            // Never use it until the independent recursive safety checks pass.
            self.git
                .run(None, ["worktree", "remove", "--force", &path_text])?;
        } else {
            self.git.run(None, ["worktree", "remove", &path_text])?;
        }
        Ok(())
    }

    fn check_removal(&self, path: &Path) -> Result<bool, GitError> {
        let status = self.git.run(
            Some(path),
            [
                "status",
                "--porcelain",
                "--untracked-files=all",
                "--ignore-submodules=none",
            ],
        )?;
        if !status.is_empty() {
            return Err(removal_error(
                path,
                "Modified or untracked files; commit or save them before removal",
            ));
        }
        let index = self.git.run(Some(path), ["ls-files", "--stage", "-z"])?;
        let mut has_submodules = false;
        for entry in index
            .split('\0')
            .filter(|entry| entry.starts_with("160000 "))
        {
            has_submodules = true;
            let (header, relative) = entry
                .split_once('\t')
                .ok_or_else(|| removal_error(path, "Invalid submodule index entry"))?;
            let commit = header
                .split_whitespace()
                .nth(1)
                .ok_or_else(|| removal_error(path, "Missing recorded submodule commit"))?;
            let relative = crate::settings::editor_relative_directory(relative)
                .map_err(|error| removal_error(path, &error.to_string()))?;
            let mut module = path.to_path_buf();
            for part in relative.components() {
                module.push(part);
                use std::os::windows::fs::MetadataExt;
                match std::fs::symlink_metadata(&module) {
                    Ok(metadata)
                        if metadata.file_attributes()
                            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                            != 0 =>
                    {
                        return Err(removal_error(
                            &module,
                            "Refusing a junction/symlink in a submodule path",
                        ));
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                    Err(error) => return Err(removal_error(&module, &error.to_string())),
                }
            }
            let module = path.join(relative);
            if !module.join(".git").exists() {
                match std::fs::read_dir(&module) {
                    Ok(mut entries) => {
                        if entries.next().is_some() {
                            return Err(removal_error(
                                &module,
                                "Uninitialized submodule contains local files",
                            ));
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(removal_error(&module, &error.to_string())),
                }
                continue;
            }
            self.check_removal(&module)?;
            let ignored = self.git.run(
                Some(&module),
                [
                    "ls-files",
                    "--others",
                    "--ignored",
                    "--exclude-standard",
                    "-z",
                ],
            )?;
            if !ignored.is_empty() {
                return Err(removal_error(
                    &module,
                    "Ignored local files would be lost; save or remove them explicitly",
                ));
            }
            // A submodule's local object database/refs may be removed with the worktree.
            // Protect detached commits, local branches, tags and stash not reachable
            // from the recorded gitlink or a remote-tracking ref.
            let unique = self.git.run(
                Some(&module),
                [
                    "rev-list",
                    "--max-count=1",
                    "--all",
                    "HEAD",
                    "--not",
                    commit,
                    "--remotes",
                ],
            )?;
            if !unique.trim().is_empty() {
                return Err(removal_error(
                    &module,
                    "Local submodule commits would be lost; push or back them up before removal",
                ));
            }
        }
        Ok(has_submodules)
    }

    fn find(&self, path: &Path) -> Result<GitWorktree, GitError> {
        self.git
            .worktrees()?
            .into_iter()
            .find(|item| paths_equal(&item.path, path))
            .ok_or_else(|| GitError {
                command: "git worktree list --porcelain".to_owned(),
                exit_code: None,
                stdout: String::new(),
                stderr: format!("new worktree was not reported: {}", path.display()),
            })
    }
}

fn removal_error(path: &Path, message: &str) -> GitError {
    GitError {
        command: "validate worktree removal".into(),
        exit_code: None,
        stdout: String::new(),
        stderr: format!("{}: {message}", path.display()),
    }
}

fn paths_equal(left: &Path, right: &Path) -> bool {
    let normalize = |path: &Path| {
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().unwrap_or_default().join(path)
        };
        absolute
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    normalize(left) == normalize(right)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_base_worktree_with_git_2_24() {
        let executable =
            Path::new(env!("CARGO_MANIFEST_DIR")).join(".tools/git-2.24/portable/cmd/git.exe");
        assert!(executable.is_file(), "Install the Git 2.24 test fixture");
        let root = std::env::temp_dir().join(format!(
            "ParallelDev remote base {} {}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let git = GitRunner::new(&executable, &root);
        assert_eq!(git.version().unwrap(), "git version 2.24.0.windows.1");
        git.run(None, ["init", "origin"]).unwrap();
        let origin = root.join("origin");
        git.run(Some(&origin), ["symbolic-ref", "HEAD", "refs/heads/master"])
            .unwrap();
        git.run(
            Some(&origin),
            [
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--allow-empty",
                "-m",
                "base",
            ],
        )
        .unwrap();
        git.run(None, ["clone", "origin", "checkout"]).unwrap();
        let checkout = root.join("checkout");
        let git = GitRunner::new(&executable, &checkout);
        git.run(None, ["checkout", "-b", "feature/current"])
            .unwrap();
        git.run(None, ["branch", "-d", "master"]).unwrap();
        std::fs::write(checkout.join("local-work.txt"), "preserve me").unwrap();
        let before = git.run(None, ["status", "--porcelain"]).unwrap();
        assert_eq!(git.remote_branches().unwrap(), vec!["origin/master"]);
        assert!(
            !git.local_branches()
                .unwrap()
                .iter()
                .any(|branch| branch.name == "master")
        );
        let service = WorktreeService::new(git.clone());
        let failed_path = root.join("invalid");
        let error = service
            .create_new("fix/invalid", "master", &failed_path)
            .unwrap_err();
        assert!(error.to_string().contains("Base branch 'master'"));
        assert!(!failed_path.exists());
        assert!(
            !git.local_branches()
                .unwrap()
                .iter()
                .any(|branch| branch.name == "fix/invalid")
        );
        let worktree = service
            .create_new("fix/remote", "origin/master", &root.join("remote worktree"))
            .unwrap();
        assert_eq!(worktree.branch_name(), Some("fix/remote"));
        assert_eq!(
            worktree.head,
            git.run(None, ["rev-parse", "origin/master"])
                .unwrap()
                .trim()
        );
        assert_eq!(git.run(None, ["status", "--porcelain"]).unwrap(), before);
        assert_eq!(
            git.run(None, ["symbolic-ref", "--short", "HEAD"])
                .unwrap()
                .trim(),
            "feature/current"
        );
    }

    #[test]
    fn parses_porcelain_records() {
        let parsed = parse_worktree_porcelain(
            "worktree D:/Работа/Product\nHEAD abc\nbranch refs/heads/main\n\nworktree D:/Work/fix\nHEAD def\ndetached\nlocked maintenance\nprunable missing\n\n",
        )
        .unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].branch_name(), Some("main"));
        assert!(parsed[1].is_detached);
        assert_eq!(parsed[1].lock_reason.as_deref(), Some("maintenance"));
        assert_eq!(parsed[1].prunable_reason.as_deref(), Some("missing"));
    }

    #[test]
    fn normalizes_branch_for_directory() {
        let path = default_worktree_path(
            Path::new(r"D:\Work\Product.worktrees"),
            "feature/llm:settings",
        )
        .unwrap();
        assert!(path.ends_with("feature-llm-settings"));
    }

    #[test]
    fn matches_windows_paths_from_git_and_relative_user_input() {
        assert!(paths_equal(
            Path::new(r"D:\Work\Fix"),
            Path::new("d:/work/fix/")
        ));
        let relative = Path::new("scenario-worktree");
        assert!(paths_equal(
            relative,
            &std::env::current_dir().unwrap().join(relative)
        ));
    }
}
