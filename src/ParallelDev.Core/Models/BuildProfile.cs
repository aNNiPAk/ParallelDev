namespace ParallelDev.Models;

public sealed class BuildProfile
{
    public string Command { get; set; } = string.Empty;

    public string Arguments { get; set; } = string.Empty;

    public string WorkingDirectory { get; set; } = "R:\\";
}
