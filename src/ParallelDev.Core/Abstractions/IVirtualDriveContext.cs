namespace ParallelDev.Abstractions;

public interface IVirtualDriveContext : IAsyncDisposable
{
    char DriveLetter { get; }

    string TargetPath { get; }
}
