using System.Collections.ObjectModel;
using CommunityToolkit.Mvvm.ComponentModel;
using Microsoft.Extensions.Logging;
using ParallelDev.Abstractions;
using ParallelDev.Infrastructure.Applications;
using ParallelDev.Infrastructure.Environments;
using ParallelDev.Infrastructure.Git;
using ParallelDev.Infrastructure.Settings;
using ParallelDev.Models;
using ParallelDev.Windows.Native;

namespace ParallelDev.App.ViewModels;

public sealed partial class MainViewModel : ObservableObject
{
    private readonly SettingsService _settingsService;
    private readonly ILoggerFactory _loggerFactory;
    private readonly ILogger<MainViewModel> _logger;
    private readonly Dictionary<string, List<LaunchedProcess>> _runningProcesses = new(StringComparer.OrdinalIgnoreCase);
    private AppSettings _settings = new();
    private GitService? _git;
    private WorktreeService? _worktrees;
    private LogonSessionProcessLauncher? _launcher;

    public MainViewModel(
        SettingsService settingsService,
        ILoggerFactory loggerFactory,
        ILogger<MainViewModel> logger)
    {
        _settingsService = settingsService;
        _loggerFactory = loggerFactory;
        _logger = logger;
    }

    public ObservableCollection<EnvironmentItemViewModel> Environments { get; } = [];

    public AppSettings Settings => _settings;

    [ObservableProperty]
    public partial string RepositoryPath { get; set; } = "Repository is not configured";

    [ObservableProperty]
    public partial string StatusMessage { get; set; } = "Ready";

    [ObservableProperty]
    public partial string BuildOutput { get; set; } = string.Empty;

    [ObservableProperty]
    public partial bool IsBusy { get; set; }

    public async Task InitializeAsync()
    {
        _settings = await _settingsService.LoadAsync();
        AddDetectedApplicationProfiles();
        await ReconfigureAsync();
    }

    public async Task SaveSettingsAsync(AppSettings settings)
    {
        if (_runningProcesses.Values.Any(processes => processes.Count != 0))
        {
            throw new InvalidOperationException("Stop all environments before changing settings.");
        }

        await _settingsService.SaveAsync(settings);
        _settings = settings;
        OnPropertyChanged(nameof(Settings));
        await ReconfigureAsync();
    }

    public async Task<IReadOnlyList<string>> GetLocalBranchNamesAsync()
    {
        if (_git is null)
        {
            return [];
        }

        var branches = await _git.GetLocalBranchesAsync();
        return branches
            .OrderByDescending(branch => branch.IsCurrent)
            .ThenBy(branch => branch.Name, StringComparer.OrdinalIgnoreCase)
            .Select(branch => branch.Name)
            .ToArray();
    }

    public string GetDefaultWorktreePath(string branchName)
    {
        if (string.IsNullOrWhiteSpace(_settings.WorktreesRoot) || string.IsNullOrWhiteSpace(branchName))
        {
            return "Enter a branch name to preview the worktree path.";
        }

        return WorktreePathPolicy.GetDefaultWorktreePath(_settings.WorktreesRoot, branchName);
    }

    public async Task RefreshAsync()
    {
        if (_git is null)
        {
            Environments.Clear();
            return;
        }

        await RunBusyAsync(async () =>
        {
            var catalog = new EnvironmentCatalogService(_git, _settings.VirtualDriveLetter);
            var environments = await catalog.LoadAsync();
            Environments.Clear();
            foreach (var environment in environments)
            {
                var item = new EnvironmentItemViewModel(environment);
                if (_runningProcesses.TryGetValue(environment.WorktreePath, out var processes) && processes.Count != 0)
                {
                    item.Status = EnvironmentStatus.Running;
                }

                Environments.Add(item);
            }

            StatusMessage = $"Loaded {Environments.Count} environment(s)";
        });
    }

