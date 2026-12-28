// Current-user deployment. Paths are derived locally, never from the portable
// ZIP, registry manifest, user preferences, search scopes or command line.
using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text.RegularExpressions;
using Microsoft.Win32.SafeHandles;

namespace IGoDelivery
{
    sealed class Record
    {
        internal string Version;
        internal readonly Dictionary<string, string> Files = new Dictionary<string, string>();
    }

    interface IUserEntries
    {
        Record Read();
        void Register(Record value);
        bool Login { get; set; }
        void CreateShortcut(string destination);
        IEnumerable<string> Credentials();
        void DeleteCredential(string target);
    }

    sealed class Layout
    {
        public readonly string Install, Data, Shortcut, ProfileName;
        readonly string currentData, legacyData;
        public string Executable { get { return Target("iGo.exe"); } }
        public string Uninstaller { get { return Target("Uninstall.exe"); } }
        public string Command { get { return "\"" + Executable + "\" --login"; } }
        public string RemoveCommand { get { return "\"" + Uninstaller + "\""; } }
        public const string Link = "StartMenu.lnk";
        public static readonly string[] Payload = {
            "iGo.exe", "Readme.txt", "dictionary/NOTICE.txt", "dictionary/zh-en.isd"
        };

        public Layout(string local, string programs)
        {
            Install = Path.Combine(local, @"Programs\iGo-Rewrite");
            currentData = Path.Combine(local, @"iGo\rewrite");
            legacyData = Path.Combine(local, @"iSpace\rewrite");
            bool legacy = !Directory.Exists(currentData) && Directory.Exists(legacyData);
            Data = legacy ? legacyData : currentData;
            ProfileName = legacy ? "iSpace" : "iGo";
            Shortcut = Path.Combine(programs, "iGo (Windows).lnk");
            Guard.Folder(Install);
            Guard.Folder(programs);
        }

        // Recheck under the shared resident lock before touching the profile.
        // Inaccessible paths or links must never shift deletion to another root.
        public void CheckProfile()
        {
            bool legacy = !Guard.Folder(currentData) && Guard.Folder(legacyData);
            if (Data != (legacy ? legacyData : currentData))
                throw new IOException("共享数据目录已变化，已停止清理。请重新核对后再试。");
        }

        public void RemoveEmptyDataRoot()
        {
            // Keep the empty selected directory when removing it would switch
            // a retry or the post-exit verifier to a different credential set.
            if (Data == currentData && !Directory.Exists(legacyData)) Guard.RemoveEmpty(Data);
        }

        public string Target(string name)
        {
            if (name == Link) return Shortcut;
            if (name != "Uninstall.exe" && !Payload.Contains(name))
                throw new IOException("安装清单包含未知文件，已停止操作。");
            return Path.Combine(Install, name.Replace('/', '\\'));
        }
    }

    static class Guard
    {
        static readonly SecurityIdentifier User = WindowsIdentity.GetCurrent().User;

        [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Unicode, SetLastError = true)]
        static extern SafeFileHandle CreateFileW(string path, uint access, FileShare share,
            IntPtr security, FileMode mode, uint flags, IntPtr template);

        static FileAttributes? Attributes(string path)
        {
            try { return File.GetAttributes(path); }
            catch (FileNotFoundException) { return null; }
            catch (DirectoryNotFoundException) { return null; }
        }

        // Validate every existing ancestor from the local volume downward.
        public static bool Folder(string path)
        {
            if (String.IsNullOrEmpty(path) || Path.GetFullPath(path) != path ||
                !Regex.IsMatch(path, @"\A[A-Za-z]:\\") ||
                new DriveInfo(Path.GetPathRoot(path)).DriveType != DriveType.Fixed)
                throw new IOException("需要当前用户的本机固定磁盘目录。");
            var cursor = Path.GetPathRoot(path);
            foreach (var part in path.Substring(cursor.Length).Split('\\'))
            {
                cursor = Path.Combine(cursor, part);
                var attr = Attributes(cursor);
                if (attr == null) return false;
                if ((attr & (FileAttributes.Directory | FileAttributes.ReparsePoint)) != FileAttributes.Directory)
                    throw new IOException("路径中存在链接、联接或非目录对象，已停止操作。");
            }
            return true;
        }

