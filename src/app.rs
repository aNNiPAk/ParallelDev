use crate::action_state::{ActionRunResult, ActionRunStatus, ActionStateStore};
use crate::actions;
use crate::environment::{
    ControlledProcess, ProcessLauncher, create_shared_directory_junctions,
    create_shared_file_hardlinks, has_shared_directory_junctions, has_shared_file_hardlinks,
    relink_shared_file_hardlink, remove_shared_directory_junctions, remove_shared_file_hardlinks,
    shared_file_contents_match, validate_shared_directories, validate_shared_files,
};
use crate::git::{GitRunner, SubmoduleState, WorktreeService, default_worktree_path};
use crate::logging;
use crate::model::{
    AppSettings, ApplicationProfile, CommandAction, CommandActionKind, DevelopmentEnvironment,
    EnvironmentStatus, GitWorktree,
};
use crate::preparation::{
    self, PreparationEvent, PreparationRecord, PreparationRequest, PreparationStatus,
};
use crate::settings;
use crate::win::{quote_argument, wide};
use std::collections::HashMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
pub type AnyResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[derive(Clone)]
pub struct EnvironmentView {
    pub preparation: PreparationRecord,
    pub path: PathBuf,
    pub branch: String,
    pub primary: bool,
    pub processes: usize,
    pub builds: usize,
    pub git: Option<Result<usize, String>>,
    pub shared: (usize, usize, usize),
    pub latest_build: Option<ActionRunResult>,
    pub results: HashMap<String, ActionRunResult>,
    pub shared_paths: Vec<SharedPathView>,
    pub submodules: SubmoduleState,
}

#[derive(Clone)]
pub struct SharedPathView {
    pub file: bool,
    pub relative: String,
    pub status: String,
    pub linked: bool,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub settings: AppSettings,
    pub branches: Vec<String>,
    pub remote_branches: Vec<String>,
    pub environments: Vec<EnvironmentView>,
    pub notice: Notice,
    pub force_stop: Option<PathBuf>,
    pub busy: bool,
    pub revision: u64,
}

pub enum WorkspaceCommand {
    Prepare(PathBuf),
    ConfirmPreparation(PathBuf, String),
    RejectPreparation(PathBuf),
    FetchDependencies,
    Refresh,
    Save(Box<AppSettings>),
    Create(CreateRequest),
    Launch(PathBuf, String),
    Run(PathBuf, String),
    Stop(PathBuf),
    ForceStop(PathBuf),
    DismissStop,
    Remove(PathBuf),
    ForceRemove(PathBuf),
    LinkDirectory(PathBuf, String),
    LinkFile(PathBuf, String, bool),
    InitializeSubmodules(PathBuf),
}

pub struct WorkspaceClient {
    pub commands: Sender<WorkspaceCommand>,
    pub updates: Receiver<Snapshot>,
}