    public async Task CreateEnvironmentAsync(
        bool newBranch,
        string branchName,
        string? baseBranch,
        bool startImmediately,
        bool openDelphi)
    {
        EnsureConfigured();
        ArgumentException.ThrowIfNullOrWhiteSpace(branchName);
        var path = WorktreePathPolicy.GetDefaultWorktreePath(_settings.WorktreesRoot, branchName);
        await RunBusyAsync(async () =>
        {
            if (newBranch)
            {
                await _worktrees!.CreateForNewBranchAsync(
                    branchName,
                    string.IsNullOrWhiteSpace(baseBranch) ? _settings.DefaultBaseBranch : baseBranch,
                    path);
            }
            else
            {
                await _worktrees!.CreateForExistingBranchAsync(branchName, path);
            }

            await RefreshAsync();
            var item = Environments.First(environment => PathsEqual(environment.WorktreePath, path));
            if (startImmediately)
            {
                await StartTerminalAsync(item);
            }

            if (openDelphi)
            {
                await StartDelphiAsync(item);
            }

            StatusMessage = $"Created {branchName}";
        });
    }

    public Task StartTerminalAsync(EnvironmentItemViewModel environment)
    {
        var configured = _settings.Applications.FirstOrDefault(
            profile => string.Equals(profile.Name, "Terminal", StringComparison.OrdinalIgnoreCase));
        var profile = configured ?? new ApplicationProfile
        {
            Name = "Terminal",
            ExecutablePath = Environment.GetEnvironmentVariable("ComSpec") ?? "cmd.exe",
            WorkingDirectory = $"{_settings.VirtualDriveLetter}:\\",
        };
        return LaunchAsync(environment, profile);
    }

    public Task StartDelphiAsync(EnvironmentItemViewModel environment)
    {
        var profile = _settings.Applications.FirstOrDefault(
            item => string.Equals(item.Name, "Delphi", StringComparison.OrdinalIgnoreCase) &&
                    !string.IsNullOrWhiteSpace(item.ExecutablePath))
            ?? throw new InvalidOperationException("Configure the Delphi executable in Settings first.");
        return LaunchAsync(environment, profile);
    }

    public Task StartVsCodeAsync(EnvironmentItemViewModel environment)
    {
        var configured = _settings.Applications.FirstOrDefault(
            profile => string.Equals(profile.Name, "VS Code", StringComparison.OrdinalIgnoreCase) &&
                       !string.IsNullOrWhiteSpace(profile.ExecutablePath))
            ?? throw new InvalidOperationException("Configure the VS Code executable in Settings first.");
        var profile = ApplicationProfileFactory.CreateVsCodeProfile(configured, environment.Environment);
        var dataDirectory = ExtractUserDataDirectory(profile.Arguments);
        if (dataDirectory is not null)
        {
            Directory.CreateDirectory(dataDirectory);
        }

        return LaunchAsync(environment, profile);
    }

    public Task StartApplicationAsync(
        EnvironmentItemViewModel environment,
        ApplicationProfile profile)
    {
        if (string.Equals(profile.Name, "VS Code", StringComparison.OrdinalIgnoreCase))
        {
            return StartVsCodeAsync(environment);
        }

        return LaunchAsync(environment, new ApplicationProfile
        {
            Name = profile.Name,
            ExecutablePath = profile.ExecutablePath,
            Arguments = profile.Arguments,
            WorkingDirectory = string.IsNullOrWhiteSpace(profile.WorkingDirectory)
                ? $"{_settings.VirtualDriveLetter}:\\"
                : profile.WorkingDirectory,
        });
    }

