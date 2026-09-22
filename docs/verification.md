# Verification

## Automated checks

Run unit tests:

```powershell
cargo test --all-targets
```

Run the blocking isolation proof:

```powershell
target\x86_64-pc-windows-msvc\release\parallel-dev.exe --self-test
```

A zero exit code proves that two concurrent logon-session process hosts can independently map `R:\` to different directories and that a child process in each environment inherits the correct mapping.

The unit suite covers Git worktree porcelain parsing, Windows-safe worktree directory normalization, settings persistence, and Windows command-line argument quoting.

## Manual acceptance

1. Configure the repository, worktrees root, Git executable, and application profiles through Settings. Verify both folder and file pickers.
2. With uncommitted changes in the primary checkout, create a Quick Fix branch from the configured base branch.
3. Open terminals in the primary and bugfix environments and run `dir R:\` in both. The physical directories must differ.
4. Start Build in both environments. Verify separate `Build-*.log` files beside the executable.
5. Stop the bugfix environment. If a GUI process refuses to close, verify that ParallelDev asks before force stopping.
6. Modify or add a file in the worktree and attempt Remove. ParallelDev must refuse normal removal.
7. Clean/commit the worktree, remove it, and verify that the branch remains.

## Release artifact

The release is one native MSVC executable with no companion DLLs. Verify it with:

```powershell
Get-Item artifacts\rust\ParallelDev.exe | Select-Object Length
Get-FileHash artifacts\rust\ParallelDev.exe -Algorithm SHA256
Start-Process artifacts\rust\ParallelDev.exe -ArgumentList --self-test -Wait -PassThru
```
