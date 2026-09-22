using ParallelDev.Models;

namespace ParallelDev.Infrastructure.Git;

public static class GitWorktreePorcelainParser
{
    public static IReadOnlyList<GitWorktree> Parse(string output)
    {
        ArgumentNullException.ThrowIfNull(output);

        var result = new List<GitWorktree>();
        WorktreeBuilder? current = null;
        using var reader = new StringReader(output);
        while (reader.ReadLine() is { } line)
        {
            if (line.Length == 0)
            {
                AddCurrent();
                continue;
            }

            var separator = line.IndexOf(' ');
            var key = separator < 0 ? line : line[..separator];
            var value = separator < 0 ? string.Empty : line[(separator + 1)..];

            if (key == "worktree")
            {
                AddCurrent();
                current = new WorktreeBuilder { Path = value };
                continue;
            }

            if (current is null)
            {
                throw new FormatException($"Unexpected worktree porcelain field before 'worktree': {key}");
            }

            switch (key)
            {
                case "HEAD":
                    current.Head = value;
                    break;
                case "branch":
                    current.BranchReference = value;
                    break;
                case "bare":
                    current.IsBare = true;
                    break;
                case "detached":
                    current.IsDetached = true;
                    break;
                case "locked":
                    current.IsLocked = true;
                    current.LockReason = NullIfEmpty(value);
                    break;
                case "prunable":
                    current.PrunableReason = NullIfEmpty(value);
                    break;
            }
        }

        AddCurrent();
        return result;

        void AddCurrent()
        {
            if (current is null)
            {
                return;
            }

            if (string.IsNullOrWhiteSpace(current.Path))
            {
                throw new FormatException("A worktree record does not contain a path.");
            }

            result.Add(current.Build());
            current = null;
        }
    }

    private static string? NullIfEmpty(string value) => value.Length == 0 ? null : value;

    private sealed class WorktreeBuilder
    {
        internal string Path { get; set; } = string.Empty;
        internal string Head { get; set; } = string.Empty;
        internal string? BranchReference { get; set; }
        internal bool IsBare { get; set; }
        internal bool IsDetached { get; set; }
        internal bool IsLocked { get; set; }
        internal string? LockReason { get; set; }
        internal string? PrunableReason { get; set; }

        internal GitWorktree Build() => new()
        {
            Path = Path,
            Head = Head,
            BranchReference = BranchReference,
            IsBare = IsBare,
            IsDetached = IsDetached,
            IsLocked = IsLocked,
            LockReason = LockReason,
            PrunableReason = PrunableReason,
        };
    }
}
