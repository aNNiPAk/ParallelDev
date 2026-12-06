use super::*;
use crate::{
    environment::ProcessLauncher,
    git::GitRunner,
    logging,
    model::{AppSettings, ApplicationProfile, DevelopmentEnvironment, EnvironmentStatus},
};
use std::{
    io::Write,
    sync::mpsc::Sender,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

pub struct PreparationRequest {
    pub settings: AppSettings,
    pub worktree: PathBuf,
    pub state_root: PathBuf,
    pub approval: Option<String>,
    pub initialize_submodules: bool,
}
#[derive(Clone)]
pub struct PreparationEvent {
    pub path: PathBuf,
    pub record: PreparationRecord,
    pub finished: bool,
    pub validation: bool,
}

pub fn lock_root() -> PrepResult<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is undefined")?)
            .join("ParallelDev/PreparationLocks"),
    )
}
pub fn busy(path: &Path) -> bool {
    lock_root()
        .and_then(|root| {
            let _worker = ExclusiveLock::acquire(&root, path)?;
            let _command = ExclusiveLock::acquire(&root.join("Commands"), path)?;
            Ok(())
        })
        .is_err()
}

pub fn inspect(
    settings: &AppSettings,
    path: &Path,
    state_root: &Path,
) -> PrepResult<PreparationRecord> {
    let mut record = PreparationRecord::load(state_root, path)?;
    if lock_root()
        .and_then(|root| Ok(ExclusiveLock::acquire(&root, path)?))
        .is_err()
    {
        record.status = PreparationStatus::Preparing;
        return Ok(record);
    }
    if busy(path) {
        record.status = PreparationStatus::Unknown;
        record.message = "A command from the previous preparation is still running; wait for it to exit before preparing again".into();
        return Ok(record);
    }
    if record.status == PreparationStatus::Preparing {
        record.status = PreparationStatus::Unknown;
        record.conflict = None;
        record.message = "Previous preparation was interrupted; run preparation again".into();
    }
    if let Some(profile) = settings.preparation.as_ref().filter(|p| p.enabled) {
        let git = GitRunner::new(&settings.git_executable, path);
        let head = git.run(None, ["rev-parse", "--verify", "HEAD"])?;
        let version = if !profile.dependencies_repository.as_os_str().is_empty() {
            read_version(profile, path).unwrap_or_default()
        } else {
            String::new()
        };
        record.required_version = version.clone();
        if record.status.ready()
            && (record.head != head.trim()
                || record.profile_hash != profile_hash(profile)
                || record.prepared_version != version)
        {
            record.status = PreparationStatus::NotPrepared;
            record.message =
                "Project HEAD, dependency version or preparation profile changed".into();
        }
    }
    Ok(record)
}
pub fn read_version(profile: &PreparationProfile, path: &Path) -> PrepResult<String> {
    let file = files::checked(path, &profile.version_file, false)?;
    let value = fs::read_to_string(&file)
        .map_err(|e| format!("Cannot read dependency version {}: {e}", file.display()))?;
    let tag = value.trim().trim_start_matches('\u{feff}').trim();
    let valid = tag.strip_prefix('v').is_some_and(|v| {
        let parts = v.split('.').collect::<Vec<_>>();
        parts.len() == 3
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    });
    if !valid {
        return Err(
            format!("Invalid dependency version '{tag}'; expected vMajor.Minor.Patch").into(),
        );
    }
    Ok(tag.into())
}

