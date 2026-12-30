// iGo and iSpace share a resident class. Verify the user, session and image
// before sending any message. Portable updates also require the caller's PID.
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
        readonly string executable;
        readonly Action checkExecutable;
        readonly string residentClass;

        public RunningApp(Layout paths, Deployment deployment, string residentClass)
            : this(paths.Executable, deployment.CheckExecutable, residentClass) { }

        public RunningApp(string executable, Action check, string residentClass)
        {
            this.executable = executable;
            this.checkExecutable = check;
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

        public bool Stop(Action<int, string> report, bool onlineUpdate = false, int caller = 0)
        {
            var resident = FindWindowEx(IntPtr.Zero, IntPtr.Zero, residentClass, null);
            if (caller != 0 && resident == IntPtr.Zero) throw new IOException(Other);
            if (resident == IntPtr.Zero) return false;
            int pid;
            uint thread = GetWindowThreadProcessId(resident, out pid);
            if (thread == 0) throw new IOException(Busy);
            if (caller != 0 && caller != pid) throw new IOException(Other);
            using (var app = Process.GetProcessById(pid))
            using (var setup = Process.GetCurrentProcess())
            {
                if (app.SessionId != setup.SessionId || !SameUser(app) ||
                    !String.Equals(app.MainModule.FileName, executable,
                        caller == 0 ? StringComparison.OrdinalIgnoreCase : StringComparison.Ordinal))
                    throw new IOException(Other);
                checkExecutable();
                report(40, "正在保存便签并退出旧版 iGo…");
                IntPtr accepted;
                if (app.HasExited || !Owned(resident, pid, thread) ||
                    SendMessageTimeout(resident, QuitForUpdate, IntPtr.Zero, IntPtr.Zero,
                        2 /* SMTO_ABORTIFHUNG */, 3000, out accepted) == IntPtr.Zero)
                    throw new IOException(Busy);
                if (accepted == IntPtr.Zero)
                {
                    // Online updates always originate from a version that
                    // understands QuitForUpdate. A refusal must be respected.
                    if (onlineUpdate) throw new IOException(Busy);
                    CloseLegacy(app, resident, thread);
                }
                if (!app.WaitForExit(12000) || app.ExitCode != 0) throw new IOException(Busy);
            }
            return true;
        }

        public void Resume()
        {
            checkExecutable();
            Restart(executable, residentClass, "--login");
        }

        internal static void Restart(string executable, string residentClass, string arguments)
        {
            using (var app = Process.Start(new ProcessStartInfo(executable, arguments) {
                WorkingDirectory = Path.GetDirectoryName(executable), UseShellExecute = false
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

    // A portable update takes only the executable from the authenticated
    // installer. No shortcuts, user entries, dictionary or other neighbours.
    static class PortableUpdate
    {
        static void Verify(string path, string digest)
        {
            if (!Guard.Present(path) || Guard.Hash(path) != digest)
                throw new IOException("便携版文件已变化，已停止更新。\n" + path);
        }

        internal static void Apply(string target, byte[] data, Func<string> registered,
            Action<Action> stop, Action<Action> locked, Action restart)
        {
            var folder = Path.GetDirectoryName(target);
            if (String.IsNullOrEmpty(folder) || Path.GetFullPath(target) != target ||
                !String.Equals(Path.GetFileName(target), "iGo.exe", StringComparison.OrdinalIgnoreCase))
                throw new IOException("无法确认便携版路径。");
            Action check = () => {
                if (String.Equals(folder, registered(), StringComparison.OrdinalIgnoreCase) ||
                    !Guard.Folder(folder) || Guard.Present(Path.Combine(folder, "Uninstall.exe")))
                    throw new IOException("无法确认便携版目录，已保留现有文件。");
            };
            string prefix = Path.Combine(folder, "iGo-" + Guid.NewGuid().ToString("N"));
            string stage = prefix + ".tmp", backup = prefix + ".bak";
            string original = null, next;
            using (var stream = new MemoryStream(data)) next = Guard.Hash(stream);
            Action<string> resume = digest => {
                check();
                using (var guard = File.OpenRead(target))
                {
                    Verify(target, digest);
                    restart();
                }
            };
            bool created = false, replacing = false;
            try
            {
                // Called only after the active window, PID, session and user
                // match. Prepare everything while the old app is still alive.
                stop(() => {
                    check();
                    Guard.CheckVolume(folder);
                    if (!Guard.Present(target)) throw new IOException("未找到正在运行的便携版。");
                    Guard.CheckRemoval(target, true);
                    original = Guard.Hash(target);
                    using (var output = new FileStream(stage, FileMode.CreateNew, FileAccess.Write))
                    {
                        created = true;
                        output.Write(data, 0, data.Length);
                        output.Flush(true);
                    }
                    Verify(stage, next);
                });
                try
                {
                    locked(() => {
                        check();
                        Verify(target, original);
                        Verify(stage, next);
                        Guard.CheckRemoval(target);
                        if (Guard.Present(backup)) throw new IOException("备份位置已占用。");
                        replacing = true;
                        File.Replace(stage, target, backup);
                        Verify(backup, original);
                        Verify(target, next);
                    });
                    resume(next);
                }
                catch (Exception error)
                {
                    try
                    {
                        locked(() => {
                            check();
                            if (replacing && Guard.Present(backup))
                            {
                                Verify(backup, original);
                                if (!Guard.Present(target)) File.Move(backup, target);
                                else
                                {
                                    Verify(target, next);
                                    if (Guard.Present(stage)) throw new IOException("暂存位置已占用。");
                                    File.Replace(backup, target, stage);
                                }
                            }
                            Verify(target, original);
                        });
                        resume(original);
                    }
                    catch (Exception restore)
                    {
                        throw new IOException("无法确认旧版恢复，请核对程序和备份位置。\n" + target + "\n" +
                            backup + "\n" + restore.Message, error);
                    }
                    throw new IOException("更新未完成，已恢复原版本。\n" + error.Message, error);
                }
                Verify(backup, original);
                File.Delete(backup);
            }
            finally
            {
                if (created && Guard.Present(stage) && Guard.Hash(stage) == next) File.Delete(stage);
            }
        }
    }
}
