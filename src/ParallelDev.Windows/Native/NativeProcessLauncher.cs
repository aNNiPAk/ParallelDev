using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;
using ParallelDev.Abstractions;
using ParallelDev.Models;

namespace ParallelDev.Windows.Native;

public sealed class NativeProcessLauncher : IEnvironmentProcessLauncher
{
    public Task<LaunchedProcess> LaunchAsync(
        DevelopmentEnvironment environment,
        ApplicationProfile application,
        CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(environment);
        ArgumentNullException.ThrowIfNull(application);
        cancellationToken.ThrowIfCancellationRequested();

        if (string.IsNullOrWhiteSpace(application.ExecutablePath))
        {
            throw new ArgumentException("An executable path is required.", nameof(application));
        }

        var deviceMap = DeviceMap.Create(environment.VirtualDriveLetter, environment.WorktreePath);
        try
        {
            var commandLine = new StringBuilder(Quote(application.ExecutablePath));
            if (!string.IsNullOrWhiteSpace(application.Arguments))
            {
                commandLine.Append(' ').Append(application.Arguments);
            }

            var startupInfo = new NtNative.StartupInfo
            {
                Size = Marshal.SizeOf<NtNative.StartupInfo>(),
            };

            // CreateProcess resolves its working directory in the launcher's device map.
            // Use the equivalent physical path until the suspended child receives its map.
            var workingDirectory = ResolvePhysicalWorkingDirectory(
                application.WorkingDirectory,
                environment.VirtualDriveLetter,
                environment.WorktreePath);

            if (!NtNative.CreateProcess(
                    null,
                    commandLine,
                    IntPtr.Zero,
                    IntPtr.Zero,
                    false,
                    NtNative.CreateSuspended,
                    IntPtr.Zero,
                    workingDirectory,
                    ref startupInfo,
                    out var processInformation))
            {
                throw new Win32Exception(Marshal.GetLastWin32Error(), $"Could not start {application.ExecutablePath}");
            }

            var processHandle = new SafeWin32ProcessHandle(processInformation.Process);
            using var threadHandle = new SafeWin32ThreadHandle(processInformation.Thread);
            try
            {
                ApplyDeviceMap(processHandle, deviceMap);

                // A device map assigned after process creation is not propagated by a
                // subsequent ordinary CreateProcess call on current Windows. Create the
                // real process with the mapped suspended process as its explicit parent;
                // the kernel then supplies the map at creation time and descendants retain it.
                var inheritedProcess = CreateWithMappedParent(
                    processHandle,
                    commandLine,
                    workingDirectory);
                _ = NtNative.TerminateProcess(processHandle, 0);
                processHandle.Dispose();

                using var inheritedThreadHandle = new SafeWin32ThreadHandle(inheritedProcess.Thread);
                var inheritedProcessHandle = new SafeWin32ProcessHandle(inheritedProcess.Process);
                if (NtNative.ResumeThread(inheritedThreadHandle) == uint.MaxValue)
                {
                    _ = NtNative.TerminateProcess(inheritedProcessHandle, 1);
                    inheritedProcessHandle.Dispose();
                    throw new Win32Exception(Marshal.GetLastWin32Error(), "ResumeThread failed");
                }

                return Task.FromResult<LaunchedProcess>(
                    new NativeLaunchedProcess(
                        checked((int)inheritedProcess.ProcessId),
                        inheritedProcessHandle,
                        deviceMap));
            }
            catch
            {
                // A process that never left CREATE_SUSPENDED cannot own user data.
                // Ensure a failed device-map setup does not leak an orphan process.
                _ = NtNative.TerminateProcess(processHandle, 1);
                processHandle.Dispose();
                throw;
            }
        }
        catch
        {
            deviceMap.DisposeAsync().AsTask().GetAwaiter().GetResult();
            throw;
        }
    }

    private static NtNative.ProcessInformation CreateWithMappedParent(
        SafeWin32ProcessHandle parentProcess,
        StringBuilder commandLine,
        string? workingDirectory)
    {
        nuint attributeListSize = 0;
        _ = NtNative.InitializeProcThreadAttributeList(IntPtr.Zero, 1, 0, ref attributeListSize);
        if (attributeListSize == 0)
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), "Cannot determine process attribute-list size");
        }

        var attributeList = Marshal.AllocHGlobal(checked((nint)attributeListSize));
        var parentHandleValue = Marshal.AllocHGlobal(IntPtr.Size);
        try
        {
            if (!NtNative.InitializeProcThreadAttributeList(attributeList, 1, 0, ref attributeListSize))
            {
                throw new Win32Exception(Marshal.GetLastWin32Error(), "InitializeProcThreadAttributeList failed");
            }

            Marshal.WriteIntPtr(parentHandleValue, parentProcess.DangerousGetHandle());
            if (!NtNative.UpdateProcThreadAttribute(
                    attributeList,
                    0,
                    NtNative.ProcThreadAttributeParentProcess,
                    parentHandleValue,
                    checked((nuint)IntPtr.Size),
                    IntPtr.Zero,
                    IntPtr.Zero))
            {
                throw new Win32Exception(Marshal.GetLastWin32Error(), "UpdateProcThreadAttribute(PARENT_PROCESS) failed");
            }

            var startupInfo = new NtNative.StartupInfoEx
            {
                StartupInfo = new NtNative.StartupInfo
                {
                    Size = Marshal.SizeOf<NtNative.StartupInfoEx>(),
                },
                AttributeList = attributeList,
            };

            if (!NtNative.CreateProcessExtended(
                    null,
                    new StringBuilder(commandLine.ToString()),
                    IntPtr.Zero,
                    IntPtr.Zero,
                    false,
                    NtNative.CreateSuspended | NtNative.ExtendedStartupInfoPresent,
                    IntPtr.Zero,
                    workingDirectory,
                    ref startupInfo,
                    out var processInformation))
            {
                throw new Win32Exception(Marshal.GetLastWin32Error(), "CreateProcess with mapped parent failed");
            }

            return processInformation;
        }
        finally
        {
            NtNative.DeleteProcThreadAttributeList(attributeList);
            Marshal.FreeHGlobal(parentHandleValue);
            Marshal.FreeHGlobal(attributeList);
        }
    }

    private static void ApplyDeviceMap(SafeWin32ProcessHandle processHandle, DeviceMap deviceMap)
    {
        // For the set operation Windows expects the Set union member only.
        // Querying ProcessDeviceMap uses the larger (drive map + types) member.
        var size = IntPtr.Size;
        var information = Marshal.AllocHGlobal(size);
        try
        {
            Marshal.WriteIntPtr(information, deviceMap.DirectoryHandle.DangerousGetHandle());
            NtNative.ThrowIfNtFailed(
                NtNative.NtSetInformationProcess(
                    processHandle,
                    NtNative.ProcessDeviceMap,
                    information,
                    checked((uint)size)),
                "NtSetInformationProcess(ProcessDeviceMap)");
        }
        finally
        {
            Marshal.FreeHGlobal(information);
        }
    }

    private static string? ResolvePhysicalWorkingDirectory(string configured, char driveLetter, string targetPath)
    {
        if (string.IsNullOrWhiteSpace(configured))
        {
            return targetPath;
        }

        var prefix = $"{char.ToUpperInvariant(driveLetter)}:\\";
        if (!configured.StartsWith(prefix, StringComparison.OrdinalIgnoreCase))
        {
            return configured;
        }

        return Path.Combine(targetPath, configured[prefix.Length..]);
    }

    private static string Quote(string value) => '"' + value.Replace("\"", "\\\"") + '"';
}
