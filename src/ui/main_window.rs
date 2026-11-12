use crate::app::{
    self, AnyResult, CreateMode, CreateRequest, EnvironmentView, Snapshot, WorkspaceClient,
    WorkspaceCommand,
};
use crate::model::{AppSettings, ApplicationProfile, CommandAction, CommandActionKind};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Disableable, Sizable, Theme, ThemeMode, WindowExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    dialog::{DialogAction, DialogClose, DialogFooter},
    form::{field, v_form},
    group_box::{GroupBox, GroupBoxVariants},
    h_flex,
    input::{Input, InputState},
    menu::{DropdownMenu, PopupMenuItem},
    notification::Notification,
    select::{SearchableVec, Select, SelectEvent, SelectState},
    tab::{Tab, TabBar},
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Duration;
#[path = "preparation.rs"]
mod preparation_ui;

gpui_kit::assets::icon_assets!(ActionIcons, [Code, Terminal, GitBranch, SunMoon, Trash]);

struct AppAssets;
impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some(icon) = ActionIcons.load(path)? {
            return Ok(Some(icon));
        }
        gpui_kit::assets::Assets.load(path)
    }
    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut icons = gpui_kit::assets::Assets.list(path)?;
        icons.extend(ActionIcons.list(path)?);
        Ok(icons)
    }
}

pub fn run() -> AnyResult<()> {
    gpui_kit::application().with_assets(AppAssets).run(|cx| {
        gpui_kit::init(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1120.), px(780.)), cx);
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(820.), px(560.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("ParallelDev".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            cx,
            |window, cx| cx.new(|cx| Dashboard::new(window, cx)),
        )
        .expect("Could not open ParallelDev");
        cx.activate(true);
    });
    Ok(())
}

struct Dashboard {
    workspace: WorkspaceClient,
    snapshot: Snapshot,
    last_revision: u64,
    confirmed_stop: Option<PathBuf>,
    initial_notice: bool,
}

