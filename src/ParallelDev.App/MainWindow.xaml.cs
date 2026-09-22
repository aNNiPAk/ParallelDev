using System.Diagnostics;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using ParallelDev.App.ViewModels;
using ParallelDev.Models;
using Windows.Graphics;
using Windows.Storage.Pickers;
using WinRT.Interop;

namespace ParallelDev.App;

public sealed partial class MainWindow : Window
{
    public MainWindow(MainViewModel viewModel)
    {
        ViewModel = viewModel;
        InitializeComponent();
        AppWindow.Resize(new SizeInt32(1180, 820));
        Activated += OnActivated;
    }

    public MainViewModel ViewModel { get; }

    private async void OnActivated(object sender, WindowActivatedEventArgs args)
    {
        Activated -= OnActivated;
        await GuardAsync(ViewModel.InitializeAsync);
    }

    private async void QuickFix_Click(object sender, RoutedEventArgs e)
    {
        var branch = new TextBox { Header = "Branch", Text = "fix/" };
        var branchNames = await ViewModel.GetLocalBranchNamesAsync();
        var baseBranch = CreateBranchComboBox("Base", ViewModel.Settings.DefaultBaseBranch, branchNames);
        var worktree = new TextBlock { Opacity = 0.68, TextWrapping = TextWrapping.Wrap };
        void UpdatePath() => worktree.Text = $"Worktree: {ViewModel.GetDefaultWorktreePath(branch.Text)}";
        branch.TextChanged += (_, _) => UpdatePath();
        UpdatePath();
        var createWorktree = new CheckBox { Content = "Create worktree", IsChecked = true, IsEnabled = false };
        var start = new CheckBox { Content = "Start environment", IsChecked = true };
        var delphi = new CheckBox { Content = "Open Delphi", IsChecked = true };
        var panel = new StackPanel { Spacing = 12 };
        panel.Children.Add(branch);
        panel.Children.Add(baseBranch);
        panel.Children.Add(worktree);
        panel.Children.Add(createWorktree);
        panel.Children.Add(start);
        panel.Children.Add(delphi);
        var dialog = CreateDialog("Quick Fix", panel, "Create");
        if (await dialog.ShowAsync() == ContentDialogResult.Primary)
        {
            await GuardAsync(() => ViewModel.CreateEnvironmentAsync(
                true,
                branch.Text,
                baseBranch.Text,
                start.IsChecked == true,
                delphi.IsChecked == true));
        }
    }

    private async void AddEnvironment_Click(object sender, RoutedEventArgs e)
    {
        var mode = new ComboBox { Header = "Mode", SelectedIndex = 0 };
        mode.Items.Add("Existing branch");
        mode.Items.Add("New branch");
        var branchNames = await ViewModel.GetLocalBranchNamesAsync();
        var branch = CreateBranchComboBox("Branch", string.Empty, branchNames);
        var baseBranch = CreateBranchComboBox("Base branch", ViewModel.Settings.DefaultBaseBranch, branchNames);
        baseBranch.Visibility = Visibility.Collapsed;
        mode.SelectionChanged += (_, _) =>
            baseBranch.Visibility = mode.SelectedIndex == 1 ? Visibility.Visible : Visibility.Collapsed;
        var worktree = new TextBlock { Opacity = 0.68, TextWrapping = TextWrapping.Wrap };
        void UpdatePath() => worktree.Text = $"Worktree: {ViewModel.GetDefaultWorktreePath(branch.Text)}";
        branch.TextSubmitted += (_, _) => UpdatePath();
        branch.SelectionChanged += (_, _) => UpdatePath();
        branch.LostFocus += (_, _) => UpdatePath();
        UpdatePath();
        var start = new CheckBox { Content = "Start immediately", IsChecked = true };
        var delphi = new CheckBox { Content = "Open Delphi", IsChecked = false };
        var panel = new StackPanel { Spacing = 12 };
        panel.Children.Add(mode);
        panel.Children.Add(branch);
        panel.Children.Add(baseBranch);
        panel.Children.Add(worktree);
        panel.Children.Add(start);
        panel.Children.Add(delphi);
        var dialog = CreateDialog("Create environment", panel, "Create");
        if (await dialog.ShowAsync() == ContentDialogResult.Primary)
        {
            await GuardAsync(() => ViewModel.CreateEnvironmentAsync(
                mode.SelectedIndex == 1,
                branch.Text,
                baseBranch.Text,
                start.IsChecked == true,
                delphi.IsChecked == true));
        }
    }