    public async Task BuildAsync(EnvironmentItemViewModel environment)
    {
        EnsureConfigured();
        if (string.IsNullOrWhiteSpace(_settings.Build.Command))
        {
            throw new InvalidOperationException("Configure a build command in Settings first.");
        }

        environment.Status = EnvironmentStatus.Starting;
        environment.BuildStatusLabel = "Build: Running";
        var started = DateTimeOffset.Now;
        _logger.LogInformation(
            "Build started for {BranchName} in {WorktreePath}",
            environment.BranchName,
            environment.WorktreePath);
        var outputPath = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "ParallelDev",
            "Logs",
            $"Build-{DateTimeOffset.Now:yyyyMMdd-HHmmss}-{Guid.NewGuid():N}.log");
        CapturedProcess? captured = null;
        try
        {
            captured = await _launcher!.LaunchCapturedAsync(
                environment.Environment,
                CreateBuildApplication(_settings.Build),
                outputPath);
            AddRunningProcess(environment, captured.Process);
            var exitCode = await captured.Process.WaitForExitAsync();
            BuildOutput = File.Exists(outputPath) ? await File.ReadAllTextAsync(outputPath) : string.Empty;
            var duration = DateTimeOffset.Now - started;
            environment.BuildStatusLabel = $"Build: {(exitCode == 0 ? "Success" : "Failed")} · exit {exitCode} · {duration:g}";
            StatusMessage = $"Build {(exitCode == 0 ? "succeeded" : "failed")} (exit {exitCode}) in {duration:g}";
            _logger.LogInformation(
                "Build ended for {BranchName} with exit code {ExitCode} after {Duration}",
                environment.BranchName,
                exitCode,
                duration);
        }
        catch (Exception exception)
        {
            environment.BuildStatusLabel = $"Build: Failed · {exception.Message}";
            _logger.LogError(exception, "Build failed to launch or complete for {BranchName}", environment.BranchName);
            throw;
        }
        finally
        {
            if (captured is not null)
            {
                await captured.Process.DisposeAsync();
                RemoveRunningProcess(environment, captured.Process);
            }
        }
    }

    public async Task RemoveAsync(EnvironmentItemViewModel environment)
    {
        EnsureConfigured();
        if (environment.IsPrimary)
        {
            throw new InvalidOperationException("The primary worktree cannot be removed.");
        }

        if (environment.Status != EnvironmentStatus.Stopped)
        {
            throw new InvalidOperationException("Stop the environment before removing its worktree.");
        }

        if (await _git!.HasChangesAsync(environment.WorktreePath))
        {
            throw new InvalidOperationException("The worktree contains modified or untracked files and was not removed.");
        }

        await _worktrees!.RemoveAsync(environment.WorktreePath);
        await RefreshAsync();
    }

    public async Task<bool> StopAsync(EnvironmentItemViewModel environment)
    {
        if (!_runningProcesses.TryGetValue(environment.WorktreePath, out var processes) || processes.Count == 0)
        {
            environment.Status = EnvironmentStatus.Stopped;
            return true;
        }

        environment.Status = EnvironmentStatus.Stopping;
        _logger.LogInformation("Stopping environment {BranchName}", environment.BranchName);
        foreach (var process in processes.ToArray())
        {
            var result = await process.RequestStopAsync(TimeSpan.FromSeconds(10));
            if (result == StopRequestResult.ProcessesRemain)
            {
                environment.Status = EnvironmentStatus.Running;
                _logger.LogWarning(
                    "Some applications remain in environment {BranchName} after graceful stop",
                    environment.BranchName);
                return false;
            }
        }

        StatusMessage = $"Stopped {environment.BranchName}";
        return true;
    }

    public async Task ForceStopAsync(EnvironmentItemViewModel environment)
    {
        if (!_runningProcesses.TryGetValue(environment.WorktreePath, out var processes))
        {
            environment.Status = EnvironmentStatus.Stopped;
            return;
        }

        environment.Status = EnvironmentStatus.Stopping;
        _logger.LogWarning("Force-stopping environment {BranchName}", environment.BranchName);
        foreach (var process in processes.ToArray())
        {
            await process.ForceStopAsync();
        }

        StatusMessage = $"Force-stopped {environment.BranchName}";
    }

    private async Task ReconfigureAsync()
    {
        if (string.IsNullOrWhiteSpace(_settings.RepositoryPath) || !Directory.Exists(_settings.RepositoryPath))
        {
            RepositoryPath = "Repository is not configured";
            StatusMessage = "Open Settings and choose a Git repository";
            Environments.Clear();
            return;
        }

        if (string.IsNullOrWhiteSpace(_settings.WorktreesRoot))
        {
            _settings.WorktreesRoot = Path.GetFullPath(_settings.RepositoryPath) + ".worktrees";
        }

        RepositoryPath = Path.GetFullPath(_settings.RepositoryPath);
        var runner = new GitCommandRunner(_settings.GitExecutable, _loggerFactory.CreateLogger<GitCommandRunner>());
        _git = new GitService(RepositoryPath, runner);
        _worktrees = new WorktreeService(
            RepositoryPath,
            runner,
            _git,
            _loggerFactory.CreateLogger<WorktreeService>());
        var processHost = Path.Combine(AppContext.BaseDirectory, "ParallelDev.ProcessHost.exe");
        if (!File.Exists(processHost))
        {
            processHost = Environment.ProcessPath
                ?? throw new InvalidOperationException("Cannot resolve the embedded process-host executable.");
            _logger.LogInformation("Using the application executable as the embedded process host");
        }

        _launcher = new LogonSessionProcessLauncher(processHost);

        var version = await _git.GetVersionAsync();
        await _git.GetRepositoryRootAsync();
        _logger.LogInformation("Using {GitVersion} for repository {RepositoryPath}", version, RepositoryPath);
        await RefreshAsync();
    }

    private async Task LaunchAsync(EnvironmentItemViewModel environment, ApplicationProfile profile)
    {
        EnsureConfigured();
        environment.Status = EnvironmentStatus.Starting;
        _logger.LogInformation(
            "Starting {ApplicationName} in environment {BranchName}",
            profile.Name,
            environment.BranchName);
        try
        {
            var process = await _launcher!.LaunchAsync(environment.Environment, profile);
            Track(environment, process);
            _logger.LogInformation(
                "Started process host {ProcessId} for {ApplicationName} in environment {BranchName}",
                process.ProcessId,
                profile.Name,
                environment.BranchName);
            StatusMessage = $"Started {profile.Name} in {environment.BranchName}";
        }
        catch
        {
            environment.Status = EnvironmentStatus.Error;
            throw;
        }
    }

    private void Track(EnvironmentItemViewModel environment, LaunchedProcess process)
    {
        AddRunningProcess(environment, process);
        _ = ObserveProcessAsync(environment, process);
    }

    private void AddRunningProcess(EnvironmentItemViewModel environment, LaunchedProcess process)
    {
        if (!_runningProcesses.TryGetValue(environment.WorktreePath, out var processes))
        {
            processes = [];
            _runningProcesses.Add(environment.WorktreePath, processes);
        }

        processes.Add(process);
        SetEnvironmentStatus(environment.WorktreePath, EnvironmentStatus.Running, environment);
    }

    private async Task ObserveProcessAsync(EnvironmentItemViewModel environment, LaunchedProcess process)
    {
        try
        {
            var exitCode = await process.WaitForExitAsync();
            _logger.LogInformation(
                "Process host {ProcessId} exited with code {ExitCode} for environment {BranchName}",
                process.ProcessId,
                exitCode,
                environment.BranchName);
        }
        catch (Exception exception)
        {
            _logger.LogError(exception, "Error while observing process {ProcessId}", process.ProcessId);
            SetEnvironmentStatus(environment.WorktreePath, EnvironmentStatus.Error, environment);
        }
        finally
        {
            await process.DisposeAsync();
            RemoveRunningProcess(environment, process);
        }
    }

    private void RemoveRunningProcess(EnvironmentItemViewModel environment, LaunchedProcess process)
    {
        if (_runningProcesses.TryGetValue(environment.WorktreePath, out var processes))
        {
            processes.Remove(process);
            if (processes.Count == 0 && environment.Status != EnvironmentStatus.Error)
            {
                SetEnvironmentStatus(environment.WorktreePath, EnvironmentStatus.Stopped, environment);
            }
        }
    }

    private void SetEnvironmentStatus(
        string worktreePath,
        EnvironmentStatus status,
        EnvironmentItemViewModel fallback)
    {
        fallback.Status = status;
        var current = Environments.FirstOrDefault(
            environment => PathsEqual(environment.WorktreePath, worktreePath));
        if (current is not null && !ReferenceEquals(current, fallback))
        {
            current.Status = status;
        }
    }

    private async Task RunBusyAsync(Func<Task> action)
    {
        IsBusy = true;
        try
        {
            await action();
        }
        finally
        {
            IsBusy = false;
        }
    }

    private void EnsureConfigured()
    {
        if (_git is null || _worktrees is null || _launcher is null)
        {
            throw new InvalidOperationException("Configure a valid repository first.");
        }
    }

    private void AddDetectedApplicationProfiles()
    {
        if (!_settings.Applications.Any(
                profile => string.Equals(profile.Name, "Terminal", StringComparison.OrdinalIgnoreCase)))
        {
            _settings.Applications.Add(new ApplicationProfile
            {
                Name = "Terminal",
                ExecutablePath = Environment.GetEnvironmentVariable("ComSpec") ?? "cmd.exe",
                WorkingDirectory = $"{_settings.VirtualDriveLetter}:\\",
            });
        }

        if (_settings.Applications.Any(
                profile => string.Equals(profile.Name, "VS Code", StringComparison.OrdinalIgnoreCase)))
        {
            return;
        }

        var vsCodeExecutable = InstalledApplicationDiscovery.FindVsCodeExecutable();
        if (vsCodeExecutable is not null)
        {
            _settings.Applications.Add(new ApplicationProfile
            {
                Name = "VS Code",
                ExecutablePath = vsCodeExecutable,
                WorkingDirectory = $"{_settings.VirtualDriveLetter}:\\",
            });
            _logger.LogInformation("Detected VS Code executable at {ExecutablePath}", vsCodeExecutable);
        }
    }

    private static bool PathsEqual(string left, string right) =>
        string.Equals(
            Path.TrimEndingDirectorySeparator(Path.GetFullPath(left)),
            Path.TrimEndingDirectorySeparator(Path.GetFullPath(right)),
            StringComparison.OrdinalIgnoreCase);

    private static ApplicationProfile CreateBuildApplication(BuildProfile build)
    {
        var extension = Path.GetExtension(build.Command);
        if (extension.Equals(".cmd", StringComparison.OrdinalIgnoreCase) ||
            extension.Equals(".bat", StringComparison.OrdinalIgnoreCase))
        {
            var command = $"\"{build.Command}\"";
            if (!string.IsNullOrWhiteSpace(build.Arguments))
            {
                command += " " + build.Arguments;
            }

            return new ApplicationProfile
            {
                Name = "Build",
                ExecutablePath = Environment.GetEnvironmentVariable("ComSpec") ?? "cmd.exe",
                Arguments = $"/d /s /c \"{command}\"",
                WorkingDirectory = build.WorkingDirectory,
            };
        }

        return new ApplicationProfile
        {
            Name = "Build",
            ExecutablePath = build.Command,
            Arguments = build.Arguments,
            WorkingDirectory = build.WorkingDirectory,
        };
    }

    private static string? ExtractUserDataDirectory(string arguments)
    {
        const string marker = "--user-data-dir \"";
        var start = arguments.IndexOf(marker, StringComparison.OrdinalIgnoreCase);
        if (start < 0)
        {
            return null;
        }

        start += marker.Length;
        var end = arguments.IndexOf('"', start);
        return end < 0 ? null : arguments[start..end];
    }
}
