using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Reflection;
using System.Text;
using System.Threading;
using System.Windows.Forms;

namespace IGoDelivery
{
    static class Setup
    {
        // Shared with the previous product to protect the same user profile.
        const string ResidentClass = "iSpace.Resident.iSpace-rewrite";
        const string LockName = @"Local\" + ResidentClass;
        static readonly Assembly Binary = Assembly.GetExecutingAssembly();
        static readonly string Local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        static readonly string Programs = Environment.GetFolderPath(Environment.SpecialFolder.Programs,
            Environment.SpecialFolderOption.DoNotVerify);
        static readonly string Desktop = Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory,
            Environment.SpecialFolderOption.DoNotVerify);

        static string ProfileLock()
        {
            var user = System.Security.Principal.WindowsIdentity.GetCurrent().User;
            byte[] data = new byte[user.BinaryLength];
            user.GetBinaryForm(data, 0);
            return @"Global\" + ResidentClass + "." + BitConverter.ToString(data).Replace("-", "");
        }

        static Mutex Acquire(string name)
        {
            bool created;
            var lease = new Mutex(false, name, out created);
            if (created) return lease;
            lease.Dispose();
            throw new IOException("iGo 或旧版 iSpace 正在运行或更新。请用 Ctrl+Q 退出所有版本，再重试。");
        }

#if UNINSTALL
        static bool ConfirmRemoval(out bool selected)
        {
            using (var icon = Icon.ExtractAssociatedIcon(Binary.Location))
            using (var form = new Form {
                Icon = icon,
                Text = "iGo",
                Font = new Font("Microsoft YaHei UI", 10f),
                AutoScaleDimensions = new SizeF(96f, 96f), AutoScaleMode = AutoScaleMode.Dpi,
                FormBorderStyle = FormBorderStyle.FixedDialog, StartPosition = FormStartPosition.CenterScreen,
                MinimizeBox = false, MaximizeBox = false, BackColor = Color.White,
                ClientSize = new Size(470, 260)
            })
            {
                var heading = new Label { Left = 20, Top = 20, Width = 430, Height = 32,
                    Font = new Font(form.Font.FontFamily, 14f, FontStyle.Bold) };
                var description = new Label { Left = 22, Top = 58, Width = 426, Height = 52,
                    ForeColor = Color.FromArgb(69, 84, 102) };
                var cancel = new Button { Text = "取消", DialogResult = DialogResult.Cancel,
                    Width = 84, Height = 36, Left = 250, Top = 204 };
                var ok = new Button { DialogResult = DialogResult.OK, Width = 102, Height = 36,
                    Left = 346, Top = 204, ForeColor = Color.White,
                    BackColor = Color.FromArgb(20, 123, 210), FlatStyle = FlatStyle.Flat };
                ok.FlatAppearance.BorderSize = 0;
                form.AcceptButton = ok;
                form.CancelButton = cancel;
                form.Controls.AddRange(new Control[] { heading, description, cancel, ok });
                heading.Text = "卸载 iGo";
                description.Text = "安装版和免安装版共用当前账户的数据。\n完整卸载将清空两者的便签、偏好与服务凭据。";
                var keep = new RadioButton { Text = "仅卸载程序，保留设置与数据", Left = 24,
                    Top = 114, AutoSize = true, Checked = true };
                var option = new RadioButton { Text = "完整卸载，删除便签、其他共享数据与服务凭据", Left = 24,
                    Top = 150, AutoSize = true };
                form.Controls.Add(keep);
                ok.Text = "卸载";
                form.Controls.Add(option);
                var accepted = form.ShowDialog() == DialogResult.OK;
                selected = option.Checked;
                return accepted;
            }
        }

