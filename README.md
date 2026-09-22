# ParallelDev

ParallelDev manages parallel development environments for one Git repository. Each environment combines a Git worktree, a process-specific virtual drive, and the applications launched inside that device-map context.

The first milestone is the native isolation proof of concept. Build and run its automated two-environment/child-process check:

```powershell
dotnet run --project src/ParallelDev.ProofOfConcept -- --self-test
```

Or launch an interactive process with the required command-line shape:

```powershell
ParallelDev.ProofOfConcept.exe R D:\Work\WT-A cmd.exe
```

The verified implementation uses a separate logon-session DOS-device namespace rather than global `subst`, so simultaneous environments can map the same drive letter to different directories and child processes inherit the mapping. The native `ProcessDeviceMap` experiment and fallback decision are documented in [docs/device-map-findings.md](docs/device-map-findings.md).

Application-specific behavior for Delphi, VS Code, Explorer, and shared external resources is documented in [docs/application-behavior.md](docs/application-behavior.md).

When no editor profile has been saved, ParallelDev detects standard VS Code and then VS Code Insiders. Every launched VS Code environment receives a stable worktree-specific `--user-data-dir` so the editor cannot forward the request into a process belonging to another `R:` mapping.

The repeatable compatibility and acceptance checks are listed in [docs/verification.md](docs/verification.md).

The numbered implementation-to-requirement audit is in [docs/specification-compliance.md](docs/specification-compliance.md).

The WinUI 3 application is an unpackaged, self-contained Windows App SDK app:

```powershell
dotnet build ParallelDev.slnx
src\ParallelDev.App\bin\Debug\net10.0-windows10.0.19041.0\win-x64\ParallelDev.App.exe
```

Repository path, worktrees root, and build working directory can be entered manually or selected with the native Windows folder picker in Settings. Git, Delphi, VS Code, Terminal, and Build executable/command fields likewise provide a native file picker.

## Single-file publish

Create a self-contained x64 build distributed as one executable:

```powershell
dotnet publish src\ParallelDev.App\ParallelDev.App.csproj -p:PublishProfile=SingleFile --output artifacts\single-file
```

The resulting `ParallelDev.App.exe` contains the managed runtime, Windows App SDK native libraries, XAML resources, and the environment process-host entry point. Native files are extracted automatically to the standard .NET single-file cache when the program starts.

Runtime logs are written directly beside the executable: daily `ParallelDev-YYYYMMDD.log` files, per-build `Build-*.log` files, and `ProcessHost-errors.log` when the standalone host reports a fatal error. The application directory therefore must be writable. Machine-specific settings remain in `%LocalAppData%\ParallelDev\settings.json`.
