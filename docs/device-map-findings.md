# Virtual drive isolation findings

## Selected backend: separate logon session

ParallelDev starts its internal process-host mode with `CreateProcessWithLogonW(LOGON_NETCREDENTIALS_ONLY)`. This creates a distinct logon-session DOS-device namespace while retaining the current user's identity for local access. The host maps `R:` with `DefineDosDeviceW`, creates the requested application suspended, assigns it to a Job Object, resumes it, and removes the mapping after the complete process tree exits.

The release executable contains both the UI and the host mode, so no companion executable or runtime extraction is required.

The automated proof launches two hosts concurrently and verifies:

- environment A reads A through `R:`;
- environment B reads B through `R:`;
- a child created in A retains A's mapping;
- a child created in B retains B's mapping.

Run it with:

```powershell
ParallelDev.exe --self-test
```

## ProcessDeviceMap experiment

The earlier native `NtSetInformationProcess(ProcessDeviceMap)` prototype isolated the directly assigned process on Windows 11 but did not reliably propagate the post-creation map to grandchildren. Because Delphi builds fan out through scripts, compilers, and resource tools, that backend did not meet the inheritance requirement and is not used by the Rust application.

`LOGON_NETCREDENTIALS_ONLY` does not validate the supplied password at logon time. Network resources that require authentication should be tested separately for each deployment.
