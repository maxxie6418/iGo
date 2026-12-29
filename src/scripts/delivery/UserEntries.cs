using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using Microsoft.Win32;

namespace IGoDelivery
{
    // Never follow target names obtained from preferences. Old model names and
    // Baidu application IDs remain discoverable even after a settings reset.
    static class Vault
    {
        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        struct Credential
        {
            public uint Flags, Type;
            public string Target, Comment;
            public long LastWritten;
            public uint Size;
            public IntPtr Blob;
            public uint Persist, AttributeCount;
            public IntPtr Attributes, Alias;
            public string User;
        }

        [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        static extern bool CredEnumerateW(string filter, uint flags, out uint count, out IntPtr credentials);
        [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        static extern bool CredDeleteW(string name, uint type, uint flags);
        [DllImport("advapi32.dll")]
        static extern void CredFree(IntPtr buffer);

        const uint Generic = 1;
        const int NotFound = 1168;
        static readonly Regex Format = new Regex(
            @"\A(https?)/([A-Za-z0-9.\-]{1,253}|\[[0-9a-fA-F:.]+\])/([0-9]{1,5}):([a-fA-F0-9]+)\z");

        static bool ValidHost(string scheme, string host)
        {
            if (host.Length > 253 || host != host.ToLowerInvariant()) return false;
            IPAddress ip;
            bool local;
            if (host.StartsWith("[", StringComparison.Ordinal))
            {
                if (!IPAddress.TryParse(host, out ip) || ip.AddressFamily != AddressFamily.InterNetworkV6)
                    return false;
                local = ip.Equals(IPAddress.IPv6Loopback);
            }
            else
            {
                string[] labels = host.Split('.');
                if (labels.Any(l => l.Length == 0 || l.Length > 63 || l[0] == '-' || l[l.Length - 1] == '-'))
                    return false;
                local = host == "localhost" || (labels.Length == 4 && labels[0] == "127" &&
                    IPAddress.TryParse(host, out ip) && ip.ToString() == host && IPAddress.IsLoopback(ip));
            }
            return local || scheme == "https";
        }

        internal static bool Owned(uint type, string user, string target)
        {
            if (type != Generic || (user != "iGo" && user != "iSpace") || target == null) return false;
            string prefix = user + "/rewrite/";
            if (!target.StartsWith(prefix, StringComparison.Ordinal)) return false;
            var match = Format.Match(target.Substring(prefix.Length));
            ushort port;
            if (!match.Success || !ushort.TryParse(match.Groups[3].Value, out port) || port == 0 ||
                port.ToString() != match.Groups[3].Value || !ValidHost(match.Groups[1].Value, match.Groups[2].Value))
                return false;
            string raw = match.Groups[4].Value;
            if (raw.Length % 2 != 0 || raw.Length > 5000) return false;
            var bytes = new byte[raw.Length / 2];
            for (int i = 0; i < bytes.Length; i++) bytes[i] = Convert.ToByte(raw.Substring(i * 2, 2), 16);
            string[] parts;
            try { parts = new UTF8Encoding(false, true).GetString(bytes).Split('\0'); }
            catch (DecoderFallbackException) { return false; }
            if (parts.Length != 2) return false;
            string path = parts[0], name = parts[1];
            if (path == "/api/trans/vip/translate")
                return match.Groups[1].Value == "https" && match.Groups[2].Value == "fanyi-api.baidu.com" &&
                    port == 443 && Regex.IsMatch(name, @"\A[0-9]{1,64}\z");
            return path.StartsWith("/", StringComparison.Ordinal) &&
                path.EndsWith("/chat/completions", StringComparison.Ordinal) &&
                Regex.IsMatch(path, @"\A[A-Za-z0-9/_~:.\-]+\z") && !path.Contains("//") &&
                !path.Split('/').Any(segment => segment == "." || segment == "..") &&
                name.Length > 0 && name == name.Trim() && Encoding.UTF8.GetByteCount(name) <= 256 &&
                !name.Any(Char.IsControl);
        }

        public static List<string> List(string profile)
        {
            var result = new List<string>();
            uint count;
            IntPtr items;
            if (!CredEnumerateW(profile + "/rewrite/*", 0, out count, out items))
            {
                if (Marshal.GetLastWin32Error() == NotFound) return result;
                throw new IOException("无法核对 Windows 服务凭据，请检查当前用户权限。");
            }
            try
            {
                for (int i = 0; i < count; i++)
                {
                    var pointer = Marshal.ReadIntPtr(items, i * IntPtr.Size);
                    var cred = (Credential)Marshal.PtrToStructure(pointer, typeof(Credential));
                    if (cred.User == profile && Owned(cred.Type, cred.User, cred.Target)) result.Add(cred.Target);
                }
            }
            finally { CredFree(items); }
            return result;
        }

        public static void Remove(string target)
        {
            if (!CredDeleteW(target, Generic, 0) && Marshal.GetLastWin32Error() != NotFound)
                throw new IOException("未能清除全部服务凭据，请检查当前用户权限后重试。");
        }
    }

    sealed class UserEntries : IUserEntries
    {
        const string Product = "iGo-Rewrite";
        const string Root = @"Software\Microsoft\Windows\CurrentVersion\";
        const string Run = Root + "Run";
        const string App = Root + @"Uninstall\" + Product;
        const string DesktopValue = "DesktopShortcutHash";
        readonly Layout paths;
        public UserEntries(Layout paths) { this.paths = paths; }

        static string Literal(RegistryKey key, string name)
        {
            var value = key.GetValue(name, null, RegistryValueOptions.DoNotExpandEnvironmentNames) as string;
            if (String.IsNullOrWhiteSpace(value) || key.GetValueKind(name) != RegistryValueKind.String)
                throw new IOException("安装位置登记不完整，请核对当前账户的 iGo 安装信息。");
            return value;
        }

        // Discover the existing location before displaying the upgrade dialog.
        // Never take an executable path from UninstallString or parse it as a command.
        internal static string InstalledLocation()
        {
            using (var key = Registry.CurrentUser.OpenSubKey(App))
            {
                if (key == null) return null;
                string dir = Literal(key, "InstallLocation");
                if (Literal(key, "UninstallString") != "\"" + Path.Combine(dir, "Uninstall.exe") + "\"")
                    throw new IOException("安装位置与卸载程序登记不一致，已停止操作。");
                return dir;
            }
        }

        // Old installation records belong to the old uninstaller. Never
        // overwrite its startup entry, shortcut, manifest or program files.
        internal static void CheckLegacyInstall()
        {
            using (var key = Registry.CurrentUser.OpenSubKey(Root + @"Uninstall\iSpace-Rewrite"))
                if (key != null)
                    throw new IOException("检测到旧版 iSpace 安装登记。请先在 Windows 已安装应用中卸载 iSpace，选择「仅卸载程序，保留设置与数据」，再安装 iGo。");
        }

        public Record Read()
        {
            using (var key = Registry.CurrentUser.OpenSubKey(App))
            {
                if (key == null) return null;
                var files = key.GetValue("OwnedFiles") as string[];
                var record = new Record { Version = key.GetValue("DisplayVersion") as string };
                if (Literal(key, "UninstallString") != paths.RemoveCommand ||
                    Literal(key, "InstallLocation") != paths.Install ||
                    files == null || String.IsNullOrEmpty(record.Version))
                    throw new IOException("发现不同来源或不完整的 iGo 安装登记，已停止操作。");
                foreach (var row in files)
                {
                    string[] pair = row.Split('|');
                    if (pair.Length != 2 || !Regex.IsMatch(pair[1], @"\A[A-F0-9]{64}\z"))
                        throw new IOException("安装清单不完整，已停止操作。");
                    paths.Target(pair[0]);
                    record.Files.Add(pair[0], pair[1]);
                }
                if (!record.Files.ContainsKey("iGo.exe") || !record.Files.ContainsKey("Uninstall.exe") ||
                    !record.Files.ContainsKey(Layout.Link) || !record.Files.ContainsKey("Readme.txt") ||
                    record.Files.ContainsKey(Layout.Payload[2]) != record.Files.ContainsKey(Layout.Payload[3]))
                    throw new IOException("安装清单项目缺失，已停止操作。");
                return record;
            }
        }

        public void Register(Record value)
        {
            if (value == null)
            {
                Registry.CurrentUser.DeleteSubKey(App, false);
                return;
            }
            using (var key = Registry.CurrentUser.CreateSubKey(App))
            {
                key.SetValue("DisplayName", "iGo (Windows)");
                key.SetValue("DisplayVersion", value.Version);
                key.SetValue("DisplayIcon", paths.Executable);
                key.SetValue("InstallLocation", paths.Install);
                key.SetValue("UninstallString", paths.RemoveCommand);
                key.SetValue("NoModify", 1);
                key.SetValue("NoRepair", 1);
                key.SetValue("OwnedFiles", value.Files.Select(p => p.Key + "|" + p.Value).ToArray());
            }
        }

        public bool Login
        {
            get
            {
                using (var key = Registry.CurrentUser.OpenSubKey(Run))
                {
                    if (key == null) return false;
                    var entry = key.GetValue(Product, null, RegistryValueOptions.DoNotExpandEnvironmentNames);
                    if (entry == null) return false;
                    // A foreign value under the same name is not our startup
                    // entry. Preserve it, including during full uninstall.
                    return key.GetValueKind(Product) == RegistryValueKind.String && entry as string == paths.Command;
                }
            }
            set
            {
                if (Login == value) return;
                if (value && paths.Command.Length >= 260) throw new IOException("自启命令路径过长。");
                using (var key = Registry.CurrentUser.CreateSubKey(Run))
                {
                    var existing = key.GetValue(Product, null, RegistryValueOptions.DoNotExpandEnvironmentNames);
                    if (existing != null && (key.GetValueKind(Product) != RegistryValueKind.String ||
                        existing as string != paths.Command))
                        throw new IOException("同名自启项指向其他程序，已保留原项。请检查后重试。");
                    if (value) key.SetValue(Product, paths.Command);
                    else if (existing != null) key.DeleteValue(Product, false);
                }
            }
        }

        // Optional, created only after the user confirms the final page.
        // Updating the program must not reset ownership of a previous shortcut.
        public string DesktopDigest
        {
            get
            {
                using (var key = Registry.CurrentUser.OpenSubKey(App))
                {
                    if (key == null || Literal(key, "InstallLocation") != paths.Install) return null;
                    var digest = key.GetValue(DesktopValue, null, RegistryValueOptions.DoNotExpandEnvironmentNames) as string;
                    return digest != null && key.GetValueKind(DesktopValue) == RegistryValueKind.String &&
                        Regex.IsMatch(digest, @"\A[A-F0-9]{64}\z") ? digest : null;
                }
            }
            set
            {
                using (var key = Registry.CurrentUser.OpenSubKey(App, true))
                {
                    if (key == null || Literal(key, "InstallLocation") != paths.Install ||
                        Literal(key, "UninstallString") != paths.RemoveCommand)
                        throw new IOException("安装登记已变化，无法保存桌面快捷方式信息。");
                    if (value == null) key.DeleteValue(DesktopValue, false);
                    else key.SetValue(DesktopValue, value, RegistryValueKind.String);
                }
            }
        }

        static dynamic OpenShortcut(string destination)
        {
            dynamic shell = Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell", true));
            return shell.CreateShortcut(destination);
        }

        internal static bool PointsTo(string destination, string executable)
        {
            dynamic link = OpenShortcut(destination);
            return String.Equals((string)link.TargetPath, executable, StringComparison.OrdinalIgnoreCase)
                && String.IsNullOrEmpty((string)link.Arguments);
        }

        public void CreateShortcut(string destination)
        {
            dynamic link = OpenShortcut(destination);
            link.TargetPath = paths.Executable;
            link.WorkingDirectory = paths.Install;
            link.IconLocation = paths.Executable + ",0";
            link.Description = "iGo";
            link.Save();
        }
        public IEnumerable<string> Credentials() { return Vault.List(paths.ProfileName); }
        public void DeleteCredential(string target) { Vault.Remove(target); }
    }
}
