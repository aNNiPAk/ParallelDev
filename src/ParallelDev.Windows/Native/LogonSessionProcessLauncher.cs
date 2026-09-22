using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using ParallelDev.Abstractions;
using ParallelDev.Models;

namespace ParallelDev.Windows.Native;

public sealed class LogonSessionProcessLauncher : IEnvironmentProcessLauncher
{
    private readonly string _hostExecutablePath;

    public LogonSessionProcessLauncher(string hostExecutablePath)
    {
        _hostExecutablePath = Path.GetFullPath(hostExecutablePath);
        if (!File.Exists(_hostExecutablePath))
        {
            throw new FileNotFoundException("The logon-session host executable was not found.", _hostExecutablePath);
        }
    }

    public Task<LaunchedProcess> LaunchAsync(
        DevelopmentEnvironment environment,
        ApplicationProfile application,
        CancellationToken cancellationToken = default)
        => LaunchCoreAsync(environment, application, null, cancellationToken);

    public async Task<CapturedProcess> LaunchCapturedAsync(
        DevelopmentEnvironment environment,
        ApplicationProfile application,
        string outputPath,
        CancellationToken cancellationToken = default)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(outputPath);
        var process = await LaunchCoreAsync(
            environment,
            application,
            Path.GetFullPath(outputPath),
            cancellationToken).ConfigureAwait(false);
        return new CapturedProcess(process, Path.GetFullPath(outputPath));
    }

    private Task<LaunchedProcess> LaunchCoreAsync(
        DevelopmentEnvironment environment,
        ApplicationProfile application,
        string? outputPath,
        CancellationToken cancellationToken)
    {
        ArgumentNullException.ThrowIfNull(environment);
        ArgumentNullException.ThrowIfNull(application);
        cancellationToken.ThrowIfCancellationRequested();

        var controlDirectory = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "ParallelDev",
            "Runtime",
            Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(controlDirectory);
        var request = new LogonSessionHostRequest(
            environment.VirtualDriveLetter,
            Path.GetFullPath(environment.WorktreePath),
            application.ExecutablePath,
            application.Arguments,
            application.WorkingDirectory,
            outputPath,
            controlDirectory);
        var payload = Convert.ToBase64String(JsonSerializer.SerializeToUtf8Bytes(request));
        var hostSwitch = string.Equals(
            Path.GetFileNameWithoutExtension(_hostExecutablePath),
            "ParallelDev.ProcessHost",
            StringComparison.OrdinalIgnoreCase)
                ? "--request"
                : "--parallel-dev-session-host";
        var commandLine = new StringBuilder($"\"{_hostExecutablePath}\" {hostSwitch} {payload}");
        var startupInfo = new NtNative.StartupInfo
        {
            Size = Marshal.SizeOf<NtNative.StartupInfo>(),
        };

        if (!NtNative.CreateProcessWithLogon(
                Environment.UserName,
                Environment.UserDomainName,
                string.Empty,
                NtNative.LogonNetCredentialsOnly,
                null,
                commandLine,
                0,
                IntPtr.Zero,
                environment.WorktreePath,
                ref startupInfo,
                out var processInformation))
        {
            Directory.Delete(controlDirectory, true);
            throw new Win32Exception(
                Marshal.GetLastWin32Error(),
                "Could not create the isolated logon session. LOGON_NETCREDENTIALS_ONLY may be restricted by local policy.");
        }

        using var threadHandle = new SafeWin32ThreadHandle(processInformation.Thread);
        var nativeProcess = new NativeLaunchedProcess(
            checked((int)processInformation.ProcessId),
            new SafeWin32ProcessHandle(processInformation.Process));
        return Task.FromResult<LaunchedProcess>(new ControlledLaunchedProcess(nativeProcess, request.ControlDirectory));
    }
}

