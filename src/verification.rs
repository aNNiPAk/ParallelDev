use crate::environment::ProcessLauncher;
use crate::model::{ApplicationProfile, CommandAction, DevelopmentEnvironment, EnvironmentStatus};
use crate::win::quote_argument;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

type AnyResult<T> = Result<T, Box<dyn Error + Send + Sync>>;
mod preparation;
mod submodule;

/// Full workflow using real Git and the same services/process host as the UI.
pub fn run_worktree_scenario(executable: &Path) -> AnyResult<()> {
    use crate::git::{GitRunner, WorktreeService};
    let root = std::env::temp_dir().join(format!(
        "ParallelDev scenario {}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    fs::create_dir_all(&root)?;
    let repository = root.join("Основной проект");
    fs::create_dir_all(&repository)?;
    let git = GitRunner::new(executable.canonicalize()?, &repository);
    let version = git.version()?;
    if version != "git version 2.24.0.windows.1" {
        return Err(format!("Required git version 2.24.0.windows.1, found {version}").into());
    }
    println!("Testing {version}; fixture: {}", root.display());
    preparation::run_fixture(executable, &root.join("Preparation fixture"), true)?;
    submodule::run(executable, &root.join("Submodule fixture"))?;
    git.run(None, ["init"])?;
    git.run(None, ["config", "user.name", "ParallelDev scenario"])?;
    git.run(None, ["config", "user.email", "scenario@example.invalid"])?;
    fs::write(repository.join("environment.txt"), "primary")?;
    create_stack_fixture(&repository)?;
    fs::write(
        repository.join(".gitignore"),
        "node_modules/\nLibraries/\nBackend/dist/\nClient/dist/\n",
    )?;
    git.run(None, ["add", "."])?;
    git.run(None, ["commit", "-m", "Scenario base"])?;
    git.run(None, ["branch", "-M", "master"])?;
    fs::write(repository.join("environment.txt"), "unsaved primary")?;
    fs::write(repository.join("local-only.txt"), "untracked primary")?;
    let before = git.run(None, ["status", "--porcelain"])?;
    let service = WorktreeService::new(git.clone());
    let worktree = root.join("Исправление с пробелами");
    service.create_new("fix/scenario", "master", &worktree)?;
    if git.worktrees()?.len() != 2 || git.local_branches()?.len() != 2 {
        return Err("Git worktree/branch discovery failed".into());
    }
    if git.run(None, ["status", "--porcelain"])? != before {
        return Err("Creating worktree changed the primary checkout".into());
    }
    fs::create_dir_all(repository.join("node_modules"))?;
    fs::create_dir_all(repository.join("node_modules/fixture-dependency"))?;
    fs::write(
        repository.join("node_modules/fixture-dependency/index.js"),
        "module.exports = 'dependency-v1';\n",
    )?;
    fs::write(
        repository.join("node_modules/runtime.txt"),
        "shared dependency",
    )?;
    crate::environment::create_shared_directory_junctions(
        &repository,
        &worktree,
        &["node_modules".to_owned()],
    )?;
    if fs::read_to_string(worktree.join("node_modules/runtime.txt"))? != "shared dependency" {
        return Err("Shared dependency junction failed".into());
    }
    fs::write(worktree.join("environment.txt"), "fix")?;
    let launcher = ProcessLauncher::current_executable()?;
    run_stack_fixture(&launcher, &repository, &worktree, &root)?;
    let probe_exe = std::env::current_exe()?;
    let primary_probe = launch_probe(&launcher, &probe_exe, &repository, "unsaved primary")?;
    let fix_probe = launch_probe(&launcher, &probe_exe, &worktree, "fix")?;
    if primary_probe.wait()? != 0 || fix_probe.wait()? != 0 {
        return Err("Real worktree process isolation failed".into());
    }
    let environment = DevelopmentEnvironment {
        branch_name: "fix/scenario".to_owned(),
        worktree_path: worktree.clone(),
        is_primary_worktree: false,
        status: EnvironmentStatus::Starting,
        virtual_drive_letter: 'R',
    };
    let profile = ApplicationProfile {
        name: "Terminal short name".to_owned(),
        executable_path: PathBuf::from("cmd.exe"),
        arguments: "/d /c \"type R:\\environment.txt & exit /b 9\"".to_owned(),
        working_directory: r"R:\".to_owned(),
    };
    let log = root.join("terminal.log");
    let process = launcher.launch(&environment, &profile, Some(log.clone()))?;
    if process.wait()? != 9 || !fs::read_to_string(&log)?.contains("fix") {
        return Err("Short-name Terminal launch/exit/log failed".into());
    }
    if service.remove(&worktree).is_ok() || !worktree.exists() {
        return Err("Dirty worktree was not protected from removal".into());
    }
    fs::write(worktree.join("environment.txt"), "primary")?;
    crate::environment::remove_shared_directory_junctions(&worktree, &["node_modules".to_owned()])?;
    service.remove(&worktree)?;
    if git.worktrees()?.len() != 1
        || !git
            .local_branches()?
            .iter()
            .any(|branch| branch.name == "fix/scenario")
    {
        return Err("Removal did not preserve branch".into());
    }
    if git.run(None, ["status", "--porcelain"])? != before {
        return Err("Scenario changed primary worktree status".into());
    }
    service.create_existing("fix/scenario", &worktree)?;
    service.remove(&worktree)?;
    run_npm_action_probe(&launcher, &root)?;
    let settings = crate::model::AppSettings {
        repository_path: repository.clone(),
        worktrees_root: root.join("worktrees"),
        git_executable: executable.canonicalize()?,
        shared_directories: vec!["node_modules".to_owned(), "Libraries".to_owned()],
        actions: vec![
            CommandAction {
                id: "backend".to_owned(),
                name: "Backend Build".to_owned(),
                command: r"R:\Backend\build.cmd".to_owned(),
                ..CommandAction::default()
            },
            CommandAction {
                id: "frontend".to_owned(),
                name: "Frontend Build".to_owned(),
                npm_script: Some("build".to_owned()),
                ..CommandAction::default()
            },
            CommandAction {
                id: "failure".to_owned(),
                name: "Fail script".to_owned(),
                kind: crate::model::CommandActionKind::Script,
                pinned: false,
                npm_script: Some("fail".to_owned()),
                ..CommandAction::default()
            },
        ],
        ..crate::model::AppSettings::default()
    };
    let settings_path = root.join("settings.json");
    crate::settings::save(&settings_path, &settings)?;
    run_workspace_worker_scenario(&settings_path, &settings)?;
    println!("GUI fixture: --settings \"{}\"", settings_path.display());
    println!(
        "PASS: dirty primary preserved; Unicode/spaced worktrees; shared dependencies; concurrent R:\\; Terminal exit/log; dirty removal refused; branch retained."
    );
    // Keep fixture and logs for inspection, including on failure.
    Ok(())
}

fn run_workspace_worker_scenario(
    settings_path: &Path,
    settings: &crate::model::AppSettings,
) -> AnyResult<()> {
    use crate::app::{CreateMode, CreateRequest, WorkspaceClient, WorkspaceCommand};
    let worker = WorkspaceClient::start(Some(settings_path.to_path_buf()));
    let ready = worker.updates.recv_timeout(Duration::from_secs(20))?;
    if ready.environments.len() != 1 || ready.notice.is_error {
        return Err(format!("Worker startup failed: {}", ready.notice.text).into());
    }
    if !ready.branches.iter().any(|branch| branch == "fix/scenario")
        || !ready.branches.iter().any(|branch| branch == "master")
    {
        return Err("Worker did not publish existing local branches".into());
    }
    let path = settings.worktrees_root.join("fix-gpui-service");
    worker
        .commands
        .send(WorkspaceCommand::Create(CreateRequest {
            prepare: false,
            mode: CreateMode::Existing,
            branch: ready
                .branches
                .iter()
                .find(|branch| *branch == "fix/scenario")
                .unwrap()
                .clone(),
            base: "master".to_owned(),
            path: path.display().to_string(),
            link_shared_directories: true,
            start_immediately: false,
            open_delphi: false,
            initialize_submodules: true,
        }))?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let state = worker.updates.recv_timeout(Duration::from_secs(10))?;
        if state.revision > 0 && !state.busy {
            if state.notice.is_error {
                return Err(state.notice.text.into());
            }
            if state.environments.len() == 2 {
                break;
            }
        }
        if Instant::now() >= deadline {
            return Err("Worker creation timed out".into());
        }
    }
    for worktree in [&settings.repository_path, &path] {
        for action in ["backend", "frontend"] {
            worker
                .commands
                .send(WorkspaceCommand::Run(worktree.clone(), action.to_owned()))?;
        }
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let state = worker.updates.recv_timeout(Duration::from_secs(10))?;
        let complete = state.environments.iter().all(|environment| {
            ["backend", "frontend"].iter().all(|id| {
                environment.results.get(*id).is_some_and(|result| {
                    result.status == crate::action_state::ActionRunStatus::Succeeded
                        && result.exit_code == Some(0)
                        && result.duration_ms.is_some()
                        && result.log_path.is_file()
                })
            })
        });
        if complete {
            break;
        }
        if state.notice.is_error {
            return Err(state.notice.text.into());
        }
        if Instant::now() >= deadline {
            return Err("Worker action tracking timed out".into());
        }
    }
    println!(
        "PASS: GPUI workspace worker created environment, ran four builds, persisted isolated results/durations/logs."
    );
    Ok(())
}

fn create_stack_fixture(repository: &Path) -> AnyResult<()> {
    fs::create_dir_all(repository.join("Backend"))?;
    fs::create_dir_all(repository.join("Client"))?;
    fs::create_dir_all(repository.join("Libraries"))?;
    fs::write(
        repository.join("Libraries/runtime.cjs"),
        "module.exports = { version: 'shared-v1' };\n",
    )?;
    fs::write(
        repository.join("Backend/build.cmd"),
        "@echo off\r\nnode R:\\Backend\\build.cjs\r\nexit /b %errorlevel%\r\n",
    )?;
    let build = r#"const fs = require('fs');
const path = require('path');
const library = require('../Libraries/runtime.cjs');
const dependency = require('fixture-dependency');
const root = path.resolve(__dirname, '..');
const marker = fs.readFileSync(path.join(root, 'environment.txt'), 'utf8');
fs.mkdirSync(path.join(__dirname, 'dist'), { recursive: true });
fs.writeFileSync(path.join(__dirname, 'dist', 'result.json'), JSON.stringify({ marker, library: library.version, dependency }));
console.log('BUILD_OK', marker, library.version, process.cwd());
"#;
    fs::write(repository.join("Backend/build.cjs"), build)?;
    fs::write(repository.join("Client/build.cjs"), build)?;
    fs::write(
        repository.join("Client/package.json"),
        r#"{"name":"parallel-dev-frontend-fixture","private":true,"scripts":{"build":"node build.cjs","fail":"node -e \"process.exit(7)\""}}"#,
    )?;
    Ok(())
}

fn run_stack_fixture(
    launcher: &ProcessLauncher,
    primary: &Path,
    fix: &Path,
    root: &Path,
) -> AnyResult<()> {
    crate::environment::create_shared_directory_junctions(primary, fix, &["Libraries".to_owned()])?;
    let mut processes = Vec::new();
    for (label, path, marker) in [("primary", primary, "unsaved primary"), ("fix", fix, "fix")] {
        let environment = DevelopmentEnvironment {
            branch_name: label.to_owned(),
            worktree_path: path.to_path_buf(),
            is_primary_worktree: label == "primary",
            status: EnvironmentStatus::Starting,
            virtual_drive_letter: 'R',
        };
        for (name, command, npm_script) in [
            ("Backend", r"R:\Backend\build.cmd", None),
            ("Frontend", "", Some("build".to_owned())),
        ] {
            let action = CommandAction {
                name: name.to_owned(),
                command: command.to_owned(),
                npm_script,
                ..CommandAction::default()
            };
            let profile = crate::app::action_profile(&action, 'R', path)?;
            let log = root.join(format!("{label}-{name}.log"));
            let process = launcher.launch(&environment, &profile, Some(log.clone()))?;
            processes.push((process, log, path.to_path_buf(), marker, name));
        }
    }
    for (process, log, path, marker, name) in processes {
        let code = process.wait()?;
        let contents = fs::read_to_string(&log)?;
        if code != 0 || !contents.contains("BUILD_OK") {
            return Err(format!(
                "{name} failed: exit {code}; log {}: {contents}",
                log.display()
            )
            .into());
        }
        let directory = if name == "Backend" {
            "Backend"
        } else {
            "Client"
        };
        let output: serde_json::Value =
            serde_json::from_slice(&fs::read(path.join(directory).join("dist/result.json"))?)?;
        if output["marker"] != marker
            || output["library"] != "shared-v1"
            || output["dependency"] != "dependency-v1"
        {
            return Err(
                format!("{name} mixed worktree output or lost shared library: {output}").into(),
            );
        }
    }
    crate::environment::remove_shared_directory_junctions(fix, &["Libraries".to_owned()])?;
    println!(
        "PASS: four concurrent backend/frontend builds, npm, shared runtime library, independent worktree outputs and logs."
    );
    Ok(())
}

pub fn run_self_test() -> AnyResult<()> {
    let root = std::env::temp_dir().join(format!(
        "ParallelDev-Rust-PoC-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    let first = root.join("A");
    let second = root.join("B");
    fs::create_dir_all(&first)?;
    fs::create_dir_all(&second)?;
    fs::write(first.join("environment.txt"), "A")?;
    fs::write(second.join("environment.txt"), "B")?;

    let executable = std::env::current_exe()?;
    let launcher = ProcessLauncher::current_executable()?;
    let first_process = launch_probe(&launcher, &executable, &first, "A")?;
    let second_process = launch_probe(&launcher, &executable, &second, "B")?;
    let first_code = first_process.wait()?;
    let second_code = second_process.wait()?;
    let npm_probe = run_npm_action_probe(&launcher, &root);
    let _ = fs::remove_dir_all(&root);
    if first_code != 0 || second_code != 0 {
        return Err(format!("isolation probes failed: A={first_code}, B={second_code}").into());
    }
    println!("PASS: two concurrent R:\\ mappings and child-process inheritance are isolated.");
    npm_probe?;
    Ok(())
}

fn run_npm_action_probe(launcher: &ProcessLauncher, root: &Path) -> AnyResult<()> {
    let available = Command::new("cmd.exe")
        .args(["/d", "/c", "where npm.cmd"])
        .output()
        .is_ok_and(|result| result.status.success());
    if !available {
        println!("SKIP: npm action runtime check; npm.cmd is not installed or not on PATH.");
        return Ok(());
    }

    let worktree = root.join("npm-worktree");
    let client = worktree.join("Client");
    fs::create_dir_all(&client)?;
    fs::write(
        client.join("package.json"),
        r#"{"scripts":{"verify":"node -e \"console.log('NPM_ACTION_LOG_OK');process.exit(7)\""}}"#,
    )?;
    let action = CommandAction {
        id: "self-test-npm".to_owned(),
        name: "npm self-test".to_owned(),
        npm_script: Some("verify".to_owned()),
        ..CommandAction::default()
    };
    let profile = crate::app::action_profile(&action, 'R', &worktree)?;
    let log_path = root.join("npm-action.log");
    let environment = DevelopmentEnvironment {
        branch_name: "npm-self-test".to_owned(),
        worktree_path: worktree,
        is_primary_worktree: false,
        status: EnvironmentStatus::Starting,
        virtual_drive_letter: 'R',
    };
    let started = Instant::now();
    let process = launcher.launch(&environment, &profile, Some(log_path.clone()))?;
    let exit_code = process.wait()?;
    let duration = started.elapsed();
    let output = fs::read_to_string(&log_path)?;
    if exit_code != 7 || !output.contains("NPM_ACTION_LOG_OK") {
        return Err(format!(
            "npm action probe failed: exit code {exit_code}, duration {} ms, log {}",
            duration.as_millis(),
            output.trim()
        )
        .into());
    }
    println!(
        "PASS: npm script ran from R:\\Client; exit code {exit_code}, duration {} ms, separate log captured.",
        duration.as_millis()
    );
    Ok(())
}

fn launch_probe(
    launcher: &ProcessLauncher,
    executable: &Path,
    path: &Path,
    expected: &str,
) -> AnyResult<crate::environment::ControlledProcess> {
    let environment = DevelopmentEnvironment {
        branch_name: expected.to_owned(),
        worktree_path: path.to_path_buf(),
        is_primary_worktree: false,
        status: EnvironmentStatus::Starting,
        virtual_drive_letter: 'R',
    };
    let application = ApplicationProfile {
        name: "Isolation probe".to_owned(),
        executable_path: executable.to_path_buf(),
        arguments: format!("--probe R {}", quote_argument(expected).to_string_lossy()),
        working_directory: r"R:\".to_owned(),
    };
    launcher.launch(&environment, &application, None)
}

pub fn run_probe(letter: char, expected: &str, child: bool) -> AnyResult<()> {
    let marker = PathBuf::from(format!("{}:\\environment.txt", letter.to_ascii_uppercase()));
    let actual = fs::read_to_string(&marker)?;
    if actual != expected {
        return Err(format!(
            "{} contained {actual:?}, expected {expected:?}",
            marker.display()
        )
        .into());
    }
    if !child {
        let code = Command::new(std::env::current_exe()?)
            .args(["--child-probe", &letter.to_string(), expected])
            .status()?;
        if !code.success() {
            return Err(format!("child inheritance probe failed with {code}").into());
        }
        // Keep both session hosts alive together long enough to catch namespace collisions.
        thread::sleep(Duration::from_millis(750));
    }
    Ok(())
}