        public static bool Present(string path)
        {
            if (!Folder(Path.GetDirectoryName(path))) return false;
            var attr = Attributes(path);
            if (attr == null) return false;
            if ((attr & (FileAttributes.Directory | FileAttributes.ReparsePoint | FileAttributes.Offline)) != 0 ||
                !User.Equals(File.GetAccessControl(path, AccessControlSections.Owner).GetOwner(typeof(SecurityIdentifier))))
                throw new IOException("目标属于其他账户、链接或离线文件，已保留。");
            return true;
        }

        // Request DELETE access without marking the file for deletion. This
        // catches existing sharing/permission failures before any destructive
        // work. Another process can still acquire a lock after the probe.
        public static void CheckRemoval(string path, bool runningHelper = false)
        {
            const uint DeleteAccess = 0x10000, OpenReparsePoint = 0x00200000;
            if (!Present(path)) return;
            if ((File.GetAttributes(path) & FileAttributes.ReadOnly) != 0)
                throw new IOException("文件为只读，请核对后解除只读属性再重试。\n" + path);
            // Its final removal is checked by the supervisor after we exit.
            if (runningHelper) return;
            using (var file = CreateFileW(path, DeleteAccess, FileShare.ReadWrite | FileShare.Delete,
                IntPtr.Zero, FileMode.Open, OpenReparsePoint, IntPtr.Zero))
            {
                if (!file.IsInvalid) return;
                int error = Marshal.GetLastWin32Error();
                if (error == 2 || error == 3) return; // Already absent.
                throw new IOException("文件正被占用或当前账户无权删除，请处理后重试。\n" + path);
            }
        }

        public static void RemoveEmpty(string path)
        {
            if (Folder(path) && !Directory.EnumerateFileSystemEntries(path).Any() &&
                User.Equals(Directory.GetAccessControl(path, AccessControlSections.Owner).GetOwner(typeof(SecurityIdentifier))))
                Directory.Delete(path, false);
        }

        public static string Hash(string path)
        {
            using (var stream = File.OpenRead(path)) return Hash(stream);
        }

