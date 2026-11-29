using System;
using System.Runtime.InteropServices;

namespace OC2MacPads
{
    internal static class Native
    {
        private const string LibSystem = "/usr/lib/libSystem.B.dylib";
        private const int BindNow = 2;
        private const int Local = 4;

        [DllImport(LibSystem)]
        private static extern IntPtr dlopen(string path, int mode);

        [DllImport(LibSystem)]
        private static extern IntPtr dlsym(IntPtr handle, string name);

        [DllImport(LibSystem)]
        private static extern int dlclose(IntPtr handle);

        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        private delegate int InitFunction();

        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        internal delegate int PollFunction([Out] int[] meta, [Out] float[] axes, int maxPads);

        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        internal delegate int NameFunction(int id, [Out] byte[] name, int length);

        internal static PollFunction Poll { get; private set; }
        internal static NameFunction Name { get; private set; }

        internal static void Initialize(string path)
        {
            IntPtr handle = dlopen(path, BindNow | Local);
            if (handle == IntPtr.Zero)
                throw new InvalidOperationException("Could not load the GameController library.");

            try
            {
                var init = Load<InitFunction>(handle, "oc2gc_init");
                var poll = Load<PollFunction>(handle, "oc2gc_poll");
                var name = Load<NameFunction>(handle, "oc2gc_name");
                if (init() != 1)
                    throw new InvalidOperationException("Could not initialize GameController.");
                Poll = poll;
                Name = name;
            }
            catch
            {
                dlclose(handle);
                throw;
            }
        }

        internal static void Disable()
        {
            Poll = null;
            Name = null;
        }

        private static T Load<T>(IntPtr handle, string name) where T : class
        {
            IntPtr address = dlsym(handle, name);
            if (address == IntPtr.Zero)
                throw new EntryPointNotFoundException(name);
            return (T)(object)Marshal.GetDelegateForFunctionPointer(address, typeof(T));
        }
    }
}
