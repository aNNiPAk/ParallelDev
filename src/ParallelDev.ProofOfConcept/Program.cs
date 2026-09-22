using ParallelDev.Abstractions;
using Microsoft.Extensions.Logging.Abstractions;
using ParallelDev.Infrastructure.Applications;
using ParallelDev.Infrastructure.Git;
using ParallelDev.Models;
using ParallelDev.Windows.Native;
using System.Diagnostics;

return await ProgramEntry.RunAsync(args);

internal static class ProgramEntry
{
    internal static async Task<int> RunAsync(string[] args)
    {
        try
        {
            if (args is ["--self-test"])
            {
                return await RunSelfTestAsync(null);
            }

            if (args is ["--self-test", var hostExecutable])
            {
                return await RunSelfTestAsync(hostExecutable);
            }

            if (args is ["--acceptance-test", var acceptanceHost])
            {
                return await RunAcceptanceTestAsync(acceptanceHost);
            }

            if (args is ["--vscode-test", var vsCodeHost, var vsCodeExecutable])
            {
                return await RunVsCodeTestAsync(vsCodeHost, vsCodeExecutable);
            }

            if (args is ["--root-probe", var rootMarker])
            {
                File.WriteAllText("R:\\environment.txt", rootMarker);
                using var child = Process.Start(new ProcessStartInfo
                {
                    FileName = Environment.ProcessPath ?? throw new InvalidOperationException("Cannot resolve the current executable."),
                    UseShellExecute = false,
                    ArgumentList = { "--child-probe", rootMarker },
                }) ?? throw new InvalidOperationException("Could not start the child probe.");
                await child.WaitForExitAsync();
                return child.ExitCode;
            }

            if (args is ["--child-probe", var childMarker])
            {
                File.WriteAllText("R:\\child.txt", childMarker);
                return 0;
            }

            if (args is ["--parallel-dev-session-host", var payload])
            {
                return await LogonSessionHost.RunAsync(payload);
            }

            if (args is ["--hang-probe"])
            {
                await Task.Delay(Timeout.InfiniteTimeSpan);
                return 0;
            }

            if (args is ["--root-child-hang"])
            {
                await Task.Delay(TimeSpan.FromSeconds(1));
                _ = Process.Start(new ProcessStartInfo
                {
                    FileName = Environment.ProcessPath ?? throw new InvalidOperationException("Cannot resolve the current executable."),
                    UseShellExecute = false,
                    ArgumentList = { "--hang-probe" },
                }) ?? throw new InvalidOperationException("Could not start the job child probe.");
                return 0;
            }

            if (args is ["--gui-probe"])
            {
                using var form = new System.Windows.Forms.Form
                {
                    Text = "ParallelDev graceful-stop probe",
                    ShowInTaskbar = false,
                    Opacity = 0,
                    Width = 1,
                    Height = 1,
                };
                form.Shown += (_, _) => File.WriteAllText("R:\\gui-ready.txt", "ready");
                System.Windows.Forms.Application.Run(form);
                return 0;
            }

            if (args is ["--root-child-gui"])
            {
                await Task.Delay(TimeSpan.FromSeconds(1));
                _ = Process.Start(new ProcessStartInfo
                {
                    FileName = Environment.ProcessPath ?? throw new InvalidOperationException("Cannot resolve the current executable."),
                    UseShellExecute = false,
                    ArgumentList = { "--gui-probe" },
                }) ?? throw new InvalidOperationException("Could not start the GUI child probe.");
                return 0;
            }

            if (args.Length < 3)
            {
                PrintUsage();
                return 2;
            }

            if (args[0].Length != 1)
            {
                throw new ArgumentException("The first argument must be a single drive letter.");
            }

            var launcher = new LogonSessionProcessLauncher(
                Environment.ProcessPath ?? throw new InvalidOperationException("Cannot resolve the current executable."));
            await using var process = await launcher.LaunchAsync(
                CreateEnvironment(args[0][0], args[1]),
                new ApplicationProfile
                {
                    Name = Path.GetFileNameWithoutExtension(args[2]),
                    ExecutablePath = args[2],
                    Arguments = string.Join(' ', args.Skip(3).Select(QuoteArgument)),
                    WorkingDirectory = args[1],
                });

            Console.WriteLine($"Started PID {process.ProcessId}: {char.ToUpperInvariant(args[0][0])}: -> {Path.GetFullPath(args[1])}");
            return await process.WaitForExitAsync();
        }
        catch (Exception exception)
        {
            Console.Error.WriteLine(exception);
            return 1;
        }
    }

