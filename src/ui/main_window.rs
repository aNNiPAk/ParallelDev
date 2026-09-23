use crate::environment::{
    ControlledProcess, ProcessLauncher, create_shared_directory_junctions,
    create_shared_file_hardlinks, has_shared_directory_junctions, has_shared_file_hardlinks,
    relink_shared_file_hardlink, remove_shared_directory_junctions, remove_shared_file_hardlinks,
    shared_file_contents_match, validate_shared_directories, validate_shared_files,
};
use crate::git::{GitRunner, WorktreeService, default_worktree_path};
use crate::logging;
use crate::model::{
    AppSettings, ApplicationProfile, DevelopmentEnvironment, EnvironmentStatus, GitWorktree,
};
use crate::settings;
use crate::win::{quote_argument, wide};
use eframe::egui::{self, Align, Color32, Layout, RichText, Stroke, Vec2};
use rfd::FileDialog;
use std::collections::HashMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

type AnyResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const BACKGROUND: Color32 = Color32::from_rgb(15, 18, 24);
const SURFACE: Color32 = Color32::from_rgb(24, 29, 39);
const SURFACE_RAISED: Color32 = Color32::from_rgb(34, 41, 54);
const BORDER: Color32 = Color32::from_rgb(70, 81, 104);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(244, 246, 250);
const TEXT_SECONDARY: Color32 = Color32::from_rgb(199, 205, 218);
const TEXT_MUTED: Color32 = Color32::from_rgb(170, 179, 197);
const ACCENT: Color32 = Color32::from_rgb(88, 101, 242);
const ACCENT_HOVER: Color32 = Color32::from_rgb(105, 119, 255);
const SUCCESS: Color32 = Color32::from_rgb(67, 203, 133);
const WARNING: Color32 = Color32::from_rgb(246, 185, 77);
const DANGER: Color32 = Color32::from_rgb(244, 105, 116);

pub fn run() -> AnyResult<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ParallelDev")
            .with_inner_size([1180.0, 800.0])
            .with_min_inner_size([860.0, 620.0]),
        renderer: eframe::Renderer::Glow,
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "ParallelDev",
        options,
        Box::new(|context| Ok(Box::new(ParallelDevApp::new(context)))),
    )
    .map_err(|error| error.to_string().into())
}

struct ParallelDevApp {
    settings_path: PathBuf,
    settings: AppSettings,
    worktrees: Vec<GitWorktree>,
    runtimes: HashMap<String, Vec<ControlledProcess>>,
    notice: Notice,
    settings_form: Option<SettingsForm>,
    settings_section: SettingsSection,
    create_form: Option<CreateForm>,
    shared_paths_dialog: Option<usize>,
    relink_file_confirmation: Option<(usize, String)>,
    force_stop: Option<usize>,
    last_build_log: Option<PathBuf>,
}

