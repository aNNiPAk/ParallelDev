use super::AnyResult;
use crate::app::{CreateMode, CreateRequest, Snapshot, WorkspaceClient, WorkspaceCommand};
use crate::git::{GitRunner, SubmoduleState, WorktreeService};
use crate::model::AppSettings;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

fn repository(executable: &Path, path: &Path) -> AnyResult<GitRunner> {
    fs::create_dir_all(path)?;
    let git = GitRunner::new(executable, path);
    git.run(None, ["init"])?;
    git.run(None, ["config", "user.name", "Submodule Fixture"])?;
    git.run(None, ["config", "user.email", "fixture@example.invalid"])?;
    git.run(None, ["config", "commit.gpgsign", "false"])?;
    Ok(git)
}

fn commit(git: &GitRunner) -> AnyResult<String> {
    git.run(None, ["add", "."])?;
    git.run(None, ["commit", "-m", "Fixture commit"])?;
    Ok(git.run(None, ["rev-parse", "HEAD"])?.trim().into())
}

fn wait(worker: &WorkspaceClient, revision: u64) -> AnyResult<(Snapshot, bool)> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut saw_preparing = false;
    while Instant::now() < deadline {
        let snapshot = match worker.updates.recv_timeout(Duration::from_secs(1)) {
            Ok(snapshot) => snapshot,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(error) => return Err(error.into()),
        };
        for environment in &snapshot.environments {
            if environment.submodules == SubmoduleState::Initializing {
                if !snapshot.busy || environment.submodules.is_ready() {
                    return Err("Preparing environment incorrectly marked Ready".into());
                }
                saw_preparing = true;
            }
        }
        if snapshot.revision > revision && !snapshot.busy {
            return Ok((snapshot, saw_preparing));
        }
    }
    Err("Submodule preparation timed out".into())
}

