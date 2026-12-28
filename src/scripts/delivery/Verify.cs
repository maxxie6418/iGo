// Test executable only. Real registry, startup, shortcuts and vault are
// replaced. Package bytes are inspected without executing either program.
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;

namespace IGoDelivery
{
    sealed class FixtureEntries : IUserEntries
    {
        public Record Saved;
        public string ProfileName = "iGo";
        public bool FailRegistration, FailVault;
        public Action OnRegistrationFailure, BeforeVaultRead;
        public bool Login { get; set; }
        public readonly List<string> Targets = new List<string>();
        public Record Read() { return Saved; }
        public void Register(Record value)
        {
            Saved = value;
            if (!FailRegistration) return;
            FailRegistration = false;
            if (OnRegistrationFailure != null) OnRegistrationFailure();
            throw new IOException("synthetic registry conflict");
        }
        public void CreateShortcut(string destination) { File.WriteAllText(destination, "test shortcut"); }
        public IEnumerable<string> Credentials()
        {
            if (FailVault) throw new IOException("synthetic vault failure");
            var inject = BeforeVaultRead;
            BeforeVaultRead = null;
            if (inject != null) inject();
            return Targets.Where(name => Vault.Owned(1, ProfileName, name));
        }
        public void DeleteCredential(string target) { Targets.Remove(target); }
    }

    static class Verify
    {
        static void Check(bool success, string name)
        {
            if (!success) throw new Exception(name);
        }

        static IOException Refuses(Action operation, string name)
        {
            try { operation(); }
            catch (IOException error) { return error; }
            throw new Exception(name);
        }

        static Dictionary<string, byte[]> CheckPackage(string package, string appHash)
        {
            var assembly = Assembly.ReflectionOnlyLoadFrom(package);
            var zip = package.Substring(0, package.Length - "-setup.exe".Length) + "-portable.zip";
            using (var archive = assembly.GetManifestResourceStream("Portable.zip"))
                Check(Guard.Hash(archive) == Guard.Hash(zip), "setup payload differs from portable ZIP");
            var payload = Deployment.Payload(assembly);
            using (var app = new MemoryStream(payload["iGo.exe"]))
                Check(Guard.Hash(app) == appHash, "application binary differs");
            Check(payload.Count == (package.EndsWith("-lite-setup.exe") ? 3 : 5), "edition contents");
            Console.WriteLine("Verified embedded ZIP and application: " + Path.GetFileName(package));
            return payload;
        }

        static string Hex(string value)
        {
            return BitConverter.ToString(Encoding.UTF8.GetBytes(value)).Replace("-", "").ToLowerInvariant();
        }

        static string Seed(string root, string name)
        {
            string path = Path.Combine(root, name);
            Directory.CreateDirectory(Path.GetDirectoryName(path));
            File.WriteAllText(path, "synthetic fixture");
            return path;
        }

        static void CheckProfileSelection(string root, Dictionary<string, byte[]> lite, string credential)
        {
            string previous = credential.Replace("iGo/", "iSpace/");
            Check(Vault.Owned(1, "iSpace", previous) && !Vault.Owned(1, "iGo", previous) &&
                !Vault.Owned(1, "iSpace", credential), "credential prefix must match its owner");
            foreach (bool both in new[] { false, true })
            {
                string local = Path.Combine(root, both ? "both" : "legacy");
                string menu = Path.Combine(local, "menu");
                string oldFile = Seed(local, @"iSpace\rewrite\settings.json");
                string newFile = Path.Combine(local, @"iGo\rewrite\settings.json");
                if (both) Seed(local, @"iGo\rewrite\settings.json");
                var paths = new Layout(local, menu);
                var user = new FixtureEntries { ProfileName = paths.ProfileName };
                user.Targets.AddRange(new[] { credential, previous });
                var deploy = new Deployment(paths, user);
                Check(paths.Data == Path.GetDirectoryName(both ? newFile : oldFile) &&
                    paths.ProfileName == (both ? "iGo" : "iSpace"), "selected profile");
                deploy.Install(lite, "initial", true);
                deploy.Remove(false);
                Check(File.Exists(oldFile) && File.Exists(newFile) == both && user.Targets.Count == 2 &&
                    Directory.Exists(Path.GetDirectoryName(newFile)) == both, "default uninstall changed a profile");
                deploy.Install(lite, "reinstall", false);
                deploy.Remove(true);
                var retry = new Layout(local, menu);
                Check(retry.Data == paths.Data && retry.ProfileName == paths.ProfileName &&
                    !File.Exists(newFile) && File.Exists(oldFile) == both &&
                    user.Targets.SequenceEqual(new[] { both ? previous : credential }), "cross-profile deletion");
                new Deployment(retry, user).CheckRemoved(true);
            }

            string race = Path.Combine(root, "profile-change");
            string old = Seed(race, @"iSpace\rewrite\settings.json");
            var layout = new Layout(race, Path.Combine(race, "menu"));
            var entries = new FixtureEntries { ProfileName = layout.ProfileName };
            entries.Targets.Add(previous);
            var deployment = new Deployment(layout, entries);
            deployment.Install(lite, "original", true);
            string current = Seed(race, @"iGo\rewrite\settings.json");
            Refuses(() => deployment.Remove(true), "profile changed during confirmation");
            Check(entries.Login && entries.Targets.Count == 1 && File.Exists(old) && File.Exists(current),
                "profile change must stop cleanup before modifying files or credentials");
        }