    private static async Task<int> RunSelfTestAsync(string? hostExecutable)
    {
        var root = Path.Combine(Path.GetTempPath(), $"ParallelDev-PoC-{Guid.NewGuid():N}");
        var pathA = Path.Combine(root, "A");
        var pathB = Path.Combine(root, "B");
        Directory.CreateDirectory(pathA);
        Directory.CreateDirectory(pathB);

        try
        {
            var launcher = new LogonSessionProcessLauncher(
                hostExecutable ?? Environment.ProcessPath ?? throw new InvalidOperationException("Cannot resolve the current executable."));
            var executablePath = Environment.ProcessPath ?? throw new InvalidOperationException("Cannot resolve the current executable.");

            await using var processA = await launcher.LaunchAsync(
                CreateEnvironment('R', pathA),
                CreateProbeProfile(executablePath, "A"));
            await using var processB = await launcher.LaunchAsync(
                CreateEnvironment('R', pathB),
                CreateProbeProfile(executablePath, "B"));

            var exitCodes = await Task.WhenAll(processA.WaitForExitAsync(), processB.WaitForExitAsync());
            Ensure(exitCodes is [0, 0], $"Unexpected exit codes: {string.Join(", ", exitCodes)}");
            EnsureFile(pathA, "environment.txt", "A");
            EnsureFile(pathB, "environment.txt", "B");
            EnsureFile(pathA, "child.txt", "A");
            EnsureFile(pathB, "child.txt", "B");

            WriteCmdVerificationScript(pathA, "A");
            WriteCmdVerificationScript(pathB, "B");
            var commandInterpreter = Environment.GetEnvironmentVariable("ComSpec") ?? "cmd.exe";
            await using var cmdA = await launcher.LaunchAsync(
                CreateEnvironment('R', pathA),
                new ApplicationProfile
                {
                    Name = "cmd A",
                    ExecutablePath = commandInterpreter,
                    Arguments = "/d /s /c R:\\cmd-probe.cmd",
                    WorkingDirectory = "R:\\",
                });
            await using var cmdB = await launcher.LaunchAsync(
                CreateEnvironment('R', pathB),
                new ApplicationProfile
                {
                    Name = "cmd B",
                    ExecutablePath = commandInterpreter,
                    Arguments = "/d /s /c R:\\cmd-probe.cmd",
                    WorkingDirectory = "R:\\",
                });
            Ensure((await Task.WhenAll(cmdA.WaitForExitAsync(), cmdB.WaitForExitAsync())) is [0, 0], "cmd probes failed.");
            EnsureFile(pathA, "cmd-root.txt", "A");
            EnsureFile(pathB, "cmd-root.txt", "B");
            EnsureFile(pathA, "cmd-child.txt", "A");
            EnsureFile(pathB, "cmd-child.txt", "B");

            File.WriteAllText(Path.Combine(pathA, "build.cmd"), "@echo off\r\ntype R:\\environment.txt\r\n");
            var buildOutputPath = Path.Combine(root, "build-output.txt");
            var capturedBuild = await launcher.LaunchCapturedAsync(
                CreateEnvironment('R', pathA),
                new ApplicationProfile
                {
                    Name = "Build capture verification",
                    ExecutablePath = Environment.GetEnvironmentVariable("ComSpec") ?? "cmd.exe",
                    Arguments = "/d /s /c R:\\build.cmd",
                    WorkingDirectory = "R:\\",
                },
                buildOutputPath);
            await using (capturedBuild.Process)
            {
                var buildExitCode = await capturedBuild.Process.WaitForExitAsync();
                Ensure(
                    buildExitCode == 0,
                    $"Captured build process failed with exit {buildExitCode}: " +
                    (File.Exists(buildOutputPath) ? File.ReadAllText(buildOutputPath) : "no output"));
            }

            Ensure(File.ReadAllText(buildOutputPath).Trim() == "A", "Captured build output was incorrect.");

            LaunchedProcess? guiProcess = null;
            try
            {
                guiProcess = await launcher.LaunchAsync(
                    CreateEnvironment('R', pathA),
                    new ApplicationProfile
                    {
                        Name = "GUI stop verification",
                        ExecutablePath = executablePath,
                        Arguments = "--root-child-gui",
                        WorkingDirectory = "R:\\",
                    });
                await WaitForFileAsync(Path.Combine(pathA, "gui-ready.txt"), TimeSpan.FromSeconds(15));
                var guiStopResult = await guiProcess.RequestStopAsync(TimeSpan.FromSeconds(10));
                Ensure(
                    guiStopResult is StopRequestResult.Stopped or StopRequestResult.AlreadyExited,
                    $"GUI grandchild did not stop gracefully: {guiStopResult}");
                _ = await guiProcess.WaitForExitAsync().WaitAsync(TimeSpan.FromSeconds(10));
            }
            finally
            {
                await StopHostedApplicationAsync(guiProcess);
            }

            LaunchedProcess? stubbornProcess = null;
            var stubbornStopped = false;
            try
            {
                stubbornProcess = await launcher.LaunchAsync(
                    CreateEnvironment('R', pathA),
                    new ApplicationProfile
                    {
                        Name = "Stop verification",
                        ExecutablePath = executablePath,
                        Arguments = "--root-child-hang",
                        WorkingDirectory = "R:\\",
                    });
                await Task.Delay(TimeSpan.FromSeconds(2));
                Console.WriteLine("Checking graceful stop behavior...");
                var gracefulResult = await stubbornProcess
                    .RequestStopAsync(TimeSpan.FromMilliseconds(100))
                    .WaitAsync(TimeSpan.FromSeconds(10));
                Ensure(
                    gracefulResult == StopRequestResult.ProcessesRemain,
                    $"A console process unexpectedly reported graceful stop result {gracefulResult}.");
                Console.WriteLine("Checking explicit force stop behavior...");
                await stubbornProcess.ForceStopAsync().WaitAsync(TimeSpan.FromSeconds(10));
                _ = await stubbornProcess.WaitForExitAsync().WaitAsync(TimeSpan.FromSeconds(10));
                stubbornStopped = true;
            }
            finally
            {
                if (stubbornProcess is not null)
                {
                    if (!stubbornStopped)
                    {
                        try
                        {
                            await stubbornProcess.ForceStopAsync().WaitAsync(TimeSpan.FromSeconds(5));
                            _ = await stubbornProcess.WaitForExitAsync().WaitAsync(TimeSpan.FromSeconds(5));
                        }
                        catch (Exception cleanupException)
                        {
                            Console.Error.WriteLine($"Stop-test cleanup failed: {cleanupException.Message}");
                        }
                    }

                    await stubbornProcess.DisposeAsync();
                }
            }

            Console.WriteLine("PASS: two simultaneous process device maps resolved R: independently.");
            Console.WriteLine("PASS: two simultaneous cmd.exe roots saw different R: mappings.");
            Console.WriteLine("PASS: child cmd.exe inherited the environment-specific R: mapping.");
            Console.WriteLine("PASS: build stdout/stderr capture completed inside the isolated environment.");
            Console.WriteLine("PASS: graceful stop preserved a non-GUI process and explicit force stop ended it.");
            Console.WriteLine("PASS: Job Object kept a grandchild tracked after its root process exited.");
            Console.WriteLine("PASS: graceful stop closed a GUI grandchild after its root process exited.");
            return 0;
        }
        finally
        {
            try
            {
                Directory.Delete(root, true);
            }
            catch (IOException cleanupException)
            {
                Console.Error.WriteLine($"Temporary proof directory cleanup failed: {cleanupException.Message}");
            }
        }
    }