public static class LogonSessionHost
{
    public static async Task<int> RunAsync(string payload, CancellationToken cancellationToken = default)
    {
        var requestBytes = Convert.FromBase64String(payload);
        var request = JsonSerializer.Deserialize<LogonSessionHostRequest>(requestBytes)
            ?? throw new InvalidOperationException("The session-host request is empty.");
        var driveName = $"{char.ToUpperInvariant(request.DriveLetter)}:";
        var targetPath = Path.GetFullPath(request.TargetPath);

        if (!NtNative.DefineDosDevice(NtNative.DddNoBroadcastSystem, driveName, targetPath))
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), $"Could not map {driveName} to {targetPath}");
        }

        try
        {
            var application = new ApplicationProfile
            {
                Name = "Hosted application",
                ExecutablePath = request.ExecutablePath,
                Arguments = request.Arguments,
                WorkingDirectory = string.IsNullOrWhiteSpace(request.WorkingDirectory)
                    ? driveName + "\\"
                    : request.WorkingDirectory,
            };

            using var startedProcess = SuspendedProcess.Start(application, request.OutputPath is not null);
            var process = startedProcess.Process;
            using var job = JobObject.TryAssign(process);

            var standardOutput = request.OutputPath is null
                ? Task.FromResult(string.Empty)
                : startedProcess.StandardOutput!.ReadToEndAsync(cancellationToken);
            var standardError = request.OutputPath is null
                ? Task.FromResult(string.Empty)
                : startedProcess.StandardError!.ReadToEndAsync(cancellationToken);
            startedProcess.Resume();
            var exitCode = await WaitForExitOrControlAsync(
                process,
                job,
                request.ControlDirectory,
                cancellationToken).ConfigureAwait(false);
            if (request.OutputPath is not null)
            {
                var outputDirectory = Path.GetDirectoryName(request.OutputPath);
                if (!string.IsNullOrEmpty(outputDirectory))
                {
                    Directory.CreateDirectory(outputDirectory);
                }

                var combined = await standardOutput.ConfigureAwait(false);
                var error = await standardError.ConfigureAwait(false);
                if (error.Length != 0)
                {
                    combined += combined.EndsWith(Environment.NewLine, StringComparison.Ordinal)
                        ? error
                        : Environment.NewLine + error;
                }

                await File.WriteAllTextAsync(request.OutputPath, combined, cancellationToken).ConfigureAwait(false);
            }

            return exitCode;
        }
        finally
        {
            _ = NtNative.DefineDosDevice(
                NtNative.DddRemoveDefinition | NtNative.DddExactMatchOnRemove | NtNative.DddNoBroadcastSystem,
                driveName,
                targetPath);
        }
    }

    private static async Task<int> WaitForExitOrControlAsync(
        System.Diagnostics.Process process,
        JobObject? job,
        string controlDirectory,
        CancellationToken cancellationToken)
    {
        while (HasActiveProcesses(process, job))
        {
            var requestPath = Directory
                .EnumerateFiles(controlDirectory, "*.request", SearchOption.TopDirectoryOnly)
                .OrderBy(path => path, StringComparer.Ordinal)
                .FirstOrDefault();
            if (requestPath is null)
            {
                await Task.Delay(100, cancellationToken).ConfigureAwait(false);
                if (!HasActiveProcesses(process, job))
                {
                    return process.HasExited ? process.ExitCode : 0;
                }

                continue;
            }

            var responsePath = Path.ChangeExtension(requestPath, ".response");
            var command = await File.ReadAllTextAsync(requestPath, cancellationToken).ConfigureAwait(false);
            File.Delete(requestPath);

            if (string.Equals(command, "force", StringComparison.Ordinal))
            {
                if (job is not null && job.HasActiveProcesses)
                {
                    job.Terminate(1);
                }
                else if (!process.HasExited)
                {
                    process.Kill(entireProcessTree: true);
                }

                if (!process.HasExited)
                {
                    await process.WaitForExitAsync(cancellationToken).ConfigureAwait(false);
                }
                await WriteResponseAsync(responsePath, "stopped", cancellationToken).ConfigureAwait(false);
                return process.ExitCode;
            }

            if (command.StartsWith("stop ", StringComparison.Ordinal) &&
                int.TryParse(command[5..], out var timeoutMilliseconds))
            {
                if (!HasActiveProcesses(process, job))
                {
                    await WriteResponseAsync(responsePath, "already-exited", cancellationToken).ConfigureAwait(false);
                    return process.HasExited ? process.ExitCode : 0;
                }

                var closeRequested = job?.RequestCloseMainWindows() ??
                    (!process.HasExited && process.CloseMainWindow());
                if (!closeRequested)
                {
                    await WriteResponseAsync(responsePath, "processes-remain", cancellationToken).ConfigureAwait(false);
                    continue;
                }

                var deadline = DateTimeOffset.UtcNow + TimeSpan.FromMilliseconds(Math.Max(0, timeoutMilliseconds));
                while (DateTimeOffset.UtcNow < deadline && HasActiveProcesses(process, job))
                {
                    await Task.Delay(100, cancellationToken).ConfigureAwait(false);
                }

                if (!HasActiveProcesses(process, job))
                {
                    await WriteResponseAsync(responsePath, "stopped", cancellationToken).ConfigureAwait(false);
                    return process.HasExited ? process.ExitCode : 0;
                }

                await WriteResponseAsync(responsePath, "processes-remain", cancellationToken).ConfigureAwait(false);
                continue;
            }

            await WriteResponseAsync(responsePath, "invalid-command", cancellationToken).ConfigureAwait(false);
        }

        return process.ExitCode;
    }

    private static bool HasActiveProcesses(System.Diagnostics.Process process, JobObject? job) =>
        job?.HasActiveProcesses ?? !process.HasExited;

    private static async Task WriteResponseAsync(
        string responsePath,
        string response,
        CancellationToken cancellationToken)
    {
        var temporaryPath = responsePath + ".tmp";
        await File.WriteAllTextAsync(temporaryPath, response, cancellationToken).ConfigureAwait(false);
        File.Move(temporaryPath, responsePath, true);
    }
}

