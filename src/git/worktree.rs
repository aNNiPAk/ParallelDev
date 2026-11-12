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
    /// Explicit destructive operation. Never follows reparse points, including
    /// the worktree root itself; Git must only operate on a registered checkout.
    pub fn force_remove(&self, path: &Path) -> Result<(), GitError> {
        let trees = self.git.worktrees()?;
        if trees
            .first()
            .is_some_and(|tree| paths_equal(&tree.path, path))
        {
            return Err(removal_error(
                path,
                "The primary worktree cannot be removed",
            ));
        }
        let tree = trees
            .iter()
            .find(|tree| paths_equal(&tree.path, path))
            .ok_or_else(|| removal_error(path, "Path is not a registered worktree"))?;
        if tree.is_locked {
            return Err(removal_error(
                path,
                "Unlock this worktree before removing it",
            ));
        }
        match std::fs::symlink_metadata(path) {
            Ok(_) => reject_reparse_points(path)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(removal_error(path, &error.to_string())),
        }
        crate::logging::write(
            "Warning",
            "Removal",
            format!(
                "User confirmed destructive removal: worktree={}",
                path.display()
            ),
        );
        let path_text = path.to_string_lossy().into_owned();
        self.git
            .run(None, ["worktree", "remove", "--force", &path_text])?;
        crate::logging::write(
            "Information",
            "Removal",
            format!(
                "Forced removal completed: worktree={}; branch retained",
                path.display()
            ),
        );
        Ok(())
    }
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

    pub fn remove(&self, path: &Path) -> Result<Vec<PathBuf>, GitError> {
        let started = std::time::Instant::now();
        crate::logging::write(
            "Information",
            "Removal",
            format!("Safety checks started: worktree={}", path.display()),
        );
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
        let mut recovery = Vec::new();
        let has_submodules = self.check_removal(path, &mut recovery)?;
        crate::logging::write(
            "Information",
            "Removal",
            format!(
                "Safety checks passed: worktree={} duration_ms={} has_submodules={has_submodules} recovery_modules={}",
                path.display(),
                started.elapsed().as_millis(),
                recovery.len()
            ),
        );
        let bundles = self.back_up_submodule_refs(&recovery)?;
        let path_text = path.to_string_lossy().into_owned();
        crate::logging::write(
            "Information",
            "Removal",
            format!(
                "Deleting worktree={} force_for_submodules={has_submodules}",
                path.display()
            ),
        );
        if has_submodules {
            // Git 2.24 refuses even clean initialized submodules without --force.
            // Never use it until the independent recursive safety checks pass.
            self.git
                .run(None, ["worktree", "remove", "--force", &path_text])?;
        } else {
            self.git.run(None, ["worktree", "remove", &path_text])?;
        }
        crate::logging::write(
            "Information",
            "Removal",
            format!(
                "Removal completed: worktree={} total_duration_ms={} recovery_bundles={}",
                path.display(),
                started.elapsed().as_millis(),
                bundles.len()
            ),
        );
        Ok(bundles)
    }

    fn check_removal(&self, path: &Path, recovery: &mut Vec<PathBuf>) -> Result<bool, GitError> {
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
                &format!(
                    "Modified or untracked files; commit or save them before removal. Status: {}",
                    crate::logging::diagnostic_preview(&status)
                ),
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
            crate::logging::write(
                "Debug",
                "Removal",
                format!(
                    "Inspect submodule={} recorded_commit={commit}",
                    module.display()
                ),
            );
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
            self.check_removal(&module, recovery)?;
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
                    &format!(
                        "Ignored local files would be lost; save or remove them explicitly. Paths: {}",
                        crate::logging::diagnostic_preview(&ignored)
                    ),
                ));
            }
            // Most submodules have no extra history at all. Test all refs first;
            // an empty result also proves that HEAD and every local branch are
            // safe, avoiding separate ref enumeration and graph walks.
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
            if unique.trim().is_empty() {
                continue;
            }
            // --all includes fetched tags with unrelated history. Check local
            // branches and stash independently before treating it as backup-only.
            let refs = self.git.run(
                Some(&module),
                [
                    "for-each-ref",
                    "--format=%(refname)",
                    "refs/heads/",
                    "refs/stash",
                ],
            )?;
            for reference in std::iter::once("HEAD").chain(refs.lines()) {
                let unique = self.git.run(
                    Some(&module),
                    [
                        "rev-list",
                        "--max-count=1",
                        reference,
                        "--not",
                        commit,
                        "--remotes",
                    ],
                )?;
                if !unique.trim().is_empty() {
                    return Err(removal_error(
                        &module,
                        &format!(
                            "Submodule {reference} contains commit {} not reachable from the recorded version or remote-tracking refs; push or back it up before removal",
                            unique.trim()
                        ),
                    ));
                }
            }
            // Preserve tag-only/custom-ref history rather than guessing whether
            // it was fetched or authored locally. The bundle must verify first.
            crate::logging::write(
                "Information",
                "Removal",
                format!(
                    "Submodule={} extra tag/custom-ref history commit={} scheduled for recovery bundle",
                    module.display(),
                    unique.trim()
                ),
            );
            recovery.push(module);
        }
        Ok(has_submodules)
    }

    fn back_up_submodule_refs(&self, modules: &[PathBuf]) -> Result<Vec<PathBuf>, GitError> {
        if modules.is_empty() {
            return Ok(Vec::new());
        }
        let local = std::env::var_os("LOCALAPPDATA").ok_or_else(|| {
            removal_error(
                &modules[0],
                "LOCALAPPDATA is required for submodule recovery bundles",
            )
        })?;
        let root = PathBuf::from(local).join("ParallelDev/RemovalBackups");
        std::fs::create_dir_all(&root).map_err(|error| removal_error(&root, &error.to_string()))?;
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| removal_error(&root, &error.to_string()))?
            .as_nanos();
        let directory = root.join(format!("{timestamp}-{}-{id}", std::process::id()));
        std::fs::create_dir(&directory)
            .map_err(|error| removal_error(&directory, &error.to_string()))?;
        let mut bundles = Vec::new();
        for (index, module) in modules.iter().enumerate() {
            let bundle = directory.join(format!("submodule-{index}.bundle"));
            crate::logging::write(
                "Information",
                "Removal",
                format!(
                    "Creating recovery bundle {}/{}: module={} destination={}",
                    index + 1,
                    modules.len(),
                    module.display(),
                    bundle.display()
                ),
            );
            self.git.run(
                Some(module),
                [
                    std::ffi::OsStr::new("bundle"),
                    std::ffi::OsStr::new("create"),
                    bundle.as_os_str(),
                    std::ffi::OsStr::new("--all"),
                    std::ffi::OsStr::new("HEAD"),
                ],
            )?;
            self.git.run(
                Some(module),
                [
                    std::ffi::OsStr::new("bundle"),
                    std::ffi::OsStr::new("verify"),
                    bundle.as_os_str(),
                ],
            )?;
            let instructions = format!(
                "Original submodule: {}\nRecovery bundle: {}\nRestore into a NEW directory (do not overwrite a checkout):\ngit clone --mirror \"{}\" \"<new-recovery-directory>\"\nThis full bundle contains all refs and HEAD. No automatic deletion.\n",
                module.display(),
                bundle.display(),
                bundle.display()
            );
            std::fs::write(
                directory.join(format!("submodule-{index}.txt")),
                instructions,
            )
            .map_err(|error| removal_error(&bundle, &error.to_string()))?;
            crate::logging::write(
                "Information",
                "Git",
                format!(
                    "Submodule refs backed up: {} -> {}",
                    module.display(),
                    bundle.display()
                ),
            );
            bundles.push(bundle);
        }
        Ok(bundles)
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
    crate::logging::write(
        "Warning",
        "Removal",
        format!("Removal blocked: path={} reason={message}", path.display()),
    );
    GitError {
        command: "validate worktree removal".into(),
        exit_code: None,
        stdout: String::new(),
        stderr: format!("{}: {message}", path.display()),
    }
}

