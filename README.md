# ParallelDev

ParallelDev is a small native Windows application for running several Git worktrees in parallel. Each environment gets an isolated `R:\` that points to its own worktree, while the primary checkout and the user's current branch stay untouched.

## Stack

- Rust 2024, target `x86_64-pc-windows-msvc`;
- `eframe`/`egui` desktop UI with the lightweight OpenGL renderer;
- native Windows file/folder pickers through `rfd`;
- direct Win32 process, Job Object, shell, and device-mapping APIs through `windows-sys`;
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

The egui main window uses a compact workspace dashboard: repository and runtime summary, clear environment cards, focused launch actions, and a separate menu for less common operations. Quick Fix is the primary workflow, while settings are split into Workspace, Applications, and Build sections.

The interface forces a consistent high-contrast dark theme instead of inheriting mixed system widget colors. On Windows it uses the installed Segoe UI font, with egui's bundled font as a fallback.

Settings uses native folder pickers for repository/worktree/build directories and native file pickers for Git, Delphi, VS Code, Terminal, and Build executables. VS Code is started with a worktree-specific `--user-data-dir`; Explorer intentionally opens the physical worktree path.

Settings lets you add shared folders and individual files with native pickers. When creating an environment, folders use NTFS junctions and individual files use hard links. File links require the primary checkout and worktree to be on the same volume. This is useful for immutable dependency trees or runtime libraries such as `ThirdParty\Runtime` and `Bin\runtime.dll`; keep build outputs and generated directories private to each worktree. Linked files and folders are the same underlying data in both worktrees.

Use `More → Manage shared paths…` on a worktree to inspect each configured link. If a file was replaced or changed in that worktree, ParallelDev marks it as diverged; relinking asks for confirmation before replacing the worktree copy with the primary checkout's file.

Runtime logs are written directly beside the executable: daily `ParallelDev-YYYYMMDD.log` files and per-build `Build-*.log` files. The executable directory therefore must be writable.

See [verification](docs/verification.md), [device-map findings](docs/device-map-findings.md), and [application behavior](docs/application-behavior.md) for implementation details.