impl WorkspaceClient {
    pub fn start(settings_path: Option<PathBuf>) -> Self {
        let (commands, requests) = mpsc::channel();
        let (updates, snapshots) = mpsc::channel();
        std::thread::spawn(move || {
            let mut workspace = Workspace::new(settings_path);
            workspace.preparation_updates = Some(updates.clone());
            let mut revision = 0;
            if updates.send(workspace.snapshot(false, revision)).is_err() {
                return;
            }
            loop {
                match requests.recv_timeout(Duration::from_millis(500)) {
                    Ok(command) => {
                        let _ = updates.send(workspace.snapshot(true, revision));
                        workspace.force_stop = None;
                        match workspace.execute(command) {
                            Ok(()) => {}
                            Err(error) => workspace.error(error),
                        }
                        revision += 1;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                workspace.clean_runtimes();
                if workspace.poll_preparations() {
                    revision += 1;
                }
                if updates.send(workspace.snapshot(false, revision)).is_err() {
                    break;
                }
            }
        });
        Self {
            commands,
            updates: snapshots,
        }
    }
}

struct Workspace {
    preparation_records: HashMap<String, PreparationRecord>,
    preparation_active: std::collections::HashSet<String>,
    preparation_auto_start: HashMap<String, String>,
    preparation_root: PathBuf,
    preparation_tx: Sender<PreparationEvent>,
    preparation_rx: Receiver<PreparationEvent>,
    settings_path: PathBuf,
    action_state_path: PathBuf,
    settings: AppSettings,
    worktrees: Vec<GitWorktree>,
    branches: Vec<String>,
    remote_branches: Vec<String>,
    runtimes: HashMap<String, Vec<RuntimeProcess>>,
    action_states: ActionStateStore,
    git_statuses: HashMap<String, Result<usize, String>>,
    git_status_tx: Sender<(String, Result<usize, String>, SubmoduleState, u64)>,
    git_status_rx: Receiver<(String, Result<usize, String>, SubmoduleState, u64)>,
    submodules: HashMap<String, SubmoduleState>,
    submodule_generation: u64,
    preparation_updates: Option<Sender<Snapshot>>,
    git_scan_in_flight: bool,
    git_scan_requested: bool,
    last_git_scan: Instant,
    notice: Notice,
    force_stop: Option<usize>,
}
struct RuntimeProcess {
    process: ControlledProcess,
    action_run: Option<ActiveActionRun>,
}

struct ActiveActionRun {
    action_id: String,
    action: CommandAction,
    run_id: u64,
    started: Instant,
}

#[derive(Clone, Default)]
pub struct Notice {
    pub text: String,
    pub is_error: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CreateMode {
    New,
    Existing,
}

#[derive(Clone)]
pub struct CreateRequest {
    pub prepare: bool,
    pub mode: CreateMode,
    pub branch: String,
    pub base: String,
    pub path: String,
    pub link_shared_directories: bool,
    pub start_immediately: bool,
    pub open_delphi: bool,
    pub initialize_submodules: bool,
}

impl Workspace {
    fn ensure_not_preparing(&self, path: &Path) -> AnyResult<()> {
        if self.preparation_active.contains(&key(path)) || preparation::busy(path) {
            return Err(
                "This environment is being prepared; wait for preparation to finish".into(),
            );
        }
        Ok(())
    }

    fn start_preparation(
        &mut self,
        path: &Path,
        approval: Option<String>,
        initialize_submodules: bool,
    ) -> AnyResult<()> {
        self.index(path)?;
        self.ensure_not_preparing(path)?;
        if self.runtimes.get(&key(path)).is_some_and(|p| !p.is_empty()) {
            return Err("Stop the environment before preparing it".into());
        }
        if !self
            .settings
            .preparation
            .as_ref()
            .is_some_and(|p| p.enabled)
        {
            return Err("Enable a preparation profile in Settings".into());
        }
        if let Some(token) = &approval
            && !self
                .preparation_records
                .get(&key(path))
                .and_then(|r| r.conflict.as_ref())
                .is_some_and(|c| c.token == *token)
        {
            return Err("This conflict is no longer current; prepare again".into());
        }
        if approval.is_some()
            && self.preparation_records.get(&key(path)).is_some_and(|r| {
                self.settings
                    .preparation
                    .as_ref()
                    .is_none_or(|p| r.profile_hash != preparation::profile_hash(p))
            })
        {
            return Err(
                "The preparation profile changed; prepare again before confirming replacement"
                    .into(),
            );
        }
        let request = PreparationRequest {
            settings: self.settings.clone(),
            worktree: path.to_path_buf(),
            state_root: self.preparation_root.clone(),
            approval,
            initialize_submodules,
        };
        let tx = self.preparation_tx.clone();
        self.preparation_active.insert(key(path));
        let record = self.preparation_records.entry(key(path)).or_default();
        record.status = PreparationStatus::Preparing;
        record.conflict = None;
        std::thread::spawn(move || {
            let path = request.worktree.clone();
            if let Err(error) = preparation::run(request, tx.clone()) {
                let _ = tx.send(PreparationEvent {
                    path,
                    finished: true,
                    validation: false,
                    record: PreparationRecord {
                        status: PreparationStatus::Failed,
                        message: error.to_string(),
                        ..Default::default()
                    },
                });
            }
        });
        self.info("Preparation started");
        Ok(())
    }

    fn poll_preparations(&mut self) -> bool {
        let mut completed = false;
        while let Ok(event) = self.preparation_rx.try_recv() {
            if event.path.as_os_str().is_empty() {
                if event.record.status == PreparationStatus::Failed {
                    self.error(event.record.message);
                } else {
                    self.info(event.record.message);
                }
                completed = true;
                continue;
            }
            let path_key = key(&event.path);
            if event.validation
                && (self.preparation_active.contains(&path_key)
                    || self
                        .preparation_records
                        .get(&path_key)
                        .is_some_and(|r| r.status == PreparationStatus::NeedsConfirmation)
                    || preparation::PreparationRecord::load(&self.preparation_root, &event.path)
                        .is_ok_and(|r| r.run_id != event.record.run_id))
            {
                continue;
            }
            if !event.finished
                && self.preparation_active.contains(&path_key)
                && event.record.status != PreparationStatus::Preparing
            {
                continue;
            }
            if event.finished {
                self.preparation_active.remove(&path_key);
                self.submodule_generation += 1;
                self.submodules.remove(&path_key);
                self.schedule_git_scan();
                completed = true;
                if event.record.status == PreparationStatus::Failed {
                    self.error(&event.record.message);
                } else {
                    self.info(format!(
                        "Preparation {:?}: {}",
                        event.record.status,
                        event.path.display()
                    ));
                }
            }
            let ready = event.finished && event.record.status.ready();
            let failed = event.finished && event.record.status == PreparationStatus::Failed;
            self.preparation_records
                .insert(path_key.clone(), event.record);
            if failed {
                self.preparation_auto_start.remove(&path_key);
            }
            if ready && let Some(name) = self.preparation_auto_start.remove(&path_key) {
                let result = self
                    .index(&event.path)
                    .and_then(|index| self.launch_named(index, &name, None));
                if let Err(error) = result {
                    self.error(error);
                }
            }
        }
        completed
    }

    fn index(&self, path: &Path) -> AnyResult<usize> {
        self.worktrees
            .iter()
            .position(|worktree| same_path(&worktree.path, path))
            .ok_or_else(|| "Environment no longer exists".into())
    }

    fn execute(&mut self, command: WorkspaceCommand) -> AnyResult<()> {
        match command {
            WorkspaceCommand::Prepare(path) => {
                self.preparation_auto_start.remove(&key(&path));
                self.start_preparation(&path, None, self.settings.initialize_submodules)
            }
            WorkspaceCommand::ConfirmPreparation(path, token) => {
                self.start_preparation(&path, Some(token), self.settings.initialize_submodules)
            }
            WorkspaceCommand::RejectPreparation(path) => {
                self.ensure_not_preparing(&path)?;
                let mut record = self
                    .preparation_records
                    .get(&key(&path))
                    .cloned()
                    .unwrap_or_default();
                record.status = PreparationStatus::NotPrepared;
                record.conflict = None;
                record.message = "Replacement declined; existing content was preserved".into();
                record.save(&self.preparation_root, &path)?;
                self.preparation_records.insert(key(&path), record);
                self.preparation_auto_start.remove(&key(&path));
                Ok(())
            }
            WorkspaceCommand::FetchDependencies => {
                let settings = self.settings.clone();
                let tx = self.preparation_tx.clone();
                std::thread::spawn(move || {
                    let result = preparation::fetch(&settings);
                    let _ = tx.send(PreparationEvent {
                        path: PathBuf::new(),
                        finished: true,
                        validation: false,
                        record: PreparationRecord {
                            status: if result.is_ok() {
                                PreparationStatus::Ready
                            } else {
                                PreparationStatus::Failed
                            },
                            message: result
                                .err()
                                .map(|e| e.to_string())
                                .unwrap_or_else(|| "Dependency tags fetched".into()),
                            ..Default::default()
                        },
                    });
                });
                self.info("Fetching dependency tags…");
                Ok(())
            }
            WorkspaceCommand::Refresh => self.refresh(),
            WorkspaceCommand::Save(settings) => self.save_settings(*settings),
            WorkspaceCommand::Create(request) => self.create_environment(request),
            WorkspaceCommand::Launch(path, name) => {
                self.launch_named(self.index(&path)?, &name, None)
            }
            WorkspaceCommand::Run(path, id) => self.launch_action(self.index(&path)?, &id),
            WorkspaceCommand::Stop(path) => self.request_stop(self.index(&path)?),
            WorkspaceCommand::ForceStop(path) => self.force_stop(self.index(&path)?),
            WorkspaceCommand::DismissStop => {
                self.force_stop = None;
                self.info("Stop canceled");
                Ok(())
            }
            WorkspaceCommand::Remove(path) => self.remove(self.index(&path)?),
            WorkspaceCommand::ForceRemove(path) => self.force_remove(self.index(&path)?),
            WorkspaceCommand::LinkDirectory(path, relative) => {
                self.ensure_not_preparing(&path)?;
                self.index(&path)?;
                self.git().protect_submodules(
                    &self.settings.repository_path,
                    &path,
                    std::slice::from_ref(&relative),
                )?;
                create_shared_directory_junctions(
                    &self.settings.repository_path,
                    &path,
                    &[relative],
                )?;
                self.info("Shared directory linked");
                Ok(())
            }
            WorkspaceCommand::LinkFile(path, relative, replace) => {
                self.ensure_not_preparing(&path)?;
                self.index(&path)?;
                self.git().protect_submodules(
                    &self.settings.repository_path,
                    &path,
                    std::slice::from_ref(&relative),
                )?;
                if replace {
                    let source = self.settings.repository_path.join(&relative);
                    let destination = path.join(&relative);
                    if destination.is_file() && !shared_file_contents_match(&source, &destination)?
                    {
                        logging::write(
                            "Warning",
                            "SharedPaths",
                            format!(
                                "Replacing divergent worktree file after confirmation: {}",
                                destination.display()
                            ),
                        );
                    }
                    relink_shared_file_hardlink(&self.settings.repository_path, &path, &relative)?;
                } else {
                    create_shared_file_hardlinks(
                        &self.settings.repository_path,
                        &path,
                        &[relative],
                    )?;
                }
                self.info("Shared file linked");
                Ok(())
            }
            WorkspaceCommand::InitializeSubmodules(path) => {
                self.ensure_not_preparing(&path)?;
                self.index(&path)?;
                if self
                    .runtimes
                    .get(&key(&path))
                    .is_some_and(|processes| !processes.is_empty())
                {
                    return Err("Stop the environment before updating submodules".into());
                }
                self.prepare_submodules(&path)?;
                self.info("Submodules initialized; environment is Ready");
                Ok(())
            }
        }
    }

    fn snapshot(&self, busy: bool, revision: u64) -> Snapshot {
        Snapshot {
            settings: self.settings.clone(),
            branches: self.branches.clone(),
            remote_branches: self.remote_branches.clone(),
            environments: self
                .worktrees
                .iter()
                .enumerate()
                .map(|(index, worktree)| {
                    let worktree_key = key(&worktree.path);
                    EnvironmentView {
                        preparation: self
                            .preparation_records
                            .get(&worktree_key)
                            .cloned()
                            .unwrap_or_default(),
                        path: worktree.path.clone(),
                        submodules: self.submodules.get(&worktree_key).cloned().unwrap_or_else(
                            || {
                                if worktree.path.join(".gitmodules").is_file() {
                                    SubmoduleState::Checking
                                } else {
                                    SubmoduleState::Absent
                                }
                            },
                        ),
                        branch: worktree.branch_name().unwrap_or("Detached HEAD").to_owned(),
                        primary: index == 0,
                        processes: self.process_count(worktree),
                        builds: self.runtimes.get(&worktree_key).map_or(0, |runtimes| {
                            runtimes
                                .iter()
                                .filter(|runtime| {
                                    runtime.action_run.as_ref().is_some_and(|run| {
                                        run.action.kind == CommandActionKind::Build
                                    })
                                })
                                .count()
                        }),
                        git: self.git_statuses.get(&worktree_key).cloned(),
                        shared: shared_path_counts(
                            &self.settings.repository_path,
                            &worktree.path,
                            &self.settings.shared_directories,
                            &self.settings.shared_files,
                        ),
                        latest_build: self
                            .action_states
                            .latest_build(&worktree_key, &self.settings.actions)
                            .cloned(),
                        results: self
                            .action_states
                            .actions_for(&worktree_key)
                            .cloned()
                            .unwrap_or_default(),
                        shared_paths: self
                            .settings
                            .shared_directories
                            .iter()
                            .map(|relative| (false, relative))
                            .chain(
                                self.settings
                                    .shared_files
                                    .iter()
                                    .map(|relative| (true, relative)),
                            )
                            .map(|(file, relative)| {
                                let source = self.settings.repository_path.join(relative);
                                let linked = if file {
                                    has_shared_file_hardlinks(
                                        &self.settings.repository_path,
                                        &worktree.path,
                                        std::slice::from_ref(relative),
                                    )
                                } else {
                                    has_shared_directory_junctions(
                                        &worktree.path,
                                        std::slice::from_ref(relative),
                                    )
                                };
                                let status = if !source.exists() {
                                    "Missing in primary"
                                } else if linked {
                                    "Linked"
                                } else if worktree.path.join(relative).exists() {
                                    "Existing worktree copy"
                                } else {
                                    "Not linked"
                                };
                                SharedPathView {
                                    file,
                                    relative: relative.clone(),
                                    status: status.to_owned(),
                                    linked,
                                }
                            })
                            .collect(),
                    }
                })
                .collect(),
            notice: self.notice.clone(),
            busy,
            revision,
            force_stop: self.force_stop.and_then(|index| {
                self.worktrees
                    .get(index)
                    .map(|worktree| worktree.path.clone())
            }),
        }
    }
    fn new(settings_path: Option<PathBuf>) -> Self {
        let settings_path = settings_path.unwrap_or_else(|| {
            settings::default_path().unwrap_or_else(|_| PathBuf::from("settings.json"))
        });
        let action_state_path = settings_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("action-results.json");
        let mut settings = settings::load(&settings_path).unwrap_or_default();
        apply_runtime_defaults(&mut settings);
        let needs_settings = settings.repository_path.as_os_str().is_empty();
        let (git_status_tx, git_status_rx) = mpsc::channel();
        let (preparation_tx, preparation_rx) = mpsc::channel();
        let preparation_root = settings_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("Preparation");
        let mut action_states = match ActionStateStore::load(&action_state_path) {
            Ok(states) => states,
            Err(error) => {
                logging::write("Error", "ActionState", error.to_string());
                ActionStateStore::default()
            }
        };
        let previous = std::mem::take(&mut action_states.worktrees);
        for (path, results) in previous {
            let normalized = action_states
                .worktrees
                .entry(key(Path::new(&path)))
                .or_default();
            for (id, result) in results {
                if normalized
                    .get(&id)
                    .is_none_or(|existing| existing.started_at_ms <= result.started_at_ms)
                {
                    normalized.insert(id, result);
                }
            }
        }
        if let Err(error) = action_states.save(&action_state_path) {
            logging::write("Error", "ActionState", error.to_string());
        }
        let mut app = Self {
            preparation_records: HashMap::new(),
            preparation_active: Default::default(),
            preparation_auto_start: HashMap::new(),
            preparation_root,
            preparation_tx,
            preparation_rx,
            settings_path,
            action_state_path,
            settings,
            worktrees: Vec::new(),
            branches: Vec::new(),
            remote_branches: Vec::new(),
            runtimes: HashMap::new(),
            action_states,
            git_statuses: HashMap::new(),
            git_status_tx,
            git_status_rx,
            submodules: HashMap::new(),
            submodule_generation: 0,
            preparation_updates: None,
            git_scan_in_flight: false,
            git_scan_requested: false,
            last_git_scan: Instant::now() - Duration::from_secs(10),
            notice: Notice::default(),
            force_stop: None,
        };
        if needs_settings {
            app.info("Choose a repository to get started");
        } else if let Err(error) = app.refresh() {
            app.error(error);
        }
        for worktree in &app.worktrees {
            if let Some(record) = app.preparation_records.get_mut(&key(&worktree.path))
                && record.status == PreparationStatus::NeedsConfirmation
                && !preparation::busy(&worktree.path)
            {
                record.status = PreparationStatus::Unknown;
                record.conflict = None;
                record.message = "Preparation was interrupted; prepare again".into();
                if let Err(error) = record.save(&app.preparation_root, &worktree.path) {
                    logging::write("Error", "Preparation", error.to_string());
                }
            }
        }
        app
    }

    fn refresh(&mut self) -> AnyResult<()> {
        self.clean_runtimes();
        if self.settings.repository_path.as_os_str().is_empty() {
            self.worktrees.clear();
            self.branches.clear();
            self.remote_branches.clear();
            return Ok(());
        }
        let git = self.git();
        let version = git.version()?;
        let root = git.repository_root()?;
        let branches = git.local_branches()?;
        self.remote_branches = git.remote_branches()?;
        self.worktrees = git.worktrees()?;
        for worktree in &self.worktrees {
            if !self.preparation_active.contains(&key(&worktree.path)) {
                match preparation::inspect(&self.settings, &worktree.path, &self.preparation_root) {
                    Ok(record) => {
                        self.preparation_records.insert(key(&worktree.path), record);
                    }
                    Err(error) => {
                        self.preparation_records.insert(
                            key(&worktree.path),
                            PreparationRecord {
                                status: PreparationStatus::Unknown,
                                message: error.to_string(),
                                ..Default::default()
                            },
                        );
                    }
                }
            }
        }
        self.submodules.retain(|path, _| {
            self.worktrees
                .iter()
                .any(|worktree| key(&worktree.path) == *path)
        });
        self.branches = branches.iter().map(|branch| branch.name.clone()).collect();
        let keys = self
            .worktrees
            .iter()
            .map(|worktree| key(&worktree.path))
            .collect::<Vec<_>>();
        if self.action_states.prune(&keys) {
            self.save_action_states();
        }
        self.schedule_git_scan();
        self.info(format!(
            "{version}  ·  {} branches  ·  {} worktrees  ·  {}",
            branches.len(),
            self.worktrees.len(),
            root.display()
        ));
        Ok(())
    }

    fn schedule_git_scan(&mut self) {
        if self.git_scan_in_flight {
            self.git_scan_requested = true;
            return;
        }
        if self.worktrees.is_empty() {
            return;
        }
        self.git_scan_requested = false;
        let settings = self.settings.clone();
        let worktrees = self
            .worktrees
            .iter()
            .map(|worktree| worktree.path.clone())
            .collect::<Vec<_>>();
        let sender = self.git_status_tx.clone();
        let generation = self.submodule_generation;
        let preparation_tx = self.preparation_tx.clone();
        let preparation_root = self.preparation_root.clone();
        self.git_scan_in_flight = true;
        self.last_git_scan = Instant::now();
        std::thread::spawn(move || {
            let git = GitRunner::new(&settings.git_executable, &settings.repository_path);
            for path in worktrees {
                if let Ok(record) = preparation::inspect(&settings, &path, &preparation_root) {
                    let _ = preparation_tx.send(PreparationEvent {
                        path: path.clone(),
                        record,
                        finished: false,
                        validation: true,
                    });
                }
                let result = git.change_count(&path).map_err(|error| error.to_string());
                let submodules = git.submodule_state(&path).unwrap_or_else(|error| {
                    logging::write(
                        "Error",
                        "Submodules",
                        format!("{}: {error}", path.display()),
                    );
                    SubmoduleState::Error(error.to_string())
                });
                if sender
                    .send((key(&path), result, submodules, generation))
                    .is_err()
                {
                    break;
                }
            }
            let _ = sender.send((String::new(), Ok(0), SubmoduleState::Absent, generation));
        });
    }

    fn git(&self) -> GitRunner {
        GitRunner::new(
            &self.settings.git_executable,
            &self.settings.repository_path,
        )
    }

    fn create_environment(&mut self, form: CreateRequest) -> AnyResult<()> {
        let branch = form.branch.trim();
        if branch.is_empty() || branch == "fix/" {
            return Err("Branch is required".into());
        }
        let path = if form.path.trim().is_empty() {
            default_worktree_path(&self.settings.worktrees_root, branch)?
        } else {
            PathBuf::from(form.path.trim())
        };
        if form.link_shared_directories {
            if self.settings.shared_directories.is_empty() && self.settings.shared_files.is_empty()
            {
                return Err("Add at least one shared directory or file in Settings".into());
            }
            validate_shared_directories(
                &self.settings.repository_path,
                &self.settings.shared_directories,
            )?;
            validate_shared_files(&self.settings.repository_path, &self.settings.shared_files)?;
        }
        let service = WorktreeService::new(self.git());
        match form.mode {
            CreateMode::New => service.create_new(branch, form.base.trim(), &path)?,
            CreateMode::Existing => service.create_existing(branch, &path)?,
        };
        // A directory reused for a newly created worktree must not inherit a
        // previous incarnation's Ready status, even at the same branch commit.
        let previous = PreparationRecord::load(&self.preparation_root, &path)?;
        let fresh = PreparationRecord {
            backups: previous.backups,
            ..Default::default()
        };
        fresh.save(&self.preparation_root, &path)?;
        self.preparation_records.insert(key(&path), fresh);
        self.refresh()?;
        if form.link_shared_directories {
            let shared = self
                .settings
                .shared_directories
                .iter()
                .chain(&self.settings.shared_files)
                .cloned()
                .collect::<Vec<_>>();
            if let Err(error) =
                self.git()
                    .protect_submodules(&self.settings.repository_path, &path, &shared)
            {
                self.submodules
                    .insert(key(&path), SubmoduleState::Error(error.to_string()));
                return Err(error.into());
            }
        }
        let configured_preparation = self
            .settings
            .preparation
            .as_ref()
            .is_some_and(|p| p.enabled);
        if form.initialize_submodules && !(configured_preparation && form.prepare) {
            self.prepare_submodules(&path)?;
        } else {
            let state = self.git().submodule_state(&path)?;
            self.submodules.insert(key(&path), state);
        }
        let link_error = if form.link_shared_directories {
            let linked_directories = create_shared_directory_junctions(
                &self.settings.repository_path,
                &path,
                &self.settings.shared_directories,
            );
            match linked_directories {
                Ok(directories) => create_shared_file_hardlinks(
                    &self.settings.repository_path,
                    &path,
                    &self.settings.shared_files,
                )
                .err()
                .map(|error| {
                    let created_directories = directories
                        .iter()
                        .filter_map(|link| link.strip_prefix(&path).ok())
                        .map(|relative| relative.to_string_lossy().into_owned())
                        .collect::<Vec<_>>();
                    let _ = remove_shared_directory_junctions(&path, &created_directories);
                    error.to_string()
                }),
                Err(error) => Some(error.to_string()),
            }
        } else {
            None
        };
        self.refresh()?;
        let index = self
            .worktrees
            .iter()
            .position(|worktree| same_path(&worktree.path, &path));
        if configured_preparation && form.prepare {
            if let Some(error) = link_error {
                return Err(format!("Environment created but shared paths failed: {error}").into());
            }
            if form.start_immediately {
                let profile = if form.open_delphi
                    && self
                        .settings
                        .application("Delphi")
                        .is_some_and(|p| !p.executable_path.as_os_str().is_empty())
                {
                    "Delphi"
                } else {
                    "Terminal"
                };
                self.preparation_auto_start
                    .insert(key(&path), profile.into());
            }
            return self.start_preparation(&path, None, form.initialize_submodules);
        }
        if form.start_immediately
            && !configured_preparation
            && self
                .submodules
                .get(&key(&path))
                .is_some_and(SubmoduleState::is_ready)
        {
            let profile = if form.open_delphi
                && self
                    .settings
                    .application("Delphi")
                    .is_some_and(|profile| !profile.executable_path.as_os_str().is_empty())
            {
                "Delphi"
            } else {
                "Terminal"
            };
            if let Some(index) = index {
                self.launch_named(index, profile, None)?;
            }
        };
        if let Some(error) = link_error {
            self.error(format!(
                "Environment {branch} was created, but shared paths could not be linked: {error}"
            ));
        } else if form.link_shared_directories {
            self.info(format!(
                "Environment {branch} created with shared dependencies"
            ));
        } else {
            self.info(format!(
                "Environment {branch} created{}",
                if self
                    .submodules
                    .get(&key(&path))
                    .is_some_and(SubmoduleState::is_ready)
                {
                    " · Ready"
                } else {
                    " · submodules require initialization"
                }
            ));
        }
        Ok(())
    }

    fn save_settings(&mut self, updated: AppSettings) -> AnyResult<()> {
        settings::save(&self.settings_path, &updated)?;
        self.settings = updated;
        apply_runtime_defaults(&mut self.settings);
        self.refresh()?;
        self.info("Settings saved");
        Ok(())
    }

    fn prepare_submodules(&mut self, path: &Path) -> AnyResult<()> {
        if !path.join(".gitmodules").is_file() {
            self.submodules.insert(key(path), SubmoduleState::Absent);
            return Ok(());
        }
        self.submodule_generation += 1;
        self.submodules
            .insert(key(path), SubmoduleState::Initializing);
        logging::write(
            "Information",
            "Submodules",
            format!("Preparing {}: initializing submodules", path.display()),
        );
        self.info(format!(
            "Preparing {}: initializing submodules",
            path.display()
        ));
        if let Some(updates) = &self.preparation_updates {
            let _ = updates.send(self.snapshot(true, 0));
        }
        let started = Instant::now();
        match self.git().initialize_submodules(path) {
            Ok(state) => {
                self.submodules.insert(key(path), state);
                logging::write(
                    "Information",
                    "Submodules",
                    format!(
                        "Preparation completed for {} in {:?}",
                        path.display(),
                        started.elapsed()
                    ),
                );
                Ok(())
            }
            Err(error) => {
                let message = format!(
                    "Environment {} exists but submodule initialization failed: {error}",
                    path.display()
                );
                self.submodules
                    .insert(key(path), SubmoduleState::Error(message.clone()));
                Err(message.into())
            }
        }
    }

    fn environment(&self, index: usize) -> AnyResult<DevelopmentEnvironment> {
        let worktree = self
            .worktrees
            .get(index)
            .ok_or("Environment no longer exists")?;
        Ok(DevelopmentEnvironment {
            branch_name: worktree.branch_name().unwrap_or("(detached)").to_owned(),
            worktree_path: worktree.path.clone(),
            is_primary_worktree: index == 0,
            status: if self.is_running(worktree) {
                EnvironmentStatus::Running
            } else {
                EnvironmentStatus::Stopped
            },
            virtual_drive_letter: self.settings.virtual_drive_letter,
        })
    }

    fn launch_named(&mut self, index: usize, name: &str, output: Option<PathBuf>) -> AnyResult<()> {
        let environment = self.environment(index)?;
        self.ensure_not_preparing(&environment.worktree_path)?;
        let mut profile = if matches!(name, "VS Code Client" | "VS Code Server") {
            vs_code_folder_profile(&self.settings, &environment, name)?
        } else {
            self.settings
                .application(name)
                .cloned()
                .ok_or_else(|| format!("Configure {name} executable in Settings"))?
        };
        if profile.executable_path.as_os_str().is_empty() {
            return Err(format!("Configure {name} executable in Settings").into());
        }
        if profile.working_directory.trim().is_empty() {
            profile.working_directory = format!("{}:\\", self.settings.virtual_drive_letter);
        }
        if matches!(name, "VS Code" | "VS Code Client" | "VS Code Server") {
            prepare_vs_code_profile(&mut profile, &environment)?;
        }
        let path_key = key(&environment.worktree_path);
        let process =
            ProcessLauncher::current_executable()?.launch(&environment, &profile, output)?;
        let process_id = process.process_id();
        self.runtimes
            .entry(path_key)
            .or_default()
            .push(RuntimeProcess {
                process,
                action_run: None,
            });
        self.info(format!("Started {name} in process host {process_id}"));
        Ok(())
    }

    fn launch_action(&mut self, index: usize, action_id: &str) -> AnyResult<()> {
        let path = &self.worktrees[index].path;
        self.ensure_not_preparing(path)?;
        if self
            .settings
            .preparation
            .as_ref()
            .is_some_and(|p| p.enabled)
            && !preparation::inspect(&self.settings, path, &self.preparation_root)?
                .status
                .ready()
        {
            return Err("Prepare this environment before running Build/scripts".into());
        }
        if !self.git().submodule_state(path)?.is_ready() {
            return Err("Initialize/update submodules before building this environment".into());
        }
        let action = self
            .settings
            .actions
            .iter()
            .find(|action| action.id == action_id)
            .cloned()
            .ok_or("Configured action no longer exists")?;
        let environment = self.environment(index)?;
        let profile = action_profile(
            &action,
            self.settings.virtual_drive_letter,
            &environment.worktree_path,
        )?;
        let log = logging::action_log_path(&action.name)?;
        let process = ProcessLauncher::current_executable()?.launch(
            &environment,
            &profile,
            Some(log.clone()),
        )?;
        let run_id = next_action_run_id();
        let started_at_ms = unix_time_ms();
        let worktree_key = key(&environment.worktree_path);
        self.action_states.record_running(
            &worktree_key,
            &action,
            run_id,
            started_at_ms,
            log.clone(),
        );
        self.save_action_states();
        self.runtimes
            .entry(worktree_key)
            .or_default()
            .push(RuntimeProcess {
                process,
                action_run: Some(ActiveActionRun {
                    action_id: action.id.clone(),
                    action: action.clone(),
                    run_id,
                    started: Instant::now(),
                }),
            });
        self.info(format!("{} started · {}", action.name, log.display()));
        Ok(())
    }

    fn request_stop(&mut self, index: usize) -> AnyResult<()> {
        let worktree = self
            .worktrees
            .get(index)
            .ok_or("Environment no longer exists")?;
        let runtime_key = key(&worktree.path);
        let Some(processes) = self.runtimes.get(&runtime_key) else {
            self.info("Environment is already stopped");
            return Ok(());
        };
        let mut remains = false;
        for process in processes {
            remains |= !process.process.request_stop(Duration::from_secs(3))?;
        }
        if remains {
            self.force_stop = Some(index);
        } else {
            self.clean_runtimes();
            self.info("Environment stopped");
        }
        Ok(())
    }

    fn force_stop(&mut self, index: usize) -> AnyResult<()> {
        let worktree = self
            .worktrees
            .get(index)
            .ok_or("Environment no longer exists")?;
        if let Some(processes) = self.runtimes.get(&key(&worktree.path)) {
            for process in processes {
                process.process.force_stop()?;
            }
        }
        self.clean_runtimes();
        self.info("Environment force-stopped");
        Ok(())
    }

    fn force_remove(&mut self, index: usize) -> AnyResult<()> {
        let worktree = self
            .worktrees
            .get(index)
            .ok_or("Environment no longer exists")?;
        self.ensure_not_preparing(&worktree.path)?;
        if index == 0 {
            return Err("The primary worktree cannot be removed".into());
        }
        if self.is_running(worktree) {
            return Err("Stop the environment before removing it".into());
        }
        let path = worktree.path.clone();
        WorktreeService::new(self.git()).force_remove(&path)?;
        self.refresh()?;
        self.info(format!(
            "Force removed worktree {}. The branch was kept.",
            path.display()
        ));
        Ok(())
    }

    fn remove(&mut self, index: usize) -> AnyResult<()> {
        self.ensure_not_preparing(&self.worktrees[index].path)?;
        if index == 0 {
            return Err("The primary worktree cannot be removed".into());
        }
        let worktree = self
            .worktrees
            .get(index)
            .ok_or("Environment no longer exists")?;
        if self.is_running(worktree) {
            return Err("Stop the environment before removing it".into());
        }
        let path = worktree.path.clone();
        let git = self.git();
        crate::logging::write(
            "Information",
            "Removal",
            format!("Requested worktree removal: {}", path.display()),
        );
        let removed_directories =
            remove_shared_directory_junctions(&path, &self.settings.shared_directories)?;
        crate::logging::write(
            "Debug",
            "Removal",
            format!(
                "worktree={} detached_shared_junctions={}",
                path.display(),
                removed_directories.len()
            ),
        );
        let restore_directories = || {
            let relative_directories = removed_directories
                .iter()
                .filter_map(|link| link.strip_prefix(&path).ok())
                .map(|relative| relative.to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            if let Err(error) = create_shared_directory_junctions(
                &self.settings.repository_path,
                &path,
                &relative_directories,
            ) {
                crate::logging::write(
                    "Error",
                    "Removal",
                    format!(
                        "worktree={} shared junction restoration failed: {error}",
                        path.display()
                    ),
                );
            }
        };
        match git.run(Some(&path), ["status", "--porcelain"]) {
            Ok(status) if !status.is_empty() => {
                restore_directories();
                return Err(format!(
                    "Worktree {} has modified or untracked files and was not removed: {}",
                    path.display(),
                    crate::logging::diagnostic_preview(&status)
                )
                .into());
            }
            Err(error) => {
                restore_directories();
                return Err(error.into());
            }
            Ok(_) => {}
        }
        let removed_files = match remove_shared_file_hardlinks(
            &self.settings.repository_path,
            &path,
            &self.settings.shared_files,
        ) {
            Ok(files) => files,
            Err(error) => {
                restore_directories();
                return Err(error.into());
            }
        };
        let restore_links = || {
            restore_directories();
            let relative_files = removed_files
                .iter()
                .filter_map(|link| link.strip_prefix(&path).ok())
                .map(|relative| relative.to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            if let Err(error) =
                create_shared_file_hardlinks(&self.settings.repository_path, &path, &relative_files)
            {
                crate::logging::write(
                    "Error",
                    "Removal",
                    format!(
                        "worktree={} shared hardlink restoration failed: {error}",
                        path.display()
                    ),
                );
            }
        };
        let bundles = match WorktreeService::new(git).remove(&path) {
            Ok(bundles) => bundles,
            Err(error) => {
                restore_links();
                return Err(error.into());
            }
        };
        crate::logging::write(
            "Information",
            "Removal",
            format!(
                "Git removed worktree={}; recovery_bundles={}; branch retained",
                path.display(),
                bundles.len()
            ),
        );
        self.refresh()?;
        let mut message = format!("Removed worktree {}. The branch was kept.", path.display());
        if let Some(bundle) = bundles.first() {
            message.push_str(&format!(
                " Submodule recovery bundles: {}",
                bundle.parent().unwrap_or(bundle).display()
            ));
        }
        self.info(message);
        Ok(())
    }

    fn clean_runtimes(&mut self) {
        while let Ok((path, result, submodules, generation)) = self.git_status_rx.try_recv() {
            if path.is_empty() {
                self.git_scan_in_flight = false;
                if self.git_scan_requested {
                    self.schedule_git_scan();
                }
            } else {
                self.git_statuses.insert(path.clone(), result);
                if generation == self.submodule_generation
                    && !(matches!(self.submodules.get(&path), Some(SubmoduleState::Error(_)))
                        && !submodules.is_ready())
                {
                    self.submodules.insert(path, submodules);
                }
            }
        }
        if self.last_git_scan.elapsed() >= Duration::from_secs(10) {
            self.schedule_git_scan();
        }
        let mut completed = Vec::new();
        for (worktree, processes) in &mut self.runtimes {
            processes.retain(|runtime| match runtime.process.has_exited() {
                Ok(false) => true,
                Ok(true) | Err(_) => {
                    if let Some(run) = &runtime.action_run {
                        let exit_code = runtime.process.wait().unwrap_or(1) as i32;
                        completed.push((
                            worktree.clone(),
                            run.action_id.clone(),
                            run.run_id,
                            exit_code,
                            run.started.elapsed().as_millis() as u64,
                        ));
                    }
                    false
                }
            });
        }
        self.runtimes.retain(|_, processes| !processes.is_empty());
        for (worktree, action_id, run_id, exit_code, duration_ms) in completed {
            self.action_states.record_finished(
                &worktree,
                &action_id,
                run_id,
                exit_code,
                duration_ms,
            );
            self.save_action_states();
        }
    }

    fn is_running(&self, worktree: &GitWorktree) -> bool {
        self.runtimes
            .get(&key(&worktree.path))
            .is_some_and(|items| !items.is_empty())
    }

    fn save_action_states(&self) {
        if let Err(error) = self.action_states.save(&self.action_state_path) {
            logging::write("Error", "ActionState", error.to_string());
        }
    }

    fn process_count(&self, worktree: &GitWorktree) -> usize {
        self.runtimes.get(&key(&worktree.path)).map_or(0, Vec::len)
    }

    fn info(&mut self, text: impl Into<String>) {
        self.notice = Notice {
            text: text.into(),
            is_error: false,
        };
    }

    fn error(&mut self, error: impl std::fmt::Display) {
        let text = error.to_string();
        logging::write("Error", "UI", &text);
        self.notice = Notice {
            text,
            is_error: true,
        };
    }
}
fn shared_path_counts(
    primary: &Path,
    worktree: &Path,
    directories: &[String],
    files: &[String],
) -> (usize, usize, usize) {
    let total = directories.len() + files.len();
    if same_path(primary, worktree) {
        return (total, total, 0);
    }
    let linked_directories = directories
        .iter()
        .filter(|path| has_shared_directory_junctions(worktree, &[(*path).clone()]))
        .count();
    let linked_files = files
        .iter()
        .filter(|path| has_shared_file_hardlinks(primary, worktree, &[(*path).clone()]))
        .count();
    let linked = linked_directories + linked_files;
    (linked, total, total - linked)
}

pub(crate) fn action_profile(
    action: &CommandAction,
    drive_letter: char,
    worktree: &Path,
) -> AnyResult<ApplicationProfile> {
    let drive_root = format!("{}:\\", drive_letter.to_ascii_uppercase());
    if let Some(script) = &action.npm_script {
        if !actions::worktree_has_npm_script(worktree, script)? {
            return Err(format!(
                "npm script '{script}' is not available: {} is missing or does not define it",
                worktree.join("Client/package.json").display()
            )
            .into());
        }
        return Ok(ApplicationProfile {
            name: action.name.clone(),
            executable_path: cmd_executable_path(),
            arguments: format!("/d /s /c \"npm.cmd run {script}\""),
            working_directory: format!("{drive_root}Client"),
        });
    }
    if action.command.trim().is_empty() {
        return Err(format!("Configure command for '{}' in Settings", action.name).into());
    }
    let command = PathBuf::from(&action.command);
    let extension = command
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    let working_directory = if action.working_directory.trim().is_empty() {
        drive_root
    } else {
        action.working_directory.clone()
    };
    if extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat") {
        Ok(ApplicationProfile {
            name: action.name.clone(),
            executable_path: cmd_executable_path(),
            arguments: format!(
                "/d /s /c \"{} {}\"",
                quote_argument(&command).to_string_lossy(),
                action.arguments
            ),
            working_directory,
        })
    } else {
        Ok(ApplicationProfile {
            name: action.name.clone(),
            executable_path: command,
            arguments: action.arguments.clone(),
            working_directory,
        })
    }
}

fn cmd_executable_path() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32")
        .join("cmd.exe")
}

pub fn action_result_text(result: &ActionRunResult) -> String {
    match result.status {
        ActionRunStatus::Running => "Running".to_owned(),
        ActionRunStatus::Unknown => "Unknown (interrupted)".to_owned(),
        ActionRunStatus::Succeeded => format!(
            "Succeeded · {}",
            format_duration(result.duration_ms.unwrap_or_default())
        ),
        ActionRunStatus::Failed => format!(
            "Failed · exit {} · {}",
            result.exit_code.unwrap_or(-1),
            format_duration(result.duration_ms.unwrap_or_default())
        ),
    }
}

fn format_duration(milliseconds: u64) -> String {
    if milliseconds < 1_000 {
        format!("{milliseconds} ms")
    } else {
        format!("{:.1} s", milliseconds as f64 / 1_000.0)
    }
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn next_action_run_id() -> u64 {
    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    unix_time_ms().wrapping_shl(16) ^ NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

pub fn new_action_id() -> String {
    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    format!(
        "action-{}-{}",
        unix_time_ms(),
        NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

fn prepare_vs_code_profile(
    profile: &mut ApplicationProfile,
    environment: &DevelopmentEnvironment,
) -> AnyResult<()> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not defined")?;
    let mut user_data = PathBuf::from(local)
        .join("ParallelDev")
        .join("VSCode")
        .join(safe_directory_name(&environment.branch_name));
    if profile.name != "VS Code" {
        user_data = user_data.join(safe_directory_name(&profile.name));
    }
    std::fs::create_dir_all(&user_data)?;
    let insiders = profile
        .executable_path
        .to_string_lossy()
        .to_lowercase()
        .contains("insiders");
    if let Some(roaming) = std::env::var_os("APPDATA") {
        let source = PathBuf::from(roaming)
            .join(if insiders { "Code - Insiders" } else { "Code" })
            .join("User");
        crate::editor_profile::seed(&source, &user_data.join("User"))?;
        logging::write(
            "Debug",
            "VSCode",
            format!(
                "Preferences source={} isolated_profile={} model_config_present={}; existing files kept",
                source.display(),
                user_data.display(),
                source.join("chatLanguageModels.json").is_file()
            ),
        );
    }
    let extensions = std::env::var_os("USERPROFILE")
        .map(|home| {
            PathBuf::from(home)
                .join(if insiders {
                    ".vscode-insiders"
                } else {
                    ".vscode"
                })
                .join("extensions")
        })
        .filter(|path| path.is_dir());
    let extensions_argument = extensions
        .map(|path| {
            format!(
                " --extensions-dir {}",
                quote_argument(&path).to_string_lossy()
            )
        })
        .unwrap_or_default();
    let target = if profile.arguments.trim().is_empty() {
        format!("{}:\\", environment.virtual_drive_letter)
    } else {
        profile.arguments.clone()
    };
    profile.arguments = format!(
        "--new-window --user-data-dir {}{} {}",
        quote_argument(&user_data).to_string_lossy(),
        extensions_argument,
        target
    );
    Ok(())
}

fn vs_code_folder_profile(
    settings: &AppSettings,
    environment: &DevelopmentEnvironment,
    name: &str,
) -> AnyResult<ApplicationProfile> {
    let configured = match name {
        "VS Code Client" => &settings.vs_code_client_directory,
        "VS Code Server" => &settings.vs_code_server_directory,
        _ => return Err("Unknown VS Code folder target".into()),
    };
    let relative = crate::settings::editor_relative_directory(configured)?;
    if !environment.worktree_path.join(&relative).is_dir() {
        return Err(format!(
            "Folder {} is missing in worktree {}",
            relative.display(),
            environment.worktree_path.display()
        )
        .into());
    }
    let mut profile = settings
        .application("VS Code")
        .cloned()
        .ok_or("Configure VS Code / Insiders executable in Settings")?;
    let target = PathBuf::from(format!("{}:\\", environment.virtual_drive_letter)).join(relative);
    profile.name = name.to_owned();
    profile.arguments = quote_argument(&target).to_string_lossy().into_owned();
    profile.working_directory = target.to_string_lossy().into_owned();
    Ok(profile)
}

fn apply_runtime_defaults(settings: &mut AppSettings) {
    if !settings.repository_path.as_os_str().is_empty()
        && settings.worktrees_root.as_os_str().is_empty()
    {
        settings.worktrees_root =
            PathBuf::from(format!("{}.worktrees", settings.repository_path.display()));
    }
    if settings.application("Terminal").is_none() {
        settings.set_application(ApplicationProfile {
            name: "Terminal".into(),
            executable_path: PathBuf::from("cmd.exe"),
            arguments: String::new(),
            working_directory: format!("{}:\\", settings.virtual_drive_letter),
        });
    }
    if settings.application("VS Code").is_none()
        && let Some(executable_path) = discover_vs_code()
    {
        settings.set_application(ApplicationProfile {
            name: "VS Code".into(),
            executable_path,
            arguments: format!("{}:\\", settings.virtual_drive_letter),
            working_directory: format!("{}:\\", settings.virtual_drive_letter),
        });
    }
}

fn discover_vs_code() -> Option<PathBuf> {
    let roots = [
        std::env::var_os("LOCALAPPDATA").map(|path| PathBuf::from(path).join("Programs")),
        std::env::var_os("ProgramFiles").map(PathBuf::from),
        std::env::var_os("ProgramFiles(x86)").map(PathBuf::from),
    ];
    for (directory, executable) in [
        ("Microsoft VS Code", "Code.exe"),
        ("Microsoft VS Code Insiders", "Code - Insiders.exe"),
    ] {
        for root in roots.iter().flatten() {
            let candidate = root.join(directory).join(executable);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

pub fn shell_open(path: &Path) -> AnyResult<()> {
    let verb = wide("open");
    let file = wide(path);
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if result <= 32 {
        Err(format!(
            "Could not open {} (ShellExecute error {result})",
            path.display()
        )
        .into())
    } else {
        Ok(())
    }
}

fn safe_directory_name(value: &str) -> String {
    let value: String = value
        .chars()
        .map(|character| match character {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '-',
            _ => character,
        })
        .collect();
    let value = value.trim_matches([' ', '.', '-']);
    if value.is_empty() {
        "environment"
    } else {
        value
    }
    .to_owned()
}

fn key(path: &Path) -> String {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    absolute
        .to_string_lossy()
        .replace('/', "\\")
        .trim_start_matches(r"\\?\")
        .trim_end_matches('\\')
        .to_lowercase()
}
fn same_path(left: &Path, right: &Path) -> bool {
    key(left) == key(right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempWorktree(PathBuf);

    impl TempWorktree {
        fn new() -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "ParallelDev-Action-Profile-{}-{id}",
                std::process::id()
            ));
            std::fs::create_dir_all(path.join("Client")).unwrap();
            Self(path)
        }
    }

    impl Drop for TempWorktree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn vs_code_opens_client_server_in_separate_profiles_and_checks_each_worktree() {
        let worktree = TempWorktree::new();
        std::fs::create_dir_all(worktree.0.join("Server App")).unwrap();
        let mut settings = AppSettings {
            vs_code_server_directory: "./Server App".into(),
            ..AppSettings::default()
        };
        settings.set_application(ApplicationProfile {
            name: "VS Code".into(),
            executable_path: "Code - Insiders.exe".into(),
            arguments: "R:\\".into(),
            working_directory: "R:\\".into(),
        });
        let mut environment = DevelopmentEnvironment {
            branch_name: "fix/editor-folder-test".into(),
            worktree_path: worktree.0.clone(),
            is_primary_worktree: false,
            status: EnvironmentStatus::Stopped,
            virtual_drive_letter: 'R',
        };
        let mut client = vs_code_folder_profile(&settings, &environment, "VS Code Client").unwrap();
        let mut server = vs_code_folder_profile(&settings, &environment, "VS Code Server").unwrap();
        assert_eq!(client.working_directory, r"R:\Client");
        assert_eq!(server.working_directory, r"R:\Server App");
        assert_eq!(server.arguments, "\"R:\\Server App\"");
        assert_eq!(
            client.executable_path,
            settings.application("VS Code").unwrap().executable_path
        );
        prepare_vs_code_profile(&mut client, &environment).unwrap();
        prepare_vs_code_profile(&mut server, &environment).unwrap();
        assert!(client.arguments.contains("--new-window --user-data-dir"));
        assert!(client.arguments.contains("VS Code Client"));
        assert!(server.arguments.contains("VS Code Server"));
        assert_ne!(client.arguments, server.arguments);
        let other_worktree = TempWorktree::new();
        environment.worktree_path = other_worktree.0.clone();
        assert!(
            vs_code_folder_profile(&settings, &environment, "VS Code Server")
                .unwrap_err()
                .to_string()
                .contains("missing in worktree")
        );
        environment.virtual_drive_letter = 'S';
        assert_eq!(
            vs_code_folder_profile(&settings, &environment, "VS Code Client")
                .unwrap()
                .working_directory,
            r"S:\Client"
        );
        assert_eq!(settings.application("VS Code").unwrap().arguments, "R:\\");
    }

    #[test]
    fn npm_script_runs_from_environment_client_directory() {
        let worktree = TempWorktree::new();
        std::fs::write(
            worktree.0.join("Client/package.json"),
            r#"{"scripts":{"build":"vite build"}}"#,
        )
        .unwrap();
        let action = CommandAction {
            id: "client-build".to_owned(),
            name: "Client build".to_owned(),
            npm_script: Some("build".to_owned()),
            ..CommandAction::default()
        };

        let profile = action_profile(&action, 'R', &worktree.0).unwrap();
        assert_eq!(profile.executable_path, cmd_executable_path());
        assert_eq!(profile.arguments, "/d /s /c \"npm.cmd run build\"");
        assert_eq!(profile.working_directory, r"R:\Client");
    }

    #[test]
    fn npm_script_reports_missing_or_branch_specific_manifest() {
        let worktree = TempWorktree::new();
        let action = CommandAction {
            npm_script: Some("build".to_owned()),
            ..CommandAction::default()
        };

        let error = action_profile(&action, 'R', &worktree.0).unwrap_err();
        assert!(error.to_string().contains("Client/package.json"));
    }
}
