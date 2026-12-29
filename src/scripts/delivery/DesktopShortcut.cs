using System;
using System.IO;

namespace IGoDelivery
{
    // Keep the optional link separate from the required Start menu entry.
    // Only the current user's desktop determines where to look, never a
    // saved absolute path or a target read from a .lnk file.
    sealed class DesktopShortcut
    {
        readonly Layout paths;
        readonly IUserEntries entries;
        readonly string directory;

        public DesktopShortcut(Layout paths, IUserEntries entries, string desktopDirectory)
        {
            this.paths = paths;
            this.entries = entries;
            directory = desktopDirectory;
        }

        static bool Matches(string path, string digest)
        {
            return Guard.Present(path) && Guard.Hash(path) == digest;
        }

        public void Create()
        {
            try
            {
                var record = entries.Read();
                if (record == null || !Matches(paths.Executable, record.Files["iGo.exe"]))
                    throw new IOException("安装文件已变化，请重新运行安装程序。");
                if (!Guard.Folder(directory))
                {
                    Directory.CreateDirectory(directory);
                    Guard.Folder(directory);
                }
                string link = Path.Combine(directory, "iGo.lnk");
                if (Guard.Present(link))
                {
                    // Never claim an existing, user-created link on uninstall.
                    if (Guard.Hash(link) == entries.DesktopDigest || UserEntries.PointsTo(link, paths.Executable)) return;
                    throw new IOException("桌面已有其他同名快捷方式，请先重命名或移走原文件。");
                }

                // WScript.Save overwrites an existing file. Publish its output
                // with a no-replace move, including if a collision appears late.
                string draft = Path.Combine(directory, "igoTxn1-link-" + Guid.NewGuid().ToString("N") + ".lnk");
                entries.CreateShortcut(draft);
                if (!Guard.Present(draft)) throw new IOException("未找到新建的快捷方式。");
                string digest = Guard.Hash(draft);
                try
                {
                    File.Move(draft, link);
                    try { entries.DesktopDigest = digest; }
                    catch
                    {
                        if (Matches(link, digest)) File.Delete(link);
                        throw;
                    }
                }
                finally
                {
                    if (Matches(draft, digest)) File.Delete(draft);
                }
            }
            catch (Exception e)
            {
                throw new IOException("无法创建桌面快捷方式。" + e.Message, e);
            }
        }

        public void Remove()
        {
            try
            {
                string digest = entries.DesktopDigest;
                if (digest == null) return;
                string link = Path.Combine(directory, "iGo.lnk");
                if (Matches(link, digest))
                {
                    Guard.CheckRemoval(link);
                    if (Matches(link, digest)) File.Delete(link);
                }
                entries.DesktopDigest = null;
            }
            catch (Exception e)
            {
                throw new IOException("无法清理桌面快捷方式。" + e.Message, e);
            }
        }
    }
}
