using ParallelDev.Models;

namespace ParallelDev.Infrastructure.Git;

public sealed class GitService
{
    private readonly string _repositoryPath;
    private readonly GitCommandRunner _runner;

    public GitService(string repositoryPath, GitCommandRunner runner)
    {
        _repositoryPath = Path.GetFullPath(repositoryPath);
        _runner = runner;
    }

    public async Task<string> GetVersionAsync(CancellationToken cancellationToken = default)
    {
        var result = await _runner.RunAsync(null, ["--version"], cancellationToken: cancellationToken);
        return result.StandardOutput.Trim();
    }

    public async Task<string> GetRepositoryRootAsync(CancellationToken cancellationToken = default)
    {
        var result = await _runner.RunAsync(
            _repositoryPath,
            ["rev-parse", "--show-toplevel"],
            cancellationToken: cancellationToken);
        return Path.GetFullPath(result.StandardOutput.Trim());
    }

    public async Task<IReadOnlyList<GitWorktree>> GetWorktreesAsync(CancellationToken cancellationToken = default)
    {
        var result = await _runner.RunAsync(
            _repositoryPath,
            ["-c", "core.quotePath=false", "worktree", "list", "--porcelain"],
            cancellationToken: cancellationToken);
        return GitWorktreePorcelainParser.Parse(result.StandardOutput);
    }

    public async Task<IReadOnlyList<GitBranch>> GetLocalBranchesAsync(CancellationToken cancellationToken = default)
    {
        var result = await _runner.RunAsync(
            _repositoryPath,
            ["for-each-ref", "--format=%(refname)%00%(refname:short)%00%(HEAD)", "refs/heads"],
            cancellationToken: cancellationToken);

        return result.StandardOutput
            .Split('\n', StringSplitOptions.RemoveEmptyEntries)
            .Select(line => line.TrimEnd('\r').Split('\0'))
            .Where(fields => fields.Length >= 3)
            .Select(fields => new GitBranch(fields[1], fields[0], fields[2] == "*"))
            .ToArray();
    }

    public async Task<bool> HasChangesAsync(string worktreePath, CancellationToken cancellationToken = default)
    {
        var result = await _runner.RunAsync(
            worktreePath,
            ["status", "--porcelain"],
            cancellationToken: cancellationToken);
        return result.StandardOutput.Length != 0;
    }
}
