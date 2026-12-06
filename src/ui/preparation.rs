use super::*;
use crate::preparation::{
    FileRule, Placement, PreparationCommand, PreparationProfile, PreparationRecord, Source,
};

pub struct PreparationSettings {
    enabled: bool,
    repository: PathBuf,
    deps: Entity<InputState>,
    version: Entity<InputState>,
    metadata_zip: Entity<InputState>,
    rules: Vec<FileRule>,
    commands: Vec<PreparationCommand>,
}
impl PreparationSettings {
    pub fn set_repository(&mut self, path: PathBuf) {
        self.repository = path;
    }
    pub fn new(settings: &AppSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let profile = settings.preparation.clone().unwrap_or_default();
        Self {
            enabled: profile.enabled,
            repository: settings.repository_path.clone(),
            deps: input(
                profile.dependencies_repository.display().to_string(),
                window,
                cx,
            ),
            version: input(profile.version_file, window, cx),
            metadata_zip: input(profile.metadata_zip, window, cx),
            rules: profile.rules,
            commands: profile.commands,
        }
    }
    pub fn profile(&self, cx: &App) -> AnyResult<Option<PreparationProfile>> {
        let profile = PreparationProfile {
            enabled: self.enabled,
            dependencies_repository: PathBuf::from(value(&self.deps, cx).trim()),
            version_file: value(&self.version, cx),
            metadata_zip: value(&self.metadata_zip, cx).trim().to_owned(),
            rules: self.rules.clone(),
            commands: self.commands.clone(),
        };
        profile.validate(std::iter::empty())?;
        Ok(Some(profile))
    }
    fn template(&self, company_dev: bool, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        let profile = PreparationProfile::template_for(company_dev);
        let description = format!(
            "Replace the current rules and commands with this editable example?\n\n{}\n\nCommands (initially disabled):\n{}\n\nChoose your dependencies repository afterwards. Shared packages/cef junctions are disabled. Bash/npm executables must be configured explicitly.",
            profile
                .rules
                .iter()
                .map(|r| format!("{}{}", if r.enabled { "" } else { "[disabled] " }, r.name))
                .collect::<Vec<_>>()
                .join("\n"),
            profile
                .commands
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            let profile = profile.clone();
            dialog
                .confirm()
                .title(if company_dev {
                    "company-dev template preview"
                } else {
                    "worktree-tools template preview"
                })
                .description(description.clone())
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.rules = profile.rules.clone();
                        view.commands = profile.commands.clone();
                        cx.notify();
                    });
                    true
                })
        });
    }
    fn edit_rule(&self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let rule = index.map(|i| self.rules[i].clone()).unwrap_or_default();
        let deps = PathBuf::from(value(&self.deps, cx));
        let repository = self.repository.clone();
        let editor = cx.new(|cx| RuleEditor::new(rule, repository, deps, window, cx));
        let weak = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let editor = editor.clone();
            let weak = weak.clone();
            dialog
                .title("Preparation file rule")
                .w(px(620.))
                .overlay_closable(false)
                .child(editor.clone())
                .footer(form_footer("Apply rule"))
                .on_ok(move |_, window, cx| match editor.read(cx).rule(cx) {
                    Ok(rule) => {
                        let _ = weak.update(cx, |view, cx| {
                            if let Some(i) = index {
                                view.rules[i] = rule;
                            } else {
                                view.rules.push(rule);
                            }
                            cx.notify();
                        });
                        true
                    }
                    Err(e) => {
                        window.push_notification(Notification::error(e.to_string()), cx);
                        false
                    }
                })
        });
    }
    fn edit_command(&self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let command = index.map(|i| self.commands[i].clone()).unwrap_or_default();
        let editor = cx.new(|cx| CommandEditor::new(command, self.repository.clone(), window, cx));
        let weak = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let editor = editor.clone();
            let weak = weak.clone();
            dialog
                .title("Preparation command")
                .w(px(600.))
                .overlay_closable(false)
                .child(editor.clone())
                .footer(form_footer("Apply command"))
                .on_ok(move |_, window, cx| match editor.read(cx).command(cx) {
                    Ok(command) => {
                        let _ = weak.update(cx, |view, cx| {
                            if let Some(i) = index {
                                view.commands[i] = command;
                            } else {
                                view.commands.push(command);
                            }
                            cx.notify();
                        });
                        true
                    }
                    Err(e) => {
                        window.push_notification(Notification::error(e.to_string()), cx);
                        false
                    }
                })
        });
    }
}
impl Render for PreparationSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = v_flex().gap_3()
            .child(Checkbox::new("prep-enabled").label("Enable project preparation").checked(self.enabled).on_click(cx.listener(|view, checked, _, cx| { view.enabled = *checked; cx.notify(); })))
            .child(v_form().child(field().label("Dependencies repository (optional for file-only profiles)").child(path_input(&self.deps, true, "prep-deps")))
                .child(field().label("Version file inside each environment").child(relative_input(&self.version, self.repository.clone(), "prep-version"))))
            .child(v_form().child(field().label("Metadata ZIP (optional)").description("Use gitlab for the configured GitLab job, local for cache only, or a ZIP location containing {commit}").child(Input::new(&self.metadata_zip))))
            .child(h_flex().gap_2()
                .child(Button::new("prep-template-company").label("Use company-dev example…").on_click(cx.listener(|view, _, window, cx| view.template(true, window, cx))))
                .child(Button::new("prep-template").label("Fill from worktree-tools example…").on_click(cx.listener(|view, _, window, cx| view.template(false, window, cx)))))
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Rules and commands run in the order shown. Fetch tags is explicit in the environment menu. Commands must use paths relative to the environment; the configured virtual drive is applied at launch."))
            .child(h_flex().justify_between().child("File rules").child(Button::new("prep-add-rule").small().label("Add rule").on_click(cx.listener(|view, _, window, cx| view.edit_rule(None, window, cx)))));
        for (i, rule) in self.rules.iter().enumerate() {
            content = content.child(
                GroupBox::new().outline().child(
                    v_flex()
                        .gap_2()
                        .child(format!(
                            "{} · {:?} · {} → {}",
                            rule.name, rule.mode, rule.from, rule.to
                        ))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Checkbox::new(("rule-enabled", i))
                                        .label("Enabled")
                                        .checked(rule.enabled)
                                        .on_click(cx.listener(move |view, checked, _, cx| {
                                            view.rules[i].enabled = *checked;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Checkbox::new(("rule-required", i))
                                        .label("Required")
                                        .checked(rule.required)
                                        .on_click(cx.listener(move |view, checked, _, cx| {
                                            view.rules[i].required = *checked;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(("rule-up", i))
                                        .small()
                                        .label("↑")
                                        .disabled(i == 0)
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.rules.swap(i, i - 1);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(("rule-down", i))
                                        .small()
                                        .label("↓")
                                        .disabled(i + 1 == self.rules.len())
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.rules.swap(i, i + 1);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(("rule-edit", i))
                                        .small()
                                        .label("Edit")
                                        .on_click(cx.listener(move |view, _, window, cx| {
                                            view.edit_rule(Some(i), window, cx)
                                        })),
                                )
                                .child(
                                    Button::new(("rule-remove", i))
                                        .small()
                                        .label("Remove")
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.rules.remove(i);
                                            cx.notify();
                                        })),
                                ),
                        ),
                ),
            );
        }
        content = content.child(
            h_flex()
                .justify_between()
                .child("Commands (after all file rules)")
                .child(
                    Button::new("prep-add-command")
                        .small()
                        .label("Add command")
                        .on_click(
                            cx.listener(|view, _, window, cx| view.edit_command(None, window, cx)),
                        ),
                ),
        );
        for (i, command) in self.commands.iter().enumerate() {
            content = content.child(
                GroupBox::new().outline().child(
                    v_flex()
                        .gap_2()
                        .child(format!(
                            "{} · {} {}",
                            command.name, command.command, command.arguments
                        ))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Checkbox::new(("cmd-enabled", i))
                                        .label("Enabled")
                                        .checked(command.enabled)
                                        .on_click(cx.listener(move |view, checked, _, cx| {
                                            view.commands[i].enabled = *checked;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Checkbox::new(("cmd-required", i))
                                        .label("Required")
                                        .checked(command.required)
                                        .on_click(cx.listener(move |view, checked, _, cx| {
                                            view.commands[i].required = *checked;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(("cmd-up", i))
                                        .small()
                                        .label("↑")
                                        .disabled(i == 0)
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.commands.swap(i, i - 1);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(("cmd-down", i))
                                        .small()
                                        .label("↓")
                                        .disabled(i + 1 == self.commands.len())
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.commands.swap(i, i + 1);
                                            cx.notify();
                                        })),
                                )
                                .child(Button::new(("cmd-edit", i)).small().label("Edit").on_click(
                                    cx.listener(move |view, _, window, cx| {
                                        view.edit_command(Some(i), window, cx)
                                    }),
                                ))
                                .child(
                                    Button::new(("cmd-remove", i))
                                        .small()
                                        .label("Remove")
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.commands.remove(i);
                                            cx.notify();
                                        })),
                                ),
                        ),
                ),
            );
        }
        content
    }
}