#[derive(Default)]
struct Notice {
    text: String,
    is_error: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CreateMode {
    New,
    Existing,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsSection {
    Workspace,
    Applications,
    Build,
}

#[derive(Clone)]
struct CreateForm {
    title: &'static str,
    mode: CreateMode,
    lock_mode: bool,
    branch: String,
    base: String,
    path: String,
    path_auto: bool,
    link_shared_directories: bool,
    start_immediately: bool,
    open_delphi: bool,
}

#[derive(Clone)]
struct SettingsForm {
    repository: String,
    worktrees_root: String,
    drive_letter: String,
    base_branch: String,
    git: String,
    shared_directories: Vec<String>,
    shared_files: Vec<String>,
    shared_paths_error: Option<String>,
    delphi: String,
    delphi_arguments: String,
    vscode: String,
    terminal: String,
    build_command: String,
    build_arguments: String,
    build_directory: String,
}

enum UiAction {
    Launch(usize, &'static str),
    Build(usize),
    Explorer(usize),
    ManageSharedPaths(usize),
    Stop(usize),
    Remove(usize),
}

enum SharedPathAction {
    LinkDirectory(String),
    LinkFile(String),
    ConfirmFileRelink(String),
}

#[derive(Clone, Copy)]
enum SharedFileState {
    Linked,
    NotLinked,
    SameContent,
    Diverged,
    MissingPrimary,
    TargetConflict,
    Unavailable,
}

#[derive(Clone, Copy)]
struct CardState {
    primary: bool,
    running: bool,
    process_count: usize,
    has_shared_paths: bool,
    shared_paths_configured: bool,
}

impl ParallelDevApp {
    fn new(context: &eframe::CreationContext<'_>) -> Self {
        configure_theme(&context.egui_ctx);
        let settings_path =
            settings::default_path().unwrap_or_else(|_| PathBuf::from("settings.json"));
        let mut settings = settings::load(&settings_path).unwrap_or_default();
        apply_runtime_defaults(&mut settings);
        let needs_settings = settings.repository_path.as_os_str().is_empty();
        let mut app = Self {
            settings_path,
            settings,
            worktrees: Vec::new(),
            runtimes: HashMap::new(),
            notice: Notice::default(),
            settings_form: None,
            settings_section: SettingsSection::Workspace,
            create_form: None,
            shared_paths_dialog: None,
            relink_file_confirmation: None,
            force_stop: None,
            last_build_log: None,
        };
        if needs_settings {
            app.open_settings();
            app.info("Choose a repository to get started");
        } else if let Err(error) = app.refresh() {
            app.error(error);
        }
        app
    }

    fn refresh(&mut self) -> AnyResult<()> {
        self.clean_runtimes();
        if self.settings.repository_path.as_os_str().is_empty() {
            self.worktrees.clear();
            return Ok(());
        }
        let git = self.git();
        let version = git.version()?;
        let root = git.repository_root()?;
        let branches = git.local_branches()?;
        self.worktrees = git.worktrees()?;
        self.info(format!(
            "{version}  ·  {} branches  ·  {} worktrees  ·  {}",
            branches.len(),
            self.worktrees.len(),
            root.display()
        ));
        Ok(())
    }

    fn git(&self) -> GitRunner {
        GitRunner::new(
            &self.settings.git_executable,
            &self.settings.repository_path,
        )
    }

    fn open_settings(&mut self) {
        self.settings_section = SettingsSection::Workspace;
        self.settings_form = Some(SettingsForm::from_settings(&self.settings));
    }

    fn open_create(&mut self, quick_fix: bool) {
        self.create_form = Some(CreateForm {
            title: if quick_fix {
                "Quick Fix"
            } else {
                "Create environment"
            },
            mode: if quick_fix {
                CreateMode::New
            } else {
                CreateMode::Existing
            },
            lock_mode: quick_fix,
            branch: if quick_fix {
                "fix/".to_owned()
            } else {
                String::new()
            },
            base: self.settings.default_base_branch.clone(),
            path: String::new(),
            path_auto: true,
            link_shared_directories: false,
            start_immediately: quick_fix,
            open_delphi: quick_fix,
        });
    }

    fn create_environment(&mut self, form: CreateForm) -> AnyResult<()> {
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
        if form.start_immediately {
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
            self.info(format!("Environment {branch} created"));
        }
        Ok(())
    }

    fn save_settings(&mut self, form: SettingsForm) -> AnyResult<()> {
        let updated = form.into_settings(self.settings.clone())?;
        settings::save(&self.settings_path, &updated)?;
        self.settings = updated;
        apply_runtime_defaults(&mut self.settings);
        self.refresh()?;
        self.info("Settings saved");
        Ok(())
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
        let mut profile = self
            .settings
            .application(name)
            .cloned()
            .ok_or_else(|| format!("Configure {name} executable in Settings"))?;
        if profile.executable_path.as_os_str().is_empty() {
            return Err(format!("Configure {name} executable in Settings").into());
        }
        if profile.working_directory.trim().is_empty() {
            profile.working_directory = format!("{}:\\", self.settings.virtual_drive_letter);
        }
        if name.eq_ignore_ascii_case("VS Code") {
            prepare_vs_code_profile(&mut profile, &environment)?;
        }
        let path_key = key(&environment.worktree_path);
        let process =
            ProcessLauncher::current_executable()?.launch(&environment, &profile, output)?;
        let process_id = process.process_id();
        self.runtimes.entry(path_key).or_default().push(process);
        self.info(format!("Started {name} in process host {process_id}"));
        Ok(())
    }

    fn launch_build(&mut self, index: usize) -> AnyResult<()> {
        if self.settings.build.command.trim().is_empty() {
            return Err("Configure Build command in Settings".into());
        }
        let command = PathBuf::from(&self.settings.build.command);
        let extension = command
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        let profile =
            if extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat") {
                ApplicationProfile {
                    name: "Build".into(),
                    executable_path: PathBuf::from("cmd.exe"),
                    arguments: format!(
                        "/d /s /c \"{} {}\"",
                        quote_argument(&command).to_string_lossy(),
                        self.settings.build.arguments
                    ),
                    working_directory: self.settings.build.working_directory.clone(),
                }
            } else {
                ApplicationProfile {
                    name: "Build".into(),
                    executable_path: command,
                    arguments: self.settings.build.arguments.clone(),
                    working_directory: self.settings.build.working_directory.clone(),
                }
            };
        let environment = self.environment(index)?;
        let log = logging::build_log_path()?;
        let process = ProcessLauncher::current_executable()?.launch(
            &environment,
            &profile,
            Some(log.clone()),
        )?;
        self.runtimes
            .entry(key(&environment.worktree_path))
            .or_default()
            .push(process);
        self.last_build_log = Some(log.clone());
        self.info(format!("Build started · {}", log.display()));
        Ok(())
    }

    fn open_explorer(&mut self, index: usize) -> AnyResult<()> {
        let worktree = self
            .worktrees
            .get(index)
            .ok_or("Environment no longer exists")?;
        shell_open(&worktree.path)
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
            remains |= !process.request_stop(Duration::from_secs(3))?;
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
                process.force_stop()?;
            }
        }
        self.clean_runtimes();
        self.info("Environment force-stopped");
        Ok(())
    }