public sealed record LogonSessionHostRequest(
    char DriveLetter,
    string TargetPath,
    string ExecutablePath,
    string Arguments,
    string WorkingDirectory,
    string? OutputPath,
    string ControlDirectory);

public sealed record CapturedProcess(LaunchedProcess Process, string OutputPath);

internal sealed class ControlledLaunchedProcess(
    NativeLaunchedProcess process,
    string controlDirectory) : LaunchedProcess
{
    public override int ProcessId => process.ProcessId;

    public override Task<int> WaitForExitAsync(CancellationToken cancellationToken = default) =>
        process.WaitForExitAsync(cancellationToken);

    public override async Task<StopRequestResult> RequestStopAsync(
        TimeSpan timeout,
        CancellationToken cancellationToken = default)
    {
        if (process.HasExited)
        {
            return StopRequestResult.AlreadyExited;
        }

        var response = await SendCommandAsync(
            $"stop {Math.Max(0, checked((int)timeout.TotalMilliseconds))}",
            timeout + TimeSpan.FromSeconds(5),
            cancellationToken).ConfigureAwait(false);
        return response switch
        {
            "stopped" => StopRequestResult.Stopped,
            "already-exited" => StopRequestResult.AlreadyExited,
            _ => StopRequestResult.ProcessesRemain,
        };
    }

    public override async Task ForceStopAsync(CancellationToken cancellationToken = default)
    {
        if (process.HasExited)
        {
            return;
        }

        var response = await SendCommandAsync(
            "force",
            TimeSpan.FromSeconds(10),
            cancellationToken).ConfigureAwait(false);
        if (response is not ("stopped" or "already-exited"))
        {
            throw new InvalidOperationException($"Process host did not confirm force stop: {response}");
        }
    }

    public override async ValueTask DisposeAsync()
    {
        var hasExited = process.HasExited;
        await process.DisposeAsync().ConfigureAwait(false);
        if (!hasExited)
        {
            return;
        }

        try
        {
            if (Directory.Exists(controlDirectory))
            {
                Directory.Delete(controlDirectory, true);
            }
        }
        catch (IOException)
        {
            // A host finishing concurrently may still have a short-lived file handle.
        }
    }

    private async Task<string> SendCommandAsync(
        string command,
        TimeSpan responseTimeout,
        CancellationToken cancellationToken)
    {
        Directory.CreateDirectory(controlDirectory);
        var commandId = Guid.NewGuid().ToString("N");
        var requestPath = Path.Combine(controlDirectory, commandId + ".request");
        var temporaryPath = requestPath + ".tmp";
        var responsePath = Path.Combine(controlDirectory, commandId + ".response");
        await File.WriteAllTextAsync(temporaryPath, command, cancellationToken).ConfigureAwait(false);
        File.Move(temporaryPath, requestPath);

        var deadline = DateTimeOffset.UtcNow + responseTimeout;
        while (DateTimeOffset.UtcNow < deadline)
        {
            cancellationToken.ThrowIfCancellationRequested();
            if (File.Exists(responsePath))
            {
                var response = await File.ReadAllTextAsync(responsePath, cancellationToken).ConfigureAwait(false);
                File.Delete(responsePath);
                return response;
            }

            await Task.Delay(100, cancellationToken).ConfigureAwait(false);
        }

        try
        {
            _ = await process.WaitForExitAsync(CancellationToken.None).WaitAsync(TimeSpan.Zero).ConfigureAwait(false);
            return "already-exited";
        }
        catch (TimeoutException)
        {
            return "processes-remain";
        }
    }
}
