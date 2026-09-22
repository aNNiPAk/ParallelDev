using Microsoft.Extensions.Logging.Abstractions;
using ParallelDev.Infrastructure.Applications;
using ParallelDev.Infrastructure.Environments;
using ParallelDev.Infrastructure.Git;
using ParallelDev.Infrastructure.Settings;
using ParallelDev.Models;

return await Verification.RunAsync(args);

internal static class Verification
{
    internal static async Task<int> RunAsync(string[] args)
    {
        try
        {
            var gitExecutable = args switch
            {
                [] => "git.exe",
                ["--git", var path] => Path.GetFullPath(path),
                _ => throw new ArgumentException("Usage: ParallelDev.Verification.exe [--git <git.exe>]."),
            };
            VerifyPorcelainParser();
            VerifyPathPolicy();
            VerifyVsCodeIsolationProfiles();
            await VerifySettingsRoundTripAsync();
            await VerifyGitWorktreeFlowAsync(gitExecutable);
            Console.WriteLine("PASS: core and Git worktree verification completed.");
            return 0;
        }
        catch (Exception exception)
        {
            Console.Error.WriteLine(exception);
            return 1;
        }
    }

    private static void VerifyPorcelainParser()
    {
        const string sample = """
            worktree D:/Работа/Product
            HEAD 0123456789012345678901234567890123456789
            branch refs/heads/main

            worktree D:/Work/Product.worktrees/fix-one
            HEAD abcdefabcdefabcdefabcdefabcdefabcdefabcd
            branch refs/heads/fix/one
            locked maintenance

            worktree D:/Work/Product.worktrees/detached
            HEAD fedcbafedcbafedcbafedcbafedcbafedcbafedc
            detached
            prunable gitdir file points to non-existent location

            """;

        var worktrees = GitWorktreePorcelainParser.Parse(sample);
        Ensure(worktrees.Count == 3, "Porcelain parser did not return all records.");
        Ensure(worktrees[0].Path.Contains("Работа", StringComparison.Ordinal), "Unicode worktree path was not preserved.");
        Ensure(worktrees[0].BranchName == "main", "Branch ref was not normalized.");
        Ensure(worktrees[1].IsLocked && worktrees[1].LockReason == "maintenance", "Lock state was lost.");
        Ensure(worktrees[2].IsDetached && worktrees[2].PrunableReason is not null, "Detached/prunable state was lost.");
    }

    private static void VerifyPathPolicy()
    {
        var path = WorktreePathPolicy.GetDefaultWorktreePath("D:\\Work\\Product.worktrees", "feature/llm:settings");
        Ensure(path.EndsWith("feature-llm-settings", StringComparison.OrdinalIgnoreCase), "Branch path normalization failed.");

        var rejected = false;
        try
        {
            WorktreePathPolicy.EnsureOutsideRepository("D:\\Work\\Product", "D:\\Work\\Product\\nested");
        }
        catch (InvalidOperationException)
        {
            rejected = true;
        }

        Ensure(rejected, "A worktree inside the repository was not rejected.");
    }

    private static void VerifyVsCodeIsolationProfiles()
    {
        var configured = new ApplicationProfile
        {
            Name = "VS Code",
            ExecutablePath = "code.exe",
        };
        var first = ApplicationProfileFactory.CreateVsCodeProfile(
            configured,
            new DevelopmentEnvironment
            {
                BranchName = "feature/a",
                WorktreePath = "D:\\Work\\A",
                VirtualDriveLetter = 'R',
            },
            "D:\\Profiles");
        var second = ApplicationProfileFactory.CreateVsCodeProfile(
            configured,
            new DevelopmentEnvironment
            {
                BranchName = "feature/b",
                WorktreePath = "D:\\Work\\B",
                VirtualDriveLetter = 'R',
            },
            "D:\\Profiles");

        Ensure(first.Arguments.Contains("--user-data-dir", StringComparison.Ordinal), "VS Code isolation option is missing.");
        Ensure(first.Arguments.EndsWith("R:\\", StringComparison.Ordinal), "VS Code virtual workspace argument is missing.");
        Ensure(first.Arguments != second.Arguments, "Different worktrees reused one VS Code user-data directory.");
    }

    private static async Task VerifySettingsRoundTripAsync()
    {
        var root = Path.Combine(Path.GetTempPath(), $"ParallelDev Settings {Guid.NewGuid():N}");
        var path = Path.Combine(root, "settings.json");
        try
        {
            var service = new SettingsService(NullLogger<SettingsService>.Instance, path);
            var expected = new AppSettings
            {
                RepositoryPath = "D:\\Work\\Product",
                WorktreesRoot = "D:\\Work\\Product.worktrees",
                VirtualDriveLetter = 'S',
                DefaultBaseBranch = "main",
                GitExecutable = "git.exe",
                Applications =
                [
                    new ApplicationProfile
                    {
                        Name = "Delphi",
                        ExecutablePath = "C:\\Tools\\bds.exe",
                        Arguments = "R:\\Project.groupproj",
                        WorkingDirectory = "R:\\",
                    },
                ],
                Build = new BuildProfile
                {
                    Command = "R:\\Build\\build.cmd",
                    WorkingDirectory = "R:\\",
                },
            };

            await service.SaveAsync(expected);
            var actual = await service.LoadAsync();
            Ensure(actual.RepositoryPath == expected.RepositoryPath, "Repository setting did not round-trip.");
            Ensure(actual.VirtualDriveLetter == 'S', "Drive-letter setting did not round-trip.");
            Ensure(actual.Applications.Single().ExecutablePath == "C:\\Tools\\bds.exe", "Application profile did not round-trip.");
            Ensure(actual.Build.Command == "R:\\Build\\build.cmd", "Build profile did not round-trip.");
        }
        finally
        {
            if (Directory.Exists(root))
            {
                Directory.Delete(root, true);
            }
        }
    }