    fn remove(&mut self, index: usize) -> AnyResult<()> {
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
        let removed_directories =
            remove_shared_directory_junctions(&path, &self.settings.shared_directories)?;
        let restore_directories = || {
            let relative_directories = removed_directories
                .iter()
                .filter_map(|link| link.strip_prefix(&path).ok())
                .map(|relative| relative.to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            let _ = create_shared_directory_junctions(
                &self.settings.repository_path,
                &path,
                &relative_directories,
            );
        };
        match git.has_changes(&path) {
            Ok(true) => {
                restore_directories();
                return Err(
                    "This worktree has modified or untracked files and was not removed".into(),
                );
            }
            Err(error) => {
                restore_directories();
                return Err(error.into());
            }
            Ok(false) => {}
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
            let _ = create_shared_file_hardlinks(
                &self.settings.repository_path,
                &path,
                &relative_files,
            );
        };
        if let Err(error) = WorktreeService::new(git).remove(&path) {
            restore_links();
            return Err(error.into());
        }
        self.refresh()?;
        self.info(format!(
            "Removed worktree {}. The branch was kept.",
            path.display()
        ));
        Ok(())
    }

    fn clean_runtimes(&mut self) {
        for processes in self.runtimes.values_mut() {
            processes.retain(|process| !process.has_exited().unwrap_or(true));
        }
        self.runtimes.retain(|_, processes| !processes.is_empty());
    }

    fn is_running(&self, worktree: &GitWorktree) -> bool {
        self.runtimes
            .get(&key(&worktree.path))
            .is_some_and(|items| !items.is_empty())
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

    fn handle_action(&mut self, action: UiAction) {
        let result = match action {
            UiAction::Launch(index, name) => self.launch_named(index, name, None),
            UiAction::Build(index) => self.launch_build(index),
            UiAction::Explorer(index) => self.open_explorer(index),
            UiAction::ManageSharedPaths(index) => {
                self.shared_paths_dialog = Some(index);
                Ok(())
            }
            UiAction::Stop(index) => self.request_stop(index),
            UiAction::Remove(index) => self.remove(index),
        };
        if let Err(error) = result {
            self.error(error);
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    RichText::new("ParallelDev")
                        .size(27.0)
                        .strong()
                        .color(Color32::WHITE),
                );
                ui.label(
                    RichText::new("Parallel workspaces without branch switching").color(TEXT_MUTED),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if quiet_button(ui, "Settings").clicked() {
                    self.open_settings();
                }
                if quiet_button(ui, "Refresh").clicked()
                    && let Err(error) = self.refresh()
                {
                    self.error(error);
                }
                if secondary_button(ui, "New environment").clicked() {
                    self.open_create(false);
                }
                if primary_button(ui, "Quick fix").clicked() {
                    self.open_create(true);
                }
            });
        });
        ui.add_space(16.0);
        egui::Frame::new()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(10)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("REPOSITORY")
                            .size(11.5)
                            .strong()
                            .color(TEXT_MUTED),
                    );
                    let repository = if self.settings.repository_path.as_os_str().is_empty() {
                        "Not configured".to_owned()
                    } else {
                        self.settings.repository_path.display().to_string()
                    };
                    ui.label(RichText::new(repository).monospace().color(TEXT_PRIMARY));
                });
            });
    }

    fn summary_strip(&self, ui: &mut egui::Ui) {
        let running = self
            .worktrees
            .iter()
            .filter(|worktree| self.is_running(worktree))
            .count();
        egui::Frame::new()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(12)
            .inner_margin(14)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    metric(ui, &self.worktrees.len().to_string(), "environments");
                    ui.separator();
                    metric(ui, &running.to_string(), "running");
                    ui.separator();
                    metric(
                        ui,
                        &format!("{}:\\", self.settings.virtual_drive_letter),
                        "virtual drive",
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(&self.settings.default_base_branch)
                                .monospace()
                                .color(TEXT_PRIMARY),
                        );
                        ui.label(RichText::new("Default base").color(TEXT_MUTED));
                    });
                });
            });
    }

    fn environments(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Environments")
                    .size(20.0)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.label(
                RichText::new(format!("{} total", self.worktrees.len()))
                    .size(12.0)
                    .color(TEXT_MUTED),
            );
        });
        ui.add_space(8.0);
        if self.worktrees.is_empty() {
            egui::Frame::new()
                .fill(SURFACE)
                .stroke(Stroke::new(1.0, BORDER))
                .corner_radius(12)
                .inner_margin(28)
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("No environments yet")
                                .size(20.0)
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        ui.label(
                            RichText::new(
                                "Choose your primary Git repository to load its worktrees.",
                            )
                            .color(TEXT_MUTED),
                        );
                        ui.add_space(10.0);
                        if primary_button(ui, "Configure repository").clicked() {
                            self.open_settings();
                        }
                    });
                });
            return;
        }
        let mut action = None;
        let scroll_height = (ui.available_height() - 62.0).max(180.0);
        egui::ScrollArea::vertical()
            .max_height(scroll_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, worktree) in self.worktrees.iter().enumerate() {
                    if let Some(next) = environment_card(
                        ui,
                        index,
                        worktree,
                        CardState {
                            primary: index == 0,
                            running: self.is_running(worktree),
                            process_count: self.process_count(worktree),
                            has_shared_paths: index != 0
                                && (has_shared_directory_junctions(
                                    &worktree.path,
                                    &self.settings.shared_directories,
                                ) || has_shared_file_hardlinks(
                                    &self.settings.repository_path,
                                    &worktree.path,
                                    &self.settings.shared_files,
                                )),
                            shared_paths_configured: !self.settings.shared_directories.is_empty()
                                || !self.settings.shared_files.is_empty(),
                        },
                        self.settings.virtual_drive_letter,
                    ) {
                        action = Some(next);
                    }
                    ui.add_space(10.0);
                }
            });
        if let Some(action) = action {
            self.handle_action(action);
        }
    }

    fn footer(&mut self, ui: &mut egui::Ui) {
        let color = if self.notice.is_error {
            DANGER
        } else {
            TEXT_MUTED
        };
        let mut open_path = None;
        egui::Frame::new()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(10)
            .inner_margin(10)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    badge(
                        ui,
                        if self.notice.is_error {
                            "ERROR"
                        } else {
                            "READY"
                        },
                        color,
                    );
                    ui.label(RichText::new(&self.notice.text).color(color));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if quiet_button(ui, "Logs folder").clicked()
                            && let Ok(path) = logging::executable_directory()
                        {
                            open_path = Some(path);
                        }
                        if let Some(path) = &self.last_build_log
                            && quiet_button(ui, "Build log").clicked()
                        {
                            open_path = Some(path.clone());
                        }
                    });
                });
            });
        if let Some(path) = open_path
            && let Err(error) = shell_open(&path)
        {
            self.error(error);
        }
    }

    fn shared_paths_window(&mut self, context: &egui::Context) {
        let Some(index) = self.shared_paths_dialog else {
            return;
        };
        let Some(worktree) = self.worktrees.get(index) else {
            self.shared_paths_dialog = None;
            return;
        };
        let worktree_path = worktree.path.clone();
        let branch = worktree.branch_name().unwrap_or("Detached HEAD").to_owned();
        let primary_path = self.settings.repository_path.clone();
        let directories = self.settings.shared_directories.clone();
        let files = self.settings.shared_files.clone();
        let mut open = true;
        let mut action = None;
        egui::Window::new(format!("Shared paths · {branch}"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(700.0)
            .min_width(560.0)
            .max_height(620.0)
            .show(context, |ui| {
                ui.label(
                    RichText::new("Each path is checked against the primary checkout.")
                        .color(TEXT_MUTED),
                );
                ui.add_space(8.0);
                if directories.is_empty() && files.is_empty() {
                    ui.label("No shared paths configured. Add folders or files in Settings.");
                }
                if !directories.is_empty() {
                    field_label(ui, "FOLDERS");
                    for relative in &directories {
                        let (label, color, linkable) = shared_directory_state(
                            &primary_path,
                            &worktree_path,
                            relative,
                        );
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(relative).monospace().color(TEXT_PRIMARY));
                            badge(ui, label, color);
                            if linkable && secondary_button(ui, "Link").clicked() {
                                action = Some(SharedPathAction::LinkDirectory(relative.clone()));
                            }
                        });
                    }
                }
                if !files.is_empty() {
                    if !directories.is_empty() {
                        ui.add_space(10.0);
                    }
                    field_label(ui, "FILES");
                    for relative in &files {
                        let state = shared_file_state(&primary_path, &worktree_path, relative);
                        let (label, color, button) = match state {
                            SharedFileState::Linked => ("Linked", SUCCESS, None),
                            SharedFileState::NotLinked => ("Not linked", WARNING, Some("Link")),
                            SharedFileState::SameContent => {
                                ("Same contents · not linked", WARNING, Some("Link"))
                            }
                            SharedFileState::Diverged => {
                                ("Different contents", DANGER, Some("Relink…"))
                            }
                            SharedFileState::MissingPrimary => ("Missing in primary", DANGER, None),
                            SharedFileState::TargetConflict => ("Target is not a file", DANGER, None),
                            SharedFileState::Unavailable => ("Cannot inspect", DANGER, None),
                        };
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(relative).monospace().color(TEXT_PRIMARY));
                            badge(ui, label, color);
                            if let Some(button) = button
                                && secondary_button(ui, button).clicked()
                            {
                                action = Some(if matches!(state, SharedFileState::Diverged) {
                                    SharedPathAction::ConfirmFileRelink(relative.clone())
                                } else {
                                    SharedPathAction::LinkFile(relative.clone())
                                });
                            }
                        });
                    }
                }
                ui.add_space(12.0);
                ui.separator();
                ui.label(
                    RichText::new(
                        "Relinking a changed file replaces the worktree copy with the primary file.",
                    )
                    .size(12.0)
                    .color(TEXT_MUTED),
                );
            });
        if !open {
            self.shared_paths_dialog = None;
        }
        match action {
            Some(SharedPathAction::LinkDirectory(relative)) => {
                match create_shared_directory_junctions(
                    &primary_path,
                    &worktree_path,
                    std::slice::from_ref(&relative),
                ) {
                    Ok(_) => self.info(format!("Linked folder {relative}")),
                    Err(error) => self.error(error),
                }
            }
            Some(SharedPathAction::LinkFile(relative)) => {
                match create_shared_file_hardlinks(
                    &primary_path,
                    &worktree_path,
                    std::slice::from_ref(&relative),
                ) {
                    Ok(_) => self.info(format!("Linked file {relative}")),
                    Err(error) => self.error(error),
                }
            }
            Some(SharedPathAction::ConfirmFileRelink(relative)) => {
                self.relink_file_confirmation = Some((index, relative));
            }
            None => {}
        }
    }

    fn relink_file_confirmation_window(&mut self, context: &egui::Context) {
        let Some((index, relative)) = self.relink_file_confirmation.clone() else {
            return;
        };
        let Some(worktree) = self.worktrees.get(index) else {
            self.relink_file_confirmation = None;
            return;
        };
        let branch = worktree.branch_name().unwrap_or("Detached HEAD").to_owned();
        let worktree_path = worktree.path.clone();
        let destination = worktree_path.join(&relative);
        let source = self.settings.repository_path.join(&relative);
        let mut open = true;
        let mut replace = false;
        let mut cancel = false;
        egui::Window::new("Replace changed shared file?")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(520.0)
            .show(context, |ui| {
                ui.label(
                    RichText::new(format!("{relative} differs in {branch}."))
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.add_space(8.0);
                ui.label("Relinking will replace the worktree file with the primary checkout's version. Worktree-only changes to this file will be lost.");
                ui.add_space(6.0);
                ui.label(RichText::new(format!("Primary: {}", source.display())).color(TEXT_MUTED));
                ui.label(
                    RichText::new(format!("Worktree: {}", destination.display()))
                        .color(TEXT_MUTED),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new("Replace and relink").fill(DANGER)).clicked() {
                        replace = true;
                    }
                    if secondary_button(ui, "Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        if !open || cancel {
            self.relink_file_confirmation = None;
        } else if replace {
            self.relink_file_confirmation = None;
            match relink_shared_file_hardlink(
                &self.settings.repository_path,
                &worktree_path,
                &relative,
            ) {
                Ok(()) => self.info(format!("Re-linked {relative} to the primary checkout")),
                Err(error) => self.error(error),
            }
        }
    }

    fn settings_window(&mut self, context: &egui::Context) {
        let Some(mut form) = self.settings_form.take() else {
            return;
        };
        let mut open = true;
        let mut save = false;
        let mut cancel = false;
        egui::Window::new("Settings")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(860.0)
            .min_width(760.0)
            .max_height(720.0)
            .show(context, |ui| {
                ui.label(
                    RichText::new("Configure ParallelDev")
                        .size(22.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.label(
                    RichText::new("Machine-specific paths are stored only on this computer.")
                        .color(TEXT_MUTED),
                );
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(8.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(165.0);
                        settings_nav_button(
                            ui,
                            &mut self.settings_section,
                            SettingsSection::Workspace,
                            "Workspace",
                            "Repository and Git",
                        );
                        settings_nav_button(
                            ui,
                            &mut self.settings_section,
                            SettingsSection::Applications,
                            "Applications",
                            "Editors and terminal",
                        );
                        settings_nav_button(
                            ui,
                            &mut self.settings_section,
                            SettingsSection::Build,
                            "Build",
                            "Command and output",
                        );
                    });
                    ui.separator();
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.set_min_width(620.0);
                        egui::ScrollArea::vertical()
                            .id_salt("settings-content")
                            .max_height(455.0)
                            .show(ui, |ui| match self.settings_section {
                                SettingsSection::Workspace => {
                                    section_intro(
                                        ui,
                                        "Workspace",
                                        "Select the primary checkout and where additional worktrees are created.",
                                    );
                                    folder_field(ui, "Repository", &mut form.repository);
                                    folder_field(ui, "Worktrees root", &mut form.worktrees_root);
                                    ui.columns(2, |columns| {
                                        text_field(
                                            &mut columns[0],
                                            "Virtual drive letter",
                                            &mut form.drive_letter,
                                        );
                                        text_field(
                                            &mut columns[1],
                                            "Default base branch",
                                            &mut form.base_branch,
                                        );
                                    });
                                    file_field(ui, "Git executable", &mut form.git);
                                    field_label(ui, "Shared dependency folders");
                                    ui.label(
                                        RichText::new(
                                            "Choose folders from the primary checkout. A directory junction exposes their contents in each worktree.",
                                        )
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                    );
                                    let mut remove_directory = None;
                                    for (index, directory) in
                                        form.shared_directories.iter().enumerate()
                                    {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(directory).monospace());
                                            if danger_button(ui, "Remove").clicked() {
                                                remove_directory = Some(index);
                                            }
                                        });
                                    }
                                    if let Some(index) = remove_directory {
                                        form.shared_directories.remove(index);
                                    }
                                    if secondary_button(ui, "Add folder…").clicked()
                                        && let Some(path) = pick_folder_from(&form.repository)
                                    {
                                        add_relative_picker_path(
                                            &form.repository,
                                            path,
                                            &mut form.shared_directories,
                                            &mut form.shared_paths_error,
                                        );
                                    }
                                    ui.add_space(12.0);
                                    field_label(ui, "Shared dependency files");
                                    ui.label(
                                        RichText::new(
                                            "The picker offers runtime-library and all-file filters. Files use hard links and require the same volume.",
                                        )
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                    );
                                    let mut remove_file = None;
                                    for (index, file) in form.shared_files.iter().enumerate() {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(file).monospace());
                                            if danger_button(ui, "Remove").clicked() {
                                                remove_file = Some(index);
                                            }
                                        });
                                    }
                                    if let Some(index) = remove_file {
                                        form.shared_files.remove(index);
                                    }
                                    if secondary_button(ui, "Add file…").clicked()
                                        && let Some(path) = pick_shared_file(&form.repository)
                                    {
                                        add_relative_picker_path(
                                            &form.repository,
                                            path,
                                            &mut form.shared_files,
                                            &mut form.shared_paths_error,
                                        );
                                    }
                                    if let Some(error) = &form.shared_paths_error {
                                        ui.label(RichText::new(error).color(DANGER));
                                    }
                                }
                                SettingsSection::Applications => {
                                    section_intro(
                                        ui,
                                        "Applications",
                                        "Programs launched inside the selected isolated environment.",
                                    );
                                    file_field(ui, "Delphi executable", &mut form.delphi);
                                    text_field(ui, "Delphi arguments", &mut form.delphi_arguments);
                                    file_field(ui, "VS Code / Insiders", &mut form.vscode);
                                    file_field(ui, "Terminal executable", &mut form.terminal);
                                }
                                SettingsSection::Build => {
                                    section_intro(
                                        ui,
                                        "Build",
                                        "The command runs inside the environment and writes a log beside ParallelDev.exe.",
                                    );
                                    file_field(ui, "Build command", &mut form.build_command);
                                    text_field(ui, "Arguments", &mut form.build_arguments);
                                    folder_field(
                                        ui,
                                        "Working directory",
                                        &mut form.build_directory,
                                    );
                                }
                            });
                    });
                });
                ui.add_space(8.0);
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary_button(ui, "Save changes").clicked() {
                        save = true;
                    }
                    if quiet_button(ui, "Cancel").clicked() {
                        cancel = true;
                    }
                    ui.label(RichText::new("Settings file").small().color(TEXT_MUTED))
                        .on_hover_text(self.settings_path.display().to_string());
                });
            });
        if cancel {
            open = false;
        }
        if save {
            let retry_form = form.clone();
            match self.save_settings(form) {
                Ok(()) => {}
                Err(error) => {
                    self.error(error);
                    self.settings_form = Some(retry_form);
                }
            }
        } else if open {
            self.settings_form = Some(form);
        }
    }

    fn create_window(&mut self, context: &egui::Context) {
        let Some(mut form) = self.create_form.take() else {
            return;
        };
        let mut open = true;
        let mut create = false;
        let mut cancel = false;
        egui::Window::new(form.title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(640.0)
            .show(context, |ui| {
                let subtitle = if form.lock_mode {
                    "Create an isolated bugfix workspace without touching your current branch."
                } else {
                    "Attach an existing branch or create a new isolated workspace."
                };
                ui.label(
                    RichText::new(form.title)
                        .size(22.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.label(RichText::new(subtitle).color(TEXT_MUTED));
                ui.add_space(12.0);
                if !form.lock_mode {
                    ui.label(
                        RichText::new("BRANCH MODE")
                            .size(11.5)
                            .strong()
                            .color(TEXT_MUTED),
                    );
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut form.mode, CreateMode::Existing, "Use existing");
                        ui.selectable_value(&mut form.mode, CreateMode::New, "Create new");
                    });
                    ui.add_space(6.0);
                }
                let before = form.branch.clone();
                text_field(ui, "Branch", &mut form.branch);
                if before != form.branch && form.path_auto {
                    form.path = default_worktree_path(&self.settings.worktrees_root, &form.branch)
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                }
                if form.mode == CreateMode::New {
                    text_field(ui, "Base branch", &mut form.base);
                }
                ui.label(
                    RichText::new("Worktree folder")
                        .small()
                        .strong()
                        .color(TEXT_MUTED),
                );
                ui.horizontal(|ui| {
                    let field_width = (ui.available_width() - 96.0).max(220.0);
                    let changed = ui
                        .add_sized(
                            [field_width, 30.0],
                            egui::TextEdit::singleline(&mut form.path),
                        )
                        .changed();
                    if changed {
                        form.path_auto = false;
                    }
                    if secondary_button(ui, "Browse").clicked()
                        && let Some(path) = pick_folder(&form.path)
                    {
                        form.path = path.display().to_string();
                        form.path_auto = false;
                    }
                });
                ui.add_space(10.0);
                egui::Frame::new()
                    .fill(SURFACE)
                    .stroke(Stroke::new(1.0, BORDER))
                    .corner_radius(10)
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.checkbox(
                            &mut form.link_shared_directories,
                            "Link shared dependency paths from the primary checkout",
                        );
                        if form.link_shared_directories {
                            ui.label(
                                RichText::new(
                                    "Folders use junctions; files use hard links and must be on the same volume. Both worktrees access the same data.",
                                )
                                .size(12.0)
                                .color(WARNING),
                            );
                            ui.add_space(4.0);
                        }
                        ui.checkbox(&mut form.start_immediately, "Start environment immediately");
                        ui.add_enabled_ui(form.start_immediately, |ui| {
                            ui.checkbox(&mut form.open_delphi, "Open Delphi after creation");
                        });
                    });
                ui.add_space(10.0);
                if form.lock_mode {
                    ui.label(
                        RichText::new(format!(
                            "The new branch will start from {}.",
                            form.base.trim()
                        ))
                        .small()
                        .color(TEXT_MUTED),
                    );
                }
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary_button(ui, "Create environment").clicked() {
                        create = true;
                    }
                    if quiet_button(ui, "Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        if cancel {
            open = false;
        }
        if create {
            let retry_form = form.clone();
            if let Err(error) = self.create_environment(form) {
                self.error(error);
                self.create_form = Some(retry_form);
            }
        } else if open {
            self.create_form = Some(form);
        }
    }

    fn force_stop_window(&mut self, context: &egui::Context) {
        let Some(index) = self.force_stop else { return };
        let mut open = true;
        egui::Window::new("Applications are still running")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(context, |ui| {
                ui.label("Some applications did not close gracefully. Unsaved work may be lost.");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        self.force_stop = None;
                    }
                    if ui
                        .add(egui::Button::new("Force stop").fill(DANGER))
                        .clicked()
                    {
                        self.force_stop = None;
                        if let Err(error) = self.force_stop(index) {
                            self.error(error);
                        }
                    }
                });
            });
        if !open {
            self.force_stop = None;
        }
    }
}