        // The child holds a second handle to the same mutex until the final
        // verification completes. The validated path travels only as data.
        static void Finish(string digest, bool full, string install)
        {
            string readyName = @"Local\iGo.Remove." + Guid.NewGuid().ToString("N");
            using (var ready = new EventWaitHandle(false, EventResetMode.ManualReset, readyName))
            using (var resource = new StreamReader(Binary.GetManifestResourceStream("Finish.ps1"), Encoding.ASCII))
            {
                var start = new ProcessStartInfo {
                    FileName = Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe"),
                    Arguments = "-NoProfile -NonInteractive -WindowStyle Hidden -Command -",
                    WorkingDirectory = Environment.SystemDirectory,
                    UseShellExecute = false, CreateNoWindow = true, RedirectStandardInput = true
                };
                start.EnvironmentVariables["IGO_PARENT"] = Process.GetCurrentProcess().Id.ToString();
                start.EnvironmentVariables["IGO_READY"] = readyName;
                start.EnvironmentVariables["IGO_DIGEST"] = digest;
                start.EnvironmentVariables["IGO_INSTALL"] = install;
                start.EnvironmentVariables["IGO_CHECK"] = full ? "--check-full" : "--check-program";
                start.EnvironmentVariables["IGO_FINISHED"] = full
                    ? "已卸载 iGo 并清理当前账户选定的共享数据。"
                    : "已卸载 iGo，当前账户的设置、缓存及服务凭据已保留。";
                start.EnvironmentVariables["IGO_FAILED"] = "卸载工具或系统登记尚未清理完成，请关闭占用后重试，必要时通过安装包修复。";
                using (var child = Process.Start(start))
                {
                    using (var writer = child.StandardInput)
                    {
                        writer.WriteLine(resource.ReadToEnd());
                        writer.WriteLine();
                        writer.WriteLine("Complete-CurrentUserRemoval");
                        writer.WriteLine();
                    }
                    if (!ready.WaitOne(12000))
                        throw new IOException("无法启动卸载后核对。请检查系统 PowerShell 权限，再次运行卸载工具。");
                }
            }
        }
#else
        // A wizard opened inside iGo must not become a fresh installation
        // or replace a different installation while waiting for confirmation.
        static string onlineOriginal;

        static void UpdatePortable(string[] args)
        {
            int pid;
            if (args.Length != 4 || args[2] != Build.Version ||
                !Int32.TryParse(args[3], System.Globalization.NumberStyles.None,
                    System.Globalization.CultureInfo.InvariantCulture, out pid) || pid <= 0)
                throw new IOException("便携版更新参数无效，请从 iGo 内重新检查更新。");
            string target = args[1], profile = ProfileLock();
            using (Acquire(profile + ".Setup"))
            {
                byte[] binary = Deployment.Payload(Binary)["iGo.exe"];
                PortableUpdate.Apply(target, binary, UserEntries.InstalledLocation,
                    prepare => new RunningApp(target, prepare, ResidentClass).Stop(delegate { }, true, pid),
                    apply => { using (Acquire(LockName)) using (Acquire(profile)) apply(); },
                    () => RunningApp.Restart(target, ResidentClass, String.Empty));
            }
        }

        static void CheckLocation(string registered)
        {
            if (UserEntries.InstalledLocation() != registered)
                throw new IOException("安装位置已变化，请重新运行。");
            UserEntries.CheckLegacyInstall();
        }

        internal static string Install(Layout paths, string registered, bool login, Action<int, string> report)
        {
            // Finish extracting before interrupting the old reminder scheduler.
            var payload = Deployment.Payload(Binary, report);
            string profile = ProfileLock();
            using (Acquire(profile + ".Setup"))
            {
                CheckLocation(registered);
                var entries = new UserEntries(paths);
                var deployment = new Deployment(paths, entries);
                bool online = onlineOriginal != null;
                if (online && entries.Read().Files["iGo.exe"] != onlineOriginal)
                    throw new IOException("已安装版本已变化，请重新检查更新。");
                var app = new RunningApp(paths, deployment, ResidentClass);
                bool stopped = registered != null && app.Stop(report, online);
                return RunningApp.Update(stopped, () => {
                    using (Acquire(LockName))
                    using (Acquire(profile))
                    {
                        CheckLocation(registered);
                        deployment.Install(payload, Build.Version, login, report, online);
                    }
                    if (stopped) report(98, "正在恢复后台提醒…");
                }, app.Resume);
            }
        }