    private async void Settings_Click(object sender, RoutedEventArgs e)
    {
        var settings = ViewModel.Settings;
        var repository = new TextBox { Header = "Repository path", Text = settings.RepositoryPath };
        var worktrees = new TextBox { Header = "Worktrees root", Text = settings.WorktreesRoot };
        var drive = new TextBox { Header = "Virtual drive letter", Text = settings.VirtualDriveLetter.ToString(), MaxLength = 1 };
        var baseBranch = new TextBox { Header = "Default base branch", Text = settings.DefaultBaseBranch };
        var git = new TextBox { Header = "Git executable", Text = settings.GitExecutable };
        var delphiExecutable = new TextBox { Header = "Delphi executable", Text = FindApplication("Delphi")?.ExecutablePath ?? string.Empty };
        var delphiArguments = new TextBox { Header = "Delphi arguments", Text = FindApplication("Delphi")?.Arguments ?? string.Empty };
        var vsCodeExecutable = new TextBox { Header = "VS Code executable", Text = FindApplication("VS Code")?.ExecutablePath ?? string.Empty };
        var vsCodeArguments = new TextBox { Header = "VS Code arguments", Text = FindApplication("VS Code")?.Arguments ?? string.Empty };
        var terminalExecutable = new TextBox
        {
            Header = "Terminal executable",
            Text = FindApplication("Terminal")?.ExecutablePath ?? Environment.GetEnvironmentVariable("ComSpec") ?? "cmd.exe",
        };
        var terminalArguments = new TextBox { Header = "Terminal arguments", Text = FindApplication("Terminal")?.Arguments ?? string.Empty };
        var buildCommand = new TextBox { Header = "Build command", Text = settings.Build.Command };
        var buildArguments = new TextBox { Header = "Build arguments", Text = settings.Build.Arguments };
        var buildDirectory = new TextBox { Header = "Build working directory", Text = settings.Build.WorkingDirectory };
        var repositoryPicker = CreateDirectoryPickerRow(repository);
        var worktreesPicker = CreateDirectoryPickerRow(worktrees);
        var buildDirectoryPicker = CreateDirectoryPickerRow(buildDirectory);
        var gitPicker = CreateFilePickerRow(git);
        var delphiExecutablePicker = CreateFilePickerRow(delphiExecutable);
        var vsCodeExecutablePicker = CreateFilePickerRow(vsCodeExecutable);
        var terminalExecutablePicker = CreateFilePickerRow(terminalExecutable);
        var buildCommandPicker = CreateFilePickerRow(buildCommand);
        var customProfiles = new TextBox
        {
            Header = "Custom applications (Name|Executable|Arguments|Working directory)",
            Text = SerializeCustomProfiles(settings.Applications),
            AcceptsReturn = true,
            TextWrapping = TextWrapping.NoWrap,
            MinHeight = 90,
        };
        var panel = new StackPanel { Spacing = 10, Width = 520 };
        foreach (var element in new UIElement[]
                 {
                     repositoryPicker, worktreesPicker, drive, baseBranch, gitPicker, delphiExecutablePicker,
                     delphiArguments, vsCodeExecutablePicker, vsCodeArguments, terminalExecutablePicker,
                     terminalArguments, buildCommandPicker, buildArguments, buildDirectoryPicker, customProfiles,
                 })
        {
            panel.Children.Add(element);
        }

        var scroller = new ScrollViewer { Content = panel, MaxHeight = 560 };
        var dialog = CreateDialog("Settings", scroller, "Save");
        if (await dialog.ShowAsync() == ContentDialogResult.Primary)
        {
            await GuardAsync(async () =>
            {
                var driveLetter = drive.Text.Length == 1 ? char.ToUpperInvariant(drive.Text[0]) : 'R';
                var applications = new List<ApplicationProfile>
                {
                    new ApplicationProfile
                    {
                        Name = "Delphi",
                        ExecutablePath = delphiExecutable.Text,
                        Arguments = delphiArguments.Text,
                        WorkingDirectory = $"{driveLetter}:\\",
                    },
                    new ApplicationProfile
                    {
                        Name = "VS Code",
                        ExecutablePath = vsCodeExecutable.Text,
                        Arguments = vsCodeArguments.Text,
                        WorkingDirectory = $"{driveLetter}:\\",
                    },
                    new ApplicationProfile
                    {
                        Name = "Terminal",
                        ExecutablePath = terminalExecutable.Text,
                        Arguments = terminalArguments.Text,
                        WorkingDirectory = $"{driveLetter}:\\",
                    },
                };
                applications.AddRange(ParseCustomProfiles(customProfiles.Text));

                var updated = new AppSettings
                {
                    RepositoryPath = repository.Text,
                    WorktreesRoot = worktrees.Text,
                    VirtualDriveLetter = driveLetter,
                    DefaultBaseBranch = baseBranch.Text,
                    GitExecutable = git.Text,
                    Build = new BuildProfile
                    {
                        Command = buildCommand.Text,
                        Arguments = buildArguments.Text,
                        WorkingDirectory = buildDirectory.Text,
                    },
                    Applications = applications,
                };
                await ViewModel.SaveSettingsAsync(updated);
            });
        }
    }