impl eframe::App for ParallelDevApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.clean_runtimes();
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        ui.set_min_size(ui.available_size());
        egui::Frame::new()
            .fill(BACKGROUND)
            .inner_margin(22)
            .show(ui, |ui| {
                self.top_bar(ui);
                ui.add_space(12.0);
                self.summary_strip(ui);
                ui.add_space(18.0);
                self.environments(ui);
                ui.add_space(8.0);
                self.footer(ui);
            });
        let context = ui.ctx().clone();
        self.settings_window(&context);
        self.create_window(&context);
        self.shared_paths_window(&context);
        self.relink_file_confirmation_window(&context);
        self.force_stop_window(&context);
    }
}

fn environment_card(
    ui: &mut egui::Ui,
    index: usize,
    worktree: &GitWorktree,
    state: CardState,
    drive_letter: char,
) -> Option<UiAction> {
    let mut action = None;
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(12)
        .inner_margin(18)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        let branch = worktree.branch_name().unwrap_or("Detached HEAD");
                        ui.label(
                            RichText::new(branch)
                                .size(19.0)
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        badge(
                            ui,
                            if state.primary { "PRIMARY" } else { "WORKTREE" },
                            if state.primary { ACCENT } else { TEXT_MUTED },
                        );
                        if state.has_shared_paths {
                            badge(ui, "SHARED DEPS", SUCCESS);
                        }
                    });
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    status_badge(ui, state.running, state.process_count);
                });
            });
            ui.add_space(10.0);
            egui::Frame::new()
                .fill(SURFACE_RAISED)
                .corner_radius(8)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("MAPPED DRIVE")
                                .size(11.5)
                                .strong()
                                .color(TEXT_MUTED),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{}:\\  ->  {}",
                                drive_letter.to_ascii_uppercase(),
                                worktree.path.display()
                            ))
                            .monospace()
                            .color(TEXT_PRIMARY),
                        );
                    });
                });
            if worktree.is_locked {
                ui.add_space(6.0);
                ui.label(RichText::new("Git reports this worktree as locked").color(WARNING));
            }
            if let Some(reason) = &worktree.prunable_reason {
                ui.label(RichText::new(reason).color(WARNING));
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("OPEN WITH")
                        .size(11.5)
                        .strong()
                        .color(TEXT_MUTED),
                );
                if tool_button(ui, "Delphi").clicked() {
                    action = Some(UiAction::Launch(index, "Delphi"));
                }
                if tool_button(ui, "VS Code").clicked() {
                    action = Some(UiAction::Launch(index, "VS Code"));
                }
                if tool_button(ui, "Terminal").clicked() {
                    action = Some(UiAction::Launch(index, "Terminal"));
                }
                if tool_button(ui, "Build").clicked() {
                    action = Some(UiAction::Build(index));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.menu_button(RichText::new("More").color(TEXT_SECONDARY), |ui| {
                        if ui.button("Open folder").clicked() {
                            action = Some(UiAction::Explorer(index));
                            ui.close();
                        }
                        if !state.primary
                            && state.shared_paths_configured
                            && ui.button("Manage shared paths…").clicked()
                        {
                            action = Some(UiAction::ManageSharedPaths(index));
                            ui.close();
                        }
                        if state.running
                            && ui
                                .button(RichText::new("Stop environment").color(WARNING))
                                .clicked()
                        {
                            action = Some(UiAction::Stop(index));
                            ui.close();
                        }
                        if !state.primary
                            && !state.running
                            && ui
                                .button(RichText::new("Remove worktree").color(DANGER))
                                .clicked()
                        {
                            action = Some(UiAction::Remove(index));
                            ui.close();
                        }
                    });
                    if state.running && warning_button(ui, "Stop").clicked() {
                        action = Some(UiAction::Stop(index));
                    }
                    if !state.primary && !state.running && danger_button(ui, "Remove").clicked() {
                        action = Some(UiAction::Remove(index));
                    }
                });
            });
        });
    action
}

