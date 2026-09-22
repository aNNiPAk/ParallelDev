using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace ParallelDev.Windows.Native;

internal sealed class JobObject : IDisposable
{
    private readonly SafeJobHandle _handle;

    private JobObject(SafeJobHandle handle) => _handle = handle;

    internal static JobObject? TryAssign(Process process)
    {
        var handle = CreateJobObject(IntPtr.Zero, null);
        if (handle.IsInvalid)
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), "CreateJobObject failed");
        }

        if (!AssignProcessToJobObject(handle, process.SafeHandle))
        {
            var error = Marshal.GetLastWin32Error();
            handle.Dispose();
            const int errorAccessDenied = 5;
            if (error == errorAccessDenied)
            {
                return null;
            }

            throw new Win32Exception(error, $"Could not assign process {process.Id} to a job object");
        }

        return new JobObject(handle);
    }

    internal bool HasActiveProcesses
    {
        get
        {
            if (!QueryInformationJobObject(
                    _handle,
                    1,
                    out var information,
                    Marshal.SizeOf<BasicAccountingInformation>(),
                    IntPtr.Zero))
            {
                throw new Win32Exception(Marshal.GetLastWin32Error(), "QueryInformationJobObject failed");
            }

            return information.ActiveProcesses != 0;
        }
    }

    internal void Terminate(uint exitCode)
    {
        if (!TerminateJobObject(_handle, exitCode))
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), "TerminateJobObject failed");
        }
    }

    internal bool RequestCloseMainWindows()
    {
        var processIds = GetProcessIds().Select(processId => unchecked((uint)processId)).ToHashSet();
        var requested = false;
        _ = EnumWindows(
            (window, parameter) =>
            {
                _ = GetWindowThreadProcessId(window, out var processId);
                if (processIds.Contains(processId))
                {
                    requested |= PostMessage(window, 0x0010, IntPtr.Zero, IntPtr.Zero);
                }

                return true;
            },
            IntPtr.Zero);

        if (requested)
        {
            return true;
        }

        // Fall back to Process.CloseMainWindow for windowing implementations that
        // do not expose a conventional top-level window to EnumWindows.
        foreach (var processId in processIds)
        {
            try
            {
                using var process = Process.GetProcessById(checked((int)processId));
                requested |= process.CloseMainWindow();
            }
            catch (ArgumentException)
            {
                // The process exited between the job query and OpenProcess.
            }
            catch (InvalidOperationException)
            {
                // A process without an accessible GUI window cannot close gracefully here.
            }
        }

        return requested;
    }

    public void Dispose() => _handle.Dispose();

    private IReadOnlyList<int> GetProcessIds()
    {
        var capacity = 32;
        while (true)
        {
            var size = checked(8 + (capacity * IntPtr.Size));
            var buffer = Marshal.AllocHGlobal(size);
            try
            {
                if (QueryInformationJobObjectProcessIds(
                        _handle,
                        3,
                        buffer,
                        size,
                        IntPtr.Zero))
                {
                    var count = Marshal.ReadInt32(buffer, sizeof(uint));
                    var result = new int[count];
                    for (var index = 0; index < count; index++)
                    {
                        var offset = checked(8 + (index * IntPtr.Size));
                        var processId = IntPtr.Size == 8
                            ? Marshal.ReadInt64(buffer, offset)
                            : Marshal.ReadInt32(buffer, offset);
                        result[index] = checked((int)processId);
                    }

                    return result;
                }

                var error = Marshal.GetLastWin32Error();
                const int errorMoreData = 234;
                if (error != errorMoreData)
                {
                    throw new Win32Exception(error, "Could not enumerate job processes");
                }

                capacity = Math.Max(capacity * 2, Marshal.ReadInt32(buffer, 0));
            }
            finally
            {
                Marshal.FreeHGlobal(buffer);
            }
        }
    }

    [DllImport("kernel32.dll", EntryPoint = "CreateJobObjectW", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern SafeJobHandle CreateJobObject(IntPtr securityAttributes, string? name);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool AssignProcessToJobObject(SafeJobHandle job, SafeProcessHandle process);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool TerminateJobObject(SafeJobHandle job, uint exitCode);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool QueryInformationJobObject(
        SafeJobHandle job,
        int informationClass,
        out BasicAccountingInformation information,
        int informationLength,
        IntPtr returnLength);

    [DllImport("kernel32.dll", EntryPoint = "QueryInformationJobObject", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool QueryInformationJobObjectProcessIds(
        SafeJobHandle job,
        int informationClass,
        IntPtr information,
        int informationLength,
        IntPtr returnLength);

    private delegate bool EnumWindowsCallback(IntPtr window, IntPtr parameter);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool EnumWindows(EnumWindowsCallback callback, IntPtr parameter);

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool PostMessage(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);

    [StructLayout(LayoutKind.Sequential)]
    private struct BasicAccountingInformation
    {
        internal long TotalUserTime;
        internal long TotalKernelTime;
        internal long ThisPeriodTotalUserTime;
        internal long ThisPeriodTotalKernelTime;
        internal uint TotalPageFaultCount;
        internal uint TotalProcesses;
        internal uint ActiveProcesses;
        internal uint TotalTerminatedProcesses;
    }

    private sealed class SafeJobHandle : SafeHandleZeroOrMinusOneIsInvalid
    {
        private SafeJobHandle()
            : base(true)
        {
        }

        protected override bool ReleaseHandle() => CloseHandle(handle);

        [DllImport("kernel32.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool CloseHandle(IntPtr handle);
    }
}
