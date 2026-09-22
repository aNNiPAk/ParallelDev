using System.Diagnostics;
using System.Text;
using Microsoft.Extensions.Logging;

namespace ParallelDev.Infrastructure.Git;

public sealed class GitCommandRunner
{
    private readonly string _gitExecutable;
    private readonly ILogger<GitCommandRunner> _logger;

    public GitCommandRunner(string gitExecutable, ILogger<GitCommandRunner> logger)
    {
        _gitExecutable = string.IsNullOrWhiteSpace(gitExecutable) ? "git.exe" : gitExecutable;
        _logger = logger;
    }

    public async Task<GitCommandResult> RunAsync(
        string? workingDirectory,
        IReadOnlyList<string> arguments,
        bool throwOnError = true,
        CancellationToken cancellationToken = default)
    {
        var startInfo = new ProcessStartInfo
        {
            FileName = _gitExecutable,
            WorkingDirectory = string.IsNullOrWhiteSpace(workingDirectory)
                ? Environment.CurrentDirectory
                : workingDirectory,
            UseShellExecute = false,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            StandardOutputEncoding = Encoding.UTF8,
            StandardErrorEncoding = Encoding.UTF8,
            CreateNoWindow = true,
        };

        foreach (var argument in arguments)
        {
            startInfo.ArgumentList.Add(argument);
        }

        var displayCommand = FormatCommand(arguments);
        _logger.LogDebug("Running Git command: {GitCommand}", displayCommand);

        using var process = new Process { StartInfo = startInfo };
        if (!process.Start())
        {
            throw new InvalidOperationException($"Could not start {_gitExecutable}.");
        }

        var standardOutput = process.StandardOutput.ReadToEndAsync(cancellationToken);
        var standardError = process.StandardError.ReadToEndAsync(cancellationToken);
        try
        {
            await process.WaitForExitAsync(cancellationToken).ConfigureAwait(false);
        }
        catch (OperationCanceledException)
        {
            if (!process.HasExited)
            {
                process.Kill(entireProcessTree: true);
                await process.WaitForExitAsync(CancellationToken.None).ConfigureAwait(false);
            }

            _logger.LogWarning("Git command was cancelled: {GitCommand}", displayCommand);
            throw;
        }

        var result = new GitCommandResult(
            process.ExitCode,
            await standardOutput.ConfigureAwait(false),
            await standardError.ConfigureAwait(false));

        if (throwOnError && result.ExitCode != 0)
        {
            _logger.LogError(
                "Git command failed with exit code {ExitCode}: {GitCommand}",
                result.ExitCode,
                displayCommand);
            throw new GitCommandException(displayCommand, result.ExitCode, result.StandardOutput, result.StandardError);
        }

        return result;
    }

    private string FormatCommand(IReadOnlyList<string> arguments)
    {
        static string Quote(string value) => value.Any(char.IsWhiteSpace)
            ? '"' + value.Replace("\"", "\\\"") + '"'
            : value;

        return string.Join(' ', new[] { _gitExecutable }.Concat(arguments).Select(Quote));
    }
}
