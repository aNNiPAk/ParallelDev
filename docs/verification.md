# Verification matrix

## Git compatibility

The Git/worktree verifier is executable with an explicit Git binary:

```powershell
ParallelDev.Verification.exe --git C:\Path\To\git.exe
```

It covers:

- `git --version` and repository-root validation;
- `git worktree list --porcelain` parsing, including Unicode and spaces in paths;
- new branch plus worktree creation;
- existing branch worktree creation;
- modified-worktree removal refusal without `--force`;
- clean worktree removal while retaining the branch;
- primary worktree detection and environment recovery;
- local branch enumeration.

The full verifier passed with both the installed Git 2.46 and the official [Git for Windows 2.24.0 release](https://github.com/git-for-windows/git/releases/tag/v2.24.0.windows.1). The downloaded `MinGit-2.24.0-64-bit.zip` matched the release SHA-256 `5e500b0ad7575c0a061f834bfae89ab642c6670113da457f8e1d7634ce9c4ed7` before execution. The temporary distribution was removed after the run.

## Process isolation proof

```powershell
ParallelDev.ProofOfConcept.exe --self-test ParallelDev.ProcessHost.exe
```

This verifies:

- two simultaneous root `cmd.exe` processes resolve `R:` to different directories;
- a child `cmd.exe` inherits the correct mapping;
- captured build output comes from the correct environment;
- a non-GUI process is preserved by graceful Stop and ended only by explicit Force Stop;
- a Job Object retains a grandchild after its root exits;
- graceful Stop closes a GUI grandchild after its root exits.

## End-to-end Quick Fix acceptance

```powershell
ParallelDev.ProofOfConcept.exe --acceptance-test ParallelDev.ProcessHost.exe
```

The acceptance test creates a temporary primary checkout on `feature/large-task` with uncommitted content, creates `fix/critical-bug` from `master`, runs two isolated builds concurrently, commits and pushes the bugfix to a temporary bare remote, removes the bugfix worktree, and verifies that:

- the primary checkout never changes branch;
- the primary uncommitted file is unchanged;
- the two build results come from different worktrees;
- the bugfix branch remains after environment removal;
- no checkout, stash, or restore operation touches the primary checkout.

## VS Code Insiders isolation experiment

```powershell
ParallelDev.ProofOfConcept.exe --vscode-test ParallelDev.ProcessHost.exe "C:\Program Files\Microsoft VS Code Insiders\Code - Insiders.exe"
```

The test passed with VS Code Insiders 1.108.0. It launches two real instances concurrently through separate ProcessHost jobs and confirms that both remain active and populate two distinct worktree-specific `--user-data-dir` directories. Cleanup requests graceful close for each environment and uses that environment's Job Object as the force-stop fallback.

## UI smoke check

The unpackaged self-contained WinUI executable is launched and observed for five seconds. A running process plus the `ParallelDev-YYYYMMDD.log` record beside the executable prove bootstrap, dependency injection, settings loading, logging, and initial window creation complete without immediate failure.

The current automation host does not expose native Windows windows through its Computer Use surface, so a screenshot-based interaction pass could not be performed. Dialog behavior remains covered by build-time XAML compilation and the underlying service/view-model integration checks rather than being reported as visually verified.

## Single-file package

The `SingleFile` publish profile produces exactly one self-contained x64 file, `ParallelDev.App.exe`. The published executable passes both the UI startup smoke check and the complete process-isolation self-test when used directly as the ProcessHost executable. This proves that the embedded host mode still provides separate `R:` mappings, child inheritance, Job Object tracking, build capture, and graceful/forced stopping without a companion executable or DLLs.