impl Dashboard {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                if view
                    .update_in(cx, |view, window, cx| view.poll(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            workspace: WorkspaceClient::start(
                std::env::args_os()
                    .nth(1)
                    .filter(|arg| arg == "--settings")
                    .and_then(|_| std::env::args_os().nth(2))
                    .map(PathBuf::from),
            ),
            snapshot: Snapshot::default(),
            last_revision: 0,
            confirmed_stop: None,
            initial_notice: false,
        }
    }

    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut next = None;
        while let Ok(snapshot) = self.workspace.updates.try_recv() {
            next = Some(snapshot);
        }
        if let Some(snapshot) = next {
            if (!self.initial_notice || snapshot.revision != self.last_revision) && !snapshot.busy {
                if !snapshot.notice.text.is_empty() {
                    let note = if snapshot.notice.is_error {
                        Notification::error(snapshot.notice.text.clone())
                    } else {
                        Notification::success(snapshot.notice.text.clone())
                    };
                    window.push_notification(note, cx);
                }
                self.initial_notice = true;
                self.last_revision = snapshot.revision;
            }
            if let Some(path) = &snapshot.force_stop {
                if self.confirmed_stop.as_ref() != Some(path) {
                    self.confirmed_stop = Some(path.clone());
                    let sender = self.workspace.commands.clone();
                    let path = path.clone();
                    window.open_alert_dialog(cx, move |dialog, _, _| {
                        let sender = sender.clone();
                        let cancel = sender.clone();
                        let path = path.clone();
                        dialog
                            .confirm()
                            .title("Applications are still running")
                            .description("Force stopping may discard unsaved changes.")
                            .show_cancel(true)
                            .close_button(false)
                            .on_cancel(move |_, _, _| {
                                let _ = cancel.send(WorkspaceCommand::DismissStop);
                                true
                            })
                            .on_ok(move |_, _, _| {
                                let _ = sender.send(WorkspaceCommand::ForceStop(path.clone()));
                                true
                            })
                    });
                }
            } else {
                self.confirmed_stop = None;
            }
            self.snapshot = snapshot;
            cx.notify();
        }
    }

    fn settings(&self, window: &mut Window, cx: &mut Context<Self>) {
        let sender = self.workspace.commands.clone();
        let settings = self.snapshot.settings.clone();
        let form = cx.new(|cx| SettingsView::new(settings, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            let form = form.clone();
            let sender = sender.clone();
            let save = form.clone();
            dialog
                .title("Settings")
                .w(px(760.))
                .overlay_closable(false)
                .child(form)
                .footer(form_footer("Save settings"))
                .on_ok(move |_, window, cx| match save.read(cx).settings(cx) {
                    Ok(settings) => {
                        let _ = sender.send(WorkspaceCommand::Save(Box::new(settings)));
                        true
                    }
                    Err(error) => {
                        window.push_notification(Notification::error(error.to_string()), cx);
                        false
                    }
                })
        });
    }

    fn create(&self, quick: bool, window: &mut Window, cx: &mut Context<Self>) {
        let sender = self.workspace.commands.clone();
        let form = cx.new(|cx| CreateView::new(&self.snapshot, quick, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            let sender = sender.clone();
            let save = form.clone();
            dialog
                .title(if quick {
                    "Quick Fix"
                } else {
                    "New environment"
                })
                .w(px(600.))
                .overlay_closable(false)
                .child(form.clone())
                .footer(form_footer("Create environment"))
                .on_ok(move |_, window, cx| {
                    let request = save.read(cx).request(cx);
                    if request.branch.trim().is_empty() || request.branch.trim() == "fix/" {
                        window.push_notification(
                            Notification::error(if request.mode == CreateMode::Existing {
                                "Select an existing branch"
                            } else {
                                "Enter a branch name"
                            }),
                            cx,
                        );
                        return false;
                    }
                    if request.mode == CreateMode::New && request.base.is_empty() {
                        window.push_notification(Notification::error("Select a base branch"), cx);
                        return false;
                    }
                    let _ = sender.send(WorkspaceCommand::Create(request));
                    true
                })
        });
    }

    fn environment(
        &self,
        environment: &EnvironmentView,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut actions = h_flex().gap_2().flex_wrap();
        let preparing = environment.preparation.status.busy();
        let preparation_configured = self
            .snapshot
            .settings
            .preparation
            .as_ref()
            .is_some_and(|p| p.enabled);
        let preparation_ready = !preparation_configured || environment.preparation.status.ready();
        if preparation_configured
            && environment.preparation.status
                == crate::preparation::PreparationStatus::NeedsConfirmation
        {
            let record = environment.preparation.clone();
            let path = environment.path.clone();
            let sender = self.workspace.commands.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!(
                    "{}-review-preparation",
                    path.display()
                )))
                .label("Review replacement…")
                .small()
                .on_click(move |_, window, cx| {
                    preparation_ui::details(
                        record.clone(),
                        path.clone(),
                        sender.clone(),
                        window,
                        cx,
                    );
                }),
            );
        }
        for (name, icon) in [
            ("Delphi", IconName::Code),
            ("Terminal", IconName::Terminal),
            ("VS Code Client", IconName::Code),
            ("VS Code Server", IconName::Code),
        ] {
            let path = environment.path.clone();
            let sender = self.workspace.commands.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("{}-{name}", path.display())))
                    .label(name)
                    .icon(icon)
                    .small()
                    .disabled(self.snapshot.busy || preparing)
                    .on_click(move |_, _, _| {
                        let _ =
                            sender.send(WorkspaceCommand::Launch(path.clone(), name.to_owned()));
                    }),
            );
        }
        for action in self
            .snapshot
            .settings
            .actions
            .iter()
            .filter(|action| action.pinned)
        {
            let path = environment.path.clone();
            let id = action.id.clone();
            let sender = self.workspace.commands.clone();
            let status = environment
                .results
                .get(&action.id)
                .map(app::action_result_text)
                .unwrap_or_else(|| "Never run".to_owned());
            actions = actions.child(
                Button::new(SharedString::from(format!("{}-{}", path.display(), id)))
                    .label(action.name.clone())
                    .small()
                    .tooltip(status)
                    .disabled(
                        self.snapshot.busy
                            || preparing
                            || !preparation_ready
                            || !environment.submodules.is_ready(),
                    )
                    .on_click(move |_, _, _| {
                        let _ = sender.send(WorkspaceCommand::Run(path.clone(), id.clone()));
                    }),
            );
        }
        let sender = self.workspace.commands.clone();
        let path = environment.path.clone();
        let configured = self.snapshot.settings.actions.clone();
        let submodules_ready = environment.submodules.is_ready() && preparation_ready && !preparing;
        let results = environment.results.clone();
        let running = environment.processes > 0;
        let primary = environment.primary;
        let weak = cx.entity().downgrade();
        let shared_env = environment.clone();
        let more = Button::new(SharedString::from(format!("{}-more", path.display())))
            .icon(IconName::Ellipsis).accessibility_label("More environment actions").small().ghost().tooltip("Actions, logs and environment tools")
            .dropdown_menu(move |mut menu, _, _| {
                if preparation_configured {
                    let prep_sender = sender.clone(); let prep_path = path.clone();
                    menu = menu.item(PopupMenuItem::new("Prepare / repeat preparation").disabled(running || preparing)
                        .on_click(move |_, _, _| { let _ = prep_sender.send(WorkspaceCommand::Prepare(prep_path.clone())); }));
                    let record = shared_env.preparation.clone(); let detail_path = path.clone(); let detail_sender = sender.clone();
                    menu = menu.item(PopupMenuItem::new("Preparation details / conflicts / backups…").on_click(move |_, window, cx| {
                        preparation_ui::details(record.clone(), detail_path.clone(), detail_sender.clone(), window, cx);
                    }));
                    let fetch_sender = sender.clone();
                    menu = menu.item(PopupMenuItem::new("Fetch dependency tags").on_click(move |_, _, _| { let _ = fetch_sender.send(WorkspaceCommand::FetchDependencies); }));
                }
                let init_path = path.clone();
                let init_sender = sender.clone();
                menu = menu.item(PopupMenuItem::new("Initialize / update submodules")
                    .disabled(running || preparing).on_click(move |_, _, _| { let _ = init_sender.send(WorkspaceCommand::InitializeSubmodules(init_path.clone())); }));
                let root_path = path.clone();
                let root_sender = sender.clone();
                menu = menu.item(PopupMenuItem::new("VS Code · repository root").icon(IconName::Code)
                    .disabled(preparing).on_click(move |_, _, _| { let _ = root_sender.send(WorkspaceCommand::Launch(root_path.clone(), "VS Code".into())); }));
                for action in &configured {
                    let sender = sender.clone();
                    let path = path.clone();
                    let id = action.id.clone();
                    let status = results.get(&id).map(app::action_result_text).unwrap_or_else(|| "Never run".to_owned());
                    menu = menu.item(PopupMenuItem::new(format!("{} · {status}", action.name))
                        .disabled(!submodules_ready).on_click(move |_, _, _| { let _ = sender.send(WorkspaceCommand::Run(path.clone(), id.clone())); }));
                    if let Some(result) = results.get(&action.id) {
                        let log = result.log_path.clone();
                        menu = menu.item(PopupMenuItem::new(format!("Open {} log", action.name))
                            .on_click(move |_, window, cx| notify_result(app::shell_open(&log), window, cx)));
                    }
                }
                let folder = path.clone();
                menu = menu.separator().item(PopupMenuItem::new("Open folder").icon(IconName::FolderOpen)
                    .on_click(move |_, window, cx| notify_result(app::shell_open(&folder), window, cx)));
                if !primary {
                    let weak = weak.clone();
                    let shared_env = shared_env.clone();
                    menu = menu.item(PopupMenuItem::new("Shared paths…").on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |view, cx| view.shared(&shared_env, window, cx));
                    }));
                    let force_path = path.clone();
                    let force_sender = sender.clone();
                    menu = menu.item(PopupMenuItem::new("Force remove worktree…")
                        .disabled(running || preparing).on_click(move |_, window, cx| {
                            let force_path = force_path.clone();
                            let force_sender = force_sender.clone();
                            let description = format!("Worktree: {}\n\nThis permanently deletes local modified, untracked and ignored files, including files and local commits inside submodules. No backup is created. The worktree branch is kept. Stop all other tools using this worktree before proceeding. Junctions and symbolic links must be removed separately.\n\nIf the folder is already missing, only its Git worktree registration is removed.", force_path.display());
                            window.open_alert_dialog(cx, move |dialog, _, _| {
                                let force_path = force_path.clone();
                                let force_sender = force_sender.clone();
                                dialog.confirm().title("Permanently force remove worktree?")
                                    .description(description.clone()).show_cancel(true)
                                    .on_ok(move |_, _, _| { let _ = force_sender.send(WorkspaceCommand::ForceRemove(force_path.clone())); true })
                            });
                        }));
                }
                let path = path.clone();
                let sender = sender.clone();
                menu.item(PopupMenuItem::new(if running { "Stop environment" } else { "Remove worktree" })
                    .disabled(preparing || (primary && !running)).on_click(move |_, window, cx| {
                        if running { let _ = sender.send(WorkspaceCommand::Stop(path.clone())); }
                        else {
                            let sender = sender.clone(); let path = path.clone();
                            window.open_alert_dialog(cx, move |dialog, _, _| {
                                let sender = sender.clone(); let path = path.clone();
                                dialog.confirm().title("Remove worktree?")
                                    .description("The branch is kept. Worktrees with local changes cannot be removed.")
                                    .show_cancel(true).on_ok(move |_, _, _| { let _ = sender.send(WorkspaceCommand::Remove(path.clone())); true })
                            });
                        }
                    }))
            });
        let (linked, total, issues) = environment.shared;
        let git = match &environment.git {
            Some(Ok(0)) => "Git clean".to_owned(),
            Some(Ok(count)) => format!("{count} change(s)"),
            Some(Err(_)) => "Git unavailable".to_owned(),
            None => "Checking Git…".to_owned(),
        };
        let mut summary = h_flex()
            .gap_3()
            .flex_wrap()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(git)
            .child(
                if preparation_configured
                    && matches!(environment.submodules, crate::git::SubmoduleState::Absent)
                {
                    "Submodules: none".into()
                } else {
                    environment.submodules.description()
                },
            )
            .when(preparation_configured, |row| {
                row.child(format!(
                    "Preparation {:?} · required {} · prepared {} · {}",
                    environment.preparation.status,
                    environment.preparation.required_version,
                    environment.preparation.prepared_version,
                    environment
                        .preparation
                        .steps
                        .last()
                        .map(|s| format!("{}: {}", s.name, s.status))
                        .unwrap_or_default()
                ))
            })
            .child(format!(
                "Shared {linked}/{total}{}",
                if issues > 0 {
                    format!(" · {issues} issue(s)")
                } else {
                    String::new()
                }
            ));
        if environment.builds > 0 {
            summary = summary.child(
                Tag::primary()
                    .small()
                    .child(format!("{} build(s) running", environment.builds)),
            );
        }
        if let Some(result) = &environment.latest_build {
            summary = summary.child(format!("Build: {}", app::action_result_text(result)));
        }
        GroupBox::new()
            .outline()
            .w_full()
            .title(
                h_flex()
                    .gap_2()
                    .child(environment.branch.clone())
                    .when(primary, |row| {
                        row.child(Tag::secondary().small().child("Primary"))
                    }),
            )
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "{}:\\ → {}",
                                        self.snapshot.settings.virtual_drive_letter,
                                        environment.path.display()
                                    )),
                            )
                            .child(if running {
                                Tag::success()
                                    .small()
                                    .child(format!("Running · {}", environment.processes))
                            } else if !environment.submodules.is_ready()
                                || !preparation_ready
                                || preparing
                            {
                                Tag::warning().small().child("Not ready")
                            } else {
                                Tag::secondary().small().child("Stopped")
                            }),
                    )
                    .child(summary)
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(actions)
                            .child(more),
                    ),
            )
    }

    fn shared(&self, environment: &EnvironmentView, window: &mut Window, cx: &mut Context<Self>) {
        let dashboard = cx.entity();
        let view = cx.new(|cx| SharedView {
            environment: environment.clone(),
            sender: self.workspace.commands.clone(),
            dashboard: dashboard.downgrade(),
            _subscription: cx.observe(&dashboard, |_, _, cx| cx.notify()),
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog.title("Shared paths").w(px(620.)).child(view.clone())
        });
    }
}

