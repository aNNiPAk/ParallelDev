using ParallelDev.Models;

namespace ParallelDev.Abstractions;

public interface IEnvironmentProcessLauncher
{
    Task<LaunchedProcess> LaunchAsync(
        DevelopmentEnvironment environment,
        ApplicationProfile application,
        CancellationToken cancellationToken = default);
}
