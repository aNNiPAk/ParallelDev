using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;
using ParallelDev.Models;

namespace ParallelDev.Windows.Native;

internal sealed class SuspendedProcess : IDisposable
{
    private readonly SafeWin32ProcessHandle _nativeProcessHandle;
    private SafeWin32ThreadHandle? _primaryThreadHandle;
    private bool _resumed;
    private bool _disposed;

    private SuspendedProcess(
        Process process,
        SafeWin32ProcessHandle nativeProcessHandle,
        SafeWin32ThreadHandle primaryThreadHandle,
        StreamReader? standardOutput,
        StreamReader? standardError)
    {
        Process = process;
        _nativeProcessHandle = nativeProcessHandle;
        _primaryThreadHandle = primaryThreadHandle;
        StandardOutput = standardOutput;
        StandardError = standardError;
    }

    internal Process Process { get; }

    internal StreamReader? StandardOutput { get; }

    internal StreamReader? StandardError { get; }

    internal static SuspendedProcess Start(ApplicationProfile application, bool captureOutput)
    {
        SafeFileHandle? standardOutputRead = null;
        SafeFileHandle? standardOutputWrite = null;
        SafeFileHandle? standardErrorRead = null;
        SafeFileHandle? standardErrorWrite = null;
        try
        {
            var startupInfo = new NtNative.StartupInfo
            {
                Size = Marshal.SizeOf<NtNative.StartupInfo>(),
            };
            if (captureOutput)
            {
                CreateOutputPipe(out standardOutputRead, out standardOutputWrite);
                CreateOutputPipe(out standardErrorRead, out standardErrorWrite);
                startupInfo.Flags = NtNative.StartfUseStdHandles;
                startupInfo.StandardInput = NtNative.GetStdHandle(NtNative.StdInputHandle);
                startupInfo.StandardOutput = standardOutputWrite.DangerousGetHandle();
                startupInfo.StandardError = standardErrorWrite.DangerousGetHandle();
            }

            var commandLine = new StringBuilder(Quote(application.ExecutablePath));
            if (!string.IsNullOrWhiteSpace(application.Arguments))
            {
                commandLine.Append(' ').Append(application.Arguments);
            }

            if (!NtNative.CreateProcess(
                    null,
                    commandLine,
                    IntPtr.Zero,
                    IntPtr.Zero,
                    captureOutput,
                    NtNative.CreateSuspended,
                    IntPtr.Zero,
                    string.IsNullOrWhiteSpace(application.WorkingDirectory) ? null : application.WorkingDirectory,
                    ref startupInfo,
                    out var processInformation))
            {
                throw new Win32Exception(Marshal.GetLastWin32Error(), $"Could not start {application.ExecutablePath}");
            }

            var nativeProcess = new SafeWin32ProcessHandle(processInformation.Process);
            var nativeThread = new SafeWin32ThreadHandle(processInformation.Thread);
            try
            {
                var process = Process.GetProcessById(checked((int)processInformation.ProcessId));
                standardOutputWrite?.Dispose();
                standardOutputWrite = null;
                standardErrorWrite?.Dispose();
                standardErrorWrite = null;
                var standardOutput = CreateReader(standardOutputRead);
                standardOutputRead = null;
                var standardError = CreateReader(standardErrorRead);
                standardErrorRead = null;

                return new SuspendedProcess(
                    process,
                    nativeProcess,
                    nativeThread,
                    standardOutput,
                    standardError);
            }
            catch
            {
                _ = NtNative.TerminateProcess(nativeProcess, 1);
                nativeThread.Dispose();
                nativeProcess.Dispose();
                throw;
            }
        }
        finally
        {
            standardOutputWrite?.Dispose();
            standardErrorWrite?.Dispose();
            standardOutputRead?.Dispose();
            standardErrorRead?.Dispose();
        }
    }

    internal void Resume()
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        if (_resumed)
        {
            return;
        }

        if (NtNative.ResumeThread(_primaryThreadHandle!) == uint.MaxValue)
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), "ResumeThread failed");
        }

        _resumed = true;
        _primaryThreadHandle!.Dispose();
        _primaryThreadHandle = null;
        _nativeProcessHandle.Dispose();
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        if (!_resumed)
        {
            _ = NtNative.TerminateProcess(_nativeProcessHandle, 1);
        }

        _primaryThreadHandle?.Dispose();
        _nativeProcessHandle.Dispose();
        StandardOutput?.Dispose();
        StandardError?.Dispose();
        Process.Dispose();
        _disposed = true;
    }

    private static void CreateOutputPipe(out SafeFileHandle readPipe, out SafeFileHandle writePipe)
    {
        var attributes = new NtNative.SecurityAttributes
        {
            Length = Marshal.SizeOf<NtNative.SecurityAttributes>(),
            InheritHandle = true,
        };
        if (!NtNative.CreatePipe(out readPipe, out writePipe, ref attributes, 0))
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), "CreatePipe failed");
        }

        if (!NtNative.SetHandleInformation(readPipe, NtNative.HandleFlagInherit, 0))
        {
            var error = Marshal.GetLastWin32Error();
            readPipe.Dispose();
            writePipe.Dispose();
            throw new Win32Exception(error, "SetHandleInformation failed");
        }
    }

    private static StreamReader? CreateReader(SafeFileHandle? handle)
    {
        if (handle is null)
        {
            return null;
        }

        // CreatePipe returns synchronous handles; StreamReader's async APIs safely
        // schedule reads without requiring FILE_FLAG_OVERLAPPED on this handle.
        var stream = new FileStream(handle, FileAccess.Read, 4096, isAsync: false);
        return new StreamReader(stream, Encoding.UTF8, true);
    }

    private static string Quote(string value) => '"' + value.Replace("\"", "\\\"") + '"';
}