    private static async Task<int> RunAcceptanceTestAsync(string hostExecutable)
    {
        var root = Path.Combine(Path.GetTempPath(), $"ParallelDev Acceptance {Guid.NewGuid():N}");
        var repository = Path.Combine(root, "Product");
        var worktreesRoot = Path.Combine(root, "Product.worktrees");
        var remote = Path.Combine(root, "remote.git");
        Directory.CreateDirectory(repository);
        Directory.CreateDirectory(remote);

        try
        {
            var runner = new GitCommandRunner("git.exe", NullLogger<GitCommandRunner>.Instance);
            await runner.RunAsync(repository, ["init"]);
            await runner.RunAsync(repository, ["symbolic-ref", "HEAD", "refs/heads/master"]);
            await runner.RunAsync(repository, ["config", "user.name", "ParallelDev Acceptance"]);
            await runner.RunAsync(repository, ["config", "user.email", "parallel-dev@example.invalid"]);
            File.WriteAllText(Path.Combine(repository, "tracked.txt"), "committed");
            File.WriteAllText(Path.Combine(repository, "marker.txt"), "PRIMARY");
            await runner.RunAsync(repository, ["add", "."]);
            await runner.RunAsync(repository, ["commit", "-m", "initial"]);
            await runner.RunAsync(repository, ["checkout", "-b", "feature/large-task"]);
            File.WriteAllText(Path.Combine(repository, "tracked.txt"), "uncommitted primary work");

            var git = new GitService(repository, runner);
            var worktrees = new WorktreeService(
                repository,
                runner,
                git,
                NullLogger<WorktreeService>.Instance);
            var fixPath = WorktreePathPolicy.GetDefaultWorktreePath(worktreesRoot, "fix/critical-bug");
            await worktrees.CreateForNewBranchAsync("fix/critical-bug", "master", fixPath);
            File.WriteAllText(Path.Combine(fixPath, "marker.txt"), "BUGFIX");

            WriteAcceptanceBuildScript(repository);
            WriteAcceptanceBuildScript(fixPath);
            var launcher = new LogonSessionProcessLauncher(Path.GetFullPath(hostExecutable));
            var primaryEnvironment = new DevelopmentEnvironment
            {
                BranchName = "feature/large-task",
                WorktreePath = repository,
                IsPrimaryWorktree = true,
                VirtualDriveLetter = 'R',
                Status = EnvironmentStatus.Starting,
            };
            var fixEnvironment = new DevelopmentEnvironment
            {
                BranchName = "fix/critical-bug",
                WorktreePath = fixPath,
                VirtualDriveLetter = 'R',
                Status = EnvironmentStatus.Starting,
            };
            var buildProfile = new ApplicationProfile
            {
                Name = "Acceptance build",
                ExecutablePath = Environment.GetEnvironmentVariable("ComSpec") ?? "cmd.exe",
                Arguments = "/d /s /c R:\\acceptance-build.cmd",
                WorkingDirectory = "R:\\",
            };

            await using var primaryBuild = await launcher.LaunchAsync(primaryEnvironment, buildProfile);
            await using var fixBuild = await launcher.LaunchAsync(fixEnvironment, buildProfile);
            Ensure(
                (await Task.WhenAll(primaryBuild.WaitForExitAsync(), fixBuild.WaitForExitAsync())) is [0, 0],
                "Parallel acceptance builds failed.");
            EnsureFile(repository, "build-result.txt", "PRIMARY");
            EnsureFile(fixPath, "build-result.txt", "BUGFIX");

            Ensure(await git.HasChangesAsync(repository), "Primary uncommitted work disappeared.");
            var branch = await runner.RunAsync(repository, ["symbolic-ref", "--short", "HEAD"]);
            Ensure(branch.StandardOutput.Trim() == "feature/large-task", "Primary checkout changed branches.");
            Ensure(File.ReadAllText(Path.Combine(repository, "tracked.txt")) == "uncommitted primary work", "Primary file changed.");

            await runner.RunAsync(fixPath, ["add", "."]);
            await runner.RunAsync(fixPath, ["commit", "-m", "fix critical bug"]);
            await runner.RunAsync(remote, ["init", "--bare"]);
            await runner.RunAsync(fixPath, ["remote", "add", "acceptance-origin", remote]);
            await runner.RunAsync(fixPath, ["push", "-u", "acceptance-origin", "fix/critical-bug"]);
            var remoteBranch = await runner.RunAsync(
                fixPath,
                ["ls-remote", "--heads", "acceptance-origin", "refs/heads/fix/critical-bug"]);
            Ensure(remoteBranch.StandardOutput.Contains("refs/heads/fix/critical-bug", StringComparison.Ordinal), "Bugfix push was not visible in the remote.");

            await worktrees.RemoveAsync(fixPath);
            Ensure(!Directory.Exists(fixPath), "Bugfix worktree still exists after removal.");
            var branches = await git.GetLocalBranchesAsync();
            Ensure(branches.Any(item => item.Name == "fix/critical-bug"), "Removing the environment deleted its branch.");
            Ensure(File.ReadAllText(Path.Combine(repository, "tracked.txt")) == "uncommitted primary work", "Primary work changed after removal.");

            Console.WriteLine("PASS: end-to-end Quick Fix acceptance scenario completed without checkout, stash, or primary-file loss.");
            return 0;
        }
        finally
        {
            if (Directory.Exists(root))
            {
                foreach (var file in Directory.EnumerateFiles(root, "*", SearchOption.AllDirectories))
                {
                    File.SetAttributes(file, FileAttributes.Normal);
                }

                Directory.Delete(root, true);
            }
        }
    }