fn reject_reparse_points(root: &Path) -> Result<(), GitError> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata = std::fs::symlink_metadata(&path)
            .map_err(|error| removal_error(&path, &error.to_string()))?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(removal_error(
                &path,
                "Forced removal cannot safely traverse a junction or symbolic link; remove the link separately and retry",
            ));
        }
        if metadata.is_dir() {
            for entry in std::fs::read_dir(&path)
                .map_err(|error| removal_error(&path, &error.to_string()))?
            {
                pending.push(
                    entry
                        .map_err(|error| removal_error(&path, &error.to_string()))?
                        .path(),
                );
            }
        }
    }
    Ok(())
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
    fn force_remove_guards_and_missing_checkout_with_git_2_24() {
        let executable =
            Path::new(env!("CARGO_MANIFEST_DIR")).join(".tools/git-2.24/portable/cmd/git.exe");
        let root = std::env::temp_dir().join(format!(
            "ParallelDev force removal {}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let git = GitRunner::new(&executable, &root);
        assert_eq!(git.version().unwrap(), "git version 2.24.0.windows.1");
        git.run(None, ["init"]).unwrap();
        git.run(
            None,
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
        let service = WorktreeService::new(git.clone());
        assert!(service.force_remove(&root).is_err());
        assert!(service.force_remove(&root.join("unregistered")).is_err());
        let worktree = root.with_extension("worktree");
        service
            .create_new("force-fixture", "HEAD", &worktree)
            .unwrap();
        std::fs::write(worktree.join("local.txt"), "local work").unwrap();
        assert!(service.remove(&worktree).is_err());
        let external = root.with_extension("external");
        std::fs::create_dir_all(&external).unwrap();
        std::fs::write(external.join("keep.txt"), "preserved").unwrap();
        junction::create(&external, worktree.join("shared")).unwrap();
        assert!(service.force_remove(&worktree).is_err());
        assert!(worktree.exists());
        assert_eq!(
            std::fs::read_to_string(external.join("keep.txt")).unwrap(),
            "preserved"
        );
        junction::delete(worktree.join("shared")).unwrap();
        std::fs::remove_dir(worktree.join("shared")).unwrap();
        service.force_remove(&worktree).unwrap();
        assert!(!worktree.exists());
        assert!(
            git.local_branches()
                .unwrap()
                .iter()
                .any(|branch| branch.name == "force-fixture")
        );
        assert_eq!(
            std::fs::read_to_string(external.join("keep.txt")).unwrap(),
            "preserved"
        );
        let missing = root.with_extension("missing");
        service
            .create_new("missing-fixture", "HEAD", &missing)
            .unwrap();
        let moved = root.with_extension("moved");
        std::fs::rename(&missing, &moved).unwrap();
        service.force_remove(&missing).unwrap();
        assert!(moved.exists());
        assert!(
            !git.worktrees()
                .unwrap()
                .iter()
                .any(|tree| paths_equal(&tree.path, &missing))
        );
    }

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
