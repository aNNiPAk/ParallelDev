use super::*;
use crate::git::GitRunner;
use std::io::Write;

const HELP: &str = "parallel-dev-cache configure [--worktree PATH] [--server HTTPS_URL --project ID --job NAME]\nparallel-dev-cache restore [--worktree PATH]\nparallel-dev-cache save [--worktree PATH]\nExit codes: 0 success, 2 no matching artifact, 1 error. CI token: PARALLELDEV_GITLAB_TOKEN.";

pub fn is_miss(error: &(dyn std::error::Error + 'static)) -> bool {
    error.is::<gitlab::Miss>()
}
fn ask(options: &mut BTreeMap<String, String>, name: &str) -> PrepResult<String> {
    if let Some(value) = options.remove(name) {
        return Ok(value);
    }
    print!("{}: ", name.trim_start_matches('-'));
    io::stdout().flush()?;
    let mut value = String::new();
    io::stdin().read_line(&mut value)?;
    Ok(value.trim().to_owned())
}
pub fn run() -> PrepResult<()> {
    let mut args = std::env::args().skip(1);
    let cmd = args.next().unwrap_or_else(|| "--help".into());
    if matches!(cmd.as_str(), "--help" | "-h" | "help") {
        println!("{HELP}");
        return Ok(());
    }
    if !matches!(cmd.as_str(), "restore" | "save" | "configure") {
        return Err(HELP.into());
    }
    let mut options = BTreeMap::new();
    while let Some(k) = args.next() {
        if !(k == "--worktree"
            || (cmd == "configure" && matches!(k.as_str(), "--server" | "--project" | "--job")))
        {
            return Err(HELP.into());
        }
        options.insert(k, args.next().ok_or(HELP)?);
    }
    let settings_path = crate::settings::default_path()?;
    let settings = crate::settings::load(&settings_path)?;
    let git = GitRunner::new(
        &settings.git_executable,
        options.remove("--worktree").unwrap_or_else(|| ".".into()),
    );
    let tree = git.repository_root()?;
    let repo = git
        .worktrees()?
        .into_iter()
        .next()
        .ok_or("Missing primary checkout")?
        .path;
    if cmd == "configure" {
        gitlab::configure(
            &repo,
            gitlab::Config {
                server: ask(&mut options, "--server")?,
                project: ask(&mut options, "--project")?.parse()?,
                job: ask(&mut options, "--job")?,
            },
        )?;
        println!("GitLab configuration saved for {}", repo.display());
        return Ok(());
    }
    let mut profile = if settings.repository_path.canonicalize().ok() == Some(repo.canonicalize()?)
    {
        settings.preparation.unwrap_or_default()
    } else {
        PreparationProfile::default()
    };
    profile.metadata_zip = "gitlab".into();
    let locks = runner::lock_root()?;
    let _worker = ExclusiveLock::acquire(&locks, &tree)?;
    let _commands = ExclusiveLock::acquire(&locks.join("Commands"), &tree)?;
    let state = settings_path.with_file_name("Preparation");
    let head = git.run(None, ["rev-parse", "--verify", "HEAD"])?;
    let head = head.trim();
    for root in metadata::ROOTS {
        git.protect_submodules(&repo, &tree, &[root.into()])?;
        if settings
            .shared_directories
            .iter()
            .chain(&settings.shared_files)
            .any(|p| overlap(p, root))
        {
            return Err("Metadata overlaps shared paths".into());
        }
    }
    if !git
        .run(
            Some(&tree),
            [
                "status",
                "--porcelain",
                "--untracked-files=all",
                "--ignore-submodules=none",
                "--",
                ".",
                ":(exclude,glob)Client/pg/ts/**/*.d.ts",
                ":(exclude)Server/Metadata/Pas",
            ],
        )?
        .trim()
        .is_empty()
    {
        return Err("Worktree has local changes; cannot use commit-specific cache".into());
    }
    if cmd == "save" {
        metadata::save_generated(&profile, &repo, &state, &tree, head)?;
        println!("Cached metadata for {head}");
        return Ok(());
    }
    let stage = tempfile::tempdir()?;
    let message = metadata::restore(&profile, head, &repo, &state, stage.path())?;
    let mut folders = vec![stage.path().to_owned()];
    let mut pending = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let source = entry?.path();
            if source.is_dir() {
                folders.push(source);
                continue;
            }
            let rel = source
                .strip_prefix(stage.path())?
                .to_str()
                .ok_or("Invalid metadata path")?;
            let target = files::checked(&tree, rel, false)?;
            if target.exists() {
                if files::fingerprint(&source)? != files::fingerprint(&target)? {
                    return Err(format!(
                        "Existing file differs: {}. Review replacement in ParallelDev.",
                        target.display()
                    )
                    .into());
                }
            } else {
                pending.push((source, target));
            }
        }
    }
    for (source, target) in pending {
        let parent = target.parent().ok_or("Invalid destination")?;
        fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        io::copy(&mut fs::File::open(source)?, temp.as_file_mut())?;
        temp.persist_noclobber(target)?;
    }
    println!("{message}");
    Ok(())
}
