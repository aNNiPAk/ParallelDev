namespace ParallelDev.Models;

public sealed class DevelopmentEnvironment
{
    public required string BranchName { get; init; }

    public required string WorktreePath { get; init; }

    public bool IsPrimaryWorktree { get; init; }

    public EnvironmentStatus Status { get; set; }

    public char VirtualDriveLetter { get; init; } = 'R';
}