fn shared_directory_state(
    primary: &Path,
    worktree: &Path,
    relative: &str,
) -> (&'static str, Color32, bool) {
    if !primary.join(relative).is_dir() {
        return ("Missing in primary", DANGER, false);
    }
    if has_shared_directory_junctions(worktree, &[relative.to_owned()]) {
        return ("Linked", SUCCESS, false);
    }
    match std::fs::symlink_metadata(worktree.join(relative)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => ("Not linked", WARNING, true),
        Err(_) => ("Cannot inspect", DANGER, false),
        Ok(_) => ("Path already exists", DANGER, false),
    }
}

fn shared_file_state(primary: &Path, worktree: &Path, relative: &str) -> SharedFileState {
    let source = primary.join(relative);
    let destination = worktree.join(relative);
    if !source.is_file() {
        return SharedFileState::MissingPrimary;
    }
    match std::fs::symlink_metadata(&destination) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return SharedFileState::NotLinked;
        }
        Err(_) => return SharedFileState::Unavailable,
        Ok(metadata) if !metadata.file_type().is_file() => {
            return SharedFileState::TargetConflict;
        }
        Ok(_) => {}
    }
    if has_shared_file_hardlinks(primary, worktree, &[relative.to_owned()]) {
        return SharedFileState::Linked;
    }
    match shared_file_contents_match(&source, &destination) {
        Ok(true) => SharedFileState::SameContent,
        Ok(false) => SharedFileState::Diverged,
        Err(_) => SharedFileState::Unavailable,
    }
}

