using System.Security.Cryptography;
using System.Text;
using ParallelDev.Models;

namespace ParallelDev.Infrastructure.Applications;

public static class ApplicationProfileFactory
{
    public static ApplicationProfile CreateVsCodeProfile(
        ApplicationProfile configured,
        DevelopmentEnvironment environment,
        string? profilesRoot = null)
    {
        ArgumentNullException.ThrowIfNull(configured);
        ArgumentNullException.ThrowIfNull(environment);

        var root = profilesRoot ?? Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "ParallelDev",
            "VSCode");
        var profileDirectory = Path.Combine(
            Path.GetFullPath(root),
            Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(environment.WorktreePath)))[..16]);

        var arguments = configured.Arguments;
        if (!arguments.Contains("--user-data-dir", StringComparison.OrdinalIgnoreCase))
        {
            arguments = $"{arguments} --user-data-dir \"{profileDirectory}\"".Trim();
        }

        var virtualRoot = $"{char.ToUpperInvariant(environment.VirtualDriveLetter)}:\\";
        if (!arguments.Contains(virtualRoot, StringComparison.OrdinalIgnoreCase))
        {
            // A drive root contains no spaces. Leaving it unquoted avoids the
            // Windows command-line ambiguity where the final backslash can
            // escape the closing quote (for example, "R:\\").
            arguments = $"{arguments} {virtualRoot}".Trim();
        }

        return new ApplicationProfile
        {
            Name = string.IsNullOrWhiteSpace(configured.Name) ? "VS Code" : configured.Name,
            ExecutablePath = configured.ExecutablePath,
            Arguments = arguments,
            WorkingDirectory = string.IsNullOrWhiteSpace(configured.WorkingDirectory)
                ? virtualRoot
                : configured.WorkingDirectory,
        };
    }
}