struct Execution<'a> {
    request: &'a PreparationRequest,
    record: PreparationRecord,
    sender: &'a Sender<PreparationEvent>,
    warnings: bool,
    claimed: BTreeMap<String, String>,
}
impl Execution<'_> {
    fn publish(&self, finished: bool) -> PrepResult<()> {
        self.record
            .save(&self.request.state_root, &self.request.worktree)?;
        let _ = self.sender.send(PreparationEvent {
            path: self.request.worktree.clone(),
            record: self.record.clone(),
            finished,
            validation: false,
        });
        Ok(())
    }
    fn log(&self, message: &str) -> PrepResult<()> {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.record.log)?;
        writeln!(file, "{message}")?;
        file.flush()?;
        logging::write(
            "Information",
            "Preparation",
            format!("{}: {message}", self.request.worktree.display()),
        );
        Ok(())
    }
    fn step<T>(
        &mut self,
        name: &str,
        required: bool,
        execute: impl FnOnce(&mut Self, &Path) -> PrepResult<(T, Vec<String>, Option<i32>)>,
    ) -> PrepResult<Option<T>> {
        let log = logging::action_log_path(&format!("Prepare-{name}"))?;
        let index = self.record.steps.len();
        self.record.steps.push(StepResult {
            name: name.into(),
            status: "Running".into(),
            log: log.clone(),
            ..Default::default()
        });
        self.log(&format!("Starting {name}; log: {}", log.display()))?;
        self.publish(false)?;
        let started = Instant::now();
        let result = execute(self, &log);
        let step = &mut self.record.steps[index];
        step.duration_ms = started.elapsed().as_millis() as u64;
        match result {
            Ok((value, warnings, exit)) => {
                step.status = if warnings.is_empty() {
                    "Succeeded"
                } else {
                    "Warning"
                }
                .into();
                step.exit_code = exit;
                step.message = warnings.join("\n");
                self.warnings |= !warnings.is_empty();
                fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&log)?
                    .write_all(format!("\n{}\n", step.message).as_bytes())?;
                self.publish(false)?;
                Ok(Some(value))
            }
            Err(error) => {
                step.status = if self.record.conflict.is_some() {
                    "NeedsConfirmation"
                } else {
                    "Failed"
                }
                .into();
                step.message = error.to_string();
                fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&log)?
                    .write_all(format!("\n{error}\n").as_bytes())?;
                if required || self.record.conflict.is_some() {
                    return Err(error);
                }
                self.warnings = true;
                self.publish(false)?;
                Ok(None)
            }
        }
    }
}