impl SettingsForm {
    fn from_settings(settings: &AppSettings) -> Self {
        let app = |name: &str| settings.application(name).cloned().unwrap_or_default();
        let delphi = app("Delphi");
        let vscode = app("VS Code");
        let terminal = app("Terminal");
        Self {
            repository: settings.repository_path.display().to_string(),
            worktrees_root: settings.worktrees_root.display().to_string(),
            drive_letter: settings.virtual_drive_letter.to_string(),
            base_branch: settings.default_base_branch.clone(),
            git: settings.git_executable.display().to_string(),
            shared_directories: settings.shared_directories.clone(),
            shared_files: settings.shared_files.clone(),
            shared_paths_error: None,
            delphi: delphi.executable_path.display().to_string(),
            delphi_arguments: delphi.arguments,
            vscode: vscode.executable_path.display().to_string(),
            terminal: terminal.executable_path.display().to_string(),
            build_command: settings.build.command.clone(),
            build_arguments: settings.build.arguments.clone(),
            build_directory: settings.build.working_directory.clone(),
        }
    }

    fn into_settings(self, mut settings: AppSettings) -> AnyResult<AppSettings> {
        settings.repository_path = PathBuf::from(self.repository.trim());
        settings.worktrees_root = PathBuf::from(self.worktrees_root.trim());
        settings.virtual_drive_letter = self
            .drive_letter
            .chars()
            .next()
            .ok_or("Virtual drive letter is required")?
            .to_ascii_uppercase();
        settings.default_base_branch = self.base_branch.trim().to_owned();
        settings.git_executable = PathBuf::from(self.git.trim());
        settings.shared_directories = self.shared_directories;
        settings.shared_files = self.shared_files;
        let root = format!("{}:\\", settings.virtual_drive_letter);
        settings.set_application(ApplicationProfile {
            name: "Delphi".into(),
            executable_path: PathBuf::from(self.delphi.trim()),
            arguments: self.delphi_arguments,
            working_directory: root.clone(),
        });
        settings.set_application(ApplicationProfile {
            name: "VS Code".into(),
            executable_path: PathBuf::from(self.vscode.trim()),
            arguments: root.clone(),
            working_directory: root.clone(),
        });
        settings.set_application(ApplicationProfile {
            name: "Terminal".into(),
            executable_path: PathBuf::from(self.terminal.trim()),
            arguments: String::new(),
            working_directory: root,
        });
        settings.build.command = self.build_command;
        settings.build.arguments = self.build_arguments;
        settings.build.working_directory = self.build_directory;
        settings::validate(&settings)?;
        Ok(settings)
    }
}