    private static async Task<int> RunVsCodeTestAsync(string hostExecutable, string executablePath)
    {
        executablePath = Path.GetFullPath(executablePath);
        if (!File.Exists(executablePath))
        {
            throw new FileNotFoundException("The VS Code executable was not found.", executablePath);
        }

        var root = Path.Combine(Path.GetTempPath(), $"ParallelDev VSCode {Guid.NewGuid():N}");
        var pathA = Path.Combine(root, "A");
        var pathB = Path.Combine(root, "B");
        var profilesRoot = Path.Combine(root, "Profiles");
        Directory.CreateDirectory(pathA);
        Directory.CreateDirectory(pathB);

        LaunchedProcess? processA = null;
        LaunchedProcess? processB = null;
        try
        {
            var launcher = new LogonSessionProcessLauncher(Path.GetFullPath(hostExecutable));
            var configured = new ApplicationProfile
            {
                Name = "VS Code",
                ExecutablePath = executablePath,
                Arguments = "--new-window --disable-extensions --disable-workspace-trust --skip-welcome",
            };
            var environmentA = CreateEnvironment('R', pathA);
            var environmentB = CreateEnvironment('R', pathB);
            var profileA = ApplicationProfileFactory.CreateVsCodeProfile(configured, environmentA, profilesRoot);
            var profileB = ApplicationProfileFactory.CreateVsCodeProfile(configured, environmentB, profilesRoot);

            processA = await launcher.LaunchAsync(environmentA, profileA);
            processB = await launcher.LaunchAsync(environmentB, profileB);
            await Task.Delay(TimeSpan.FromSeconds(10));

            Ensure(!Process.GetProcessById(processA.ProcessId).HasExited, "The first VS Code environment exited during startup.");
            Ensure(!Process.GetProcessById(processB.ProcessId).HasExited, "The second VS Code environment exited during startup.");
            var profileDirectories = Directory.Exists(profilesRoot)
                ? Directory.GetDirectories(profilesRoot)
                : [];
            Ensure(profileDirectories.Length == 2, "VS Code did not create two independent user-data directories.");
            Ensure(
                profileDirectories.All(path => Directory.EnumerateFileSystemEntries(path).Any()),
                "A VS Code user-data directory remained empty after startup.");

            Console.WriteLine("PASS: two VS Code instances remained active with distinct worktree-specific user-data directories.");
            return 0;
        }
        finally
        {
            await StopHostedApplicationAsync(processA);
            await StopHostedApplicationAsync(processB);
            if (Directory.Exists(root))
            {
                Directory.Delete(root, true);
            }
        }
    }

