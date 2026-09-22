using ParallelDev.Windows.Native;

if (args is not ["--request", var payload])
{
    Console.Error.WriteLine("ParallelDev.ProcessHost is an internal process-isolation component.");
    return 2;
}

try
{
    return await LogonSessionHost.RunAsync(payload);
}
catch (Exception exception)
{
    Console.Error.WriteLine(exception);
    try
    {
        var logDirectory = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "ParallelDev",
            "Logs");
        Directory.CreateDirectory(logDirectory);
        await File.AppendAllTextAsync(
            Path.Combine(logDirectory, "ProcessHost-errors.log"),
            $"{DateTimeOffset.Now:O}{Environment.NewLine}{exception}{Environment.NewLine}");
    }
    catch
    {
        // Do not mask the original host failure.
    }

    return 1;
}
