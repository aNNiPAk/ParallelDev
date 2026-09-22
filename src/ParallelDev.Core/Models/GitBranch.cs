namespace ParallelDev.Models;

public sealed record GitBranch(string Name, string ReferenceName, bool IsCurrent = false);
