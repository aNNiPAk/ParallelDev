namespace ParallelDev.Models;

public sealed class GitWorktree
{
    public required string Path { get; init; }

    public string Head { get; init; } = string.Empty;

    public string? BranchReference { get; init; }

    public string? BranchName => BranchReference?.StartsWith("refs/heads/", StringComparison.Ordinal) == true
        ? BranchReference["refs/heads/".Length..]
        : BranchReference;

    public bool IsBare { get; init; }

    public bool IsDetached { get; init; }

    public bool IsLocked { get; init; }

    public string? LockReason { get; init; }

    public string? PrunableReason { get; init; }
}
