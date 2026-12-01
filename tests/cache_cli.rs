use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

#[test]
fn cli_restores_between_worktrees_offline_with_git_224() {
    let git = Path::new(env!("CARGO_MANIFEST_DIR")).join(".tools/git-2.24/portable/cmd/git.exe");
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("primary");
    let other = tmp.path().join("other");
    fs::create_dir(&repo).unwrap();
    let checked = |result: Output| {
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        result
    };
    let run_git = |args: &[&str]| {
        checked(
            Command::new(&git)
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap(),
        )
    };
    assert_eq!(
        String::from_utf8_lossy(&run_git(&["--version"]).stdout).trim(),
        "git version 2.24.0.windows.1"
    );
    run_git(&["init"]);
    run_git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "--allow-empty",
        "-m",
        "fixture",
    ]);
    run_git(&["worktree", "add", "--detach", other.to_str().unwrap()]);
    let exe = env!("CARGO_BIN_EXE_parallel-dev-cache");
    let mut paths = vec![git.parent().unwrap().to_owned()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let path = std::env::join_paths(paths).unwrap();
    let cache = |cwd: &Path, args: &[&str]| {
        Command::new(exe)
            .env("LOCALAPPDATA", tmp.path().join("data"))
            .env("PARALLELDEV_GITLAB_TOKEN", "fixture-only")
            .env("PATH", &path)
            .current_dir(cwd)
            .args(args)
            .output()
            .unwrap()
    };
    checked(cache(
        &repo,
        &[
            "configure",
            "--server",
            "https://example.invalid",
            "--project",
            "1",
            "--job",
            "metadata",
        ],
    ));
    for (folder, file) in [
        ("Client/pg/ts", "module.d.ts"),
        ("Server/Metadata/Pas", "Proxy.pas"),
    ] {
        fs::create_dir_all(repo.join(folder)).unwrap();
        fs::write(repo.join(folder).join(file), file).unwrap();
    }
    checked(cache(&repo, &["save"]));
    checked(cache(&other, &["restore"]));
    assert_eq!(
        fs::read(other.join("Client/pg/ts/module.d.ts")).unwrap(),
        b"module.d.ts"
    );
    fs::write(other.join("Server/Metadata/Pas/Proxy.pas"), "user edit").unwrap();
    assert_eq!(cache(&other, &["restore"]).status.code(), Some(1));
    assert_eq!(
        fs::read(other.join("Server/Metadata/Pas/Proxy.pas")).unwrap(),
        b"user edit"
    );
}
