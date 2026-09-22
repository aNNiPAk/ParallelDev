using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace ParallelDev.Windows.Native;

internal static class NtNative
{
    internal const uint DirectoryAllAccess = 0x000F000F;
    internal const uint SymbolicLinkAllAccess = 0x000F0001;
    internal const uint ObjCaseInsensitive = 0x00000040;
    internal const uint CreateSuspended = 0x00000004;
    internal const uint ExtendedStartupInfoPresent = 0x00080000;
    internal const nuint ProcThreadAttributeParentProcess = 0x00020000;
    internal const uint Infinite = 0xFFFFFFFF;
    internal const int StartfUseStdHandles = 0x00000100;
    internal const uint HandleFlagInherit = 0x00000001;
    internal const int StdInputHandle = -10;
    internal const int ProcessDeviceMap = 23;
    internal const uint LogonNetCredentialsOnly = 0x00000002;
    internal const uint DddRemoveDefinition = 0x00000002;
    internal const uint DddExactMatchOnRemove = 0x00000004;
    internal const uint DddNoBroadcastSystem = 0x00000008;

    [DllImport("ntdll.dll")]
    internal static extern int NtCreateDirectoryObject(
        out IntPtr directoryHandle,
        uint desiredAccess,
        ref ObjectAttributes objectAttributes);

    [DllImport("ntdll.dll")]
    internal static extern int NtCreateSymbolicLinkObject(
        out IntPtr linkHandle,
        uint desiredAccess,
        ref ObjectAttributes objectAttributes,
        ref UnicodeString linkTarget);

    [DllImport("ntdll.dll")]
    internal static extern int NtSetInformationProcess(
        SafeWin32ProcessHandle processHandle,
        int processInformationClass,
        IntPtr processInformation,
        uint processInformationLength);

    [DllImport("ntdll.dll")]
    internal static extern uint RtlNtStatusToDosError(int status);

    [DllImport("kernel32.dll", EntryPoint = "QueryDosDeviceW", SetLastError = true, CharSet = CharSet.Unicode)]
    internal static extern uint QueryDosDevice(
        string deviceName,
        [Out] char[] targetPath,
        int maximumLength);

    [DllImport("kernel32.dll", EntryPoint = "CreateProcessW", SetLastError = true, CharSet = CharSet.Unicode)]
    [return: MarshalAs(UnmanagedType.Bool)]
    internal static extern bool CreateProcess(
        string? applicationName,
        StringBuilder commandLine,
        IntPtr processAttributes,
        IntPtr threadAttributes,
        [MarshalAs(UnmanagedType.Bool)] bool inheritHandles,
        uint creationFlags,
        IntPtr environment,
        string? currentDirectory,
        ref StartupInfo startupInfo,
        out ProcessInformation processInformation);

    [DllImport("kernel32.dll", EntryPoint = "CreateProcessW", SetLastError = true, CharSet = CharSet.Unicode)]
    [return: MarshalAs(UnmanagedType.Bool)]
    internal static extern bool CreateProcessExtended(
        string? applicationName,
        StringBuilder commandLine,
        IntPtr processAttributes,
        IntPtr threadAttributes,
        [MarshalAs(UnmanagedType.Bool)] bool inheritHandles,
        uint creationFlags,
        IntPtr environment,
        string? currentDirectory,
        ref StartupInfoEx startupInfo,
        out ProcessInformation processInformation);

    [DllImport("advapi32.dll", EntryPoint = "CreateProcessWithLogonW", SetLastError = true, CharSet = CharSet.Unicode)]
    [return: MarshalAs(UnmanagedType.Bool)]
    internal static extern bool CreateProcessWithLogon(
        string userName,
        string domain,
        string password,
        uint logonFlags,
        string? applicationName,
        StringBuilder commandLine,
        uint creationFlags,
        IntPtr environment,
        string? currentDirectory,
        ref StartupInfo startupInfo,
        out ProcessInformation processInformation);

    [DllImport("kernel32.dll", EntryPoint = "DefineDosDeviceW", SetLastError = true, CharSet = CharSet.Unicode)]
    [return: MarshalAs(UnmanagedType.Bool)]
    internal static extern bool DefineDosDevice(uint flags, string deviceName, string? targetPath);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    internal static extern bool InitializeProcThreadAttributeList(
        IntPtr attributeList,
        int attributeCount,
        uint flags,
        ref nuint size);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    internal static extern bool UpdateProcThreadAttribute(
        IntPtr attributeList,
        uint flags,
        nuint attribute,
        IntPtr value,
        nuint size,
        IntPtr previousValue,
        IntPtr returnSize);