    private async void Refresh_Click(object sender, RoutedEventArgs e) => await GuardAsync(ViewModel.RefreshAsync);

    private async void Delphi_Click(object sender, RoutedEventArgs e) =>
        await GuardAsync(() => ViewModel.StartDelphiAsync(GetEnvironment(sender)));

    private async void Terminal_Click(object sender, RoutedEventArgs e) =>
        await GuardAsync(() => ViewModel.StartTerminalAsync(GetEnvironment(sender)));

    private async void VsCode_Click(object sender, RoutedEventArgs e) =>
        await GuardAsync(() => ViewModel.StartVsCodeAsync(GetEnvironment(sender)));

    private async void Build_Click(object sender, RoutedEventArgs e) =>
        await GuardAsync(() => ViewModel.BuildAsync(GetEnvironment(sender)));

    private async void Applications_Click(object sender, RoutedEventArgs e)
    {
        var environment = GetEnvironment(sender);
        var profiles = ViewModel.Settings.Applications
            .Where(profile =>
                !string.IsNullOrWhiteSpace(profile.ExecutablePath) &&
                !IsBuiltInProfile(profile.Name))
            .ToArray();
        var panel = new StackPanel { Spacing = 8, MinWidth = 320 };
        ContentDialog? dialog = null;
        if (profiles.Length == 0)
        {
            panel.Children.Add(new TextBlock
            {
                Text = "No custom applications are configured. Add them in Settings.",
                TextWrapping = TextWrapping.Wrap,
            });
        }
        else
        {
            foreach (var profile in profiles)
            {
                var button = new Button { Content = profile.Name, HorizontalAlignment = HorizontalAlignment.Stretch };
                button.Click += async (_, _) =>
                {
                    dialog?.Hide();
                    await GuardAsync(() => ViewModel.StartApplicationAsync(environment, profile));
                };
                panel.Children.Add(button);
            }
        }

        dialog = CreateDialog("Applications", panel, string.Empty);
        dialog.CloseButtonText = "Close";
        await dialog.ShowAsync();
    }

    private void Explorer_Click(object sender, RoutedEventArgs e)
    {
        Process.Start(new ProcessStartInfo
        {
            FileName = "explorer.exe",
            ArgumentList = { GetEnvironment(sender).WorktreePath },
            UseShellExecute = false,
        });
    }

    private async void Stop_Click(object sender, RoutedEventArgs e)
    {
        var environment = GetEnvironment(sender);
        var stopped = false;
        await GuardAsync(async () => stopped = await ViewModel.StopAsync(environment));
        if (stopped)
        {
            return;
        }

        var confirmation = CreateDialog(
            "Some applications are still running",
            new TextBlock
            {
                Text = "ParallelDev could not close every application safely. Force stop may discard unsaved changes.",
                TextWrapping = TextWrapping.Wrap,
            },
            "Force stop");
        if (await confirmation.ShowAsync() == ContentDialogResult.Primary)
        {
            await GuardAsync(() => ViewModel.ForceStopAsync(environment));
        }
    }

    private async void Remove_Click(object sender, RoutedEventArgs e)
    {
        var environment = GetEnvironment(sender);
        var confirmation = CreateDialog(
            "Remove environment?",
            new TextBlock
            {
                Text = $"The worktree for {environment.BranchName} will be removed. The Git branch will remain.",
                TextWrapping = TextWrapping.Wrap,
            },
            "Remove");
        if (await confirmation.ShowAsync() == ContentDialogResult.Primary)
        {
            await GuardAsync(() => ViewModel.RemoveAsync(environment));
        }
    }