fn selection(
    values: &[&str],
    index: usize,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SelectState<Vec<SharedString>>> {
    cx.new(|cx| {
        SelectState::new(
            values
                .iter()
                .map(|v| SharedString::from(v.to_string()))
                .collect(),
            Some(gpui_kit::component::IndexPath::new(index)),
            window,
            cx,
        )
    })
}
fn selected(entity: &Entity<SelectState<Vec<SharedString>>>, cx: &App) -> String {
    entity
        .read(cx)
        .selected_value()
        .map(ToString::to_string)
        .unwrap_or_default()
}
struct RuleEditor {
    _source_subscription: Subscription,
    original: FileRule,
    name: Entity<InputState>,
    from: Entity<InputState>,
    to: Entity<InputState>,
    patterns: Entity<InputState>,
    source: Entity<SelectState<Vec<SharedString>>>,
    mode: Entity<SelectState<Vec<SharedString>>>,
    repository: PathBuf,
    dependencies: PathBuf,
}
impl RuleEditor {
    fn new(
        rule: FileRule,
        repository: PathBuf,
        dependencies: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let source = selection(
            &["Primary", "Dependencies", "Environment"],
            match rule.source {
                Source::Primary => 0,
                Source::Dependencies => 1,
                Source::Environment => 2,
            },
            window,
            cx,
        );
        let subscription = cx.subscribe(&source, |_, _, _: &SelectEvent<Vec<SharedString>>, cx| {
            cx.notify()
        });
        Self {
            _source_subscription: subscription,
            name: input(&rule.name, window, cx),
            from: input(&rule.from, window, cx),
            to: input(&rule.to, window, cx),
            patterns: input(rule.patterns.join(", "), window, cx),
            source,
            mode: selection(
                &["Copy", "Hardlink", "Junction"],
                match rule.mode {
                    Placement::Copy => 0,
                    Placement::Hardlink => 1,
                    Placement::Junction => 2,
                },
                window,
                cx,
            ),
            original: rule,
            repository,
            dependencies,
        }
    }
    fn rule(&self, cx: &App) -> AnyResult<FileRule> {
        let rule = FileRule {
            name: value(&self.name, cx),
            from: value(&self.from, cx),
            to: value(&self.to, cx),
            patterns: value(&self.patterns, cx)
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect(),
            source: match selected(&self.source, cx).as_str() {
                "Dependencies" => Source::Dependencies,
                "Environment" => Source::Environment,
                _ => Source::Primary,
            },
            mode: match selected(&self.mode, cx).as_str() {
                "Hardlink" => Placement::Hardlink,
                "Junction" => Placement::Junction,
                _ => Placement::Copy,
            },
            ..self.original.clone()
        };
        if rule.name.trim().is_empty() {
            return Err("Rule name is required".into());
        }
        let mut check = rule.clone();
        check.enabled = true;
        PreparationProfile {
            rules: vec![check],
            ..Default::default()
        }
        .validate(std::iter::empty())?;
        Ok(rule)
    }
}
impl Render for RuleEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = if selected(&self.source, cx) == "Dependencies" {
            self.dependencies.clone()
        } else {
            self.repository.clone()
        };
        v_form().child(field().label("Name").child(Input::new(&self.name)))
            .child(field().label("Source root").child(Select::new(&self.source)))
            .child(field().label("Source path (relative)").child(relative_input(&self.from, root, "rule-from")))
            .child(field().label("Destination path inside environment").child(relative_input(&self.to, self.repository.clone(), "rule-to")))
            .child(field().label("Placement").description("Junction shares writes with the primary checkout. Hardlink shares files only within this environment.").child(Select::new(&self.mode)))
            .child(field().label("Top-level masks (comma separated; blank = file or directory contents)").description("*.dll, *.so, *.so.*").child(Input::new(&self.patterns)))
    }
}
struct CommandEditor {
    original: PreparationCommand,
    name: Entity<InputState>,
    executable: Entity<InputState>,
    args: Entity<InputState>,
    directory: Entity<InputState>,
    repository: PathBuf,
}
impl CommandEditor {
    fn new(
        command: PreparationCommand,
        repository: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            name: input(&command.name, window, cx),
            executable: input(&command.command, window, cx),
            args: input(&command.arguments, window, cx),
            directory: input(&command.working_directory, window, cx),
            original: command,
            repository,
        }
    }
    fn command(&self, cx: &App) -> AnyResult<PreparationCommand> {
        let command = PreparationCommand {
            name: value(&self.name, cx),
            command: value(&self.executable, cx),
            arguments: value(&self.args, cx),
            working_directory: value(&self.directory, cx),
            ..self.original.clone()
        };
        if command.name.trim().is_empty() || command.command.trim().is_empty() {
            return Err("Name and executable are required".into());
        }
        if !command.working_directory.is_empty() {
            crate::preparation::relative(&command.working_directory)?;
        }
        Ok(command)
    }
}
impl Render for CommandEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_form()
            .child(
                field().child(
                    Checkbox::new("generates-metadata")
                        .label("Skip when metadata ZIP was restored")
                        .checked(self.original.generates_metadata)
                        .on_click(cx.listener(|view, checked, _, cx| {
                            view.original.generates_metadata = *checked;
                            cx.notify();
                        })),
                ),
            )
            .child(field().label("Name").child(Input::new(&self.name)))
            .child(
                field()
                    .label("Executable (Bash, npm.cmd, or another tool)")
                    .child(path_input(&self.executable, false, "prep-executable")),
            )
            .child(field().label("Arguments").child(Input::new(&self.args)))
            .child(
                field()
                    .label("Working folder relative to environment (blank = root)")
                    .child(relative_input(
                        &self.directory,
                        self.repository.clone(),
                        "prep-cwd",
                    )),
            )
    }
}
fn relative_input(
    entity: &Entity<InputState>,
    root: PathBuf,
    id: &'static str,
) -> impl IntoElement {
    let mut row = h_flex().gap_2().child(Input::new(entity).flex_1());
    for folder in [true, false] {
        let entity = entity.downgrade();
        let root = root.clone();
        row = row.child(Button::new(SharedString::from(format!("{id}-{folder}"))).small().label(if folder { "Folder…" } else { "File…" }).on_click(move |_, window, cx| {
            let entity = entity.clone(); let root = root.clone();
            let dialog = rfd::AsyncFileDialog::new().set_parent(window).set_directory(&root);
            window.spawn(cx, async move |cx| {
                let chosen = if folder { dialog.pick_folder().await } else { dialog.pick_file().await };
                if let Some(chosen) = chosen {
                    let relative = root.canonicalize().and_then(|root| chosen.path().canonicalize().map(|p| (root, p))).ok().and_then(|(root,p)| p.strip_prefix(root).ok().map(Path::to_path_buf));
                    let _ = cx.update(|window, cx| {
                        if let Some(path) = relative.filter(|p| !p.as_os_str().is_empty()) { let _ = entity.update(cx, |input, cx| input.set_value(path.display().to_string(), window, cx)); }
                        else { window.push_notification(Notification::error("Choose a file or folder inside the selected source repository"), cx); }
                    });
                }
            }).detach();
        }));
    }
    row
}