fn configure_theme(context: &egui::Context) {
    context.set_theme(egui::Theme::Dark);
    configure_fonts(context);
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = Color32::from_rgb(18, 22, 30);
    visuals.faint_bg_color = SURFACE_RAISED;
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.hyperlink_color = ACCENT_HOVER;
    visuals.warn_fg_color = WARNING;
    visuals.error_fg_color = DANGER;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_SECONDARY);
    visuals.widgets.inactive.bg_fill = SURFACE_RAISED;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(38, 44, 59);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_HOVER);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.active.bg_fill = Color32::from_rgb(45, 51, 70);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.open.bg_fill = SURFACE_RAISED;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, ACCENT);
    context.set_visuals(visuals);
    context.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = Vec2::new(10.0, 8.0);
        style.spacing.button_padding = Vec2::new(14.0, 8.0);
        style.spacing.interact_size.y = 32.0;
        style
            .text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(15.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
    });
}

fn configure_fonts(context: &egui::Context) {
    let Some(windows_directory) = std::env::var_os("WINDIR") else {
        return;
    };
    let path = PathBuf::from(windows_directory)
        .join("Fonts")
        .join("segoeui.ttf");
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "Segoe UI".to_owned(),
        egui::FontData::from_owned(bytes).into(),
    );
    if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        family.insert(0, "Segoe UI".to_owned());
    }
    context.set_fonts(fonts);
}

fn text_field(ui: &mut egui::Ui, label: &str, value: &mut String) {
    field_label(ui, label);
    ui.add_sized(
        [ui.available_width(), 30.0],
        egui::TextEdit::singleline(value),
    );
    ui.add_space(4.0);
}

fn file_field(ui: &mut egui::Ui, label: &str, value: &mut String) {
    field_label(ui, label);
    ui.horizontal(|ui| {
        let field_width = (ui.available_width() - 90.0).max(220.0);
        ui.add_sized([field_width, 30.0], egui::TextEdit::singleline(value));
        if secondary_button(ui, "Browse").clicked()
            && let Some(path) = pick_file(value)
        {
            *value = path.display().to_string();
        }
    });
    ui.add_space(4.0);
}

fn folder_field(ui: &mut egui::Ui, label: &str, value: &mut String) {
    field_label(ui, label);
    ui.horizontal(|ui| {
        let field_width = (ui.available_width() - 90.0).max(220.0);
        ui.add_sized([field_width, 30.0], egui::TextEdit::singleline(value));
        if secondary_button(ui, "Browse").clicked()
            && let Some(path) = pick_folder(value)
        {
            *value = path.display().to_string();
        }
    });
    ui.add_space(4.0);
}

