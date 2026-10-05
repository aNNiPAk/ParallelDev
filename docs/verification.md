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

The GPUI Kit test harness additionally renders the real dialog footer, clicks its confirm button, checks that invalid form data leaves the dialog open, and verifies the callback runs once valid. It renders the dashboard in light and dark modes and checks command visibility. A separate test checks embedded application and component SVG assets. These tests run without desktop input and do not need access to the user's repository.

## Git 2.24 real workflow regression

Install the official MinGit 2.24.0.windows.1 archive into `.tools/git-2.24/portable`, then run:

```powershell
artifacts\rust\ParallelDev.exe --scenario-test .tools\git-2.24\portable\cmd\git.exe
```

The test requires the exact version (a newer Git fails the version gate). It uses real Git commands and production process/worktree services in a disposable repository, with dirty and untracked primary files, Unicode and spaces in paths, new and existing branches, shared dependency junctions, concurrent isolated drives, short-name `cmd.exe`, captured exit code/output, dirty-worktree removal refusal, and branch preservation. npm is tested when available without installing dependencies. Fixtures and logs stay in the printed temporary directory for inspection. The user's configured repository is untouched.

This is a service/runtime regression test; interactive GUI acceptance uses the generated fixture rather than the user's repository. The scenario also exercises the framework-independent workspace worker used by GPUI: environment creation, four concurrent backend/frontend actions, and persisted separate results, durations and log paths. It prints a `--settings` argument for opening that same fixture in the UI.

The generated repository contains `Backend/build.cmd` and a Node backend build, `Client/package.json` with frontend npm scripts, a shared `Libraries/runtime.cjs` runtime library, and a local package under shared `node_modules`. Four backend/frontend builds run concurrently in primary and bugfix environments. Each output must contain its own worktree marker and the expected library/dependency versions; each run has an independent log. No external project or npm installation step is used.

## Interactive acceptance

Open `ParallelDev.exe --settings "<printed fixture directory>\settings.json"` to keep test settings and action results separate from the real configuration. Verify light/dark switching, Quick Fix and New environment forms, Settings tabs, action editing/pinning/reordering, menus/log opening, and shared-path dialogs.

1. Configure the repository, worktrees root, Git executable, and application profiles through Settings. Verify both folder and file pickers.
2. With uncommitted changes in the primary checkout, create a Quick Fix branch from the configured base branch.
3. Open terminals in the primary and bugfix environments and run `dir R:\` in both. The physical directories must differ.
4. Start Build in both environments. Verify separate `Build-*.log` files beside the executable.
5. Stop the bugfix environment. If a GUI process refuses to close, verify that ParallelDev asks before force stopping.
6. Modify or add a file in the worktree and attempt Remove. ParallelDev must refuse normal removal.
7. Clean/commit the worktree, remove it, and verify that the branch remains.

## Release artifact

The release is one native MSVC executable with embedded icons and shaders. It uses Windows graphics/system DLLs and the Microsoft Visual C++ runtime (`VCRUNTIME140.dll`); no GPUI component DLL or UI asset folder is shipped. Verify it with:

```powershell
Get-Item artifacts\rust\ParallelDev.exe | Select-Object Length
Get-FileHash artifacts\rust\ParallelDev.exe -Algorithm SHA256
Start-Process artifacts\rust\ParallelDev.exe -ArgumentList --self-test -Wait -PassThru
```
