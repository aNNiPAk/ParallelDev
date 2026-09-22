using Microsoft.Extensions.Logging;
using ParallelDev.Models;

namespace ParallelDev.Infrastructure.Git;

public sealed class WorktreeService
{
    private readonly string _repositoryPath;
    private readonly GitCommandRunner _runner;
    private readonly GitService _git;
    private readonly ILogger<WorktreeService> _logger;

    public WorktreeService(
        string repositoryPath,
        GitCommandRunner runner,
        GitService git,
        ILogger<WorktreeService> logger)
    {
        _repositoryPath = Path.GetFullPath(repositoryPath);
        _runner = runner;
        _git = git;
        _logger = logger;
    }

    public async Task<GitWorktree> CreateForNewBranchAsync(
        string branchName,
        string baseBranch,
        string worktreePath,
        CancellationToken cancellationToken = default)
    {
        ValidateInputs(branchName, worktreePath);
        ArgumentException.ThrowIfNullOrWhiteSpace(baseBranch);
        _logger.LogInformation(
            "Creating worktree {WorktreePath} for new branch {BranchName} from {BaseBranch}",
            worktreePath,
            branchName,
            baseBranch);
        await _runner.RunAsync(
            _repositoryPath,
            ["worktree", "add", "-b", branchName, Path.GetFullPath(worktreePath), baseBranch],
            cancellationToken: cancellationToken);
        return await FindCreatedAsync(worktreePath, cancellationToken);
    }

    public async Task<GitWorktree> CreateForExistingBranchAsync(
        string branchName,
        string worktreePath,
        CancellationToken cancellationToken = default)
    {
        ValidateInputs(branchName, worktreePath);
        _logger.LogInformation(
            "Creating worktree {WorktreePath} for existing branch {BranchName}",
            worktreePath,
            branchName);
        await _runner.RunAsync(
            _repositoryPath,
            ["worktree", "add", Path.GetFullPath(worktreePath), branchName],
            cancellationToken: cancellationToken);
        return await FindCreatedAsync(worktreePath, cancellationToken);
    }

    public async Task RemoveAsync(string worktreePath, CancellationToken cancellationToken = default)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(worktreePath);
        var fullPath = Path.GetFullPath(worktreePath);
        var worktrees = await _git.GetWorktreesAsync(cancellationToken);
        if (worktrees.Count == 0 || PathsEqual(worktrees[0].Path, fullPath))
        {
            throw new InvalidOperationException("The primary worktree cannot be removed.");
        }

        _logger.LogInformation("Removing worktree {WorktreePath}", fullPath);
        await _runner.RunAsync(
            _repositoryPath,
            ["worktree", "remove", fullPath],
            cancellationToken: cancellationToken);
    }

    private void ValidateInputs(string branchName, string worktreePath)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(branchName);
        ArgumentException.ThrowIfNullOrWhiteSpace(worktreePath);
        WorktreePathPolicy.EnsureOutsideRepository(_repositoryPath, worktreePath);
        if (Directory.Exists(worktreePath) || File.Exists(worktreePath))
        {
            throw new IOException($"The worktree path already exists: {worktreePath}");
        }
    }

    private async Task<GitWorktree> FindCreatedAsync(string worktreePath, CancellationToken cancellationToken)
    {
        var fullPath = Path.GetFullPath(worktreePath);
        var worktrees = await _git.GetWorktreesAsync(cancellationToken);
        return worktrees.FirstOrDefault(item => PathsEqual(item.Path, fullPath))
            ?? throw new InvalidOperationException($"Git did not report the newly-created worktree: {fullPath}");
    }

    private static bool PathsEqual(string left, string right) =>
        string.Equals(
            Path.TrimEndingDirectorySeparator(Path.GetFullPath(left)),
            Path.TrimEndingDirectorySeparator(Path.GetFullPath(right)),
            StringComparison.OrdinalIgnoreCase);
}