fn field_label(ui: &mut egui::Ui, label: &str) {
    ui.label(
        RichText::new(label)
            .size(12.0)
            .strong()
            .color(TEXT_SECONDARY),
    );
}

fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).strong().color(TEXT_PRIMARY))
            .fill(ACCENT)
            .stroke(Stroke::NONE)
            .corner_radius(8)
            .min_size(Vec2::new(108.0, 34.0)),
    )
}

fn secondary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).color(TEXT_PRIMARY))
            .fill(SURFACE_RAISED)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(8)
            .min_size(Vec2::new(78.0, 32.0)),
    )
}

fn quiet_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).color(TEXT_SECONDARY))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .corner_radius(8),
    )
}

fn tool_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).color(TEXT_PRIMARY))
            .fill(SURFACE_RAISED)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(7)
            .min_size(Vec2::new(72.0, 30.0)),
    )
}

fn warning_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).strong().color(WARNING))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, WARNING))
            .corner_radius(7),
    )
}

fn danger_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).strong().color(DANGER))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, DANGER))
            .corner_radius(7),
    )
}

fn metric(ui: &mut egui::Ui, value: &str, label: &str) {
    ui.vertical(|ui| {
        ui.label(RichText::new(value).size(18.0).strong().color(TEXT_PRIMARY));
        ui.label(RichText::new(label).size(12.0).color(TEXT_MUTED));
    });
}

fn badge(ui: &mut egui::Ui, label: &str, color: Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.15))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.55)))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(label).size(11.5).strong().color(color));
        });
}

fn status_badge(ui: &mut egui::Ui, running: bool, process_count: usize) {
    let (label, color) = if running {
        (
            format!(
                "Running · {process_count} process{}",
                if process_count == 1 { "" } else { "es" }
            ),
            SUCCESS,
        )
    } else {
        ("Stopped".to_owned(), TEXT_MUTED)
    };
    badge(ui, &label, color);
}

fn settings_nav_button(
    ui: &mut egui::Ui,
    current: &mut SettingsSection,
    section: SettingsSection,
    title: &str,
    description: &str,
) {
    let selected = *current == section;
    if ui
        .add_sized(
            [160.0, 34.0],
            egui::Button::selectable(selected, RichText::new(title).strong()),
        )
        .clicked()
    {
        *current = section;
    }
    ui.label(RichText::new(description).size(12.0).color(TEXT_MUTED));
    ui.add_space(8.0);
}

fn section_intro(ui: &mut egui::Ui, title: &str, description: &str) {
    ui.label(RichText::new(title).size(19.0).strong().color(TEXT_PRIMARY));
    ui.label(RichText::new(description).color(TEXT_MUTED));
    ui.add_space(12.0);
}

fn pick_file(current: &str) -> Option<PathBuf> {
    let mut dialog =
        FileDialog::new().add_filter("Programs and scripts", &["exe", "cmd", "bat", "com"]);
    if let Some(parent) = Path::new(current).parent().filter(|path| path.is_dir()) {
        dialog = dialog.set_directory(parent);
    }
    dialog.pick_file()
}

fn pick_folder(current: &str) -> Option<PathBuf> {
    let mut dialog = FileDialog::new();
    let current = Path::new(current);
    if current.is_dir() {
        dialog = dialog.set_directory(current);
    }
    dialog.pick_folder()
}

fn pick_folder_from(repository: &str) -> Option<PathBuf> {
    let mut dialog = FileDialog::new();
    let repository = Path::new(repository);
    if repository.is_dir() {
        dialog = dialog.set_directory(repository);
    }
    dialog.pick_folder()
}

fn pick_shared_file(repository: &str) -> Option<PathBuf> {
    let mut dialog = FileDialog::new()
        .add_filter("Runtime libraries", &["dll", "bpl", "ocx", "tlb"])
        .add_filter("All files", &["*"]);
    let repository = Path::new(repository);
    if repository.is_dir() {
        dialog = dialog.set_directory(repository);
    }
    dialog.pick_file()
}

fn add_relative_picker_path(
    repository: &str,
    selected: PathBuf,
    entries: &mut Vec<String>,
    error: &mut Option<String>,
) {
    let repository = Path::new(repository);
    let canonical_repository = match repository.canonicalize() {
        Ok(path) => path,
        Err(problem) => {
            *error = Some(format!("Cannot open repository path: {problem}"));
            return;
        }
    };
    let canonical_selected = match selected.canonicalize() {
        Ok(path) => path,
        Err(problem) => {
            *error = Some(format!("Cannot resolve selected path: {problem}"));
            return;
        }
    };
    let relative = match canonical_selected.strip_prefix(&canonical_repository) {
        Ok(path) if !path.as_os_str().is_empty() => path,
        _ => {
            *error = Some("Choose a path located inside the primary repository".to_owned());
            return;
        }
    };
    let relative = relative.to_string_lossy().into_owned();
    if !entries
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(&relative))
    {
        entries.push(relative);
        entries.sort_by_key(|entry| entry.to_ascii_lowercase());
    }
    *error = None;
}

fn prepare_vs_code_profile(
    profile: &mut ApplicationProfile,
    environment: &DevelopmentEnvironment,
) -> AnyResult<()> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not defined")?;
    let user_data = PathBuf::from(local)
        .join("ParallelDev")
        .join("VSCode")
        .join(safe_directory_name(&environment.branch_name));
    std::fs::create_dir_all(&user_data)?;
    let target = if profile.arguments.trim().is_empty() {
        format!("{}:\\", environment.virtual_drive_letter)
    } else {
        profile.arguments.clone()
    };
    profile.arguments = format!(
        "--new-window --user-data-dir {} {}",
        quote_argument(&user_data).to_string_lossy(),
        target
    );
    Ok(())
}

fn apply_runtime_defaults(settings: &mut AppSettings) {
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

fn shell_open(path: &Path) -> AnyResult<()> {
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
    path.to_string_lossy().to_lowercase()
}
fn same_path(left: &Path, right: &Path) -> bool {
    key(left) == key(right)
}