        internal static void Complete(Layout paths, bool shortcut, bool launch)
        {
            // The user can leave the completion page open indefinitely. Recheck
            // the registered installation before creating a link or starting it.
            var entries = new UserEntries(paths);
            if (shortcut) new DesktopShortcut(paths, entries, Desktop).Create();
            if (!launch) return;
            new Deployment(paths, entries).CheckExecutable();
            using (Process.Start(new ProcessStartInfo(paths.Executable) {
                WorkingDirectory = paths.Install, UseShellExecute = false
            })) { }
        }
#endif

        [STAThread]
        static int Main(string[] args)
        {
#if UNINSTALL
            bool checking = args.Length == 1 && (args[0] == "--check-full" || args[0] == "--check-program");
#endif
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            try
            {
#if !UNINSTALL
                if (args.Length > 0 && args[0] == "--portable-update")
                {
                    UpdatePortable(args);
                    return 0;
                }
#endif
                string registered = UserEntries.InstalledLocation();
                // Let a new user choose a different folder even when the suggested
                // default is inaccessible. Existing records must validate up front.
                var paths = registered == null ? null : new Layout(Local, Programs, registered);
                var entries = paths == null ? null : new UserEntries(paths);
                if (entries != null && entries.Read() == null)
                    throw new IOException("安装登记已变化，请重新运行。");
#if UNINSTALL
                if (paths == null || !String.Equals(Binary.Location, paths.Uninstaller, StringComparison.OrdinalIgnoreCase))
                    throw new IOException("请从 Windows 的已安装应用中卸载本账户的 iGo。");
                if (checking)
                {
                    new Deployment(paths, entries).CheckRemoved(args[0] == "--check-full");
                    return 0;
                }
                bool choice;
                if (!ConfirmRemoval(out choice)) return 2;
                if (choice && MessageBox.Show("确认删除以下目录中的便签及其备份、设置、收藏、最近记录、文件索引、缓存，以及对应的服务密钥？\n\n" +
                    paths.Data + "\n\n使用此目录的其他版本也会失去这些共享数据。此操作无法撤销，搜索目录中的个人文件将保留。",
                    "确认完整卸载", MessageBoxButtons.YesNo, MessageBoxIcon.Warning,
                    MessageBoxDefaultButton.Button2) != DialogResult.Yes) return 2;
                using (Acquire(LockName))
                using (Acquire(ProfileLock()))
                {
                    if (UserEntries.InstalledLocation() != registered)
                        throw new IOException("安装位置已变化，请重新运行。");
                    entries = new UserEntries(paths);
                    var deployment = new Deployment(paths, entries);
                    Finish(deployment.Remove(choice, Desktop), choice, paths.Install);
                }
                return 0;
#else
                UserEntries.CheckLegacyInstall();
                if (args.Length > 0 && args[0] == "--update")
                {
                    if (args.Length != 3 || paths == null || args[2] != Build.Version ||
                        !String.Equals(args[1], paths.Executable, StringComparison.OrdinalIgnoreCase))
                        throw new IOException("未能核对当前安装位置和目标版本，请重新检查更新。");
                    onlineOriginal = entries.Read().Files["iGo.exe"];
                    new Deployment(paths, entries).CheckExecutable();
                }
                using (var form = new InstallForm(Local, Programs, registered, entries != null && entries.Login))
                {
                    Application.Run(form);
                    return form.ExitCode;
                }
#endif
            }
            catch (Exception e)
            {
#if UNINSTALL
                if (checking) return 1;
#endif
                MessageBox.Show("操作未完成。请检查文件占用及账户权限，再运行此工具重试。\n\n" + e.Message,
                    "iGo", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                return 1;
            }
        }
    }
}
