namespace ParallelDev.Infrastructure.Git;

public static class WorktreePathPolicy
{
    private static readonly HashSet<string> ReservedNames = new(StringComparer.OrdinalIgnoreCase)
    {
        "CON", "PRN", "AUX", "NUL",
        "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
        "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    };

    public static string GetDefaultWorktreePath(string worktreesRoot, string branchName)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(worktreesRoot);
        ArgumentException.ThrowIfNullOrWhiteSpace(branchName);

        var invalid = Path.GetInvalidFileNameChars().ToHashSet();
        var characters = branchName
            .Select(character => character is '/' or '\\' || invalid.Contains(character) ? '-' : character)
            .ToArray();
        var directoryName = new string(characters).Trim(' ', '.', '-');
        while (directoryName.Contains("--", StringComparison.Ordinal))
        {
            directoryName = directoryName.Replace("--", "-", StringComparison.Ordinal);
        }

        if (directoryName.Length == 0)
        {
            directoryName = "worktree";
        }
        else if (ReservedNames.Contains(directoryName))
        {
            directoryName = '_' + directoryName;
        }

        return Path.Combine(Path.GetFullPath(worktreesRoot), directoryName);
    }

    public static void EnsureOutsideRepository(string repositoryPath, string worktreePath)
    {
        var repository = Path.TrimEndingDirectorySeparator(Path.GetFullPath(repositoryPath));
        var worktree = Path.TrimEndingDirectorySeparator(Path.GetFullPath(worktreePath));
        var relative = Path.GetRelativePath(repository, worktree);
        if (relative == "." || (!relative.StartsWith(".." + Path.DirectorySeparatorChar, StringComparison.Ordinal) && relative != ".."))
        {
            throw new InvalidOperationException("A worktree cannot be stored inside the primary repository.");
        }
    }
}