    [DllImport("kernel32.dll")]
    internal static extern void DeleteProcThreadAttributeList(IntPtr attributeList);

    [DllImport("kernel32.dll", SetLastError = true)]
    internal static extern uint ResumeThread(SafeWin32ThreadHandle threadHandle);

    [DllImport("kernel32.dll", SetLastError = true)]
    internal static extern uint WaitForSingleObject(SafeWin32ProcessHandle handle, uint milliseconds);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    internal static extern bool GetExitCodeProcess(SafeWin32ProcessHandle processHandle, out uint exitCode);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    internal static extern bool TerminateProcess(SafeWin32ProcessHandle processHandle, uint exitCode);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    internal static extern bool CreatePipe(
        out SafeFileHandle readPipe,
        out SafeFileHandle writePipe,
        ref SecurityAttributes pipeAttributes,
        int size);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    internal static extern bool SetHandleInformation(
        SafeFileHandle handle,
        uint mask,
        uint flags);

    [DllImport("kernel32.dll")]
    internal static extern IntPtr GetStdHandle(int standardHandle);

    internal static void ThrowIfNtFailed(int status, string operation)
    {
        if (status >= 0)
        {
            return;
        }

        var error = unchecked((int)RtlNtStatusToDosError(status));
        throw new Win32Exception(error, $"{operation} failed with NTSTATUS 0x{status:X8}");
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct UnicodeString
    {
        internal ushort Length;
        internal ushort MaximumLength;
        internal IntPtr Buffer;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct ObjectAttributes
    {
        internal int Length;
        internal IntPtr RootDirectory;
        internal IntPtr ObjectName;
        internal uint Attributes;
        internal IntPtr SecurityDescriptor;
        internal IntPtr SecurityQualityOfService;

        internal static ObjectAttributes Create(IntPtr rootDirectory, IntPtr objectName) => new()
        {
            Length = Marshal.SizeOf<ObjectAttributes>(),
            RootDirectory = rootDirectory,
            ObjectName = objectName,
            Attributes = ObjCaseInsensitive,
        };
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    internal struct StartupInfo
    {
        internal int Size;
        internal string? Reserved;
        internal string? Desktop;
        internal string? Title;
        internal int X;
        internal int Y;
        internal int XSize;
        internal int YSize;
        internal int XCountChars;
        internal int YCountChars;
        internal int FillAttribute;
        internal int Flags;
        internal short ShowWindow;
        internal short Reserved2;
        internal IntPtr Reserved2Pointer;
        internal IntPtr StandardInput;
        internal IntPtr StandardOutput;
        internal IntPtr StandardError;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct ProcessInformation
    {
        internal IntPtr Process;
        internal IntPtr Thread;
        internal uint ProcessId;
        internal uint ThreadId;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct SecurityAttributes
    {
        internal int Length;
        internal IntPtr SecurityDescriptor;

        [MarshalAs(UnmanagedType.Bool)]
        internal bool InheritHandle;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct StartupInfoEx
    {
        internal StartupInfo StartupInfo;
        internal IntPtr AttributeList;
    }
}

internal sealed class SafeWin32ProcessHandle : SafeHandleZeroOrMinusOneIsInvalid
{
    internal SafeWin32ProcessHandle()
        : base(true)
    {
    }

    internal SafeWin32ProcessHandle(IntPtr handle)
        : base(true) => SetHandle(handle);

    protected override bool ReleaseHandle() => CloseHandle(handle);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseHandle(IntPtr handle);
}

internal sealed class SafeWin32ThreadHandle : SafeHandleZeroOrMinusOneIsInvalid
{
    internal SafeWin32ThreadHandle(IntPtr handle)
        : base(true) => SetHandle(handle);

    protected override bool ReleaseHandle() => CloseHandle(handle);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseHandle(IntPtr handle);
}

internal sealed class SafeNtHandle : SafeHandleZeroOrMinusOneIsInvalid
{
    internal SafeNtHandle(IntPtr handle)
        : base(true) => SetHandle(handle);

    protected override bool ReleaseHandle() => NtClose(handle) >= 0;

    [DllImport("ntdll.dll")]
    private static extern int NtClose(IntPtr handle);
}