fn detail_body(
    record: &PreparationRecord,
    path: &Path,
    sender: &Sender<WorkspaceCommand>,
) -> impl IntoElement {
    let mut body = v_flex()
        .gap_3()
        .child(format!(
            "{:?} · required {} · prepared {}",
            record.status, record.required_version, record.prepared_version
        ))
        .child(record.message.clone())
        .child(format!("Dependency commit: {}", record.dependencies_commit));
    if let Some(conflict) = record.conflict.clone() {
        let approve = sender.clone();
        let decline = sender.clone();
        let approve_path = path.to_path_buf();
        let decline_path = path.to_path_buf();
        body = body.child(GroupBox::new().outline().child(v_flex().gap_2()
            .child(format!("Replace existing content?\nSource: {}\nDestination: {}\nA backup will be kept beside the worktree. Junctions share future writes with their source.", conflict.source.display(), conflict.destination.display()))
            .child(h_flex().gap_2().child(Button::new("prep-approve").label("Back up and replace").on_click(move |_, window, cx| { let _ = approve.send(WorkspaceCommand::ConfirmPreparation(approve_path.clone(), conflict.token.clone())); window.close_dialog(cx); }))
                .child(Button::new("prep-decline").label("Keep existing content").on_click(move |_, window, cx| { let _ = decline.send(WorkspaceCommand::RejectPreparation(decline_path.clone())); window.close_dialog(cx); })))));
    }
    if !record.log.as_os_str().is_empty() {
        let log = record.log.clone();
        body = body.child(
            Button::new("prep-open-log")
                .label("Open preparation log")
                .on_click(move |_, window, cx| notify_result(app::shell_open(&log), window, cx)),
        );
    }
    for (i, step) in record.steps.iter().enumerate() {
        let log = step.log.clone();
        body = body.child(
            GroupBox::new().outline().child(
                v_flex()
                    .gap_1()
                    .child(format!(
                        "{} · {} · {} ms · exit {:?}",
                        step.name, step.status, step.duration_ms, step.exit_code
                    ))
                    .child(step.message.clone())
                    .child(
                        Button::new(("prep-step-log", i))
                            .small()
                            .label("Open step log")
                            .on_click(move |_, window, cx| {
                                notify_result(app::shell_open(&log), window, cx)
                            }),
                    ),
            ),
        );
    }
    for (i, backup) in record.backups.iter().enumerate() {
        let directory = backup.parent().unwrap_or(backup).to_path_buf();
        body = body.child(
            Button::new(("prep-backup", i))
                .small()
                .label(format!("Backup: {}", backup.display()))
                .on_click(move |_, window, cx| {
                    notify_result(app::shell_open(&directory), window, cx)
                }),
        );
    }
    body
}
pub fn details(
    record: PreparationRecord,
    path: PathBuf,
    sender: Sender<WorkspaceCommand>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| {
        let path = path.clone();
        cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if view
                    .update_in(cx, |view: &mut DetailsView, _, cx| {
                        let settings_path = std::env::args_os()
                            .nth(1)
                            .filter(|arg| arg == "--settings")
                            .and_then(|_| std::env::args_os().nth(2))
                            .map(PathBuf::from)
                            .or_else(|| crate::settings::default_path().ok());
                        if let Some(root) =
                            settings_path.and_then(|p| p.parent().map(|p| p.join("Preparation")))
                            && let Ok(record) = PreparationRecord::load(&root, &view.path)
                            && !record.run_id.is_empty()
                        {
                            view.record = record;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        DetailsView {
            record,
            path,
            sender,
        }
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title("Preparation details").w(px(730.)).child(
            div()
                .id("prep-details-scroll")
                .max_h(px(480.))
                .overflow_y_scroll()
                .child(view.clone()),
        )
    });
}
struct DetailsView {
    record: PreparationRecord,
    path: PathBuf,
    sender: Sender<WorkspaceCommand>,
}
impl Render for DetailsView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        detail_body(&self.record, &self.path, &self.sender)
    }
}

#[cfg(test)]
mod tests {
    use super::{AppSettings, FileRule, PreparationProfile, PreparationSettings};
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext, WindowOptions};
    #[gpui_kit::test]
    fn preparation_form_keeps_rules_order_and_explicit_command_enable(cx: &mut TestAppContext) {
        let settings = AppSettings {
            preparation: Some(PreparationProfile {
                enabled: true,
                rules: vec![
                    FileRule {
                        name: "First".into(),
                        from: "a.txt".into(),
                        to: "out/a.txt".into(),
                        ..Default::default()
                    },
                    FileRule {
                        name: "Second".into(),
                        from: "b.txt".into(),
                        to: "out/b.txt".into(),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }),
            ..Default::default()
        };
        let (handle, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| PreparationSettings::new(&settings, window, cx))
            })
            .unwrap()
        });
        cx.update_window(handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.click(("rule-up", 1usize), cx);
            assert_eq!(
                view.read(cx).profile(cx).unwrap().unwrap().rules[0].name,
                "Second"
            );
            window.draw(cx).clear(cx);
            window.click("prep-enabled", cx);
            assert!(!view.read(cx).profile(cx).unwrap().unwrap().enabled);
        })
        .unwrap();
    }
}