    private ContentDialog CreateDialog(string title, object content, string primaryText) => new()
    {
        XamlRoot = Content.XamlRoot,
        Title = title,
        Content = content,
        PrimaryButtonText = primaryText,
        CloseButtonText = "Cancel",
        DefaultButton = ContentDialogButton.Primary,
    };

    private ApplicationProfile? FindApplication(string name) => ViewModel.Settings.Applications.FirstOrDefault(
        profile => string.Equals(profile.Name, name, StringComparison.OrdinalIgnoreCase));

    private static ComboBox CreateBranchComboBox(
        string header,
        string text,
        IReadOnlyList<string> branchNames) => new()
        {
            Header = header,
            IsEditable = true,
            Text = text,
            ItemsSource = branchNames,
        };

    private Grid CreateDirectoryPickerRow(TextBox textBox) =>
        CreatePickerRow(textBox, PickDirectoryAsync, "Folder");

    private Grid CreateFilePickerRow(TextBox textBox) =>
        CreatePickerRow(textBox, PickFileAsync, "File");

    private Grid CreatePickerRow(
        TextBox textBox,
        Func<Task<string?>> pickAsync,
        string itemKind)
    {
        var grid = new Grid { ColumnSpacing = 8 };
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        grid.Children.Add(textBox);

        var browse = new Button
        {
            Content = "Browse…",
            VerticalAlignment = VerticalAlignment.Bottom,
            MinWidth = 88,
        };
        Grid.SetColumn(browse, 1);
        browse.Click += async (_, _) =>
        {
            try
            {
                var path = await pickAsync();
                if (path is not null)
                {
                    textBox.Text = path;
                }
            }
            catch (Exception exception)
            {
                ViewModel.StatusMessage = $"{itemKind} picker failed: {exception.Message}";
            }
        };
        grid.Children.Add(browse);
        return grid;
    }

    private async Task<string?> PickDirectoryAsync()
    {
        var picker = new FolderPicker
        {
            SuggestedStartLocation = PickerLocationId.ComputerFolder,
        };
        picker.FileTypeFilter.Add("*");
        InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(this));
        var folder = await picker.PickSingleFolderAsync();
        return folder?.Path;
    }

    private async Task<string?> PickFileAsync()
    {
        var picker = new FileOpenPicker
        {
            SuggestedStartLocation = PickerLocationId.ComputerFolder,
        };
        picker.FileTypeFilter.Add("*");
        InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(this));
        var file = await picker.PickSingleFileAsync();
        return file?.Path;
    }

    private static bool IsBuiltInProfile(string name) =>
        string.Equals(name, "Delphi", StringComparison.OrdinalIgnoreCase) ||
        string.Equals(name, "Terminal", StringComparison.OrdinalIgnoreCase) ||
        string.Equals(name, "VS Code", StringComparison.OrdinalIgnoreCase);

    private static string SerializeCustomProfiles(IEnumerable<ApplicationProfile> profiles) => string.Join(
        Environment.NewLine,
        profiles
            .Where(profile => !IsBuiltInProfile(profile.Name))
            .Select(profile => string.Join('|', profile.Name, profile.ExecutablePath, profile.Arguments, profile.WorkingDirectory)));

    private static IEnumerable<ApplicationProfile> ParseCustomProfiles(string text)
    {
        foreach (var line in text.Split(['\r', '\n'], StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
        {
            var fields = line.Split('|', 4);
            if (fields.Length < 2 || string.IsNullOrWhiteSpace(fields[0]) || string.IsNullOrWhiteSpace(fields[1]))
            {
                throw new FormatException($"Invalid custom application profile: {line}");
            }

            yield return new ApplicationProfile
            {
                Name = fields[0],
                ExecutablePath = fields[1],
                Arguments = fields.Length > 2 ? fields[2] : string.Empty,
                WorkingDirectory = fields.Length > 3 ? fields[3] : string.Empty,
            };
        }
    }

    private static EnvironmentItemViewModel GetEnvironment(object sender) =>
        (EnvironmentItemViewModel)((FrameworkElement)sender).DataContext;

    private async Task GuardAsync(Func<Task> action)
    {
        try
        {
            await action();
        }
        catch (Exception exception)
        {
            var dialog = CreateDialog(
                "ParallelDev error",
                new TextBlock { Text = exception.Message, TextWrapping = TextWrapping.Wrap },
                "OK");
            dialog.CloseButtonText = string.Empty;
            await dialog.ShowAsync();
        }
    }
}
