using System.Runtime.InteropServices;

namespace ParallelDev.Windows.Native;

internal sealed class NativeString : IDisposable
{
    private readonly IntPtr _buffer;
    private readonly IntPtr _unicodeString;

    internal NativeString(string value)
    {
        _buffer = Marshal.StringToHGlobalUni(value);
        var byteLength = checked((ushort)(value.Length * sizeof(char)));
        var native = new NtNative.UnicodeString
        {
            Length = byteLength,
            MaximumLength = checked((ushort)(byteLength + sizeof(char))),
            Buffer = _buffer,
        };

        _unicodeString = Marshal.AllocHGlobal(Marshal.SizeOf<NtNative.UnicodeString>());
        Marshal.StructureToPtr(native, _unicodeString, false);
    }

    internal IntPtr Pointer => _unicodeString;

    internal NtNative.UnicodeString Value => Marshal.PtrToStructure<NtNative.UnicodeString>(_unicodeString);

    public void Dispose()
    {
        Marshal.FreeHGlobal(_unicodeString);
        Marshal.FreeHGlobal(_buffer);
    }
}
