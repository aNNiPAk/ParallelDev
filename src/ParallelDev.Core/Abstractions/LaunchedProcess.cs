namespace ParallelDev.Abstractions;

public abstract class LaunchedProcess : IAsyncDisposable
{
    public abstract int ProcessId { get; }

    public abstract Task<int> WaitForExitAsync(CancellationToken cancellationToken = default);

    public abstract Task<StopRequestResult> RequestStopAsync(
        TimeSpan timeout,
        CancellationToken cancellationToken = default);

    public abstract Task ForceStopAsync(CancellationToken cancellationToken = default);

    public abstract ValueTask DisposeAsync();
}

public enum StopRequestResult
{
    Stopped,
    ProcessesRemain,
    AlreadyExited,
}
