namespace ParallelDev;

public static class RuntimePaths
{
    public static string ExecutableDirectory
    {
        get
        {
            var processPath = Environment.ProcessPath;
            return string.IsNullOrWhiteSpace(processPath)
                ? AppContext.BaseDirectory
                : Path.GetDirectoryName(processPath) ?? AppContext.BaseDirectory;
        }
    }
}
