using CommunityToolkit.Mvvm.ComponentModel;
using ParallelDev.Models;

namespace ParallelDev.App.ViewModels;

public sealed partial class EnvironmentItemViewModel : ObservableObject
{
    internal EnvironmentItemViewModel(DevelopmentEnvironment environment)
    {
        Environment = environment;
        Status = environment.Status;
    }

    public DevelopmentEnvironment Environment { get; }

    public string BranchName => Environment.BranchName;

    public string WorktreePath => Environment.WorktreePath;

    public bool IsPrimary => Environment.IsPrimaryWorktree;

    public bool CanRemove => !IsPrimary;

    public string KindLabel => IsPrimary ? "Primary" : "Worktree";

    public string Mapping => $"{Environment.VirtualDriveLetter}:\\ → {Environment.WorktreePath}";

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(StatusLabel))]
    public partial EnvironmentStatus Status { get; set; }

    public string StatusLabel => Status switch
    {
        EnvironmentStatus.Running => "● Running",
        EnvironmentStatus.Starting => "◌ Starting",
        EnvironmentStatus.Stopping => "◌ Stopping",
        EnvironmentStatus.Error => "! Error",
        _ => "○ Stopped",
    };

    [ObservableProperty]
    public partial string BuildStatusLabel { get; set; } = "Build: not run";
}