        static void CheckEditDuringRollback(string root, Dictionary<string, byte[]> lite)
        {
            var paths = new Layout(Path.Combine(root, "rollback"), Path.Combine(root, "rollback-menu"));
            var user = new FixtureEntries();
            var deploy = new Deployment(paths, user);
            deploy.Install(lite, "original", false);
            string file = paths.Target("Readme.txt"), original = Guard.Hash(file);
            var updated = new Dictionary<string, byte[]>(lite);
            updated["Readme.txt"] = Encoding.UTF8.GetBytes("updated readme");
            user.FailRegistration = true;
            user.OnRegistrationFailure = () => File.WriteAllText(file, "user edit");
            var reason = Refuses(() => deploy.Install(updated, "update", true), "update should fail").Message;
            var backup = Directory.GetFiles(paths.Install, "igoTxn1-*-b-*.tmp").Single();
            Check(File.ReadAllText(file) == "user edit" && Guard.Hash(backup) == original &&
                reason.Contains(file) && reason.Contains(backup), "rollback lost edited file or original");
            var retry = Refuses(() => deploy.Install(lite, "retry", false), "unresolved edit must survive retry");
            Check(retry.Message.Contains(file) && retry.Message.Contains(backup) &&
                File.ReadAllText(file) == "user edit" && Guard.Hash(backup) == original,
                "retry must distinguish the edited file from its original backup");
            string saved = Path.Combine(root, "user-readme.txt");
            File.Move(file, saved);
            deploy.Install(lite, "recovered", false);
            Check(File.ReadAllText(saved) == "user edit" && Guard.Hash(file) == original && !File.Exists(backup),
                "retry after moving the edited file");
        }

        static void CheckRenameDuringRemoval(string root, Dictionary<string, byte[]> lite, string credential)
        {
            var paths = new Layout(Path.Combine(root, "rename"), Path.Combine(root, "rename-menu"));
            var user = new FixtureEntries();
            user.Targets.Add(credential);
            var deploy = new Deployment(paths, user);
            deploy.Install(lite, "initial", true);
            Seed(paths.Data, "cache/files.bin");
            var alias = Path.Combine(Path.GetDirectoryName(paths.Data), "REWRITE");
            var temporary = paths.Data + "-moving";
            bool sameFolder = Directory.Exists(alias);
            user.BeforeVaultRead = () => {
                Directory.Move(paths.Data, temporary);
                Directory.Move(temporary, alias);
            };
            if (sameFolder)
            {
                Refuses(() => deploy.Remove(true), "late alias of cache parent was ignored");
                Check(user.Targets.Contains(credential) && File.Exists(paths.Uninstaller) && user.Read() != null,
                    "alias conflict must preserve credentials and allow retry");
            }
            else deploy.Remove(true);
            Check(File.ReadAllText(Path.Combine(alias, "cache/files.bin")) == "synthetic fixture",
                "late rename of data root lost a cache file");
        }

