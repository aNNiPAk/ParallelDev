# Application behavior and external-resource boundaries

## Delphi

The Delphi executable, arguments, and working directory are user settings. ParallelDev does not assume an Embarcadero version or installation path. The process host launches the configured executable suspended, assigns it to the environment Job Object, then resumes it with `R:` already mapped.

The development machine used for automated verification does not have `bds.exe` installed. The same launch, child inheritance, Job Object, graceful GUI-close, and force-stop paths are exercised with a dedicated WinForms GUI probe. A real Delphi acceptance run is still required on a workstation that has the user's configured Delphi installation and project group.

## VS Code

VS Code can forward a request to an existing instance, in which case that existing process keeps its original environment. The [official VS Code CLI documentation](https://code.visualstudio.com/docs/configure/command-line#_isolating-vs-code-instances) explicitly recommends a distinct `--user-data-dir` when separate instances must retain separate environment variables.

ParallelDev therefore derives a stable, worktree-specific directory under `%LocalAppData%\ParallelDev\VSCode` and adds both:

```text
--user-data-dir "<environment-specific directory>"
R:\
```

Different worktrees are verified to receive different user-data directories. The verification machine has Visual Studio Code Insiders 1.108.0 installed. A vendor-binary experiment launched two instances concurrently through separate ProcessHost jobs, each with a different `R:` mapping and worktree-specific user-data directory. Both instances remained active rather than forwarding into one shared process, and both profile directories were populated. The test then stopped only those two jobs and left no Code Insiders process running. ParallelDev automatically detects stable VS Code first and Code Insiders as a fallback when no VS Code profile has been saved.

Portable VS Code mode can override `--user-data-dir`; deployments using portable mode must use separate portable data directories.

## Zed Preview

The verification machine's Zed Preview installation is an MSIX package (`ZedIndustries.Zed.Preview`) with no callable `zed.exe` execution alias. Starting it through `shell:AppsFolder` would delegate launch to the Windows shell broker, outside the environment Job Object and DOS-device namespace, so ParallelDev does not auto-add that unsafe launcher. If a Zed build exposes an ordinary executable, it can be configured as a custom application profile and will use the same isolated launcher as other executables.

## Explorer

Windows Explorer normally reuses the existing shell process and cannot be trusted to preserve a newly launched process's DOS-device namespace. The Explorer action intentionally opens `DevelopmentEnvironment.WorktreePath`, not `R:\`. This is the specified safe fallback.

## Shared external resources

Git worktrees and the `R:` mapping isolate repository-relative resources such as `R:\Bin`, `R:\Temp`, `R:\DCU`, and `R:\Generated`.

They do not isolate absolute or system-wide resources, including:

- `C:\Build` or `C:\Temp\Product`;
- shared databases;
- fixed TCP ports;
- named pipes;
- named mutexes;
- services or already-running broker processes.

Projects that use these resources must configure environment-specific names or locations themselves. ParallelDev does not claim to virtualize them.
