using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using Microsoft.UI.Xaml;
using ParallelDev.App.ViewModels;
using ParallelDev.Infrastructure.Logging;
using ParallelDev.Infrastructure.Settings;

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
        Services.GetRequiredService<ILogger<App>>().LogInformation("ParallelDev application startup");
        _window = new MainWindow(Services.GetRequiredService<MainViewModel>());
        _window.Activate();
    }
}
