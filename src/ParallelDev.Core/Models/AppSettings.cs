namespace ParallelDev.Models;

public sealed class AppSettings
{
    public string RepositoryPath { get; set; } = string.Empty;

    public string WorktreesRoot { get; set; } = string.Empty;

    public char VirtualDriveLetter { get; set; } = 'R';

    public string DefaultBaseBranch { get; set; } = "master";

    public string GitExecutable { get; set; } = "git.exe";

    public List<ApplicationProfile> Applications { get; set; } = [];

    public BuildProfile Build { get; set; } = new();
}
