# Virtual drive isolation findings

The proof of concept evaluates both mechanisms anticipated by the product specification.

## Native `ProcessDeviceMap`

`DeviceMap` creates an object-manager directory, adds an `R:` symbolic link whose target is the selected physical directory, creates a target process suspended, assigns the directory through `NtSetInformationProcess(ProcessDeviceMap)`, and resumes it.

On Windows 11 build 26100 this reliably changes `R:` for the directly assigned process without changing the interactive user's global DOS-device namespace. It does **not**, however, propagate that post-creation assignment to a grandchild created by the target process. Creating the target with a mapped suspended process supplied through `PROC_THREAD_ATTRIBUTE_PARENT_PROCESS` was also tested and did not provide a usable inherited mapping. Therefore this implementation remains an isolated experimental backend and is not the MVP default.

## Separate logon context (selected backend)

The verified backend creates `ParallelDev.ProcessHost` with `CreateProcessWithLogonW(LOGON_NETCREDENTIALS_ONLY)`. This produces a distinct logon-session DOS-device namespace while retaining the current user's local identity. The host defines `R:` only in that namespace, launches the configured application, and removes the definition when the application exits.

The automated proof launches two such contexts concurrently and verifies all four observations:

- root process A reads and writes A through `R:`;
- root process B reads and writes B through `R:`;
- a child created by A retains A's mapping;
- a child created by B retains B's mapping.

Run the proof with:

```powershell
dotnet run --project src/ParallelDev.ProofOfConcept -- --self-test
```

`LOGON_NETCREDENTIALS_ONLY` does not validate the supplied password at logon time. It gives the process a new logon session for outbound credentials while local resource access continues under the caller's identity. Network resources that require authentication must therefore be tested separately and documented per deployment.

## VS Code and Explorer

Applications that forward requests to an already-running process can escape the environment-specific namespace. The MVP must launch VS Code with a dedicated `--user-data-dir` before claiming isolation. Explorer intentionally opens the physical worktree path instead of `R:` because the Windows shell commonly reuses an existing process.
