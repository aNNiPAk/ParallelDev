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

The egui main window uses a compact workspace dashboard: repository and runtime summary, clear environment cards, focused launch actions, and a separate menu for less common operations. Quick Fix is the primary workflow, while settings are split into Workspace, Applications, and Actions sections.

The interface forces a consistent high-contrast dark theme instead of inheriting mixed system widget colors. On Windows it uses the installed Segoe UI font, with egui's bundled font as a fallback.

Settings uses native folder pickers for repository/worktree/action directories and native file pickers for Git, Delphi, VS Code, and Terminal executables. VS Code is started with a worktree-specific `--user-data-dir`; Explorer intentionally opens the physical worktree path.

Builds and scripts are configurable per action. Pin frequently used actions onto environment cards; other actions remain in the `More` menu, where each action's last result and log are available. npm script names are discovered from the configured repository's `Client/package.json`. A selected script is re-checked in each worktree branch and runs as `npm.cmd run <script>` with `R:\Client` as its working directory. ParallelDev never runs `npm ci` or installs dependencies automatically. Existing Build settings migrate to the first Build action.

Git clean/change counts and action summaries are shown on each card. Git status refreshes in the background every 10 seconds and when Refresh is requested. Per-action logs are written beside the executable; action results are stored under `%LOCALAPPDATA%\ParallelDev\action-results.json`. A run interrupted by an application restart is restored as `Unknown`.

Settings lets you add shared folders and individual files with native pickers. When creating an environment, folders use NTFS junctions and individual files use hard links. File links require the primary checkout and worktree to be on the same volume. This is useful for immutable dependency trees or runtime libraries such as `ThirdParty\Runtime` and `Bin\runtime.dll`; keep build outputs and generated directories private to each worktree. Linked files and folders are the same underlying data in both worktrees.

Use `More → Manage shared paths…` on a worktree to inspect each configured link. If a file was replaced or changed in that worktree, ParallelDev marks it as diverged; relinking asks for confirmation before replacing the worktree copy with the primary checkout's file.

Runtime logs are written directly beside the executable: daily `ParallelDev-YYYYMMDD.log` files and per-action `ActionName-*.log` files. The executable directory therefore must be writable.

See [verification](docs/verification.md), [device-map findings](docs/device-map-findings.md), and [application behavior](docs/application-behavior.md) for implementation details.
