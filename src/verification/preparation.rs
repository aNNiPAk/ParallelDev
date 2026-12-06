use crate::preparation::*;
use crate::{
    git::{GitRunner, WorktreeService},
    model::AppSettings,
};
use std::{fs, path::Path, sync::mpsc};

fn write(root: &Path, relative: &str, content: &str) -> PrepResult<()> {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, content)?;
    Ok(())
}
fn execute(
    settings: &AppSettings,
    worktree: &Path,
    state: &Path,
    approval: Option<String>,
) -> PrepResult<PreparationRecord> {
    let (tx, _rx) = mpsc::channel();
    run(
        PreparationRequest {
            settings: settings.clone(),
            worktree: worktree.into(),
            state_root: state.into(),
            approval,
            initialize_submodules: true,
        },
        tx,
    )?;
    PreparationRecord::load(state, worktree)
}
fn ready(record: &PreparationRecord) -> PrepResult<()> {
    if !record.status.ready() {
        return Err(format!(
            "Preparation {:?}: {} ({:?})",
            record.status, record.message, record.steps
        )
        .into());
    }
    Ok(())
}
pub fn run_fixture(executable: &Path, root: &Path, commands: bool) -> PrepResult<()> {
    fs::create_dir_all(root)?;
    let primary = root.join("Project primary");
    let dependencies = root.join("Dependencies source");
    fs::create_dir_all(&primary)?;
    fs::create_dir_all(&dependencies)?;
    let executable = executable.canonicalize()?;
    let git = GitRunner::new(&executable, &primary);
    if git.version()? != "git version 2.24.0.windows.1" {
        return Err("Preparation tests require Git 2.24.0.windows.1".into());
    }
    let deps = GitRunner::new(&executable, &dependencies);
    for repo in [&git, &deps] {
        repo.run(None, ["init"])?;
        repo.run(None, ["symbolic-ref", "HEAD", "refs/heads/master"])?;
        repo.run(None, ["config", "user.name", "Preparation fixture"])?;
        repo.run(None, ["config", "user.email", "fixture@example.invalid"])?;
    }
    // A full dependency checkout would fail: the unrelated SDK needs a filter
    // unavailable on this machine. Preparing the selected libraries must work.
    write(
        &dependencies,
        ".gitattributes",
        "unused.sdk filter=missing-sdk\n",
    )?;
    write(&dependencies, "unused.sdk", "not part of the profile")?;
    for (tag, content) in [("v1.0.0", "library one"), ("v2.0.0", "library two")] {
        write(&dependencies, "win/libs/Libs-x64/sample.dll", content)?;
        write(&dependencies, "linux/libs/libsample.so.1", content)?;
        deps.run(None, ["add", "."])?;
        deps.run(None, ["commit", "-m", tag])?;
        deps.run(None, ["tag", tag])?;
    }
    deps.run(None, ["config", "filter.missing-sdk.clean", "cat"])?;
    deps.run(None, ["config", "filter.missing-sdk.smudge", "false"])?;
    deps.run(None, ["config", "filter.missing-sdk.required", "true"])?;
    write(&primary, "Build/deps.ver", "v1.0.0\n")?;
    write(&primary, "Server/main.txt", "backend source")?;
    write(
        &primary,
        "Client/package.json",
        r#"{"name":"parallel-dev-preparation-fixture","version":"1.0.0","private":true,"scripts":{"prepare:fixture":"node -e \"const fs=require('fs');if(!/^R:[\\\\/]Client$/i.test(process.cwd()))process.exit(9);fs.writeFileSync('npm-ok.txt',process.cwd());console.log('NPM_FIXTURE_OK')\""}}"#,
    )?;
    write(
        &primary,
        ".gitignore",
        "Server/Bin/\nApp/\nConfig/\nvendor/\nunsafe/\nClient/npm-ok.txt\nClient/node_modules/\nClient/package-lock.json\nServer/first.txt\nServer/second.txt\n",
    )?;
    git.run(None, ["add", "."])?;
    git.run(None, ["commit", "-m", "Project version one"])?;
    let a = root.join("Environment A");
    let b = root.join("Environment B");
    let service = WorktreeService::new(git.clone());
    service.create_new("prep/old", "master", &a)?;
    write(&primary, "Build/deps.ver", "v2.0.0")?;
    git.run(None, ["commit", "-am", "Project version two"])?;
    service.create_new("prep/new", "master", &b)?;
    write(&primary, "local-config.txt", "local configuration")?;
    write(&primary, "SharedAssets/asset.txt", "shared asset")?;
    write(&primary, "Server/main.txt", "unsaved backend edits")?;
    write(&dependencies, "dirty.txt", "unsaved dependencies")?;
    let before = git.run(None, ["status", "--porcelain"])?;
    let deps_before = deps.run(None, ["status", "--porcelain"])?;
    let head_before = deps.run(None, ["rev-parse", "HEAD"])?;
    let profile = PreparationProfile {
        enabled: true,
        dependencies_repository: dependencies.clone(),
        rules: vec![
            FileRule {
                name: "Windows runtime".into(),
                source: Source::Dependencies,
                from: "win/libs/Libs-x64".into(),
                to: "Server/Bin".into(),
                ..Default::default()
            },
            FileRule {
                name: "Linux runtime".into(),
                source: Source::Dependencies,
                from: "linux/libs".into(),
                to: "Server/Bin".into(),
                ..Default::default()
            },
            FileRule {
                name: "Application runtime".into(),
                source: Source::Environment,
                from: "Server/Bin".into(),
                to: "App/Bin".into(),
                mode: Placement::Hardlink,
                patterns: vec!["*.dll".into(), "*.so".into(), "*.so.*".into()],
                ..Default::default()
            },
            FileRule {
                name: "Local configuration".into(),
                from: "local-config.txt".into(),
                to: "Config/local.txt".into(),
                ..Default::default()
            },
            FileRule {
                name: "Shared asset".into(),
                from: "SharedAssets".into(),
                to: "vendor/assets".into(),
                mode: Placement::Junction,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let settings = AppSettings {
        repository_path: primary.clone(),
        worktrees_root: root.into(),
        git_executable: executable.clone(),
        preparation: Some(profile.clone()),
        ..Default::default()
    };
    let state = root.join("State");
    let thread_settings = settings.clone();
    let thread_state = state.clone();
    let thread_a = a.clone();
    let first =
        std::thread::spawn(move || execute(&thread_settings, &thread_a, &thread_state, None));
    let second = execute(&settings, &b, &state, None)?;
    let first = first.join().map_err(|_| "Preparation worker panicked")??;
    ready(&first)?;
    ready(&second)?;
    assert_eq!(first.prepared_version, "v1.0.0");
    assert_eq!(second.prepared_version, "v2.0.0");
    for (path, expected) in [(&a, "library one"), (&b, "library two")] {
        assert_eq!(
            fs::read_to_string(path.join("Server/Bin/sample.dll"))?,
            expected
        );
        assert_eq!(
            fs::read_to_string(path.join("App/Bin/libsample.so.1"))?,
            expected
        );
        assert!(junction::exists(path.join("vendor/assets"))?);
    }
    ready(&execute(&settings, &a, &state, None)?)?;
    // In-place changes propagate only to hardlinks inside this one environment.
    write(&a, "App/Bin/sample.dll", "edited runtime")?;
    assert_eq!(
        fs::read_to_string(a.join("Server/Bin/sample.dll"))?,
        "edited runtime"
    );
    assert_eq!(
        fs::read_to_string(b.join("Server/Bin/sample.dll"))?,
        "library two"
    );
    let conflict = execute(&settings, &a, &state, None)?;
    assert_eq!(conflict.status, PreparationStatus::NeedsConfirmation);
    let stale_token = conflict.conflict.unwrap().token;
    write(&a, "Server/Bin/sample.dll", "newer user edit")?;
    let mut conflict = execute(&settings, &a, &state, Some(stale_token))?;
    assert_eq!(conflict.status, PreparationStatus::NeedsConfirmation);
    assert_eq!(
        fs::read_to_string(a.join("Server/Bin/sample.dll"))?,
        "newer user edit"
    );
    for _ in 0..4 {
        let Some(detail) = conflict.conflict else {
            break;
        };
        conflict = execute(&settings, &a, &state, Some(detail.token))?;
    }
    ready(&conflict)?;
    assert!(
        conflict
            .backups
            .iter()
            .any(|p| fs::read_to_string(p).is_ok_and(|s| s == "newer user edit"))
    );
    write(&a, "Build/deps.ver", "v2.0.0")?;
    assert_eq!(
        inspect(&settings, &a, &state)?.status,
        PreparationStatus::NotPrepared
    );
    ready(&execute(&settings, &a, &state, None)?)?;
    assert_eq!(
        fs::read_to_string(a.join("Server/Bin/sample.dll"))?,
        "library two"
    );
    for version in ["invalid", "v99.0.0"] {
        write(&a, "Build/deps.ver", version)?;
        assert_eq!(
            execute(&settings, &a, &state, None)?.status,
            PreparationStatus::Failed
        );
    }
    fs::remove_file(a.join("Build/deps.ver"))?;
    assert_eq!(
        execute(&settings, &a, &state, None)?.status,
        PreparationStatus::Failed
    );
    write(&a, "Build/deps.ver", "v2.0.0")?;
    let external = root.join("External untouched");
    fs::create_dir_all(&external)?;
    write(&external, "sample.dll", "external content")?;
    junction::create(&external, a.join("unsafe"))?;
    let mut unsafe_settings = settings.clone();
    unsafe_settings.preparation.as_mut().unwrap().rules[0].to = "unsafe/nested".into();
    assert_eq!(
        execute(&unsafe_settings, &a, &state, None)?.status,
        PreparationStatus::Failed
    );
    assert_eq!(
        fs::read_to_string(external.join("sample.dll"))?,
        "external content"
    );
    assert!(!external.join("nested").exists());
    junction::delete(a.join("unsafe"))?;
    fs::remove_dir(a.join("unsafe"))?;
    let lock_root = root.join("Locks");
    let held = ExclusiveLock::acquire(&lock_root, &a)?;
    assert!(ExclusiveLock::acquire(&lock_root, &a).is_err());
    drop(held);
    let command_locks = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
        .join("ParallelDev/PreparationLocks/Commands");
    let previous_command = ExclusiveLock::acquire(&command_locks, &a)?;
    assert_eq!(
        inspect(&settings, &a, &state)?.status,
        PreparationStatus::Unknown
    );
    assert!(
        execute(&settings, &a, &state, None).is_err(),
        "A previous process-host command must prevent a new preparation"
    );
    drop(previous_command);
    let mut interrupted = PreparationRecord::load(&state, &a)?;
    interrupted.status = PreparationStatus::Preparing;
    interrupted.save(&state, &a)?;
    assert_eq!(
        inspect(&settings, &a, &state)?.status,
        PreparationStatus::Unknown
    );
    let mut optional = settings.clone();
    optional.preparation.as_mut().unwrap().rules.push(FileRule {
        from: "not-present.txt".into(),
        to: "Config/optional.txt".into(),
        required: false,
        ..Default::default()
    });
    assert_eq!(
        execute(&optional, &a, &state, None)?.status,
        PreparationStatus::ReadyWithWarnings
    );
    let mut collision = settings.clone();
    collision
        .preparation
        .as_mut()
        .unwrap()
        .rules
        .push(FileRule {
            from: "local-config.txt".into(),
            to: "Server/Bin/sample.dll".into(),
            ..Default::default()
        });
    let failed = execute(&collision, &a, &state, None)?;
    assert_eq!(failed.status, PreparationStatus::Failed);
    assert!(failed.message.contains("collision"));
    assert!(!a.join("Client/npm-ok.txt").exists());
    assert!(!a.join("Server/first.txt").exists());
    // Explicit fetch from a local origin; the default preparation path never fetches.
    git.run(None, ["tag", "explicit-fetch-fixture"])?;
    deps.run(None, ["remote", "add", "origin", primary.to_str().unwrap()])?;
    fetch(&settings)?;
    deps.run(
        None,
        ["show-ref", "--verify", "refs/tags/explicit-fetch-fixture"],
    )?;
    if commands {
        let mut settings = settings.clone();
        settings.preparation.as_mut().unwrap().commands = vec![
            PreparationCommand {
                name: "Generator first".into(),
                command: "cmd.exe".into(),
                arguments: "/d /c echo first> first.txt".into(),
                working_directory: "Server".into(),
                enabled: true,
                ..Default::default()
            },
            PreparationCommand {
                name: "Generator second".into(),
                command: "cmd.exe".into(),
                arguments: "/d /c if exist first.txt (echo second> second.txt) else (exit /b 8)"
                    .into(),
                working_directory: "Server".into(),
                enabled: true,
                ..Default::default()
            },
            PreparationCommand {
                name: "npm install explicit".into(),
                command: "npm.cmd".into(),
                arguments:
                    "install --ignore-scripts --package-lock=false --no-audit --no-fund --offline"
                        .into(),
                working_directory: "Client".into(),
                enabled: true,
                ..Default::default()
            },
            PreparationCommand {
                name: "npm script explicit".into(),
                command: "npm.cmd".into(),
                arguments: "run prepare:fixture".into(),
                working_directory: "Client".into(),
                enabled: true,
                ..Default::default()
            },
            PreparationCommand {
                name: "Disabled install".into(),
                command: "does-not-exist.exe".into(),
                ..Default::default()
            },
        ];
        let result = execute(&settings, &a, &state, None)?;
        ready(&result)?;
        assert!(a.join("Server/second.txt").exists());
        assert!(a.join("Client/npm-ok.txt").exists());
        assert!(
            result
                .steps
                .iter()
                .filter(|s| s.name.starts_with("Generator") || s.name.starts_with("npm "))
                .all(|s| s.exit_code == Some(0) && s.log.exists())
        );
        settings.preparation.as_mut().unwrap().commands[1].arguments = "/d /c exit /b 17".into();
        let failed = execute(&settings, &a, &state, None)?;
        assert_eq!(failed.status, PreparationStatus::Failed);
        assert_eq!(failed.steps.last().unwrap().exit_code, Some(17));
    }
    verify_worker_flow(&settings, root)?;
    assert_eq!(git.run(None, ["status", "--porcelain"])?, before);
    assert_eq!(deps.run(None, ["status", "--porcelain"])?, deps_before);
    assert_eq!(deps.run(None, ["rev-parse", "HEAD"])?, head_before);
    println!(
        "PASS: preparation: Git 2.24, parallel versions, isolated libraries, repeat, conflict/backup/stale confirmation, missing tags, external junction protection, commands={commands}. Fixture: {}",
        root.display()
    );
    Ok(())
}

fn verify_worker_flow(settings: &AppSettings, root: &Path) -> PrepResult<()> {
    use crate::app::{CreateMode, CreateRequest, Snapshot, WorkspaceClient, WorkspaceCommand};
    use std::time::{Duration, Instant};
    let settings_path = root.join("Worker/settings.json");
    crate::settings::save(&settings_path, settings)?;
    let worker = WorkspaceClient::start(Some(settings_path.clone()));
    fn wait(worker: &WorkspaceClient, accept: impl Fn(&Snapshot) -> bool) -> PrepResult<Snapshot> {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            let snapshot = match worker.updates.recv_timeout(Duration::from_secs(1)) {
                Ok(snapshot) => snapshot,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(error) => return Err(error.into()),
            };
            if !snapshot.busy && accept(&snapshot) {
                return Ok(snapshot);
            }
        }
        Err("Workspace preparation event timed out".into())
    }
    let initial = wait(&worker, |_| true)?;
    let target = root.join("Worker environment");
    let state_root = settings_path.parent().unwrap().join("Preparation");
    let stale = PreparationRecord {
        status: PreparationStatus::Ready,
        run_id: "old-incarnation".into(),
        head: GitRunner::new(&settings.git_executable, &settings.repository_path)
            .run(None, ["rev-parse", "HEAD"])?
            .trim()
            .into(),
        profile_hash: profile_hash(settings.preparation.as_ref().unwrap()),
        required_version: "v2.0.0".into(),
        prepared_version: "v2.0.0".into(),
        ..Default::default()
    };
    stale.save(&state_root, &target)?;
    worker
        .commands
        .send(WorkspaceCommand::Create(CreateRequest {
            prepare: false,
            mode: CreateMode::New,
            branch: "prep/worker".into(),
            base: "master".into(),
            path: target.display().to_string(),
            link_shared_directories: false,
            start_immediately: false,
            open_delphi: false,
            initialize_submodules: true,
        }))?;
    let created = wait(&worker, |s| {
        s.revision > initial.revision && s.environments.iter().any(|e| e.path == target)
    })?;
    assert_eq!(
        created
            .environments
            .iter()
            .find(|e| e.path == target)
            .unwrap()
            .preparation
            .status,
        PreparationStatus::NotPrepared
    );
    worker
        .commands
        .send(WorkspaceCommand::Prepare(target.clone()))?;
    let snapshot = wait(&worker, |s| {
        s.revision > initial.revision
            && s.environments
                .iter()
                .any(|e| e.path == target && e.preparation.status.ready())
    })?;
    assert!(
        PreparationRecord::load(&state_root, &target)?
            .status
            .ready()
    );
    // Hold the dependencies metadata lock to make the background wait observable.
    let dependencies = &settings
        .preparation
        .as_ref()
        .unwrap()
        .dependencies_repository;
    let common = dependencies.join(".git").canonicalize()?;
    let locks = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
        .join("ParallelDev/PreparationLocks/Dependencies");
    let held = ExclusiveLock::acquire(&locks, &common)?;
    worker
        .commands
        .send(WorkspaceCommand::Prepare(target.clone()))?;
    let preparing = wait(&worker, |s| {
        s.revision > snapshot.revision
            && s.environments
                .iter()
                .any(|e| e.path == target && e.preparation.status.busy())
    })?;
    worker.commands.send(WorkspaceCommand::Run(
        target.clone(),
        "build-default".into(),
    ))?;
    let blocked = wait(&worker, |s| {
        s.revision > preparing.revision && s.notice.is_error
    })?;
    assert!(blocked.notice.text.contains("being prepared"));
    worker.commands.send(WorkspaceCommand::Refresh)?;
    let refreshed = wait(&worker, |s| s.revision > blocked.revision)?;
    assert!(
        !refreshed.notice.is_error,
        "UI workspace must remain responsive while preparation waits"
    );
    drop(held);
    let ready_snapshot = wait(&worker, |s| {
        s.environments
            .iter()
            .any(|e| e.path == target && e.preparation.status.ready())
    })?;
    write(&target, "Config/local.txt", "worker user edits")?;
    worker
        .commands
        .send(WorkspaceCommand::Prepare(target.clone()))?;
    let needs = wait(&worker, |s| {
        s.revision > ready_snapshot.revision
            && s.environments.iter().any(|e| {
                e.path == target && e.preparation.status == PreparationStatus::NeedsConfirmation
            })
    })?;
    worker
        .commands
        .send(WorkspaceCommand::RejectPreparation(target.clone()))?;
    let declined = wait(&worker, |s| {
        s.revision > needs.revision
            && s.environments
                .iter()
                .any(|e| e.path == target && e.preparation.status == PreparationStatus::NotPrepared)
    })?;
    assert_eq!(
        fs::read_to_string(target.join("Config/local.txt"))?,
        "worker user edits"
    );
    worker
        .commands
        .send(WorkspaceCommand::Prepare(target.clone()))?;
    let needs = wait(&worker, |s| {
        s.revision > declined.revision
            && s.environments.iter().any(|e| {
                e.path == target && e.preparation.status == PreparationStatus::NeedsConfirmation
            })
    })?;
    let token = needs
        .environments
        .iter()
        .find(|e| e.path == target)
        .unwrap()
        .preparation
        .conflict
        .as_ref()
        .unwrap()
        .token
        .clone();
    worker
        .commands
        .send(WorkspaceCommand::ConfirmPreparation(target.clone(), token))?;
    wait(&worker, |s| {
        s.revision > needs.revision
            && s.environments
                .iter()
                .any(|e| e.path == target && e.preparation.status.ready())
    })?;
    assert_eq!(
        fs::read_to_string(target.join("Config/local.txt"))?,
        "local configuration"
    );
    drop(worker);
    let mut interrupted = PreparationRecord::load(&state_root, &target)?;
    interrupted.status = PreparationStatus::Preparing;
    interrupted.save(&state_root, &target)?;
    let restored = WorkspaceClient::start(Some(settings_path));
    let snapshot = wait(&restored, |_| true)?;
    assert_eq!(
        snapshot
            .environments
            .iter()
            .find(|e| e.path == target)
            .unwrap()
            .preparation
            .status,
        PreparationStatus::Unknown
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };
    #[test]
    fn real_project_preparation_with_git_2_24() {
        let git =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".tools/git-2.24/portable/cmd/git.exe");
        let root = std::env::temp_dir().join(format!(
            "ParallelDev preparation {} {}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        run_fixture(&git, &root, false).unwrap();
    }
}
