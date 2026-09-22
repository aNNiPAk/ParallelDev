# ParallelDev

ParallelDev is a small native Windows application for running several Git worktrees in parallel. Each environment gets an isolated `R:\` that points to its own worktree, while the primary checkout and the user's current branch stay untouched.

## Stack

- Rust 2024, target `x86_64-pc-windows-msvc`;
- raw Win32 controls and native file/folder pickers through `windows-sys`;
- `git.exe` (commands are compatible with Git 2.24);
- `serde_json` settings in `%LOCALAPPDATA%\ParallelDev\settings.json`;
- `CreateProcessWithLogonW`, DOS-device mappings, and Job Objects for isolated processes.

There is no .NET runtime, Windows App SDK, WebView, Tokio, or libgit2 dependency. The main UI and the internal process host are modes of the same executable.

## Build and test

On a Windows machine with the Rust MSVC toolchain and Visual Studio Build Tools/Windows SDK:

```powershell
cargo test --all-targets
cargo build --release --target x86_64-pc-windows-msvc
target\x86_64-pc-windows-msvc\release\parallel-dev.exe --self-test
```

`--self-test` launches two concurrent isolated sessions and verifies that their root and child processes see different contents through the same `R:\` drive letter.

The release profile enables size optimization, LTO, one codegen unit, symbol stripping, and abort-on-panic. Distribution consists of one native executable:

```text
artifacts\rust\ParallelDev.exe
```

## UI

The main window lists the primary checkout and additional worktrees. It provides Quick Fix, existing-branch environment creation, refresh, settings, Delphi, VS Code, Terminal, Build, Explorer, Stop, and Remove actions.

Settings uses native folder pickers for repository/worktree/build directories and native file pickers for Git, Delphi, VS Code, Terminal, and Build executables. VS Code is started with a worktree-specific `--user-data-dir`; Explorer intentionally opens the physical worktree path.

Runtime logs are written directly beside the executable: daily `ParallelDev-YYYYMMDD.log` files and per-build `Build-*.log` files. The executable directory therefore must be writable.

See [verification](docs/verification.md), [device-map findings](docs/device-map-findings.md), and [application behavior](docs/application-behavior.md) for implementation details.
