using System.ComponentModel;
using System.Runtime.InteropServices;
using ParallelDev.Abstractions;

namespace ParallelDev.Windows.Native;

public sealed class DeviceMap : IVirtualDriveContext
{
    private readonly SafeNtHandle _directoryHandle;
    private readonly SafeNtHandle _linkHandle;
    private bool _disposed;

    private DeviceMap(
        char driveLetter,
        string targetPath,
        SafeNtHandle directoryHandle,
        SafeNtHandle linkHandle)
    {
        DriveLetter = driveLetter;
        TargetPath = targetPath;
        _directoryHandle = directoryHandle;
        _linkHandle = linkHandle;
    }

    public char DriveLetter { get; }

    public string TargetPath { get; }

    internal SafeNtHandle DirectoryHandle => _directoryHandle;

    public static DeviceMap Create(char driveLetter, string targetPath)
    {
        var normalizedLetter = char.ToUpperInvariant(driveLetter);
        if (normalizedLetter is < 'A' or > 'Z')
        {
            throw new ArgumentOutOfRangeException(nameof(driveLetter), "Drive letter must be A-Z.");
        }

        var fullTargetPath = Path.GetFullPath(targetPath);
        if (!Directory.Exists(fullTargetPath))
        {
            throw new DirectoryNotFoundException($"Virtual drive target does not exist: {fullTargetPath}");
        }

        var directoryAttributes = NtNative.ObjectAttributes.Create(IntPtr.Zero, IntPtr.Zero);
        NtNative.ThrowIfNtFailed(
            NtNative.NtCreateDirectoryObject(out var directoryPointer, NtNative.DirectoryAllAccess, ref directoryAttributes),
            "NtCreateDirectoryObject");

        var directoryHandle = new SafeNtHandle(directoryPointer);
        try
        {
            using var linkName = new NativeString($"{normalizedLetter}:");
            var linkAttributes = NtNative.ObjectAttributes.Create(directoryHandle.DangerousGetHandle(), linkName.Pointer);
            var target = ToNtPath(fullTargetPath);
            using var linkTarget = new NativeString(target);
            var targetValue = linkTarget.Value;

            NtNative.ThrowIfNtFailed(
                NtNative.NtCreateSymbolicLinkObject(
                    out var linkPointer,
                    NtNative.SymbolicLinkAllAccess,
                    ref linkAttributes,
                    ref targetValue),
                "NtCreateSymbolicLinkObject");

            return new DeviceMap(
                normalizedLetter,
                fullTargetPath,
                directoryHandle,
                new SafeNtHandle(linkPointer));
        }
        catch
        {
            directoryHandle.Dispose();
            throw;
        }
    }

    public ValueTask DisposeAsync()
    {
        if (!_disposed)
        {
            _linkHandle.Dispose();
            _directoryHandle.Dispose();
            _disposed = true;
        }

        return ValueTask.CompletedTask;
    }

    private static string ToNtPath(string fullPath)
    {
        if (fullPath.StartsWith("\\\\", StringComparison.Ordinal))
        {
            return "\\??\\UNC\\" + fullPath[2..];
        }

        var root = Path.GetPathRoot(fullPath);
        if (root is null || root.Length < 2 || root[1] != ':')
        {
            throw new NotSupportedException($"Unsupported virtual drive target path: {fullPath}");
        }

        var drive = root[..2];
        var buffer = new char[32_768];
        var length = NtNative.QueryDosDevice(drive, buffer, buffer.Length);
        if (length == 0)
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), $"Cannot resolve NT device path for {drive}");
        }

        var terminator = Array.IndexOf(buffer, '\0', 0, checked((int)length));
        var devicePath = new string(buffer, 0, terminator < 0 ? checked((int)length) : terminator);
        return devicePath + fullPath[2..];
    }
}
