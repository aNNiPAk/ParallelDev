namespace ParallelDev.Infrastructure.Git;

public sealed class GitCommandException : Exception
{
    public GitCommandException(
        string command,
        int exitCode,
        string standardOutput,
        string standardError)
        : base(CreateMessage(command, exitCode, standardError))
    {
        Command = command;
        ExitCode = exitCode;
        StandardOutput = standardOutput;
        StandardError = standardError;
    }

    public string Command { get; }

    public int ExitCode { get; }

    public string StandardOutput { get; }

    public string StandardError { get; }

    private static string CreateMessage(string command, int exitCode, string standardError)
    {
        var detail = string.IsNullOrWhiteSpace(standardError) ? "No error output." : standardError.Trim();
        return $"Git command failed with exit code {exitCode}: {command}{Environment.NewLine}{detail}";
    }
}