fn dependency_lock(git: &GitRunner) -> PrepResult<ExclusiveLock> {
    let common = git.run(None, ["rev-parse", "--git-common-dir"])?;
    let root = git.repository_root()?;
    let common = root.join(common.trim()).canonicalize()?;
    let locks = lock_root()?.join("Dependencies");
    let start = Instant::now();
    loop {
        match ExclusiveLock::acquire(&locks, &common) {
            Ok(lock) => return Ok(lock),
            Err(error) => {
                if start.elapsed().as_secs() > 60 {
                    return Err(error.into());
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
}
pub fn fetch(settings: &AppSettings) -> PrepResult<()> {
    let profile = settings
        .preparation
        .as_ref()
        .ok_or("Configure a preparation profile")?;
    if profile.dependencies_repository.as_os_str().is_empty() {
        return Err("Select dependencies repository".into());
    }
    let git = GitRunner::new(&settings.git_executable, &profile.dependencies_repository);
    let _lock = dependency_lock(&git)?;
    git.run(None, ["fetch", "--tags"])?;
    Ok(())
}

pub fn run(request: PreparationRequest, sender: Sender<PreparationEvent>) -> PrepResult<()> {
    static NEXT_RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let _lock = ExclusiveLock::acquire(&lock_root()?, &request.worktree)
        .map_err(|e| format!("This environment is already being prepared: {e}"))?;
    let command_root = lock_root()?.join("Commands");
    let command_lock = ExclusiveLock::acquire(&command_root, &request.worktree)
        .map_err(|e| format!("A previous preparation command is still running: {e}"))?;
    drop(command_lock);
    let profile = request
        .settings
        .preparation
        .as_ref()
        .filter(|p| p.enabled)
        .ok_or("Enable a preparation profile")?
        .clone();
    profile.validate(
        request
            .settings
            .shared_directories
            .iter()
            .chain(&request.settings.shared_files)
            .cloned(),
    )?;
    let old = PreparationRecord::load(&request.state_root, &request.worktree)?;
    let mut execution = Execution {
        request: &request,
        sender: &sender,
        warnings: false,
        claimed: BTreeMap::new(),
        record: PreparationRecord {
            run_id: format!(
                "{}-{}-{}",
                std::process::id(),
                SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
                NEXT_RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ),
            status: PreparationStatus::Preparing,
            profile_hash: profile_hash(&profile),
            profile: Some(profile.clone()),
            prepared_version: old.prepared_version,
            files: old.files,
            backups: old.backups,
            log: logging::action_log_path("Preparation")?,
            ..Default::default()
        },
    };
    execution.publish(false)?;
    let git = GitRunner::new(&request.settings.git_executable, &request.worktree);
    let mut dependency_checkout = None;
    let dependency_git = GitRunner::new(
        &request.settings.git_executable,
        &profile.dependencies_repository,
    );
    let result = (|| -> PrepResult<()> {
        execution.record.head = git
            .run(None, ["rev-parse", "--verify", "HEAD"])?
            .trim()
            .into();
        execution.step("Submodules", true, |_, log| {
            let state = if request.initialize_submodules {
                git.initialize_submodules(&request.worktree)?
            } else {
                git.submodule_state(&request.worktree)?
            };
            if !state.is_ready() {
                return Err("Initialize submodules before preparing this environment".into());
            }
            fs::write(log, state.description())?;
            Ok(((), Vec::new(), None))
        })?;
        let metadata_inputs_clean = profile.metadata_zip.is_empty()
            || git
                .run(
                    None,
                    [
                        "status",
                        "--porcelain",
                        "--untracked-files=normal",
                        "--ignore-submodules=none",
                    ],
                )?
                .trim()
                .is_empty();
        if !profile.dependencies_repository.as_os_str().is_empty() {
            execution.step("Dependency version", true, |execution, log| {
                let version = read_version(&profile, &request.worktree)?;
                let reference = format!("refs/tags/{version}^{{commit}}");
                let sha = dependency_git.run(None, ["rev-parse", "--verify", &reference]).map_err(|e| format!("Dependency tag {version} is unavailable. Use Fetch tags explicitly. {e}"))?;
                execution.record.required_version = version;
                execution.record.dependencies_commit = sha.trim().into();
                fs::write(log, format!("{} → {}", execution.record.required_version, sha.trim()))?;
                Ok(((), Vec::new(), None))
            })?;
            execution.step("Dependency checkout", true, |execution, log| {
                let root = PathBuf::from(
                    std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is undefined")?,
                )
                .join("ParallelDev/DependencyWorktrees");
                fs::create_dir_all(&root)?;
                let path = root.join(&execution.record.run_id);
                for ancestor in root.ancestors() {
                    if files::is_link(ancestor)? {
                        return Err("Dependency checkout root crosses a reparse point".into());
                    }
                }
                let _lock = dependency_lock(&dependency_git)?;
                let output = dependency_git.run(
                    None,
                    [
                        std::ffi::OsStr::new("worktree"),
                        std::ffi::OsStr::new("add"),
                        std::ffi::OsStr::new("--detach"),
                        std::ffi::OsStr::new("--no-checkout"),
                        path.as_os_str(),
                        std::ffi::OsStr::new(&execution.record.dependencies_commit),
                    ],
                )?;
                dependency_checkout = Some(path.clone());
                // Load the private index (including .gitattributes for checkout
                // filters) without creating unrelated files on disk.
                dependency_git.run(Some(&path), ["read-tree", "HEAD"])?;
                let mut detail = output;
                let mut sources = std::collections::BTreeSet::new();
                for rule in profile
                    .rules
                    .iter()
                    .filter(|r| r.enabled && r.source == Source::Dependencies)
                {
                    sources.insert(relative(&rule.from)?.to_string_lossy().replace('\\', "/"));
                }
                for source in sources {
                    // A missing path is handled by its rule (required vs optional).
                    let entry = dependency_git.run(
                        Some(&path),
                        [
                            "--literal-pathspecs",
                            "ls-tree",
                            "-z",
                            "HEAD",
                            "--",
                            &source,
                        ],
                    )?;
                    if !entry.is_empty() {
                        dependency_git.run(
                            Some(&path),
                            ["--literal-pathspecs", "checkout", "HEAD", "--", &source],
                        )?;
                        detail.push_str(&format!("\nMaterialized: {source}"));
                    }
                }
                fs::write(log, detail)?;
                Ok(((), Vec::new(), None))
            })?;
        }
        for rule in profile.rules.iter().filter(|r| r.enabled) {
            execution.step(&rule.name, rule.required, |execution, log| {
                let warnings = files::PlacementContext {
                    worktree: &request.worktree,
                    primary: &request.settings.repository_path,
                    dependencies: dependency_checkout.as_deref(),
                    dependencies_repository: &profile.dependencies_repository,
                    git: &git,
                    approval: request.approval.as_deref(),
                    record: &mut execution.record,
                    state_root: &request.state_root,
                    claimed: &mut execution.claimed,
                    hardlink: |source, destination| fs::hard_link(source, destination),
                }
                .apply(rule)?;
                fs::write(
                    log,
                    format!(
                        "{:?}: {} → {} ({:?})\n{}",
                        rule.source,
                        rule.from,
                        rule.to,
                        rule.mode,
                        warnings.join("\n")
                    ),
                )?;
                Ok(((), warnings, None))
            })?;
        }
        // Dependencies are all copied now. No temporary checkout can be a live
        // runtime target; release it before executing project commands.
        if let Some(path) = dependency_checkout.as_ref() {
            let _lock = dependency_lock(&dependency_git)?;
            dependency_git.run(
                None,
                [
                    std::ffi::OsStr::new("worktree"),
                    std::ffi::OsStr::new("remove"),
                    // Only the private staging worktree: unrelated files are absent by design.
                    std::ffi::OsStr::new("--force"),
                    path.as_os_str(),
                ],
            )?;
            dependency_checkout = None;
        }
        let mut restored = false;
        let mut cache_generation = false;
        if !profile.metadata_zip.is_empty() {
            let stage = tempfile::tempdir()?;
            let fallback = profile
                .commands
                .iter()
                .any(|c| c.enabled && c.generates_metadata);
            let available = execution.step(
                "Locate metadata ZIP",
                !fallback || profile.metadata_zip == "gitlab",
                |execution, log| {
                    if !metadata_inputs_clean {
                        if fallback && profile.metadata_zip == "gitlab" {
                            return Ok((
                                false,
                                vec!["Local changes require metadata generation".into()],
                                None,
                            ));
                        }
                        return Err(
                            "Worktree has local changes; metadata requires local generation".into(),
                        );
                    }
                    cache_generation = fallback
                        && profile
                            .commands
                            .iter()
                            .filter(|c| c.enabled && c.generates_metadata)
                            .all(|c| c.required);
                    let message = match metadata::restore(
                        &profile,
                        &execution.record.head,
                        &request.settings.repository_path,
                        &request.state_root,
                        stage.path(),
                    ) {
                        Err(e) if fallback && e.is::<gitlab::Miss>() => {
                            fs::write(log, e.to_string())?;
                            return Ok((false, Vec::new(), None));
                        }
                        other => other?,
                    };
                    fs::write(log, message)?;
                    Ok((true, Vec::new(), None))
                },
            )?;
            if available == Some(true) {
                for root in metadata::ROOTS {
                    execution.step(&format!("Restore {root}"), true, |execution, _| {
                        let warnings = files::PlacementContext {
                            worktree: &request.worktree,
                            primary: &request.settings.repository_path,
                            dependencies: Some(stage.path()),
                            dependencies_repository: &request.state_root.join("MetadataCache"),
                            git: &git,
                            approval: request.approval.as_deref(),
                            record: &mut execution.record,
                            state_root: &request.state_root,
                            claimed: &mut execution.claimed,
                            hardlink: |src, dst| fs::hard_link(src, dst),
                        }
                        .apply(&FileRule {
                            name: root.into(),
                            from: root.into(),
                            to: root.into(),
                            source: Source::Dependencies,
                            ..Default::default()
                        })?;
                        Ok(((), warnings, None))
                    })?;
                }
                restored = true;
            }
        }
        for command in profile
            .commands
            .iter()
            .filter(|c| c.enabled && !(restored && c.generates_metadata))
        {
            execution.step(&command.name, command.required, |execution, log| {
                let directory = if command.working_directory.is_empty() {
                    request.worktree.clone()
                } else {
                    files::checked(&request.worktree, &command.working_directory, false)?
                };
                if !directory.is_dir() {
                    return Err(
                        format!("Command directory is missing: {}", directory.display()).into(),
                    );
                }
                let root = format!("{}:\\", request.settings.virtual_drive_letter);
                let cwd = format!("{root}{}", command.working_directory.replace('/', "\\"));
                let mut application = ApplicationProfile {
                    name: command.name.clone(),
                    executable_path: PathBuf::from(&command.command),
                    arguments: command.arguments.clone(),
                    working_directory: cwd,
                };
                // .cmd/.bat are interpreted explicitly, never passed as PE executables.
                if matches!(
                    application
                        .executable_path
                        .extension()
                        .and_then(|s| s.to_str())
                        .map(str::to_ascii_lowercase)
                        .as_deref(),
                    Some("cmd" | "bat")
                ) {
                    application.arguments = format!(
                        "/d /s /c \"{} {}\"",
                        crate::win::quote_argument(&application.executable_path).to_string_lossy(),
                        application.arguments
                    );
                    application.executable_path = std::env::var_os("COMSPEC")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| "cmd.exe".into());
                }
                let environment = DevelopmentEnvironment {
                    branch_name: "preparation".into(),
                    worktree_path: request.worktree.clone(),
                    is_primary_worktree: false,
                    status: EnvironmentStatus::Starting,
                    virtual_drive_letter: request.settings.virtual_drive_letter,
                };
                let process = ProcessLauncher::current_executable()?.launch_guarded(
                    &environment,
                    &application,
                    Some(log.into()),
                    Some(command_root.join(format!("{}.lock", id(&request.worktree)))),
                )?;
                let code = process.wait()? as i32;
                // Store failing exit codes before returning the step error.
                if let Some(step) = execution.record.steps.last_mut() {
                    step.exit_code = Some(code);
                }
                if code != 0 {
                    return Err(format!("{} failed with exit code {code}", command.name).into());
                }
                Ok(((), Vec::new(), Some(code)))
            })?;
        }
        if execution.record.head != git.run(None, ["rev-parse", "HEAD"])?.trim()
            || (!profile.dependencies_repository.as_os_str().is_empty()
                && execution.record.required_version != read_version(&profile, &request.worktree)?)
        {
            return Err(
                "HEAD or dependency version changed during preparation; prepare again".into(),
            );
        }
        if cache_generation
            && !restored
            && !execution
                .record
                .steps
                .iter()
                .any(|s| s.status == "Failed" && s.name != "Locate metadata ZIP")
        {
            execution.step("Cache generated metadata", true, |execution, _| {
                metadata::save_generated(
                    &profile,
                    &request.settings.repository_path,
                    &request.state_root,
                    &request.worktree,
                    &execution.record.head,
                )?;
                Ok(((), Vec::new(), None))
            })?;
        }
        Ok(())
    })();
    if let Some(path) = dependency_checkout {
        let cleanup = dependency_lock(&dependency_git).and_then(|_lock| {
            dependency_git.run(
                None,
                [
                    std::ffi::OsStr::new("worktree"),
                    std::ffi::OsStr::new("remove"),
                    std::ffi::OsStr::new("--force"),
                    path.as_os_str(),
                ],
            )?;
            Ok(())
        });
        if let Err(error) = cleanup {
            execution.warnings = true;
            execution.record.message = format!(
                "Dependency checkout cleanup failed at {}: {error}",
                path.display()
            );
            execution.log(&execution.record.message)?;
        }
    }
    match result {
        Ok(()) => {
            execution.record.status = if execution.warnings {
                PreparationStatus::ReadyWithWarnings
            } else {
                PreparationStatus::Ready
            };
            execution.record.prepared_version = execution.record.required_version.clone();
        }
        Err(error) => {
            execution.record.status = if execution.record.conflict.is_some() {
                PreparationStatus::NeedsConfirmation
            } else {
                PreparationStatus::Failed
            };
            execution.record.message = error.to_string();
        }
    }
    execution.log(&format!(
        "{:?}: {}",
        execution.record.status, execution.record.message
    ))?;
    execution
        .record
        .save(&request.state_root, &request.worktree)?;
    drop(_lock);
    let _ = sender.send(PreparationEvent {
        path: request.worktree.clone(),
        record: execution.record,
        finished: true,
        validation: false,
    });
    Ok(())
}
