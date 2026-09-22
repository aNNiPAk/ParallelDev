using System.Text.Json;
using Microsoft.Extensions.Logging;
using ParallelDev.Infrastructure.Git;
using ParallelDev.Models;

namespace ParallelDev.Infrastructure.Settings;

public sealed class SettingsService
{
    private static readonly JsonSerializerOptions SerializerOptions = new()
    {
        WriteIndented = true,
        PropertyNameCaseInsensitive = true,
    };

    private readonly ILogger<SettingsService> _logger;

    public SettingsService(ILogger<SettingsService> logger, string? settingsPath = null)
    {
        _logger = logger;
        SettingsPath = settingsPath ?? Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "ParallelDev",
            "settings.json");
    }

    public string SettingsPath { get; }

    public async Task<AppSettings> LoadAsync(CancellationToken cancellationToken = default)
    {
        if (!File.Exists(SettingsPath))
        {
            _logger.LogInformation("Settings file does not exist yet: {SettingsPath}", SettingsPath);
            return new AppSettings();
        }

        await using var stream = new FileStream(
            SettingsPath,
            FileMode.Open,
            FileAccess.Read,
            FileShare.Read,
            4096,
            FileOptions.Asynchronous | FileOptions.SequentialScan);
        var settings = await JsonSerializer.DeserializeAsync<AppSettings>(
            stream,
            SerializerOptions,
            cancellationToken).ConfigureAwait(false);
        return settings ?? new AppSettings();
    }

    public async Task SaveAsync(AppSettings settings, CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(settings);
        Validate(settings);

        var directory = Path.GetDirectoryName(SettingsPath)
            ?? throw new InvalidOperationException("Settings path does not have a parent directory.");
        Directory.CreateDirectory(directory);
        var temporaryPath = SettingsPath + ".tmp";
        try
        {
            await using (var stream = new FileStream(
                temporaryPath,
                FileMode.Create,
                FileAccess.Write,
                FileShare.None,
                4096,
                FileOptions.Asynchronous))
            {
                await JsonSerializer.SerializeAsync(
                    stream,
                    settings,
                    SerializerOptions,
                    cancellationToken).ConfigureAwait(false);
                await stream.FlushAsync(cancellationToken).ConfigureAwait(false);
            }

            File.Move(temporaryPath, SettingsPath, true);
            _logger.LogInformation("Saved settings to {SettingsPath}", SettingsPath);
        }
        finally
        {
            if (File.Exists(temporaryPath))
            {
                File.Delete(temporaryPath);
            }
        }
    }

    public static void Validate(AppSettings settings)
    {
        if (settings.VirtualDriveLetter is < 'A' or > 'Z' and < 'a' or > 'z')
        {
            throw new InvalidOperationException("Virtual drive letter must be A-Z.");
        }

        ArgumentException.ThrowIfNullOrWhiteSpace(settings.GitExecutable);
        ArgumentException.ThrowIfNullOrWhiteSpace(settings.DefaultBaseBranch);
        if (!string.IsNullOrWhiteSpace(settings.RepositoryPath) &&
            !string.IsNullOrWhiteSpace(settings.WorktreesRoot))
        {
            WorktreePathPolicy.EnsureOutsideRepository(settings.RepositoryPath, settings.WorktreesRoot);
        }
    }
}