impl Render for Dashboard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cards = self
            .snapshot
            .environments
            .iter()
            .map(|environment| self.environment(environment, cx).into_any_element())
            .collect::<Vec<_>>();
        let sender = self.workspace.commands.clone();
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .p_5()
            .gap_4()
            .child(
                h_flex()
                    .justify_between()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("ParallelDev"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Parallel environments"),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("quick-fix")
                                    .primary()
                                    .label("Quick Fix")
                                    .icon(IconName::GitBranch)
                                    .disabled(self.snapshot.busy)
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.create(true, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("new-environment")
                                    .label("New environment")
                                    .icon(IconName::Plus)
                                    .disabled(self.snapshot.busy)
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.create(false, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("refresh")
                                    .accessibility_label("Refresh")
                                    .ghost()
                                    .icon(IconName::RefreshCw)
                                    .tooltip("Refresh worktrees")
                                    .disabled(self.snapshot.busy)
                                    .on_click(move |_, _, _| {
                                        let _ = sender.send(WorkspaceCommand::Refresh);
                                    }),
                            )
                            .child(
                                Button::new("theme")
                                    .accessibility_label("Switch theme")
                                    .ghost()
                                    .icon(IconName::SunMoon)
                                    .tooltip("Switch light / dark")
                                    .on_click(|_, window, cx| {
                                        let mode = if cx.theme().mode.is_dark() {
                                            ThemeMode::Light
                                        } else {
                                            ThemeMode::Dark
                                        };
                                        Theme::change(mode, Some(window), cx);
                                    }),
                            )
                            .child(
                                Button::new("settings")
                                    .accessibility_label("Settings")
                                    .ghost()
                                    .icon(IconName::Settings)
                                    .tooltip("Settings")
                                    .on_click(
                                        cx.listener(|view, _, window, cx| {
                                            view.settings(window, cx)
                                        }),
                                    ),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .justify_between()
                    .text_sm()
                    .gap_3()
                    .child(
                        div().text_color(cx.theme().muted_foreground).child(
                            if self
                                .snapshot
                                .settings
                                .repository_path
                                .as_os_str()
                                .is_empty()
                            {
                                "Choose a repository in Settings".to_owned()
                            } else {
                                self.snapshot.settings.repository_path.display().to_string()
                            },
                        ),
                    )
                    .child(format!(
                        "{} environments · base {}",
                        self.snapshot.environments.len(),
                        self.snapshot.settings.default_base_branch
                    )),
            )
            .child(
                div()
                    .id("environments")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(v_flex().gap_4().children(cards).when(
                        self.snapshot.environments.is_empty(),
                        |column| {
                            column.child(
                                GroupBox::new().fill().child(
                                    v_flex()
                                        .gap_3()
                                        .child("Open your primary Git repository to get started.")
                                        .child(
                                            Button::new("configure")
                                                .label("Configure repository")
                                                .primary()
                                                .on_click(cx.listener(|view, _, window, cx| {
                                                    view.settings(window, cx)
                                                })),
                                        ),
                                ),
                            )
                        },
                    )),
            )
            .child(
                h_flex()
                    .justify_between()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(if self.snapshot.busy {
                        "Working…"
                    } else {
                        "Ready"
                    })
                    .child(
                        Button::new("logs")
                            .ghost()
                            .small()
                            .label("Logs folder")
                            .icon(IconName::FolderOpen)
                            .on_click(|_, window, cx| {
                                notify_result(
                                    crate::logging::executable_directory()
                                        .map_err(Into::into)
                                        .and_then(|path| app::shell_open(&path)),
                                    window,
                                    cx,
                                )
                            }),
                    ),
            )
    }
}

fn notify_result(result: AnyResult<()>, window: &mut Window, cx: &mut App) {
    if let Err(error) = result {
        window.push_notification(Notification::error(error.to_string()), cx);
    }
}

fn form_footer(label: &'static str) -> DialogFooter {
    DialogFooter::new()
        .child(DialogClose::new().trigger(|button| button.label("Cancel")))
        .child(DialogAction::new().child(Button::new("confirm-form").primary().label(label)))
}

fn input(value: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    let value = value.into();
    cx.new(|cx| InputState::new(window, cx).default_value(value))
}
fn value(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().to_string()
}

struct CreateView {
    prepare: bool,
    preparation_configured: bool,
    branch: Entity<InputState>,
    existing: Entity<SelectState<SearchableVec<SharedString>>>,
    base: Entity<SelectState<SearchableVec<SharedString>>>,
    path: Entity<InputState>,
    mode: Entity<SelectState<Vec<SharedString>>>,
    quick: bool,
    shared: bool,
    start: bool,
    delphi: bool,
    initialize_submodules: bool,
    no_available_branches: bool,
    _mode_subscription: Subscription,
}
impl CreateView {
    fn new(snapshot: &Snapshot, quick: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = &snapshot.settings;
        let available = snapshot
            .branches
            .iter()
            .filter(|branch| {
                !snapshot
                    .environments
                    .iter()
                    .any(|environment| environment.branch == **branch)
            })
            .cloned()
            .map(SharedString::from)
            .collect::<Vec<_>>();
        let no_available_branches = available.is_empty();
        let mut bases = snapshot.branches.clone();
        bases.extend(snapshot.remote_branches.iter().cloned());
        bases.sort();
        bases.dedup();
        let selected_base = bases
            .iter()
            .position(|branch| branch == &settings.default_base_branch)
            .or_else(|| {
                // A stale local default may have exactly one remote counterpart.
                // Never silently choose between different remotes.
                let matches = bases
                    .iter()
                    .enumerate()
                    .filter(|(_, branch)| {
                        snapshot.remote_branches.contains(branch)
                            && branch
                                .split_once('/')
                                .is_some_and(|(_, name)| name == settings.default_base_branch)
                    })
                    .map(|(index, _)| index)
                    .collect::<Vec<_>>();
                (matches.len() == 1).then(|| matches[0])
            })
            .map(gpui_kit::component::IndexPath::new);
        let mode = cx.new(|cx| {
            SelectState::new(
                vec!["New branch".into(), "Existing branch".into()],
                Some(gpui_kit::component::IndexPath::new(
                    if quick || no_available_branches { 0 } else { 1 },
                )),
                window,
                cx,
            )
        });
        let mode_subscription = cx
            .subscribe(&mode, |_, _, _: &SelectEvent<Vec<SharedString>>, cx| {
                cx.notify()
            });
        Self {
            branch: input(if quick { "fix/" } else { "" }, window, cx),
            prepare: settings.preparation.as_ref().is_some_and(|p| p.enabled),
            preparation_configured: settings.preparation.as_ref().is_some_and(|p| p.enabled),
            existing: cx.new(|cx| {
                SelectState::new(SearchableVec::new(available), None, window, cx).searchable(true)
            }),
            base: cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(
                        bases
                            .into_iter()
                            .map(SharedString::from)
                            .collect::<Vec<_>>(),
                    ),
                    selected_base,
                    window,
                    cx,
                )
                .searchable(true)
            }),
            path: input("", window, cx),
            mode,
            quick,
            shared: false,
            start: quick,
            delphi: quick,
            initialize_submodules: settings.initialize_submodules,
            no_available_branches,
            _mode_subscription: mode_subscription,
        }
    }
    fn create_mode(&self, cx: &App) -> CreateMode {
        if self.quick
            || self
                .mode
                .read(cx)
                .selected_value()
                .is_none_or(|value| value.as_ref() == "New branch")
        {
            CreateMode::New
        } else {
            CreateMode::Existing
        }
    }
    fn request(&self, cx: &App) -> CreateRequest {
        let mode = self.create_mode(cx);
        CreateRequest {
            prepare: self.prepare,
            mode,
            branch: if mode == CreateMode::New {
                value(&self.branch, cx)
            } else {
                self.existing
                    .read(cx)
                    .selected_value()
                    .map(ToString::to_string)
                    .unwrap_or_default()
            },
            base: self
                .base
                .read(cx)
                .selected_value()
                .map(ToString::to_string)
                .unwrap_or_default(),
            path: value(&self.path, cx),
            link_shared_directories: self.shared,
            start_immediately: self.start,
            open_delphi: self.delphi,
            initialize_submodules: self.initialize_submodules,
        }
    }
}
impl Render for CreateView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let new_branch = self.create_mode(cx) == CreateMode::New;
        v_flex()
            .gap_3()
            .child(
                v_form()
                    .when(!self.quick, |form| {
                        form.child(field().label("Mode").child(Select::new(&self.mode)))
                    })
                    .when(new_branch, |form| form.child(
                        field()
                            .label("Branch")
                            .required(true)
                            .child(Input::new(&self.branch).id("new-branch-name")),
                    ).child(field().label("Base branch").required(true).child(Select::new(&self.base).id("base-branch").placeholder("Select base branch"))))
                    .when(!new_branch, |form| form.child(field().label("Existing branch").required(true)
                        .description(if self.no_available_branches { "No available local branches. Create a new branch or release an existing worktree." } else { "Search local branches. Branches already open in a worktree are excluded." })
                        .child(Select::new(&self.existing).id("existing-branch").placeholder("Select existing branch"))))
                    .child(
                        field()
                            .label("Worktree folder")
                            .description("Leave blank to generate from the branch name")
                            .child(path_input(&self.path, true, "create-path")),
                    ),
            )
            .child(
                Checkbox::new("initialize-submodules")
                    .label("Initialize submodules (if this branch has .gitmodules)")
                    .checked(self.initialize_submodules)
                    .on_click(cx.listener(|view, checked, _, cx| { view.initialize_submodules = *checked; cx.notify(); })),
            )
            .when(self.preparation_configured, |view| view.child(
                Checkbox::new("prepare-environment").label("Prepare environment using project profile")
                    .checked(self.prepare).on_click(cx.listener(|view, checked, _, cx| { view.prepare = *checked; cx.notify(); })),
            ))
            .child(
                Checkbox::new("link-shared")
                    .label("Link configured shared paths")
                    .checked(self.shared)
                    .on_click(cx.listener(|view, checked, _, cx| {
                        view.shared = *checked;
                        cx.notify();
                    })),
            )
            .child(
                Checkbox::new("start-environment")
                    .label("Start immediately")
                    .checked(self.start)
                    .on_click(cx.listener(|view, checked, _, cx| {
                        view.start = *checked;
                        cx.notify();
                    })),
            )
            .child(
                Checkbox::new("open-delphi")
                    .label("Open Delphi")
                    .checked(self.delphi)
                    .on_click(cx.listener(|view, checked, _, cx| {
                        view.delphi = *checked;
                        cx.notify();
                    })),
            )
    }
}

