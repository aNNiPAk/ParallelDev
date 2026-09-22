using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using Microsoft.UI.Xaml;
using ParallelDev.App.ViewModels;
using ParallelDev.Infrastructure.Logging;
using ParallelDev.Infrastructure.Settings;
using ParallelDev.Windows.Native;

namespace ParallelDev.App;

public partial class App : Application
{
    private Window? _window;

    public App()
    {
        InitializeComponent();

        var services = new ServiceCollection();
        services.AddLogging(builder =>
        {
            builder.SetMinimumLevel(LogLevel.Debug);
            builder.AddProvider(new SimpleFileLoggerProvider());
        });
        services.AddSingleton<SettingsService>();
        services.AddSingleton<MainViewModel>();
        Services = services.BuildServiceProvider();
    }

    public IServiceProvider Services { get; }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        var logger = Services.GetRequiredService<ILogger<App>>();
        if (Environment.GetCommandLineArgs() is [_, "--parallel-dev-session-host", var payload])
        {
            _ = RunProcessHostAsync(payload, logger);
            return;
        }

        logger.LogInformation("ParallelDev application startup");
        _window = new MainWindow(Services.GetRequiredService<MainViewModel>());
        _window.Activate();
    }

    private async Task RunProcessHostAsync(string payload, ILogger logger)
    {
        try
        {
            Environment.ExitCode = await LogonSessionHost.RunAsync(payload);
        }
        catch (Exception exception)
        {
            Environment.ExitCode = 1;
            logger.LogError(exception, "The embedded process host failed");
        }
        finally
        {
            Exit();
        }
    }
}
