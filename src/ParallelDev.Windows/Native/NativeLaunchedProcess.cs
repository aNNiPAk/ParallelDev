using System.ComponentModel;
using System.Runtime.InteropServices;
using ParallelDev.Abstractions;

namespace ParallelDev.Windows.Native;

internal sealed class NativeLaunchedProcess : LaunchedProcess
{
    private readonly SafeWin32ProcessHandle _processHandle;
    private IAsyncDisposable? _ownedResource;
    private bool _disposed;

    internal NativeLaunchedProcess(
        int processId,
        SafeWin32ProcessHandle processHandle,
        IAsyncDisposable? ownedResource = null)
    {
        ProcessId = processId;
        _processHandle = processHandle;
        _ownedResource = ownedResource;
    }

    public override int ProcessId { get; }

    internal bool HasExited =>
        !NtNative.GetExitCodeProcess(_processHandle, out var exitCode) || exitCode != 259;

    public override async Task<int> WaitForExitAsync(CancellationToken cancellationToken = default)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);

        var waitResult = await Task.Run(
            () => NtNative.WaitForSingleObject(_processHandle, NtNative.Infinite),
            CancellationToken.None).WaitAsync(cancellationToken).ConfigureAwait(false);

        if (waitResult != 0)
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), $"Waiting for process {ProcessId} failed");
        }

        if (!NtNative.GetExitCodeProcess(_processHandle, out var exitCode))
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), $"Cannot read exit code for process {ProcessId}");
        }

        return unchecked((int)exitCode);
    }

    public override async Task<StopRequestResult> RequestStopAsync(
        TimeSpan timeout,
        CancellationToken cancellationToken = default)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        try
        {
            using var process = System.Diagnostics.Process.GetProcessById(ProcessId);
            if (process.HasExited)
            {
                return StopRequestResult.AlreadyExited;
            }

            if (!process.CloseMainWindow())
            {
                return StopRequestResult.ProcessesRemain;
            }

            using var timeoutSource = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
            timeoutSource.CancelAfter(timeout);
            try
            {
                await process.WaitForExitAsync(timeoutSource.Token).ConfigureAwait(false);
                return StopRequestResult.Stopped;
            }
            catch (OperationCanceledException) when (!cancellationToken.IsCancellationRequested)
            {
                return StopRequestResult.ProcessesRemain;
            }
        }
        catch (ArgumentException)
        {
            return StopRequestResult.AlreadyExited;
        }
    }

    public override Task ForceStopAsync(CancellationToken cancellationToken = default)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        cancellationToken.ThrowIfCancellationRequested();
        if (!NtNative.TerminateProcess(_processHandle, 1))
        {
            var error = Marshal.GetLastWin32Error();
            const int errorAccessDenied = 5;
            if (error != errorAccessDenied)
            {
                throw new Win32Exception(error, $"Could not terminate process {ProcessId}");
            }
        }

        return Task.CompletedTask;
    }

    public override async ValueTask DisposeAsync()
    {
        if (_disposed)
        {
            return;
        }

        _processHandle.Dispose();
        if (_ownedResource is not null)
        {
            await _ownedResource.DisposeAsync().ConfigureAwait(false);
            _ownedResource = null;
        }

        _disposed = true;
    }
}