fn path_input(
    state: &Entity<InputState>,
    folder: bool,
    id: impl Into<ElementId>,
) -> impl IntoElement {
    let state = state.clone();
    h_flex().gap_2().child(Input::new(&state).w_full()).child(
        Button::new(id)
            .accessibility_label("Browse path")
            .icon(IconName::FolderOpen)
            .tooltip("Browse")
            .on_click(move |_, window, cx| {
                let current = value(&state, cx);
                let mut dialog = rfd::AsyncFileDialog::new().set_parent(window);
                if let Some(parent) = Path::new(&current).parent().filter(|path| path.is_dir()) {
                    dialog = dialog.set_directory(parent);
                }
                // The native modal loop must not re-enter GPUI while its App is borrowed.
                // rfd's async Windows backend runs the dialog on a separate COM thread.
                finish_path_pick(&state, window, cx, async move {
                    let selected = if folder {
                        dialog.pick_folder().await
                    } else {
                        dialog
                            .add_filter("Programs and scripts", &["exe", "cmd", "bat", "com"])
                            .pick_file()
                            .await
                    };
                    selected.map(|handle| handle.path().to_path_buf())
                })
                .detach();
            }),
    )
}

fn editor_folder_input(
    state: &Entity<InputState>,
    repository: &Entity<InputState>,
    id: &'static str,
) -> impl IntoElement {
    let state = state.clone();
    let repository = repository.clone();
    h_flex().gap_2().child(Input::new(&state).w_full()).child(
        Button::new(id)
            .icon(IconName::FolderOpen)
            .accessibility_label("Choose VS Code project folder")
            .tooltip("Choose a folder inside the repository")
            .on_click(move |_, window, cx| {
                let repository = PathBuf::from(value(&repository, cx));
                let dialog = rfd::AsyncFileDialog::new()
                    .set_parent(window)
                    .set_directory(&repository);
                let state = state.downgrade();
                window
                    .spawn(cx, async move |cx| {
                        let Some(selected) = dialog.pick_folder().await else {
                            return;
                        };
                        let relative = repository
                            .canonicalize()
                            .and_then(|root| {
                                selected.path().canonicalize().and_then(|path| {
                                    path.strip_prefix(root).map(Path::to_path_buf).map_err(|_| {
                                        std::io::Error::other(
                                            "Choose a folder inside the repository",
                                        )
                                    })
                                })
                            })
                            .map_err(|error| error.to_string())
                            .and_then(|path| {
                                crate::settings::editor_relative_directory(&path.to_string_lossy())
                                    .map_err(|error| error.to_string())
                            });
                        let _ = cx.update(|window, cx| match relative {
                            Ok(path) => {
                                let _ = state.update(cx, |input, cx| {
                                    input.set_value(path.display().to_string(), window, cx)
                                });
                            }
                            Err(error) => window.push_notification(Notification::error(error), cx),
                        });
                    })
                    .detach();
            }),
    )
}

fn finish_path_pick(
    state: &Entity<InputState>,
    window: &mut Window,
    cx: &mut App,
    selection: impl std::future::Future<Output = Option<PathBuf>> + 'static,
) -> Task<()> {
    let state = state.downgrade();
    window.spawn(cx, async move |cx| {
        crate::logging::write("Debug", "PathPicker", "Opening native path picker");
        let selected = selection.await;
        crate::logging::write(
            "Debug",
            "PathPicker",
            if selected.is_some() {
                "Path selected"
            } else {
                "Picker cancelled or unavailable"
            },
        );
        if let Some(path) = selected {
            let _ = cx.update(|window, cx| {
                let _ = state.update(cx, |state, cx| {
                    state.set_value(path.display().to_string(), window, cx)
                });
            });
        }
    })
}