        public static string Hash(Stream stream)
        {
            using (var sha = SHA256.Create()) return BitConverter.ToString(sha.ComputeHash(stream)).Replace("-", "");
        }
    }

    sealed class Deployment
    {
        readonly Layout paths;
        readonly IUserEntries entries;
        public Deployment(Layout paths, IUserEntries entries)
        {
            this.paths = paths;
            this.entries = entries;
        }

        public static Dictionary<string, byte[]> Payload(Assembly built)
        {
            var result = new Dictionary<string, byte[]>();
            using (var data = built.GetManifestResourceStream("Portable.zip"))
            using (var zip = new ZipArchive(data, ZipArchiveMode.Read))
            {
                foreach (var item in zip.Entries)
                {
                    if (!Layout.Payload.Contains(item.FullName)) throw new InvalidDataException("未知安装内容。");
                    using (var source = item.Open())
                    using (var copy = new MemoryStream())
                    {
                        source.CopyTo(copy);
                        result.Add(item.FullName, copy.ToArray());
                    }
                }
            }
            if ((result.Count != 2 && result.Count != 4) || !result.ContainsKey("iGo.exe") ||
                !result.ContainsKey("Readme.txt")) throw new InvalidDataException("缺少必要的安装文件。");
            using (var remove = built.GetManifestResourceStream("Uninstall.exe"))
            using (var copy = new MemoryStream())
            {
                remove.CopyTo(copy);
                result.Add("Uninstall.exe", copy.ToArray());
            }
            return result;
        }

        bool Owned(string name, Record previous)
        {
            string path = paths.Target(name), expected;
            if (!Guard.Present(path)) return false;
            if (previous == null || !previous.Files.TryGetValue(name, out expected) || Guard.Hash(path) != expected)
                throw new IOException("存在同名或已更改的文件。请先移走并保留该文件，再重试。\n" + path);
            return true;
        }

        void RestoreOriginal(string name, string backup, Record previous, Record next)
        {
            if (!Guard.Present(backup) || Guard.Hash(backup) != previous.Files[name])
                throw Unresolved(backup);
            var destination = paths.Target(name);
            if (Owned(name, next))
            {
                // A post-install edit must survive rollback. Also keep the
                // displaced bytes until Recover verifies their staged digest.
                File.Replace(backup, destination, Temporary(name, false, next.Files[name]));
            }
            else File.Move(backup, destination);
        }

        // Keep temporary files on the destination volume. Bind each name to
        // its slot, purpose, nonce and content digest. A prefix alone is never
        // sufficient grounds for removal, including during exception cleanup.
        static readonly string[] Slots = Layout.Payload.Concat(new[] { "Uninstall.exe", Layout.Link }).ToArray();
        static readonly Regex Pending = new Regex(@"\AigoTxn1-([0-5])-([sb])-([a-f0-9]{16})-([A-F0-9]{40})\.tmp\z");
        static readonly Regex Draft = new Regex(@"\AigoTxn1-link-[a-f0-9]{32}\.lnk\z");
        internal string Temporary(string name, bool backup, string digest, string nonce = null)
        {
            string slot = "igoTxn1-" + Array.IndexOf(Slots, name) + "-" + (backup ? "b" : "s") + "-" +
                (nonce ?? Guid.NewGuid().ToString("N").Substring(0, 16));
            string parent = Path.GetDirectoryName(paths.Target(name));
            using (var content = new MemoryStream(System.Text.Encoding.UTF8.GetBytes(slot + "|" + name + "|" + digest)))
                return Path.Combine(parent, slot + "-" + Guard.Hash(content).Substring(0, 40) + ".tmp");
        }

        static IOException Unresolved(string path)
        {
            return new IOException("发现无法安全清理的临时文件或唯一原件，已保留。请先核对并移到其他位置，再重试。\n" + path);
        }

        static string RecoveryPaths(string target, string backup)
        {
            return "当前文件：" + target + "\n原件备份位置：" + backup;
        }

        static IOException RecoveryPending(IEnumerable<string> conflicts)
        {
            return new IOException("安装回退未完成。请先另存并移走当前冲突文件，将原件备份留在原位，再重试。\n" +
                String.Join("\n", conflicts));
        }

        void Recover(Record record, bool verifyOnly = false)
        {
            var parents = Slots.Select(n => Path.GetDirectoryName(paths.Target(n))).Distinct();
            foreach (string parent in parents)
            {
                if (!Guard.Folder(parent)) continue;
                foreach (string path in Directory.GetFileSystemEntries(parent, "igoTxn1-*"))
                {
                    string leaf = Path.GetFileName(path);
                    if (Draft.IsMatch(leaf)) throw Unresolved(path);
                    var match = Pending.Match(leaf);
                    if (!match.Success) continue;
                    string name = Slots[Int32.Parse(match.Groups[1].Value)];
                    if (Path.GetDirectoryName(paths.Target(name)) != parent) continue;
                    if (verifyOnly || !Guard.Present(path)) throw Unresolved(path);
                    bool backup = match.Groups[2].Value == "b";
                    string hash = Guard.Hash(path);
                    if (Temporary(name, backup, hash, match.Groups[3].Value) != path) throw Unresolved(path);
                    if (backup)
                    {
                        string expected;
                        if (record == null) throw Unresolved(path);
                        if (record.Files.TryGetValue(name, out expected))
                        {
                            var target = paths.Target(name);
                            if (!Guard.Present(target))
                            {
                                if (expected != hash) throw Unresolved(path);
                                File.Move(path, target);
                                continue;
                            }
                            if (Guard.Hash(target) != expected)
                            {
                                if (hash == expected) throw RecoveryPending(new[] { RecoveryPaths(target, path) });
                                throw Unresolved(path);
                            }
                        }
                        else if (!name.StartsWith("dictionary/", StringComparison.Ordinal) ||
                                 Guard.Present(paths.Target(name)) || !Owned("iGo.exe", record))
                            throw Unresolved(path);
                    }
                    File.Delete(path);
                }
            }
        }

        // Stage files next to their destinations. An upgrade may also remove
        // the previous dictionary, but only if its recorded hash still matches.
        public void Install(Dictionary<string, byte[]> payload, string version, bool login)
        {
            var previous = entries.Read();
            Recover(previous);
            bool oldLogin = entries.Login;
            var names = payload.Keys.Concat(new[] { Layout.Link })
                .Union(previous == null ? Enumerable.Empty<string>() : previous.Files.Keys).ToList();
            var existed = names.ToDictionary(n => n, n => Owned(n, previous));
            var next = new Record { Version = version };
            var staged = new Dictionary<string, string>();
            var rollback = new Stack<Action>();
            var pending = new List<string>();
            bool recoverySafe = true;
            try
            {
                foreach (var name in payload.Keys.Concat(new[] { Layout.Link }))
                {
                    if (name == Layout.Link && existed[name])
                    {
                        // Same installation folder and same recorded link. Do
                        // not reset the user's existing start menu pin.
                        next.Files.Add(name, previous.Files[name]);
                        continue;
                    }
                    if (name != Layout.Link && existed[name])
                    {
                        using (var source = new MemoryStream(payload[name]))
                        {
                            if (Guard.Hash(source) == previous.Files[name])
                            {
                                next.Files.Add(name, previous.Files[name]);
                                continue;
                            }
                        }
                    }
                    string parent = Path.GetDirectoryName(paths.Target(name));
                    Directory.CreateDirectory(parent);
                    Guard.Folder(parent);
                    string tmp;
                    if (name == Layout.Link)
                    {
                        var draft = Path.Combine(parent, "igoTxn1-link-" + Guid.NewGuid().ToString("N") + ".lnk");
                        entries.CreateShortcut(draft);
                        if (!Guard.Present(draft)) throw Unresolved(draft);
                        tmp = Temporary(name, false, Guard.Hash(draft));
                        File.Move(draft, tmp);
                    }
                    else
                    {
                        var data = payload[name];
                        using (var memory = new MemoryStream(data)) tmp = Temporary(name, false, Guard.Hash(memory));
                        using (var output = new FileStream(tmp, FileMode.CreateNew, FileAccess.Write))
                            output.Write(data, 0, data.Length);
                        using (var memory = new MemoryStream(data))
                            if (Guard.Hash(tmp) != Guard.Hash(memory)) throw new IOException("临时文件校验失败。");
                    }
                    staged.Add(name, tmp);
                    next.Files.Add(name, Guard.Hash(tmp));
                }
                foreach (var name in names)
                {
                    string destination = paths.Target(name);
                    if (next.Files.ContainsKey(name) && !staged.ContainsKey(name))
                    {
                        if (!Owned(name, next)) throw new IOException("原有安装文件已更改，请重试。");
                        continue;
                    }
                    if (existed[name] && Owned(name, previous))
                    {
                        string backup = Temporary(name, true, previous.Files[name]);
                        if (staged.ContainsKey(name))
                            File.Replace(staged[name], destination, backup);
                        else File.Move(destination, backup);
                        rollback.Push(() =>
                        {
                            try { RestoreOriginal(name, backup, previous, next); }
                            catch
                            {
                                pending.Add(RecoveryPaths(destination, backup));
                                throw;
                            }
                        });
                    }
                    else if (staged.ContainsKey(name))
                    {
                        File.Move(staged[name], destination);
                        rollback.Push(() => { if (Owned(name, next)) File.Delete(destination); });
                    }
                    if (staged.ContainsKey(name) && !Owned(name, next)) throw new IOException("安装后文件校验失败。");
                }
                rollback.Push(() => entries.Register(previous));
                entries.Register(next);
                rollback.Push(() => entries.Login = oldLogin);
                entries.Login = login;
                if (entries.Login != login || !Matches(entries.Read(), next))
                    throw new IOException("系统登记核对失败。");
            }
            catch
            {
                bool failed = false;
                foreach (var undo in rollback)
                    try { undo(); } catch { failed = true; }
                recoverySafe = !failed;
                if (pending.Count != 0) throw RecoveryPending(pending);
                if (failed) throw new IOException("无法完整还原安装目录，已保留可恢复的原件。请检查权限后重试。");
                throw;
            }
            finally { if (recoverySafe) Recover(entries.Read()); }
            if (names.Contains(Layout.Payload[2])) Guard.RemoveEmpty(Path.Combine(paths.Install, "dictionary"));
        }

        static bool Matches(Record a, Record b)
        {
            return a != null && a.Version == b.Version && a.Files.Count == b.Files.Count &&
                a.Files.All(pair => b.Files.ContainsKey(pair.Key) && b.Files[pair.Key] == pair.Value);
        }

        static readonly Regex Writing = new Regex(@"\Awriting-[0-9]+-[0-9]+-[0-9]+\z");
        static readonly Regex Profile = new Regex(
            @"\A((settings|preview|quick-restore|panel)\.(backup\.)?json|note\.(backup\.)?rtf|" +
            @"(settings|preview|quick-restore|panel|note)\.damaged-[0-9]+-[0-9]+-[0-9]+)\z");
        static readonly Regex Cache = new Regex(@"\A(applications\.json|files\.bin|files-[0-9]+-[0-9]+\.tmp)\z");

        // Windows normally opens SETTINGS.JSON through settings.json. Refuse
        // that alias rather than reporting success or deleting the wrong file.
        // In a case-sensitive folder independent neighbours are left alone.
        static void RequireExactName(string path)
        {
            string leaf = Path.GetFileName(path);
            if (!Directory.EnumerateFileSystemEntries(Path.GetDirectoryName(path), leaf)
                .Any(item => Path.GetFileName(item) == leaf))
                throw new IOException("共享数据名称大小写不一致。请先备份并移走异名项，核对后再重试。\n" + path);
        }

        IEnumerable<string> ProfileFiles()
        {
            foreach (string folder in new[] { paths.Data, Path.Combine(paths.Data, "cache") })
            {
                if (!Guard.Folder(folder)) continue;
                RequireExactName(folder);
                var rule = folder == paths.Data ? Profile : Cache;
                foreach (var path in Directory.EnumerateFileSystemEntries(folder))
                {
                    var name = Path.GetFileName(path);
                    var lower = name.ToLowerInvariant();
                    if (!rule.IsMatch(lower) && !Writing.IsMatch(lower)) continue;
                    if (lower != name)
                    {
                        var canonical = Path.Combine(folder, lower);
                        if (Guard.Present(canonical)) RequireExactName(canonical);
                        continue;
                    }
                    if (Guard.Present(path)) yield return path;
                }
            }
        }

        // The interactive uninstaller and registration survive all failures.
        // A separate process verifies and removes these two last, after exit.
        public string Remove(bool full)
        {
            if (full) paths.CheckProfile();
            var record = entries.Read();
            Recover(record);
            if (record == null || !Owned("Uninstall.exe", record))
                throw new IOException("无法确认本次安装的归属，请先运行安装包修复。");
            var names = record.Files.Keys.Where(name => name != "Uninstall.exe" && Owned(name, record)).ToList();
            var data = full ? ProfileFiles().ToList() : new List<string>();
            Guard.CheckRemoval(paths.Uninstaller, true);
            foreach (var name in names) Guard.CheckRemoval(paths.Target(name));
            foreach (var path in data) Guard.CheckRemoval(path);
            var keys = full ? entries.Credentials().ToList() : new List<string>();
            if (entries.Login) entries.Login = false;
            if (entries.Login) throw new IOException("无法移除自启项，请检查系统权限。");
            if (names.Remove(Layout.Link) && Owned(Layout.Link, record)) File.Delete(paths.Shortcut);
            if (full)
            {
                foreach (var path in data)
                {
                    if (!Guard.Present(path)) continue;
                    RequireExactName(paths.Data);
                    var folder = Path.GetDirectoryName(path);
                    if (folder != paths.Data) RequireExactName(folder);
                    RequireExactName(path);
                    File.Delete(path);
                }
                if (ProfileFiles().Any())
                    throw new IOException("共享数据尚未清理完成，未开始删除服务凭据。请关闭占用后重试。");
                Guard.RemoveEmpty(Path.Combine(paths.Data, "cache"));
                paths.RemoveEmptyDataRoot();
                foreach (var target in keys) entries.DeleteCredential(target);
            }
            foreach (var name in names) if (Owned(name, record)) File.Delete(paths.Target(name));
            if (record.Files.ContainsKey(Layout.Payload[2])) Guard.RemoveEmpty(Path.Combine(paths.Install, "dictionary"));
            CheckRemoved(full);
            return record.Files["Uninstall.exe"];
        }

        public void CheckRemoved(bool full)
        {
            if (full) paths.CheckProfile();
            var record = entries.Read();
            Recover(record, true);
            if (record == null || entries.Login ||
                record.Files.Keys.Any(name => name != "Uninstall.exe" && Guard.Present(paths.Target(name))))
                throw new IOException("程序文件或系统入口仍未清理完成，请关闭占用后重试。");
            if (full && (ProfileFiles().Any() || entries.Credentials().Any()))
                throw new IOException("偏好、缓存或服务凭据尚未清理完成，请重试。");
        }
    }
}
