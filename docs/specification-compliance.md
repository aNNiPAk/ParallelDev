# Specification compliance

This file maps the implementation to the numbered requirements in the supplied ParallelDev specification. Commands are repeatable from the repository root after a Debug build.

| Sections | Implementation evidence | Runtime evidence |
|---|---|---|
| 2–3, 25–26 | .NET 10 solution split into Core, Infrastructure, Windows, ProcessHost, ProofOfConcept, App, and Verification; WinUI 3, Windows App SDK, MVVM Toolkit, DI, and logging references are explicit in the project files. | Debug and Release solution builds complete with zero warnings and errors. |
| 4, 31, 34, 36–37 | `WorktreeService`, `EnvironmentCatalogService`, and the narrow environment-oriented UI implement the Quick Fix lifecycle without Git-client features. | `--acceptance-test` preserves an uncommitted primary checkout while creating, building, committing, pushing, stopping, and removing a bugfix worktree. |
| 5–6, 9–10, 24 | The WinUI main screen contains repository header, Quick Fix/Create/Refresh/Settings actions, environment cards, primary/worktree labels, state labels, mapping, application/build/stop/remove actions, and build output. Creation dialogs expose mode, branch, base branch, computed worktree path, start, and Delphi options. | XAML compiles and the self-contained executable remains running through the startup smoke check. Primary detection is asserted by the verifier. |
| 7–8, 23, 27, 29–30 | Git runs directly with redirected UTF-8 output/error, cancellation, exit checking, and logging. Worktrees use porcelain output and never use automatic force removal. Paths are normalized and rejected inside the repository. | The verifier covers Unicode/space paths, new and existing branches, dirty removal refusal, retained branches, recovery, and startup Git queries. It passes with Git 2.24.0.windows.1. |
| 11–14, 21–22, 35 | Windows native code contains the ProcessDeviceMap prototype and the selected separate-logon-session implementation. ProcessHost maps the drive before resuming a suspended child and assigns a Job Object first. Stop requests close top-level windows before an explicit force action. | `--self-test` runs simultaneous mappings, root/child `cmd.exe`, captured build output, descendants after root exit, graceful GUI close, and explicit force-stop behavior. |
| 15–20, 28 | Settings persist application/build profiles in LocalAppData. Built-ins cover Delphi, Terminal, VS Code, Explorer, Build, plus arbitrary profiles. VS Code uses a worktree-specific user-data directory; Explorer deliberately opens the physical path. | The GUI launch path is exercised by the WinForms probe. Two real VS Code Insiders 1.108.0 instances pass `--vscode-test`. Build capture and status are exercised by the isolation and acceptance tests. |
| 32–33 | External-resource limits and application-specific behavior are documented. Startup, Git, worktree, environment, process, mapping errors, and build lifecycle events are logged beneath `%LocalAppData%\ParallelDev\Logs`. | Startup logs and ProcessHost error logging locations are checked during smoke and failure-path development. |

## Verification commands

```powershell
dotnet build ParallelDev.slnx --configuration Debug
dotnet build ParallelDev.slnx --configuration Release
dotnet format ParallelDev.slnx --verify-no-changes --no-restore

src\ParallelDev.Verification\bin\Debug\net10.0-windows10.0.19041.0\ParallelDev.Verification.exe
src\ParallelDev.ProofOfConcept\bin\Debug\net10.0-windows10.0.19041.0\ParallelDev.ProofOfConcept.exe --self-test src\ParallelDev.ProcessHost\bin\Debug\net10.0-windows10.0.19041.0\ParallelDev.ProcessHost.exe
src\ParallelDev.ProofOfConcept\bin\Debug\net10.0-windows10.0.19041.0\ParallelDev.ProofOfConcept.exe --acceptance-test src\ParallelDev.ProcessHost\bin\Debug\net10.0-windows10.0.19041.0\ParallelDev.ProcessHost.exe
src\ParallelDev.ProofOfConcept\bin\Debug\net10.0-windows10.0.19041.0\ParallelDev.ProofOfConcept.exe --vscode-test src\ParallelDev.ProcessHost\bin\Debug\net10.0-windows10.0.19041.0\ParallelDev.ProcessHost.exe "C:\Program Files\Microsoft VS Code Insiders\Code - Insiders.exe"
```

Delphi is not installed on the verification machine. Its configurable GUI launch, descendant tracking, graceful close, and force-stop mechanics use the same path as the passing GUI probe; a vendor-specific project-group run can only be performed where `bds.exe` is installed.