        static void CheckDataNames(string root, Dictionary<string, byte[]> lite, string credential)
        {
            int number = 0;
            foreach (string sample in new[] { "rewrite/SETTINGS.JSON", "rewrite/QUICK-RESTORE.JSON",
                "rewrite/PANEL.JSON", "rewrite/NOTE.BACKUP.RTF", "rewrite/cache/APPLICATIONS.JSON",
                "rewrite/CACHE/files.bin", "REWRITE/settings.json" })
            {
                string dir = Path.Combine(root, "case-" + number++);
                var paths = new Layout(Path.Combine(dir, "local"), Path.Combine(dir, "menu"));
                var user = new FixtureEntries();
                user.Targets.Add(credential);
                var deploy = new Deployment(paths, user);
                deploy.Install(lite, "initial", true);
                var parent = Path.GetDirectoryName(paths.Data);
                var alias = Seed(parent, sample);
                if (File.Exists(Path.Combine(parent, sample.ToLowerInvariant())))
                {
                    Refuses(() => deploy.Remove(true), "case alias reported as removed");
                    Check(user.Login && File.Exists(paths.Shortcut) && user.Targets.Count == 1, "late alias check");
                    var post = new Layout(Path.Combine(dir, "post"), Path.Combine(dir, "post-menu"));
                    var check = new Deployment(post, new FixtureEntries());
                    check.Install(lite, "post", false);
                    check.Remove(true);
                    Seed(Path.GetDirectoryName(post.Data), sample);
                    Refuses(() => check.CheckRemoved(true), "late alias missed by final verification");
                }
                else
                {
                    // A distinct, differently cased name on a case-sensitive
                    // filesystem is not one of the application's data files.
                    deploy.Remove(true);
                    deploy.CheckRemoved(true);
                }
                Check(File.ReadAllText(alias) == "synthetic fixture", "case neighbour was deleted");
            }
        }

        public static int Main(string[] args)
        {
            try { Run(args); return 0; }
            catch (Exception error) { Console.Error.WriteLine(error); return 1; }
        }

