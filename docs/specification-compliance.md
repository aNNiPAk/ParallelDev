# Specification compliance

| Area | Rust implementation |
|---|---|
| Native application | Rust 2024 with `eframe`/`egui`, native dialogs, and direct Win32 system APIs; one MSVC executable. |
| Git | Direct `git.exe` execution, porcelain worktree parsing, new/existing branch creation, safe normal removal, primary worktree protection. |
| Settings | JSON under `%LOCALAPPDATA%`; native file and directory pickers; atomic replacement with `MoveFileExW`; configurable repository-relative shared dependency directories and files. |
| Isolation | Separate logon-session DOS-device namespace; one process host mode embedded in the main executable. |
| Shared dependencies | Optional NTFS junctions for directories and hard links for files from additional worktrees to paths in the primary worktree; per-path state is visible, and relinking divergent files requires confirmation. |
| Inheritance | Automated `--self-test` proves root and child process isolation for two concurrent `R:\` mappings. |
| Processes | Suspended creation, Job Object accounting, graceful `WM_CLOSE`, explicit force stop, captured build output. |
| Applications | Delphi, VS Code, Terminal, Build, Explorer; VS Code uses an environment-specific user-data directory. |
| Recovery | Git worktrees persist independently; the UI reconstructs environments from `git worktree list --porcelain`. |
| Logs | Startup, Git, process host, mapping, and build logs are stored beside the executable. |

Deliberately out of scope remain commit/push/merge/diff/history UI, branch deletion, cloud integration, and virtualization of external ports, databases, mutexes, or absolute directories.