    private static async Task VerifyGitWorktreeFlowAsync(string gitExecutable)
    {
        var root = Path.Combine(Path.GetTempPath(), $"ParallelDev Git Юникод {Guid.NewGuid():N}");
        var repository = Path.Combine(root, "repository");
        var worktreesRoot = Path.Combine(root, "repository.worktrees");
        Directory.CreateDirectory(repository);

        try
        {
            var runner = new GitCommandRunner(gitExecutable, NullLogger<GitCommandRunner>.Instance);
            await runner.RunAsync(repository, ["init"]);
            await runner.RunAsync(repository, ["symbolic-ref", "HEAD", "refs/heads/master"]);
            await runner.RunAsync(repository, ["config", "user.name", "ParallelDev Verification"]);
            await runner.RunAsync(repository, ["config", "user.email", "parallel-dev@example.invalid"]);
            File.WriteAllText(Path.Combine(repository, "tracked.txt"), "primary");
            await runner.RunAsync(repository, ["add", "tracked.txt"]);
            await runner.RunAsync(repository, ["commit", "-m", "initial"]);

            var git = new GitService(repository, runner);
            Ensure((await git.GetVersionAsync()).StartsWith("git version ", StringComparison.Ordinal), "Git version check failed.");
            Ensure(PathsEqual(await git.GetRepositoryRootAsync(), repository), "Repository root validation failed.");

            var worktreeService = new WorktreeService(
                repository,
                runner,
                git,
                NullLogger<WorktreeService>.Instance);
            var fixPath = WorktreePathPolicy.GetDefaultWorktreePath(worktreesRoot, "fix/critical-bug");
            var created = await worktreeService.CreateForNewBranchAsync("fix/critical-bug", "master", fixPath);
            Ensure(created.BranchName == "fix/critical-bug", "New-branch worktree was not discovered.");

            var environments = await new EnvironmentCatalogService(git, 'R').LoadAsync();
            Ensure(environments.Count == 2, "Environment recovery did not return primary and linked worktrees.");
            Ensure(environments.Count(item => item.IsPrimaryWorktree) == 1, "Primary worktree detection failed.");

            File.WriteAllText(Path.Combine(fixPath, "tracked.txt"), "modified");
            Ensure(await git.HasChangesAsync(fixPath), "Modified worktree was reported clean.");

            var safeRemovalFailed = false;
            try
            {
                await worktreeService.RemoveAsync(fixPath);
            }
            catch (GitCommandException)
            {
                safeRemovalFailed = true;
            }

            Ensure(safeRemovalFailed && Directory.Exists(fixPath), "Modified worktree was removed without force confirmation.");
            await runner.RunAsync(fixPath, ["checkout", "--", "tracked.txt"]);
            await worktreeService.RemoveAsync(fixPath);
            Ensure(!Directory.Exists(fixPath), "Clean worktree was not removed.");

            await runner.RunAsync(repository, ["branch", "feature/existing"]);
            var existingPath = WorktreePathPolicy.GetDefaultWorktreePath(worktreesRoot, "feature/existing");
            await worktreeService.CreateForExistingBranchAsync("feature/existing", existingPath);
            await worktreeService.RemoveAsync(existingPath);

            var branches = await git.GetLocalBranchesAsync();
            Ensure(branches.Any(branch => branch.Name == "fix/critical-bug"), "Environment removal unexpectedly deleted its branch.");
            Ensure(branches.Any(branch => branch.Name == "feature/existing"), "Existing branch disappeared after worktree removal.");
        }
        finally
        {
            if (Directory.Exists(root))
            {
                DeleteDirectoryTree(root);
            }
        }
    }

    private static void DeleteDirectoryTree(string root)
    {
        var fullRoot = Path.GetFullPath(root);
        var tempRoot = Path.TrimEndingDirectorySeparator(Path.GetFullPath(Path.GetTempPath()));
        if (!fullRoot.StartsWith(tempRoot + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase))
        {
            throw new InvalidOperationException($"Refusing to clean a verification directory outside the temp root: {fullRoot}");
        }

        foreach (var file in Directory.EnumerateFiles(fullRoot, "*", SearchOption.AllDirectories))
        {
            File.SetAttributes(file, FileAttributes.Normal);
        }

        Directory.Delete(fullRoot, true);
    }

    private static bool PathsEqual(string left, string right) =>
        string.Equals(
            Path.TrimEndingDirectorySeparator(Path.GetFullPath(left)),
            Path.TrimEndingDirectorySeparator(Path.GetFullPath(right)),
            StringComparison.OrdinalIgnoreCase);

    private static void Ensure(bool condition, string message)
    {
        if (!condition)
        {
            throw new InvalidOperationException(message);
        }
    }
}