    private static async Task StopHostedApplicationAsync(LaunchedProcess? process)
    {
        if (process is null)
        {
            return;
        }

        try
        {
            var result = await process.RequestStopAsync(TimeSpan.FromSeconds(10));
            if (result == StopRequestResult.ProcessesRemain)
            {
                await process.ForceStopAsync();
            }

            _ = await process.WaitForExitAsync().WaitAsync(TimeSpan.FromSeconds(15));
        }
        catch (Exception cleanupException)
        {
            Console.Error.WriteLine($"VS Code test cleanup failed: {cleanupException.Message}");
            try
            {
                await process.ForceStopAsync().WaitAsync(TimeSpan.FromSeconds(5));
            }
            catch (Exception forceStopException)
            {
                Console.Error.WriteLine($"VS Code force-stop cleanup failed: {forceStopException.Message}");
            }
        }
        finally
        {
            await process.DisposeAsync();
        }
    }

    private static DevelopmentEnvironment CreateEnvironment(char driveLetter, string targetPath) => new()
    {
        BranchName = "proof-of-concept",
        WorktreePath = Path.GetFullPath(targetPath),
        VirtualDriveLetter = char.ToUpperInvariant(driveLetter),
        Status = EnvironmentStatus.Starting,
    };

    private static void WriteAcceptanceBuildScript(string directory)
    {
        File.WriteAllText(
            Path.Combine(directory, "acceptance-build.cmd"),
            "@echo off\r\ntype R:\\marker.txt > R:\\build-result.txt\r\n");
    }