        static void Run(string[] args)
        {
            string root = args[0], hash = args[1];
            Check(Path.GetFileName(root).StartsWith("verify-delivery-"), "unexpected fixture root");
            var paths = new Layout(Path.Combine(root, "profile"), Path.Combine(root, "menu"));
            Check(paths.ProfileName == "iGo" && paths.Data == Path.Combine(root, @"profile\iGo\rewrite") &&
                paths.Executable == Path.Combine(root, @"profile\Programs\iGo-Rewrite\iGo.exe") &&
                paths.Shortcut == Path.Combine(root, @"menu\iGo (Windows).lnk"), "new installation paths");
            var user = new FixtureEntries();
            var deploy = new Deployment(paths, user);
            var lite = CheckPackage(args[2], hash);
            var pack = args.Length > 3 ? CheckPackage(args[3], hash) : new Dictionary<string, byte[]>(lite);
            // Test the transactions with inert files after checking the real
            // package bytes. Never install runnable binaries in a fake profile.
            foreach (var pair in new[] { lite, pack })
                foreach (var name in pair.Keys.ToArray()) pair[name] = Encoding.UTF8.GetBytes("sample-" + name);
            using (var sample = new MemoryStream(lite["iGo.exe"])) hash = Guard.Hash(sample);
            pack["iGo.exe"] = Encoding.UTF8.GetBytes("updated-version");
            string embedded = paths.Target("dictionary/zh-en.isd");
            string baidu = "iGo/rewrite/https/fanyi-api.baidu.com/443:" + Hex("/api/trans/vip/translate\0" + "123456");
            string model = "iGo/rewrite/https/fixture.invalid/443:" + Hex("/v1/chat/completions\0Old-模型");
            string foreign = model + "zz";
            user.Targets.AddRange(new[] { baidu, model, foreign, "iGo/legacy/other" });
            Check(user.Credentials().Count() == 2 && !Vault.Owned(2, "iGo", baidu) &&
                !Vault.Owned(1, "other", model) && !Vault.Owned(1, "iGo", model + "00"),
                "credential scope");
            Check(!Vault.Owned(1, "iGo", model.Replace("https", "http")) &&
                !Vault.Owned(1, "iGo", model.Replace("fixture.invalid", "-broken.")) &&
                Vault.Owned(1, "iGo", model.Replace("https/fixture.invalid", "http/[::1]")) &&
                !Vault.Owned(1, "iGo", model.Replace(Hex("/v1/"), Hex("/../"))), "credential target");
            Console.WriteLine("Checking current and legacy profiles, rollback and ambiguous data names");
            CheckProfileSelection(root, lite, model);
            CheckEditDuringRollback(root, lite);
            CheckDataNames(root, lite, model);
            CheckRenameDuringRemoval(root, lite, model);
            var keep = new[] {
                Seed(paths.Install, "custom.txt"), Seed(paths.Data, "settings.personal.json"),
                Seed(paths.Data, "quick-restore.personal.json"), Seed(paths.Data, "quick-restore.damaged-1-2"),
                Seed(paths.Data, "cache/quick-restore.json"), Seed(root, "profile/iGo/legacy/quick-restore.json"),
                Seed(paths.Data, "panel.rtf"), Seed(paths.Data, "note.json"), Seed(paths.Data, "note.other.rtf"),
                Seed(paths.Data, "note.damaged-1-2"), Seed(paths.Data, "cache/note.rtf"),
                Seed(root, "profile/iGo/legacy/note.rtf"), Seed(root, "other-user/iGo/rewrite/panel.json"),
                Seed(paths.Data, "writing-note"), Seed(paths.Data, "cache/files-important.tmp"),
                Seed(root, "profile/iGo/legacy/settings.json"), Seed(root, "other-user/iGo/rewrite/settings.json"),
                Seed(root, "zip/iGo.exe"), Seed(root, "downloads/Report.docx"),
                Seed(root, "menu/iSpace (Windows).lnk"),
                Seed(root, "menu/ispTxn1-link-0123456789abcdef0123456789abcdef.lnk")
            };
            var known = new[] {
                "settings.json", "settings.backup.json", "settings.damaged-11-22-33", "writing-1-2-3",
                "preview.json", "preview.backup.json", "preview.damaged-5-6-7",
                "quick-restore.json", "quick-restore.backup.json", "quick-restore.damaged-8-9-10",
                "panel.json", "panel.backup.json", "panel.damaged-3-2-1",
                "note.rtf", "note.backup.rtf", "note.damaged-11-12-13",
                "cache/applications.json", "cache/files.bin", "cache/files-1-2.tmp", "cache/writing-1-2-3"
            }.Select(n => Seed(paths.Data, n)).ToList();

            Console.WriteLine("Checking collisions, initial deployment and update rollback");
            var clash = Seed(paths.Install, "iGo.exe");
            Refuses(() => deploy.Install(lite, "conflict", false), "overwrote unowned executable");
            File.Move(clash, Path.Combine(root, "unowned.bak"));
            deploy.Install(lite, "initial", false);
            Check(!user.Login && File.Exists(paths.Shortcut) && !File.Exists(embedded), "first install");
            Console.WriteLine("Checking interrupted file replacement, guarded staging and locked cleanup");
            var interrupted = deploy.Temporary("iGo.exe", true, hash);
            File.Move(paths.Executable, interrupted);
            deploy.Install(lite, "initial", false);
            Check(Guard.Hash(paths.Executable) == hash && !File.Exists(interrupted), "restore only original");
            string staged = deploy.Temporary("iGo.exe", false, hash);
            File.Copy(paths.Executable, staged);
            File.AppendAllText(staged, "other content");
            Refuses(() => deploy.Remove(false), "changed stage must survive");
            Check(File.Exists(staged) && File.Exists(paths.Executable), "unknown stage retained");
            File.Move(staged, Path.Combine(root, "changed-stage.bak"));
            File.Copy(paths.Executable, staged);
            using (File.Open(staged, FileMode.Open, FileAccess.Read, FileShare.None))
                Refuses(() => deploy.Install(lite, "lock", false), "busy stage must report failure");
            deploy.Install(lite, "initial", false);
            Check(!File.Exists(staged), "retry temporary cleanup");
            File.Move(paths.Executable, interrupted);
            File.WriteAllText(paths.Executable, "unknown replacement");
            Refuses(() => deploy.Install(lite, "unknown", false), "unconfirmed replacement");
            Check(File.Exists(interrupted) && Guard.Hash(interrupted) == hash, "kept original on conflict");
            File.Move(paths.Executable, Path.Combine(root, "unknown.bak"));
            deploy.Install(lite, "initial", false);
            user.FailRegistration = true;
            Refuses(() => deploy.Install(pack, "failed", true), "upgrade should fail");
            Check(user.Read().Version == "initial" && !user.Login && Guard.Hash(paths.Executable) == hash &&
                !File.Exists(embedded), "registration failure rollback");
            Console.WriteLine("Checking update, downgrade and preservation");
            deploy.Install(pack, "updated", true);
            Check(user.Login && File.Exists(embedded) == (args.Length > 3), "upgrade");
            if (args.Length > 3)
            {
                var previous = user.Read();
                var dictionary = new[] { embedded, paths.Target("dictionary/NOTICE.txt") };
                user.FailRegistration = true;
                user.OnRegistrationFailure = () => Check(!dictionary.Any(File.Exists), "dictionary still in place");
                Refuses(() => deploy.Install(lite, "failed-downgrade", false), "downgrade should fail");
                user.OnRegistrationFailure = null;
                Check(!user.FailRegistration && user.Login && user.Read().Version == previous.Version &&
                    previous.Files.All(pair => Guard.Hash(paths.Target(pair.Key)) == pair.Value),
                    "failed downgrade must restore the complete dictionary edition");
            }
            deploy.Install(lite, "previous", true);
            Check(user.Login && !File.Exists(embedded) && known.All(File.Exists), "rollback to lite");
            interrupted = deploy.Temporary("iGo.exe", true, hash);
            File.Copy(paths.Executable, interrupted);
            var similar = Seed(paths.Install, "igoTxn1-other.tmp");
            user.FailVault = true;
            deploy.Remove(false);
            Check(!File.Exists(interrupted) && File.Exists(similar), "verified backup only");
            File.Move(similar, Path.Combine(root, "similar.bak"));
            Check(!user.Login && !File.Exists(paths.Executable) && !File.Exists(paths.Shortcut) &&
                known.All(File.Exists) && user.Targets.Count == 4, "keep data");
            Console.WriteLine("Checking reinstall, ownership and failed cleanup");
            user.FailVault = false;
            deploy.Install(pack, "reinstalled", true);
            Check(known.All(File.Exists), "reinstall");
            File.AppendAllText(paths.Target("Readme.txt"), " modified");
            Refuses(() => deploy.Remove(true), "replaced file must survive");
            Check(user.Login && known.All(File.Exists), "manifest preflight before cleanup");
            File.Move(paths.Target("Readme.txt"), Path.Combine(root, "modified.bak"));
            user.FailVault = true;
            Refuses(() => deploy.Remove(true), "vault failure");
            Check(user.Login && known.All(File.Exists), "vault preflight before cleanup");
            user.FailVault = false;
            using (File.Open(known[0], FileMode.Open, FileAccess.Read, FileShare.None))
                Refuses(() => deploy.Remove(true), "locked file must not report success");
            using (File.Open(paths.Executable, FileMode.Open, FileAccess.Read, FileShare.Read))
            {
                var error = Refuses(() => deploy.Remove(true), "read sharing still denies executable deletion");
                Check(error.Message.Contains(paths.Executable) && File.Exists(paths.Executable),
                    "identify locked executable during preflight");
            }
            foreach (string file in new[] { known[1], paths.Executable, paths.Uninstaller })
            {
                var attributes = File.GetAttributes(file);
                File.SetAttributes(file, attributes | FileAttributes.ReadOnly);
                try { Refuses(() => deploy.Remove(true), "read-only file must block removal"); }
                finally { File.SetAttributes(file, attributes); }
            }
            Check(user.Login && File.Exists(paths.Shortcut) && known.All(File.Exists) && user.Targets.Count == 4 &&
                File.Exists(paths.Uninstaller) && user.Read() != null, "preflight must preserve entries and data");
            FileStream busy = null;
            user.BeforeVaultRead = () => busy = File.Open(known[0], FileMode.Open, FileAccess.Read, FileShare.None);
            try
            {
                Refuses(() => deploy.Remove(true), "new lock acquired after preflight");
                Check(busy != null && user.Targets.Count == 4 && File.Exists(paths.Uninstaller) && user.Read() != null,
                    "do not delete credentials when data removal fails");
            }
            finally { if (busy != null) busy.Dispose(); }
            Console.WriteLine("Checking cleanup and retry");
            string digest = deploy.Remove(true);
            Seed(paths.Data, "settings.json");
            Refuses(() => deploy.CheckRemoved(true), "late write after uninstall");
            Check(digest == deploy.Remove(true) && digest == Guard.Hash(paths.Uninstaller), "idempotent retry");
            Check(!known.Any(File.Exists) && !File.Exists(paths.Shortcut) && !File.Exists(embedded) &&
                !File.Exists(paths.Executable) && !user.Login && user.Targets.SequenceEqual(
                    new[] { foreign, "iGo/legacy/other" }), "full cleanup");
            Check(keep.All(p => File.ReadAllText(p) == "synthetic fixture"), "protected files changed");
            Check(Directory.GetFiles(paths.Install).Length == 2, "unexpected install residue");

            var linked = new Layout(Path.Combine(root, "links"), Path.Combine(root, "menu2"));
            var linkedDeployment = new Deployment(linked, new FixtureEntries());
            linkedDeployment.Install(lite, "linked", false);
            Refuses(() => linkedDeployment.Remove(true), "must not follow cache junction");
            Check(File.ReadAllText(Path.Combine(root, "outside", "files.bin")) == "protected", "junction target changed");
            Console.WriteLine("Isolated deployment checks passed: collision, install, rollback, update, downgrade, " +
                "preserve, reinstall, vault, locked file, full cleanup, retry and junction.");
        }
    }
}