struct SettingsView {
    preparation: Entity<preparation_ui::PreparationSettings>,
    original: AppSettings,
    tab: usize,
    initialize_submodules: bool,
    repository: Entity<InputState>,
    worktrees: Entity<InputState>,
    drive: Entity<InputState>,
    base: Entity<InputState>,
    git: Entity<InputState>,
    delphi: Entity<InputState>,
    delphi_args: Entity<InputState>,
    code: Entity<InputState>,
    code_client: Entity<InputState>,
    code_server: Entity<InputState>,
    terminal: Entity<InputState>,
    actions: Vec<CommandAction>,
    directories: Vec<String>,
    files: Vec<String>,
    npm: Entity<SelectState<SearchableVec<SharedString>>>,
}
impl SettingsView {
    fn new(settings: AppSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let app = |name| settings.application(name).cloned().unwrap_or_default();
        let delphi = app("Delphi");
        let code = app("VS Code");
        let terminal = app("Terminal");
        let scripts = crate::actions::discover_npm_scripts(&settings.repository_path)
            .unwrap_or_default()
            .into_iter()
            .map(SharedString::from)
            .collect::<Vec<_>>();
        Self {
            preparation: cx
                .new(|cx| preparation_ui::PreparationSettings::new(&settings, window, cx)),
            initialize_submodules: settings.initialize_submodules,
            repository: input(settings.repository_path.display().to_string(), window, cx),
            worktrees: input(settings.worktrees_root.display().to_string(), window, cx),
            drive: input(settings.virtual_drive_letter.to_string(), window, cx),
            base: input(settings.default_base_branch.clone(), window, cx),
            git: input(settings.git_executable.display().to_string(), window, cx),
            delphi: input(delphi.executable_path.display().to_string(), window, cx),
            delphi_args: input(delphi.arguments, window, cx),
            code: input(code.executable_path.display().to_string(), window, cx),
            code_client: input(settings.vs_code_client_directory.clone(), window, cx),
            code_server: input(settings.vs_code_server_directory.clone(), window, cx),
            terminal: input(terminal.executable_path.display().to_string(), window, cx),
            actions: settings.actions.clone(),
            directories: settings.shared_directories.clone(),
            files: settings.shared_files.clone(),
            npm: cx.new(|cx| {
                SelectState::new(SearchableVec::new(scripts), None, window, cx).searchable(true)
            }),
            original: settings,
            tab: 0,
        }
    }
    fn settings(&self, cx: &App) -> AnyResult<AppSettings> {
        let mut settings = self.original.clone();
        settings.initialize_submodules = self.initialize_submodules;
        settings.repository_path = PathBuf::from(value(&self.repository, cx).trim());
        settings.worktrees_root = PathBuf::from(value(&self.worktrees, cx).trim());
        settings.virtual_drive_letter = value(&self.drive, cx)
            .trim()
            .chars()
            .next()
            .ok_or("Drive letter is required")?
            .to_ascii_uppercase();
        settings.default_base_branch = value(&self.base, cx);
        settings.git_executable = PathBuf::from(value(&self.git, cx).trim());
        settings.vs_code_client_directory = value(&self.code_client, cx).trim().to_owned();
        settings.vs_code_server_directory = value(&self.code_server, cx).trim().to_owned();
        let root = format!("{}:\\", settings.virtual_drive_letter);
        for (name, executable, arguments) in [
            (
                "Delphi",
                value(&self.delphi, cx),
                value(&self.delphi_args, cx),
            ),
            ("VS Code", value(&self.code, cx), root.clone()),
            ("Terminal", value(&self.terminal, cx), String::new()),
        ] {
            settings.set_application(ApplicationProfile {
                name: name.to_owned(),
                executable_path: PathBuf::from(executable.trim()),
                arguments,
                working_directory: root.clone(),
            });
        }
        settings.actions = self.actions.clone();
        settings.shared_directories = self.directories.clone();
        settings.shared_files = self.files.clone();
        settings.preparation = self.preparation.read(cx).profile(cx)?;
        crate::settings::validate(&settings)?;
        Ok(settings)
    }
    fn edit_action(&self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let action = index
            .map(|index| self.actions[index].clone())
            .unwrap_or_else(|| CommandAction {
                id: app::new_action_id(),
                name: "New action".to_owned(),
                working_directory: format!("{}:\\", value(&self.drive, cx)),
                ..CommandAction::default()
            });
        let editor = cx.new(|cx| ActionView::new(action, window, cx));
        let weak = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let editor = editor.clone();
            let save = editor.clone();
            let weak = weak.clone();
            dialog
                .title("Configure action")
                .w(px(570.))
                .overlay_closable(false)
                .child(editor)
                .footer(form_footer("Apply action"))
                .on_ok(move |_, window, cx| {
                    let action = save.read(cx).action(cx);
                    if action.name.trim().is_empty()
                        || (action.npm_script.is_none() && action.command.trim().is_empty())
                    {
                        window.push_notification(
                            Notification::error("Name and command are required"),
                            cx,
                        );
                        return false;
                    }
                    let _ = weak.update(cx, |settings, cx| {
                        if let Some(index) = index {
                            settings.actions[index] = action;
                        } else {
                            settings.actions.push(action);
                        }
                        cx.notify();
                    });
                    true
                })
        });
    }
    fn pick_shared(&mut self, file: bool, window: &mut Window, cx: &mut Context<Self>) {
        let repository = PathBuf::from(value(&self.repository, cx));
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_directory(&repository);
        cx.spawn_in(window, async move |view, cx| {
            crate::logging::write("Debug", "PathPicker", "Opening native shared path picker");
            let selected = if file {
                dialog
                    .add_filter("Runtime libraries", &["dll", "bpl", "ocx", "lib"])
                    .add_filter("All files", &["*"])
                    .pick_file()
                    .await
            } else {
                dialog.pick_folder().await
            };
            crate::logging::write(
                "Debug",
                "PathPicker",
                if selected.is_some() {
                    "Shared path selected"
                } else {
                    "Picker cancelled or unavailable"
                },
            );
            if let Some(selected) = selected {
                let relative = repository
                    .canonicalize()
                    .and_then(|root| selected.path().canonicalize().map(|path| (root, path)))
                    .ok()
                    .and_then(|(root, path)| {
                        path.strip_prefix(root)
                            .ok()
                            .filter(|path| !path.as_os_str().is_empty())
                            .map(|path| path.to_string_lossy().into_owned())
                    });
                let _ = view.update_in(cx, |view, window, cx| {
                    if let Some(relative) = relative {
                        let entries = if file {
                            &mut view.files
                        } else {
                            &mut view.directories
                        };
                        if !entries
                            .iter()
                            .any(|entry| entry.eq_ignore_ascii_case(&relative))
                        {
                            entries.push(relative);
                        }
                        cx.notify();
                    } else {
                        window.push_notification(
                            Notification::error("Choose a path inside the primary repository"),
                            cx,
                        );
                    }
                });
            }
        })
        .detach();
    }
}
impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = v_flex().gap_3();
        match self.tab {
            0 => {
                content = content.child(
                    Checkbox::new("default-initialize-submodules")
                        .label("Initialize submodules when creating an environment")
                        .checked(self.initialize_submodules)
                        .on_click(cx.listener(|view, checked, _, cx| {
                            view.initialize_submodules = *checked;
                            cx.notify();
                        })),
                );
                content = content.child(
                    v_form()
                        .child(field().label("Repository").child(path_input(
                            &self.repository,
                            true,
                            "repository-picker",
                        )))
                        .child(field().label("Worktrees folder").child(path_input(
                            &self.worktrees,
                            true,
                            "worktree-picker",
                        )))
                        .child(
                            field()
                                .label("Virtual drive")
                                .child(Input::new(&self.drive)),
                        )
                        .child(
                            field()
                                .label("Default base branch")
                                .child(Input::new(&self.base)),
                        )
                        .child(field().label("Git executable").child(path_input(
                            &self.git,
                            false,
                            "git-picker",
                        ))),
                );
            }
            1 => {
                content = content.child(
                    v_form()
                        .child(field().label("Delphi").child(path_input(
                            &self.delphi,
                            false,
                            "delphi-picker",
                        )))
                        .child(
                            field()
                                .label("Delphi arguments")
                                .child(Input::new(&self.delphi_args)),
                        )
                        .child(field().label("VS Code / Insiders").child(path_input(
                            &self.code,
                            false,
                            "code-picker",
                        )))
                        .child(
                            field()
                                .label("VS Code Client folder")
                                .description("Relative to each worktree, for example Client")
                                .child(editor_folder_input(
                                    &self.code_client,
                                    &self.repository,
                                    "code-client-picker",
                                )),
                        )
                        .child(
                            field()
                                .label("VS Code Server folder")
                                .description(
                                    "Relative to each worktree, for example Server or Backend",
                                )
                                .child(editor_folder_input(
                                    &self.code_server,
                                    &self.repository,
                                    "code-server-picker",
                                )),
                        )
                        .child(field().label("Terminal").child(path_input(
                            &self.terminal,
                            false,
                            "terminal-picker",
                        ))),
                );
            }
            2 => {
                content = content.child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("add-action")
                                .label("Add command")
                                .icon(IconName::Plus)
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.edit_action(None, window, cx)
                                })),
                        )
                        .child(Select::new(&self.npm).placeholder("npm script").w(px(220.)))
                        .child(Button::new("add-npm").label("Add npm script").on_click(
                            cx.listener(|view, _, _, cx| {
                                if let Some(script) = view.npm.read(cx).selected_value().cloned() {
                                    view.actions.push(CommandAction {
                                        id: app::new_action_id(),
                                        name: script.to_string(),
                                        npm_script: Some(script.to_string()),
                                        pinned: false,
                                        kind: CommandActionKind::Script,
                                        working_directory: format!(
                                            "{}:\\Client",
                                            value(&view.drive, cx)
                                        ),
                                        ..CommandAction::default()
                                    });
                                    cx.notify();
                                }
                            }),
                        ))
                        .child(
                            Button::new("refresh-npm")
                                .accessibility_label("Refresh npm scripts")
                                .ghost()
                                .icon(IconName::RefreshCw)
                                .tooltip("Read Client/package.json")
                                .on_click(cx.listener(|view, _, window, cx| {
                                    match crate::actions::discover_npm_scripts(Path::new(&value(
                                        &view.repository,
                                        cx,
                                    ))) {
                                        Ok(scripts) => {
                                            view.npm = cx.new(|cx| {
                                                SelectState::new(
                                                    SearchableVec::new(
                                                        scripts
                                                            .into_iter()
                                                            .map(SharedString::from)
                                                            .collect::<Vec<_>>(),
                                                    ),
                                                    None,
                                                    window,
                                                    cx,
                                                )
                                                .searchable(true)
                                            });
                                            cx.notify();
                                        }
                                        Err(error) => window.push_notification(
                                            Notification::error(error.to_string()),
                                            cx,
                                        ),
                                    }
                                })),
                        ),
                );
                for (index, action) in self.actions.iter().enumerate() {
                    content = content.child(
                        GroupBox::new().outline().child(
                            h_flex()
                                .gap_2()
                                .justify_between()
                                .child(
                                    v_flex().gap_1().child(action.name.clone()).child(
                                        div()
                                            .text_sm()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(if let Some(script) = &action.npm_script {
                                                format!("npm run {script}")
                                            } else {
                                                action.command.clone()
                                            }),
                                    ),
                                )
                                .child(
                                    h_flex()
                                        .gap_1()
                                        .child(
                                            Checkbox::new(("pin", index))
                                                .label("Pin")
                                                .checked(action.pinned)
                                                .on_click(cx.listener(
                                                    move |view, checked, _, cx| {
                                                        view.actions[index].pinned = *checked;
                                                        cx.notify();
                                                    },
                                                )),
                                        )
                                        .child(
                                            Button::new(("up", index))
                                                .accessibility_label("Move action up")
                                                .ghost()
                                                .small()
                                                .icon(IconName::ArrowUp)
                                                .disabled(index == 0)
                                                .on_click(cx.listener(move |view, _, _, cx| {
                                                    view.actions.swap(index, index - 1);
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new(("down", index))
                                                .accessibility_label("Move action down")
                                                .ghost()
                                                .small()
                                                .icon(IconName::ArrowDown)
                                                .disabled(index + 1 == self.actions.len())
                                                .on_click(cx.listener(move |view, _, _, cx| {
                                                    view.actions.swap(index, index + 1);
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new(("edit", index))
                                                .small()
                                                .label("Edit")
                                                .on_click(cx.listener(
                                                    move |view, _, window, cx| {
                                                        view.edit_action(Some(index), window, cx)
                                                    },
                                                )),
                                        )
                                        .child(
                                            Button::new(("delete", index))
                                                .accessibility_label("Remove action")
                                                .ghost()
                                                .small()
                                                .icon(IconName::Trash)
                                                .on_click(cx.listener(move |view, _, _, cx| {
                                                    view.actions.remove(index);
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        ),
                    );
                }
                content = content.child(div().text_sm().text_color(cx.theme().muted_foreground).child("npm actions run from the selected environment's Client folder. Dependencies are not installed automatically."));
            }
            4 => {
                let repository = PathBuf::from(value(&self.repository, cx));
                self.preparation
                    .update(cx, |view, _| view.set_repository(repository));
                content = content.child(self.preparation.clone());
            }
            _ => {
                for (file, entries) in [
                    (false, self.directories.clone()),
                    (true, self.files.clone()),
                ] {
                    content = content.child(
                        h_flex()
                            .justify_between()
                            .child(if file {
                                "Shared files (hard links)"
                            } else {
                                "Shared folders (junctions)"
                            })
                            .child(
                                Button::new(if file { "add-file" } else { "add-folder" })
                                    .label("Browse…")
                                    .icon(IconName::Plus)
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        view.pick_shared(file, window, cx)
                                    })),
                            ),
                    );
                    for (index, relative) in entries.into_iter().enumerate() {
                        content = content.child(
                            h_flex().justify_between().child(relative).child(
                                Button::new(SharedString::from(format!("shared-{file}-{index}")))
                                    .ghost()
                                    .small()
                                    .icon(IconName::Trash)
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        if file {
                                            view.files.remove(index);
                                        } else {
                                            view.directories.remove(index);
                                        }
                                        cx.notify();
                                    })),
                            ),
                        );
                    }
                }
            }
        }
        let _ = window;
        v_flex()
            .gap_4()
            .child(
                TabBar::new("settings-tabs")
                    .segmented()
                    .selected_index(self.tab)
                    .children(
                        [
                            "Workspace",
                            "Applications",
                            "Actions",
                            "Shared paths",
                            "Preparation",
                        ]
                        .into_iter()
                        .map(Tab::from),
                    )
                    .on_click(cx.listener(|view, index, _, cx| {
                        view.tab = *index;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("settings-content")
                    .h(px(430.))
                    .overflow_y_scroll()
                    .child(content),
            )
    }
}

struct ActionView {
    original: CommandAction,
    name: Entity<InputState>,
    command: Entity<InputState>,
    args: Entity<InputState>,
    directory: Entity<InputState>,
    kind: Entity<SelectState<Vec<SharedString>>>,
}
impl ActionView {
    fn new(action: CommandAction, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            name: input(action.name.clone(), window, cx),
            command: input(action.command.clone(), window, cx),
            args: input(action.arguments.clone(), window, cx),
            directory: input(action.working_directory.clone(), window, cx),
            kind: cx.new(|cx| {
                SelectState::new(
                    vec!["Build".into(), "Script".into()],
                    Some(gpui_kit::component::IndexPath::new(
                        if action.kind == CommandActionKind::Build {
                            0
                        } else {
                            1
                        },
                    )),
                    window,
                    cx,
                )
            }),
            original: action,
        }
    }
    fn action(&self, cx: &App) -> CommandAction {
        let mut action = self.original.clone();
        action.name = value(&self.name, cx);
        action.command = value(&self.command, cx);
        action.arguments = value(&self.args, cx);
        action.working_directory = value(&self.directory, cx);
        action.kind = if self
            .kind
            .read(cx)
            .selected_value()
            .is_some_and(|kind| kind.as_ref() == "Script")
        {
            CommandActionKind::Script
        } else {
            CommandActionKind::Build
        };
        action
    }
}
impl Render for ActionView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_form()
            .child(field().label("Name").child(Input::new(&self.name)))
            .child(field().label("Type").child(Select::new(&self.kind)))
            .when(self.original.npm_script.is_none(), |form| {
                form.child(field().label("Command").child(path_input(
                    &self.command,
                    false,
                    "action-command",
                )))
                .child(field().label("Arguments").child(Input::new(&self.args)))
                .child(field().label("Working directory").child(path_input(
                    &self.directory,
                    true,
                    "action-directory",
                )))
            })
            .when_some(self.original.npm_script.clone(), |form, script| {
                form.child(
                    field()
                        .label("npm script")
                        .child(format!("npm run {script}")),
                )
            })
    }
}

struct SharedView {
    environment: EnvironmentView,
    sender: Sender<WorkspaceCommand>,
    dashboard: WeakEntity<Dashboard>,
    _subscription: Subscription,
}
impl Render for SharedView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(dashboard) = self.dashboard.upgrade()
            && let Some(environment) = dashboard
                .read(cx)
                .snapshot
                .environments
                .iter()
                .find(|environment| environment.path == self.environment.path)
        {
            self.environment = environment.clone();
        }
        let mut rows = v_flex()
            .gap_3()
            .child("Links share the same data with the primary checkout.");
        for shared in &self.environment.shared_paths {
            let file = shared.file;
            let relative = &shared.relative;
            let sender = self.sender.clone();
            let path = self.environment.path.clone();
            let relative = relative.clone();
            rows = rows.child(h_flex().justify_between().gap_2().child(format!("{relative} · {}", shared.status))
                .child(Button::new(SharedString::from(format!("link-{relative}"))).small().disabled(shared.linked).label(if file { "Relink file…" } else { "Link folder" })
                    .on_click(move |_, window, cx| {
                        if file {
                            let sender = sender.clone(); let path = path.clone(); let relative = relative.clone();
                            window.open_alert_dialog(cx, move |dialog, _, _| {
                                let sender = sender.clone(); let path = path.clone(); let relative = relative.clone();
                                dialog.confirm().title("Relink shared file?").description("The worktree copy will be replaced with the primary file. Both will refer to the same data.")
                                    .show_cancel(true).on_ok(move |_, _, _| { let _ = sender.send(WorkspaceCommand::LinkFile(path.clone(), relative.clone(), true)); true })
                            });
                        } else { let _ = sender.send(WorkspaceCommand::LinkDirectory(path.clone(), relative.clone())); }
                    })));
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::{AppAssets, CreateView, Dashboard, finish_path_pick, form_footer, input, value};
    use gpui_kit::component::WindowExt;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        AppContext, Context, IntoElement, Render, TestAppContext, Window, WindowOptions, div,
    };
    use std::cell::Cell;
    use std::rc::Rc;

    struct DialogHost;
    impl Render for DialogHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui_kit::test]
    async fn path_picker_selection_cancel_and_closed_form_are_safe(cx: &mut TestAppContext) {
        let (handle, _) = cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| DialogHost))
                .unwrap()
        });
        let state = cx
            .update_window(handle, |_, window, cx| input("original", window, cx))
            .unwrap();
        let selected = std::path::PathBuf::from("C:/fixture/worktrees");
        let task = cx
            .update_window(handle, |_, window, cx| {
                let task = finish_path_pick(
                    &state,
                    window,
                    cx,
                    std::future::ready(Some(selected.clone())),
                );
                assert_eq!(
                    value(&state, cx),
                    "original",
                    "picker completion must be deferred"
                );
                task
            })
            .unwrap();
        task.await;
        cx.update(|cx| assert_eq!(value(&state, cx), selected.display().to_string()));
        let task = cx
            .update_window(handle, |_, window, cx| {
                finish_path_pick(&state, window, cx, std::future::ready(None))
            })
            .unwrap();
        task.await;
        cx.update(|cx| {
            assert_eq!(
                value(&state, cx),
                selected.display().to_string(),
                "cancel must preserve input"
            )
        });
        let task = cx
            .update_window(handle, |_, window, cx| {
                finish_path_pick(&state, window, cx, std::future::ready(Some(selected)))
            })
            .unwrap();
        drop(state);
        task.await;
    }

    #[gpui_kit::test]
    fn editor_buttons_send_distinct_targets_and_settings_save_relative_folders(
        cx: &mut TestAppContext,
    ) {
        use crate::app::{EnvironmentView, Snapshot, WorkspaceCommand};
        let (sender, requests) = std::sync::mpsc::channel();
        let (_updates, snapshots) = std::sync::mpsc::channel();
        let path = std::path::PathBuf::from("C:/fixture");
        let snapshot = Snapshot {
            environments: vec![EnvironmentView {
                preparation: Default::default(),
                path: path.clone(),
                branch: "master".into(),
                primary: true,
                processes: 0,
                builds: 0,
                git: None,
                shared: (0, 0, 0),
                latest_build: None,
                results: Default::default(),
                shared_paths: Vec::new(),
                submodules: Default::default(),
            }],
            ..Snapshot::default()
        };
        let (handle, _) = cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| Dashboard {
                    workspace: crate::app::WorkspaceClient {
                        commands: sender,
                        updates: snapshots,
                    },
                    snapshot,
                    last_revision: 0,
                    confirmed_stop: None,
                    initial_notice: true,
                })
            })
            .unwrap()
        });
        for target in ["VS Code Client", "VS Code Server"] {
            cx.update_window(handle, |_, window, cx| {
                window.draw(cx).clear(cx);
                window.click(
                    gpui_kit::SharedString::from(format!("{}-{target}", path.display())),
                    cx,
                );
            })
            .unwrap();
            match requests.try_recv().unwrap() {
                WorkspaceCommand::Launch(selected, name) => {
                    assert_eq!(selected, path);
                    assert_eq!(name, target);
                }
                _ => panic!("wrong editor command"),
            }
        }
        let (handle, view) = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| super::SettingsView::new(Default::default(), window, cx))
            })
            .unwrap()
        });
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.tab = 1;
                cx.notify();
            });
            window.draw(cx).clear(cx);
            assert!(window.find("code-client-picker").visible());
            assert!(window.find("code-server-picker").visible());
            let client = view.read(cx).code_client.clone();
            let server = view.read(cx).code_server.clone();
            client.update(cx, |input, cx| input.set_value("./Frontend", window, cx));
            server.update(cx, |input, cx| input.set_value("Backend", window, cx));
            let settings = view.read(cx).settings(cx).unwrap();
            assert_eq!(settings.vs_code_client_directory, "./Frontend");
            assert_eq!(settings.vs_code_server_directory, "Backend");
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn remote_base_selection_preserves_remote_and_rejects_ambiguous_default(
        cx: &mut TestAppContext,
    ) {
        for (locals, remotes, expected) in [
            (
                vec!["feature/current"],
                vec!["origin/master"],
                "origin/master",
            ),
            (vec!["master"], vec!["origin/master"], "master"),
            (
                vec!["feature/current"],
                vec!["origin/master", "upstream/master"],
                "",
            ),
            (vec!["main"], vec![], ""),
        ] {
            let snapshot = crate::app::Snapshot {
                branches: locals.into_iter().map(String::from).collect(),
                remote_branches: remotes.into_iter().map(String::from).collect(),
                ..Default::default()
            };
            let (handle, form) = cx.update(|cx| {
                gpui_kit::init(cx);
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| CreateView::new(&snapshot, true, window, cx))
                })
                .unwrap()
            });
            cx.update_window(handle, |_, _, cx| {
                assert_eq!(form.read(cx).request(cx).base, expected);
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn branch_search_filters_typed_queries_and_restores_after_clear(cx: &mut TestAppContext) {
        use crate::app::Snapshot;
        let snapshot = Snapshot {
            branches: vec![
                "feature/long-name".into(),
                "fix/ready".into(),
                "master".into(),
            ],
            ..Snapshot::default()
        };
        let (handle, form) = cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| CreateView::new(&snapshot, false, window, cx))
            })
            .unwrap()
        });
        cx.update_window(handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.click("existing-branch", cx);
            window.draw(cx).clear(cx);
        })
        .unwrap();
        cx.simulate_input(handle, "READY");
        cx.background_executor
            .advance_clock(std::time::Duration::from_millis(150));
        cx.run_until_parked();
        cx.simulate_keystrokes(handle, "enter");
        cx.update(|cx| assert_eq!(form.read(cx).request(cx).branch, "fix/ready"));

        cx.update_window(handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.click("existing-branch", cx);
            window.draw(cx).clear(cx);
        })
        .unwrap();
        cx.simulate_input(handle, "not-a-branch");
        cx.background_executor
            .advance_clock(std::time::Duration::from_millis(150));
        cx.run_until_parked();
        cx.simulate_keystrokes(handle, "enter");
        cx.update(|cx| {
            assert_eq!(
                form.read(cx).request(cx).branch,
                "fix/ready",
                "an empty search must not change the selected branch"
            )
        });
        cx.simulate_keystrokes(handle, "ctrl-a backspace");
        cx.simulate_input(handle, "LONG");
        cx.background_executor
            .advance_clock(std::time::Duration::from_millis(150));
        cx.run_until_parked();
        cx.simulate_keystrokes(handle, "enter");
        cx.update(|cx| assert_eq!(form.read(cx).request(cx).branch, "feature/long-name"));
    }

    #[gpui_kit::test]
    fn creation_uses_available_branch_selection_and_keeps_new_branch_input(
        cx: &mut TestAppContext,
    ) {
        use crate::app::{CreateMode, EnvironmentView, Snapshot};
        use gpui_kit::SharedString;
        let snapshot = Snapshot {
            branches: vec![
                "master".to_owned(),
                "fix/ready".to_owned(),
                "feature/long-name".to_owned(),
            ],
            environments: vec![EnvironmentView {
                preparation: Default::default(),
                path: "C:/fixture".into(),
                branch: "master".to_owned(),
                primary: true,
                processes: 0,
                builds: 0,
                git: None,
                shared: (0, 0, 0),
                latest_build: None,
                results: Default::default(),
                shared_paths: Vec::new(),
                submodules: Default::default(),
            }],
            ..Snapshot::default()
        };
        let (handle, form) = cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| CreateView::new(&snapshot, false, window, cx))
            })
            .unwrap()
        });
        cx.update_window(handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            assert!(window.find("existing-branch").visible());
            assert!(window.try_find("new-branch-name").is_none());
            assert!(window.try_find("base-branch").is_none());
            let existing = form.read(cx).existing.clone();
            existing.update(cx, |select, cx| {
                select.set_selected_value(&SharedString::from("master"), window, cx)
            });
            assert!(
                form.read(cx).request(cx).branch.is_empty(),
                "occupied branch was offered"
            );
            existing.update(cx, |select, cx| {
                select.set_selected_value(&SharedString::from("fix/ready"), window, cx)
            });
            let request = form.read(cx).request(cx);
            assert!(request.mode == CreateMode::Existing);
            assert_eq!(request.branch, "fix/ready");
            let mode = form.read(cx).mode.clone();
            mode.update(cx, |select, cx| {
                select.set_selected_value(&SharedString::from("New branch"), window, cx);
                cx.emit(gpui_kit::component::select::SelectEvent::Confirm(Some(
                    SharedString::from("New branch"),
                )));
            });
        })
        .unwrap();
        cx.update_window(handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            assert!(window.find("new-branch-name").visible());
            assert!(window.find("base-branch").visible());
            assert!(window.try_find("existing-branch").is_none());
            let branch = form.read(cx).branch.clone();
            branch.update(cx, |input, cx| input.set_value("fix/new", window, cx));
            let request = form.read(cx).request(cx);
            assert!(request.mode == CreateMode::New);
            assert_eq!(request.branch, "fix/new");
            assert_eq!(request.base, "master");
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn form_footer_dispatches_confirmation_and_keeps_invalid_form_open(cx: &mut TestAppContext) {
        let commits = Rc::new(Cell::new(0));
        let valid = Rc::new(Cell::new(false));
        let (handle, _) = cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| DialogHost))
                .unwrap()
        });
        cx.update_window(handle, |_, window, cx| {
            let commits = commits.clone();
            let valid = valid.clone();
            window.open_dialog(cx, move |dialog, _, _| {
                let commits = commits.clone();
                let valid = valid.clone();
                dialog
                    .title("Settings")
                    .footer(form_footer("Save settings"))
                    .on_ok(move |_, _, _| {
                        if !valid.get() {
                            return false;
                        }
                        commits.set(commits.get() + 1);
                        true
                    })
            });
            window.draw(cx).clear(cx);
            window.click("confirm-form", cx);
            assert!(window.has_active_dialog(cx));
        })
        .unwrap();
        assert_eq!(commits.get(), 0);
        valid.set(true);
        cx.update_window(handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.click("confirm-form", cx);
        })
        .unwrap();
        assert_eq!(commits.get(), 1);
    }

    #[test]
    fn application_and_component_icons_are_available_without_external_files() {
        use gpui_kit::AssetSource;
        for path in [
            "icons/settings.svg",
            "icons/check.svg",
            "icons/git-branch.svg",
            "icons/sun-moon.svg",
            "icons/terminal.svg",
        ] {
            assert!(AppAssets.load(path).unwrap().is_some(), "missing {path}");
        }
    }

    #[gpui_kit::test]
    fn dashboard_commands_are_available_in_light_and_dark_themes(cx: &mut TestAppContext) {
        use gpui_kit::component::{ActiveTheme, Theme, ThemeMode};
        let (sender, _requests) = std::sync::mpsc::channel();
        let (_updates, snapshots) = std::sync::mpsc::channel();
        let (handle, _) = cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| Dashboard {
                    workspace: crate::app::WorkspaceClient {
                        commands: sender,
                        updates: snapshots,
                    },
                    snapshot: crate::app::Snapshot::default(),
                    last_revision: 0,
                    confirmed_stop: None,
                    initial_notice: true,
                })
            })
            .unwrap()
        });
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            cx.update_window(handle, |_, window, cx| {
                Theme::change(mode, Some(window), cx);
                window.draw(cx).clear(cx);
                for id in [
                    "quick-fix",
                    "new-environment",
                    "settings",
                    "theme",
                    "refresh",
                ] {
                    assert!(window.find(id).visible(), "missing {id} in {mode:?}");
                }
                assert_eq!(cx.theme().mode, mode);
            })
            .unwrap();
        }
    }
}