    private static ApplicationProfile CreateProbeProfile(string executablePath, string marker)
    {
        return new ApplicationProfile
        {
            Name = "Inheritance verification",
            ExecutablePath = executablePath,
            Arguments = $"--root-probe {marker}",
            WorkingDirectory = "R:\\",
        };
    }

    private static void WriteCmdVerificationScript(string path, string marker)
    {
        File.WriteAllText(
            Path.Combine(path, "cmd-probe.cmd"),
            $"@echo off\r\n>R:\\cmd-root.txt echo {marker}\r\n" +
            "cmd.exe /d /c type R:\\cmd-root.txt ^>R:\\cmd-child.txt\r\n");
    }

    private static void EnsureFile(string directory, string fileName, string expected)
    {
        var actual = File.ReadAllText(Path.Combine(directory, fileName)).Trim();
        Ensure(actual == expected, $"{Path.Combine(directory, fileName)} contained '{actual}', expected '{expected}'.");
    }

    private static async Task WaitForFileAsync(string path, TimeSpan timeout)
    {
        var deadline = DateTimeOffset.UtcNow + timeout;
        while (DateTimeOffset.UtcNow < deadline)
        {
            if (File.Exists(path))
            {
                return;
            }

            await Task.Delay(100);
        }

        throw new TimeoutException($"Timed out waiting for probe readiness file: {path}");
    }

    private static void Ensure(bool condition, string message)
    {
        if (!condition)
        {
            throw new InvalidOperationException(message);
        }
    }

    private static string QuoteArgument(string argument) =>
        argument.Length == 0 || argument.Any(char.IsWhiteSpace)
            ? '"' + argument.Replace("\"", "\\\"") + '"'
            : argument;

    private static void PrintUsage()
    {
        Console.WriteLine("Usage:");
        Console.WriteLine("  ParallelDev.ProofOfConcept.exe R D:\\Work\\WT-A cmd.exe");
        Console.WriteLine("  ParallelDev.ProofOfConcept.exe --self-test");
        Console.WriteLine("  ParallelDev.ProofOfConcept.exe --vscode-test <ProcessHost.exe> <Code.exe>");
    }
}