pub(super) fn run(executable: &Path, root: &Path) -> AnyResult<()> {
    let executable = executable.canonicalize()?;
    let leaf_path = root.join("Nested library");
    let leaf = repository(&executable, &leaf_path)?;
    fs::write(leaf_path.join("version.txt"), "nested-v1")?;
    let leaf_v1 = commit(&leaf)?;
    let library_path = root.join("Shared library");
    let library = repository(&executable, &library_path)?;
    library.run(
        None,
        [
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            &leaf_path.to_string_lossy(),
            "Nested",
        ],
    )?;
    fs::write(library_path.join("version.txt"), "library-v1")?;
    let lib_v1 = commit(&library)?;
    fs::write(leaf_path.join("version.txt"), "nested-v2")?;
    let leaf_v2 = commit(&leaf)?;
    library.run(Some(&library_path.join("Nested")), ["fetch"])?;
    library.run(Some(&library_path.join("Nested")), ["checkout", &leaf_v2])?;
    fs::write(library_path.join("version.txt"), "library-v2")?;
    let lib_v2 = commit(&library)?;

    let primary = root.join("Primary project");
    let git = repository(&executable, &primary)?;
    git.run(
        None,
        [
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            &library_path.to_string_lossy(),
            "Dependencies/Library",
        ],
    )?;
    git.run(
        Some(&primary.join("Dependencies/Library")),
        ["checkout", &lib_v1],
    )?;
    commit(&git)?;
    git.run(None, ["branch", "-M", "master"])?;
    git.run(None, ["checkout", "-b", "newer"])?;
    git.run(
        None,
        [
            "update-index",
            "--cacheinfo",
            "160000",
            &lib_v2,
            "Dependencies/Library",
        ],
    )?;
    git.run(None, ["commit", "-m", "Newer library commit"])?;
    git.run(None, ["checkout", "-b", "broken"])?;
    let missing = root.join("Missing library");
    git.run(
        None,
        [
            "config",
            "--file",
            ".gitmodules",
            "submodule.Broken.path",
            "Broken",
        ],
    )?;
    git.run(
        None,
        [
            "config",
            "--file",
            ".gitmodules",
            "submodule.Broken.url",
            &missing.to_string_lossy(),
        ],
    )?;
    git.run(None, ["add", ".gitmodules"])?;
    git.run(
        None,
        [
            "update-index",
            "--add",
            "--cacheinfo",
            "160000",
            &leaf_v1,
            "Broken",
        ],
    )?;
    git.run(None, ["commit", "-m", "Broken URL"])?;
    git.run(None, ["checkout", "master"])?;
    git.initialize_submodules(&primary)?;
    fs::write(primary.join("unsaved.txt"), "preserve me")?;
    let before = git.run(None, ["status", "--porcelain"])?;
    let service = WorktreeService::new(git.clone());
    let existing = root.join("Existing uninitialized");
    service.create_new("existing", "master", &existing)?;
    if !matches!(git.submodule_state(&existing)?, SubmoduleState::Pending(_)) {
        return Err("Existing worktree initialization was not detected".into());
    }
    for shared in [
        "Dependencies",
        "Dependencies/Library",
        "Dependencies/Library/version.txt",
    ] {
        if git
            .protect_submodules(&primary, &existing, &[shared.into()])
            .is_ok()
        {
            return Err("Submodule was allowed as a shared path".into());
        }
    }
    let settings = AppSettings {
        repository_path: primary.clone(),
        worktrees_root: root.join("Worktrees"),
        git_executable: executable.clone(),
        ..AppSettings::default()
    };
    let settings_path = root.join("settings.json");
    crate::settings::save(&settings_path, &settings)?;
    let worker = WorkspaceClient::start(Some(settings_path.clone()));
    let startup = worker.updates.recv_timeout(Duration::from_secs(20))?;
    if startup
        .environments
        .iter()
        .find(|env| env.path == existing)
        .is_none_or(|env| env.submodules.is_ready())
    {
        return Err("Startup incorrectly marked uninitialized worktree Ready".into());
    }
    worker
        .commands
        .send(WorkspaceCommand::InitializeSubmodules(existing.clone()))?;
    let (snapshot, saw_preparing) = wait(&worker, 0)?;
    if snapshot.notice.is_error
        || !saw_preparing
        || !snapshot
            .environments
            .iter()
            .find(|env| env.path == existing)
            .unwrap()
            .submodules
            .is_ready()
    {
        return Err(format!(
            "Existing worktree preparation failed: {}",
            snapshot.notice.text
        )
        .into());
    }

    worker.commands.send(WorkspaceCommand::LinkDirectory(
        existing.clone(),
        "Dependencies/Library".into(),
    ))?;
    let (snapshot, _) = wait(&worker, snapshot.revision)?;
    if !snapshot.notice.is_error || !snapshot.notice.text.contains("overlaps a submodule") {
        return Err("Manual shared-path linking bypassed submodule protection".into());
    }

    let newer = root.join("Newer branch worktree");
    worker
        .commands
        .send(WorkspaceCommand::Create(CreateRequest {
            prepare: false,
            mode: CreateMode::Existing,
            branch: "newer".into(),
            base: "master".into(),
            path: newer.display().to_string(),
            link_shared_directories: false,
            start_immediately: false,
            open_delphi: false,
            initialize_submodules: true,
        }))?;
    let (snapshot, preparing) = wait(&worker, snapshot.revision)?;
    if snapshot.notice.is_error
        || !preparing
        || snapshot
            .environments
            .iter()
            .find(|env| env.path == newer)
            .unwrap()
            .submodules
            != SubmoduleState::Ready(2)
    {
        return Err(format!("New worktree submodules failed: {}", snapshot.notice.text).into());
    }
    if git
        .run(
            Some(&existing.join("Dependencies/Library")),
            ["rev-parse", "HEAD"],
        )?
        .trim()
        != lib_v1
        || git
            .run(
                Some(&newer.join("Dependencies/Library")),
                ["rev-parse", "HEAD"],
            )?
            .trim()
            != lib_v2
    {
        return Err("Worktrees mixed submodule commits".into());
    }
    if fs::read_to_string(existing.join("Dependencies/Library/Nested/version.txt"))? != "nested-v1"
        || fs::read_to_string(newer.join("Dependencies/Library/Nested/version.txt"))? != "nested-v2"
    {
        return Err("Nested submodule commits were mixed".into());
    }
    if fs::read_to_string(primary.join("Dependencies/Library/version.txt"))? != "library-v1" {
        return Err("Primary submodule checkout was modified".into());
    }
    let broken = root.join("Broken URL worktree");
    worker
        .commands
        .send(WorkspaceCommand::Create(CreateRequest {
            prepare: false,
            mode: CreateMode::Existing,
            branch: "broken".into(),
            base: "master".into(),
            path: broken.display().to_string(),
            link_shared_directories: false,
            start_immediately: true,
            open_delphi: false,
            initialize_submodules: true,
        }))?;
    let (failure, preparing) = wait(&worker, snapshot.revision)?;
    let environment = failure
        .environments
        .iter()
        .find(|env| env.path == broken)
        .ok_or("Failed worktree must remain discoverable")?;
    if !failure.notice.is_error
        || !preparing
        || !matches!(environment.submodules, SubmoduleState::Error(_))
        || environment.processes != 0
    {
        return Err("Failed preparation was Ready or auto-started".into());
    }
    // Restore the missing origin without changing user Git security configuration.
    GitRunner::new(&executable, root).run(
        None,
        [
            "clone",
            &leaf_path.to_string_lossy(),
            &missing.to_string_lossy(),
        ],
    )?;
    worker
        .commands
        .send(WorkspaceCommand::InitializeSubmodules(broken.clone()))?;
    let (recovered, _) = wait(&worker, failure.revision)?;
    if recovered.notice.is_error
        || !recovered
            .environments
            .iter()
            .find(|env| env.path == broken)
            .unwrap()
            .submodules
            .is_ready()
    {
        return Err(format!("Retry failed: {}", recovered.notice.text).into());
    }
    let skipped = root.join("Skipped initialization");
    worker
        .commands
        .send(WorkspaceCommand::Create(CreateRequest {
            prepare: false,
            mode: CreateMode::New,
            branch: "skip-init".into(),
            base: "master".into(),
            path: skipped.display().to_string(),
            link_shared_directories: false,
            start_immediately: true,
            open_delphi: false,
            initialize_submodules: false,
        }))?;
    let (skipped_snapshot, _) = wait(&worker, recovered.revision)?;
    let skipped_env = skipped_snapshot
        .environments
        .iter()
        .find(|env| env.path == skipped)
        .ok_or("Skipped worktree missing")?;
    if skipped_snapshot.notice.is_error
        || !matches!(skipped_env.submodules, SubmoduleState::Pending(_))
        || skipped_env.processes != 0
    {
        return Err("Skipped initialization was Ready or auto-started".into());
    }
    let linked_module = skipped.join("Dependencies/Library");
    fs::remove_dir(&linked_module)?; // Empty gitlink directory in our generated fixture.
    junction::create(primary.join("Dependencies/Library"), &linked_module)?;
    if git.initialize_submodules(&skipped).is_ok() || git.submodule_state(&skipped).is_ok() {
        return Err("Existing submodule junction was not rejected".into());
    }
    junction::delete(&linked_module)?;
    fs::remove_dir(&linked_module)?;
    fs::create_dir(&linked_module)?; // Restore the original empty, uninitialized gitlink directory.
    // Exercise actual removal with Git 2.24, including checks that --force
    // must not bypass, even when the user configured submodule ignores.
    if service.remove(&primary).is_ok() {
        return Err("Primary worktree removal was allowed".into());
    }
    let nested = existing.join("Dependencies/Library/Nested");
    git.run(
        Some(&existing),
        ["config", "submodule.Dependencies/Library.ignore", "all"],
    )?;
    fs::write(nested.join("local.txt"), "unsaved nested data")?;
    if service.remove(&existing).is_ok() || !nested.join("local.txt").is_file() {
        return Err("Removal discarded nested untracked files".into());
    }
    fs::remove_file(nested.join("local.txt"))?;
    fs::write(nested.join("version.txt"), "unsaved tracked data")?;
    if service.remove(&existing).is_ok() {
        return Err("Removal discarded nested tracked changes".into());
    }
    fs::write(nested.join("version.txt"), "nested-v1")?;

    let excludes = root.join("removal-ignore.txt");
    fs::write(&excludes, "local.cache\n")?;
    git.run(
        Some(&nested),
        ["config", "core.excludesFile", &excludes.to_string_lossy()],
    )?;
    fs::write(nested.join("local.cache"), "ignored but valuable")?;
    if service.remove(&existing).is_ok() || !nested.join("local.cache").is_file() {
        return Err("Removal discarded ignored submodule data".into());
    }
    fs::remove_file(nested.join("local.cache"))?;

    let tree = git.run(Some(&nested), ["rev-parse", "HEAD^{tree}"])?;
    let private_commit = git.run(
        Some(&nested),
        [
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit-tree",
            tree.trim(),
            "-p",
            &leaf_v1,
            "-m",
            "Local-only commit",
        ],
    )?;
    git.run(
        Some(&nested),
        ["update-ref", "refs/heads/local-only", private_commit.trim()],
    )?;
    git.run(Some(&nested), ["tag", "local-work", private_commit.trim()])?;
    let error = service
        .remove(&existing)
        .expect_err("Local-only branch must block removal");
    if !error.to_string().contains("refs/heads/local-only")
        || !error.to_string().contains(private_commit.trim())
        || !existing.is_dir()
    {
        return Err("Removal did not identify the local-only branch and commit".into());
    }
    git.run(Some(&nested), ["update-ref", "-d", "refs/heads/local-only"])?;

    git.run(None, ["worktree", "lock", &existing.to_string_lossy()])?;
    if service.remove(&existing).is_ok() {
        return Err("Removal bypassed worktree lock".into());
    }
    git.run(None, ["worktree", "unlock", &existing.to_string_lossy()])?;
    // The actor must use the same guarded removal, not only the service API.
    worker
        .commands
        .send(WorkspaceCommand::Remove(existing.clone()))?;
    let (removed, _) = wait(&worker, skipped_snapshot.revision)?;
    if removed.notice.is_error || existing.exists() {
        return Err(format!(
            "Clean recursive submodule removal failed: {}",
            removed.notice.text
        )
        .into());
    }
    if !removed.notice.text.contains("recovery bundles:") {
        return Err("Tag recovery bundle location was not shown in the removal notice".into());
    }

    // A real fetched orphan tag must not be mistaken for an unpublished branch.
    let source_tree = leaf.run(None, ["rev-parse", "HEAD^{tree}"])?;
    let tag_commit = leaf.run(
        None,
        [
            "commit-tree",
            source_tree.trim(),
            "-m",
            "Historical release",
        ],
    )?;
    leaf.run(None, ["tag", "historical-release", tag_commit.trim()])?;
    let newer_nested = newer.join("Dependencies/Library/Nested");
    git.run(
        Some(&newer_nested),
        [
            "fetch",
            &leaf_path.to_string_lossy(),
            "refs/tags/historical-release:refs/tags/historical-release",
        ],
    )?;
    git.run(
        Some(&newer_nested),
        ["update-ref", "refs/archive/history", tag_commit.trim()],
    )?;
    let bundles = service.remove(&newer)?;
    if bundles.len() != 1 || newer.exists() {
        return Err("Fetched tag/custom ref blocked clean removal or was not backed up".into());
    }
    let recovered_refs = root.join("Recovered submodule.git");
    git.run(
        None,
        [
            "clone",
            "--mirror",
            &bundles[0].to_string_lossy(),
            &recovered_refs.to_string_lossy(),
        ],
    )?;
    for reference in ["refs/tags/historical-release", "refs/archive/history"] {
        if git
            .run(Some(&recovered_refs), ["rev-parse", reference])?
            .trim()
            != tag_commit.trim()
        {
            return Err("Removed submodule tag/custom ref did not survive bundle recovery".into());
        }
    }
    fs::write(linked_module.join("local.txt"), "uninitialized module data")?;
    if service.remove(&skipped).is_ok() || !linked_module.join("local.txt").is_file() {
        return Err("Removal discarded files in an uninitialized submodule".into());
    }
    fs::remove_file(linked_module.join("local.txt"))?;
    service.remove(&skipped)?;
    if skipped.exists()
        || !primary
            .join("Dependencies/Library/Nested/version.txt")
            .is_file()
        || !git
            .local_branches()?
            .iter()
            .any(|branch| branch.name == "existing")
    {
        return Err("Removal affected another checkout or deleted the branch".into());
    }
    if git.run(None, ["status", "--porcelain"])? != before {
        return Err("Submodule preparation changed dirty primary checkout".into());
    }
    let forced = root.join("Force removal fixture");
    service.create_new("force-removal", "master", &forced)?;
    git.initialize_submodules(&forced)?;
    let local_file = forced.join("Dependencies/Library/Nested/local-only.txt");
    fs::write(&local_file, "uncommitted submodule data")?;
    if service.remove(&forced).is_ok() || !local_file.is_file() {
        return Err("Ordinary removal failed to protect submodule data".into());
    }
    service.force_remove(&forced)?;
    if forced.exists()
        || !primary
            .join("Dependencies/Library/Nested/version.txt")
            .is_file()
    {
        return Err("Force removal failed or affected the primary checkout".into());
    }
    println!(
        "PASS: Git 2.24 submodules: preparation, retry, guarded removal of initialized/uninitialized modules, dirty/ignored files, local-only commits and locked worktree protection."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn real_submodule_workflow_with_git_2_24() {
        let git = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(".tools/git-2.24/portable/cmd/git.exe");
        if !git.is_file() {
            eprintln!("Git 2.24 fixture skipped: portable Git is not available");
            return;
        }
        assert_eq!(
            crate::git::GitRunner::new(&git, env!("CARGO_MANIFEST_DIR"))
                .version()
                .unwrap(),
            "git version 2.24.0.windows.1"
        );
        let root = std::env::temp_dir().join(format!(
            "ParallelDev submodules {} {}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        super::run(&git, &root).unwrap();
    }
}
