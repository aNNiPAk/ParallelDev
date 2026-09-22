using ParallelDev.Infrastructure.Git;
using ParallelDev.Models;

namespace ParallelDev.Infrastructure.Environments;

public sealed class EnvironmentCatalogService
{
    private readonly GitService _git;
    private readonly char _virtualDriveLetter;

    public EnvironmentCatalogService(GitService git, char virtualDriveLetter)
    {
        _git = git;
        _virtualDriveLetter = char.ToUpperInvariant(virtualDriveLetter);
    }

    public async Task<IReadOnlyList<DevelopmentEnvironment>> LoadAsync(
        CancellationToken cancellationToken = default)
    {
        var worktrees = await _git.GetWorktreesAsync(cancellationToken);
        return worktrees.Select((worktree, index) => new DevelopmentEnvironment
        {
            BranchName = worktree.BranchName ?? "(detached HEAD)",
            WorktreePath = Path.GetFullPath(worktree.Path),
            IsPrimaryWorktree = index == 0,
            Status = Directory.Exists(worktree.Path) && worktree.PrunableReason is null
                ? EnvironmentStatus.Stopped
                : EnvironmentStatus.Error,
            VirtualDriveLetter = _virtualDriveLetter,
        }).ToArray();
    }
}
