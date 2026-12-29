// Only the current user's registered installation may be stopped and resumed.
// Portable builds and iSpace share the same endpoint and must be left alone.
using System;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.Principal;

namespace IGoDelivery
{
    sealed class RunningApp
    {
        const uint Show = 0x8001, QuitForUpdate = 0x8004, CloseWindow = 0x0010;
        const string Busy = "旧版 iGo 还未正常退出。请先保存工作并退出 iGo，再重试。";
        const string Other = "另一个位置或账户的 iGo 正在运行。请先退出该版本，再重试。";
        readonly Layout paths;
        readonly Deployment deployment;
        readonly string residentClass;

        public RunningApp(Layout paths, Deployment deployment, string residentClass)
        {
            this.paths = paths;
            this.deployment = deployment;
            this.residentClass = residentClass;
        }

        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string name, string title);
        [DllImport("user32.dll")]
        static extern uint GetWindowThreadProcessId(IntPtr window, out int pid);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr w, IntPtr l,
            uint flags, uint timeout, out IntPtr result);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
        [DllImport("advapi32.dll")]
        static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
        [DllImport("kernel32.dll")]
        static extern bool CloseHandle(IntPtr handle);

        static bool SameUser(Process app)
        {
            IntPtr token;
            if (!OpenProcessToken(app.Handle, 8 /* TOKEN_QUERY */, out token)) return false;
            try
            {
                using (var owner = new WindowsIdentity(token))
                using (var current = WindowsIdentity.GetCurrent())
                    return current.User.Equals(owner.User);
            }
            finally { CloseHandle(token); }
        }

        static bool Owned(IntPtr window, int pid, uint thread)
        {
            int owner;
            return GetWindowThreadProcessId(window, out owner) == thread && owner == pid;
        }

        // Older releases don't understand QuitForUpdate. Use the normal close
        // handler on the launcher only. A login launch may have no launcher yet.
        static void CloseLegacy(Process app, IntPtr resident, uint thread)
        {
            var wait = Stopwatch.StartNew();
            bool requested = false;
            do
            {
                IntPtr panel = IntPtr.Zero;
                while ((panel = FindWindowEx(IntPtr.Zero, panel, "Window Class", "iGo")) != IntPtr.Zero)
                {
                    if (!Owned(panel, app.Id, thread)) continue;
                    if (!PostMessage(panel, CloseWindow, IntPtr.Zero, IntPtr.Zero)) throw new IOException(Busy);
                    return;
                }
                if (!requested)
                {
                    if (!Owned(resident, app.Id, thread) ||
                        !PostMessage(resident, Show, IntPtr.Zero, IntPtr.Zero)) throw new IOException(Busy);
                    requested = true;
                }
            } while (!app.WaitForExit(40) && wait.ElapsedMilliseconds < 3000);
            throw new IOException(Busy);
        }

        public bool Stop(Action<int, string> report)
        {
            var resident = FindWindowEx(IntPtr.Zero, IntPtr.Zero, residentClass, null);
            if (resident == IntPtr.Zero) return false;
            int pid;
            uint thread = GetWindowThreadProcessId(resident, out pid);
            if (thread == 0) throw new IOException(Busy);
            using (var app = Process.GetProcessById(pid))
            using (var setup = Process.GetCurrentProcess())
            {
                if (app.SessionId != setup.SessionId || !SameUser(app) ||
                    !String.Equals(app.MainModule.FileName, paths.Executable, StringComparison.OrdinalIgnoreCase))
                    throw new IOException(Other);
                deployment.CheckExecutable();
                report(40, "正在保存便签并退出旧版 iGo…");
                IntPtr accepted;
                if (app.HasExited || !Owned(resident, pid, thread) ||
                    SendMessageTimeout(resident, QuitForUpdate, IntPtr.Zero, IntPtr.Zero,
                        2 /* SMTO_ABORTIFHUNG */, 3000, out accepted) == IntPtr.Zero)
                    throw new IOException(Busy);
                if (accepted == IntPtr.Zero) CloseLegacy(app, resident, thread);
                if (!app.WaitForExit(12000) || app.ExitCode != 0) throw new IOException(Busy);
            }
            return true;
        }

        public void Resume()
        {
            deployment.CheckExecutable();
            using (var app = Process.Start(new ProcessStartInfo(paths.Executable, "--login") {
                WorkingDirectory = paths.Install, UseShellExecute = false
            }))
            {
                var wait = Stopwatch.StartNew();
                while (!app.WaitForExit(40) && wait.ElapsedMilliseconds < 8000)
                {
                    int pid;
                    var window = FindWindowEx(IntPtr.Zero, IntPtr.Zero, residentClass, null);
                    if (window != IntPtr.Zero && GetWindowThreadProcessId(window, out pid) != 0 && pid == app.Id)
                        return;
                }
                throw new IOException("未检测到后台运行的 iGo。");
            }
        }

        // The install callback holds both application mutexes. Always release
        // them before --login, including after a cancellation or rollback.
        public static string Update(bool stopped, Action install, Action resume)
        {
            const string warning = "未能恢复后台运行，请打开 iGo 以继续接收提醒。";
            try { install(); }
            catch (Exception failure)
            {
                if (stopped)
                {
                    try { resume(); }
                    catch (Exception e) { throw new IOException(failure.Message + "\n" + warning, e); }
                }
                throw;
            }
            if (stopped)
            {
                try { resume(); }
                catch (Exception) { return warning; }
            }
            return null;
        }
    }
}
