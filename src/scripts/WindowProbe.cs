// Windows-only helpers for Verify-Windows.ps1. All input targets a window
// belonging to a live Process object created by the test. No global input.
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading;

public static class WindowProbe
{
    const string Class = "iSpace.Resident.iSpace-rewrite";
    [StructLayout(LayoutKind.Sequential)] struct Rect { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] struct Monitor {
        public int Size; public Rect Bounds, Work; public int Flags;
    }
    // PROCESS_MEMORY_COUNTERS_EX2 in the x64 layout used by the M0 benchmarks.
    [StructLayout(LayoutKind.Sequential)] struct Counters {
        public uint Size, Faults;
        public ulong Peak, Working, P1, P2, P3, P4, P5, P6, Commit, Resident, Shared;
    }
    [DllImport("kernel32")] static extern bool K32GetProcessMemoryInfo(IntPtr handle, ref Counters data, uint length);
    public static ulong? PrivateWorkingSet(Process p) {
        var data = new Counters { Size = (uint)Marshal.SizeOf<Counters>() };
        if (!K32GetProcessMemoryInfo(p.Handle, ref data, data.Size) || data.Size < 96 || data.Resident == 0)
            return null;
        return data.Resident;
    }
    public const int SingleHeight = 60, ExpandedHeight = 426;
    // Sample the left stroke and red dot of the bare G, clear of both edges.
    public static bool Logo(Func<int,int,int> pixel) =>
        (pixel(21,30) == 0x232321 || pixel(21,30) == 0xf5fafb) && pixel(40,40) == 0x2b55ff;
    public static bool Selected(int bgr, bool dark) {
        // Selection is alpha-blended. Allow one rounding step per channel.
        int expected = dark ? 0x46423e : 0xedeae6;
        for (int shift = 0; shift <= 16; shift += 8)
            if (Math.Abs(((bgr >> shift) & 255) - ((expected >> shift) & 255)) > 1) return false;
        return true;
    }
    public sealed class Panel {
        public IntPtr Handle;
        public int Left, Top, Width, Height, Dpi, Space;
        public int Px(int dip) => (int)Math.Round(dip * Dpi / 96.0, MidpointRounding.AwayFromZero);
        public bool Fits(int dip) => Math.Abs(Height - Math.Min(Px(dip), Space)) <= 2;
        bool WidthMatches => Dpi > 0 && Math.Abs(Width - Px(640)) <= 2;
        public bool Expanded => WidthMatches && Fits(ExpandedHeight);
        public bool Single => WidthMatches && Fits(SingleHeight);
    }

    [DllImport("user32", CharSet=CharSet.Unicode)] static extern IntPtr FindWindowW(string cls, string title);
    [DllImport("user32", CharSet=CharSet.Unicode)] static extern IntPtr FindWindowExW(IntPtr parent, IntPtr after, string cls, string title);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr w, out uint pid);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr w);
    [DllImport("user32")] static extern int GetWindowLongW(IntPtr w, int index);
    [DllImport("dwmapi")] static extern int DwmGetWindowAttribute(IntPtr w, int attr, out int value, int size);
    [DllImport("user32")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32")] static extern bool GetWindowRect(IntPtr w, out Rect rect);
    [DllImport("user32")] static extern bool GetClientRect(IntPtr w, out Rect rect);
    [DllImport("user32")] static extern uint GetDpiForWindow(IntPtr w);
    [DllImport("user32")] static extern IntPtr MonitorFromWindow(IntPtr w, int flags);
    [DllImport("user32")] static extern bool GetMonitorInfoW(IntPtr m, ref Monitor monitor);
    [DllImport("user32")] static extern bool RegisterHotKey(IntPtr w, int id, uint modifiers, uint key);
    [DllImport("user32")] static extern bool UnregisterHotKey(IntPtr w, int id);
    [DllImport("user32")] static extern bool PostMessageW(IntPtr w, int msg, IntPtr wp, IntPtr lp);
    [DllImport("user32", CharSet=CharSet.Unicode)]
    static extern IntPtr SendMessageTimeoutW(IntPtr w, uint msg, UIntPtr wp,
        [Out] System.Text.StringBuilder text, uint flags, uint timeout, out UIntPtr result);
    [DllImport("user32")] static extern int MapVirtualKeyW(int key, int type);
    [DllImport("user32")] static extern short GetAsyncKeyState(int key);
    [DllImport("user32")] static extern IntPtr GetDC(IntPtr w);
    [DllImport("user32")] static extern int ReleaseDC(IntPtr w, IntPtr dc);
    [DllImport("gdi32")] static extern bool BitBlt(IntPtr dst, int x, int y, int width,
        int height, IntPtr src, int sx, int sy, int op);
    [DllImport("gdi32")] static extern int GetPixel(IntPtr dc, int x, int y);
    [DllImport("user32")] static extern int GetWindowRgn(IntPtr w, IntPtr region);
    [DllImport("gdi32")] static extern IntPtr CreateRectRgn(int l, int t, int r, int b);
    [DllImport("gdi32")] static extern bool PtInRegion(IntPtr region, int x, int y);
    [DllImport("gdi32")] static extern bool DeleteObject(IntPtr region);
    [DllImport("gdi32")] static extern int SelectClipRgn(IntPtr dc, IntPtr region);
    [DllImport("gdi32")] static extern int SaveDC(IntPtr dc);
    [DllImport("gdi32")] static extern bool RestoreDC(IntPtr dc, int state);

    static bool Owned(Process p, IntPtr w) =>
        w != IntPtr.Zero && !p.HasExited && GetWindowThreadProcessId(w, out uint owner) != 0 && owner == p.Id;

    public static bool ProfileProtected() {
        var user = System.Security.Principal.WindowsIdentity.GetCurrent().User;
        var data = new byte[user.BinaryLength];
        user.GetBinaryForm(data,0);
        string name = @"Global\" + Class + "." + BitConverter.ToString(data).Replace("-", "");
        System.Threading.Mutex lease;
        if (!System.Threading.Mutex.TryOpenExisting(name,out lease)) return false;
        lease.Dispose();
        return true;
    }
    public static bool Busy() {
        // The mutex also covers startup before the resident HWND is created.
        if (FindWindowW(Class, null) != IntPtr.Zero) return true;
        if (!Mutex.TryOpenExisting(@"Local\" + Class, out Mutex mutex)) return false;
        mutex.Dispose();
        return true;
    }
    public static bool Resident(Process p) => Owned(p, FindWindowW(Class, null));
    public static bool DismissOtherDirectoryError(Process p) {
        var dialog = IntPtr.Zero;
        while ((dialog = FindWindowExW(IntPtr.Zero, dialog, "#32770", "iGo")) != IntPtr.Zero) {
            if (!Owned(p, dialog) || !IsWindowVisible(dialog)) continue;
            var control = IntPtr.Zero;
            while ((control = FindWindowExW(dialog, control, "Static", null)) != IntPtr.Zero) {
                if (!Owned(p, control)) continue;
                var message = new System.Text.StringBuilder(256);
                if (SendMessageTimeoutW(control, 0x000D, (UIntPtr)256, message, 2, 250, out _) == IntPtr.Zero)
                    continue;
                if (message.ToString() == "另一个目录的 iGo 正在运行，请先用 Ctrl+Q 退出，再启动此版本"
                    && Owned(p, dialog))
                    return PostMessageW(dialog, 0x0010, IntPtr.Zero, IntPtr.Zero);
            }
        }
        return false;
    }
    public static bool ShortcutFree() {
        // Probe and release on this same thread. Never synthesize a hotkey.
        if (!RegisterHotKey(IntPtr.Zero, 0x4c3b, 0x4006, 32)) return false;
        if (!UnregisterHotKey(IntPtr.Zero, 0x4c3b)) throw new Exception("Cannot release hotkey probe");
        return true;
    }

    public static Panel Visible(Process p) {
        IntPtr w = IntPtr.Zero;
        while ((w = FindWindowExW(IntPtr.Zero, w, null, "iGo")) != IntPtr.Zero) {
            if (!Owned(p, w) || !IsWindowVisible(w)) continue;
            IntPtr old = SetThreadDpiAwarenessContext((IntPtr)(-4));
            try {
                var m = new Monitor { Size = Marshal.SizeOf<Monitor>() };
                if (!GetWindowRect(w, out Rect rect) || !GetClientRect(w, out Rect client)
                    || !GetMonitorInfoW(MonitorFromWindow(w, 2), ref m)) continue;
                var panel = new Panel { Handle = w, Left = rect.Left, Top = rect.Top,
                    Width = client.Right, Height = client.Bottom, Dpi = (int)GetDpiForWindow(w) };
                panel.Space = Math.Max(1, m.Work.Bottom - rect.Top - 4);
                return panel;
            } finally {
                if (old != IntPtr.Zero) SetThreadDpiAwarenessContext(old);
            }
        }
        return null;
    }

    static void Check(Process p, Panel panel) {
        if (panel == null || !Owned(p, panel.Handle) || !IsWindowVisible(panel.Handle))
            throw new Exception("Test panel no longer belongs to the test process");
    }
    static IntPtr EmptyRegion() {
        var region = CreateRectRgn(0, 0, 0, 0);
        if (region == IntPtr.Zero) throw new Exception("Cannot allocate window region probe");
        return region;
    }
    // Verify the HWND even on a first run with no height change. The DC
    // captured below does not include the compositor's antialiasing.
    public static string Frame(Process p, Panel panel) {
        Check(p, panel);
        if ((GetWindowLongW(panel.Handle, -16) & 0x00c40000) != 0)
            throw new Exception("Unexpected caption or resize frame");
        var region = EmptyRegion();
        try {
            if (GetWindowRgn(panel.Handle, region) == 3) return "region"; // COMPLEXREGION
        } finally { DeleteObject(region); }
        if (DwmGetWindowAttribute(panel.Handle, 33, out int pref, sizeof(int)) < 0)
            return "legacy";
        return pref == 2 ? "round" : "default";
    }

    // Compare physical pixel centres with V2's logical radii, independently
    // of the scanline algorithm used by the desktop host. Edges are exclusive.
    static void CheckCorners(IntPtr region, int left, int top, int right, int bottom,
                             double radius, bool flatBottom) {
        int extent = (int)Math.Ceiling(radius);
        for (int y = 0; y <= extent; y++) {
            double dy = Math.Max(0, radius - y - 0.5);
            for (int x = 0; x <= extent; x++) {
                double dx = Math.Max(0, radius - x - 0.5);
                bool inside = dx * dx + dy * dy <= radius * radius;
                for (int corner = 0; corner < 4; corner++) {
                    int px = (corner & 1) == 0 ? left + x : right - 1 - x;
                    int py = corner < 2 ? top + y : bottom - 1 - y;
                    bool expected = inside || (flatBottom && corner >= 2);
                    if (PtInRegion(region, px, py) != expected)
                        throw new Exception($"Incorrect window corner at ({px},{py}), radius {radius}, expected inside={expected}");
                }
            }
        }
    }

    // Only use the actual window region for BitBlt. A compositor preference
    // alone is not evidence of a particular radius or a valid capture mask.
    public static void CaptureRounded(Process p, Panel panel, IntPtr dest, string shape) {
        Check(p, panel);
        bool tab = shape == "A", floating = shape == "B";
        if (!tab && !floating && shape != "main" && shape != "reminder")
            throw new ArgumentException("Unknown V2 window shape", nameof(shape));
        var region = EmptyRegion();
        IntPtr old = SetThreadDpiAwarenessContext((IntPtr)(-4));
        try {
            if (GetWindowRgn(panel.Handle, region) != 3)
                throw new Exception($"Missing shaped region for {shape}");
            double scale = panel.Dpi / 96.0;
            int inset = panel.Px(tab ? 40 : floating ? 48 : 0);
            CheckCorners(region, 0, inset, panel.Width, panel.Height,
                         (shape == "reminder" ? 14 : 20) * scale, false);
            if (tab || floating) {
                int left = panel.Px(tab ? 16 : 140);
                int right = panel.Px(tab ? 376 : 500);
                int height = panel.Px(40);
                CheckCorners(region, left, 0, right, height, (tab ? 10 : 11) * scale, tab);
                for (int x = 0; x < panel.Width; x++) {
                    if (PtInRegion(region, x, height / 2) != (x >= left && x < right))
                        throw new Exception($"Incorrect pin width at x={x}");
                    if (floating && PtInRegion(region, x, (inset + height) / 2))
                        throw new Exception($"Pin gap is not transparent at x={x}");
                }
            }
            int state = SaveDC(dest);
            if (state == 0) throw new Exception("Cannot save capture DC");
            try {
                if (SelectClipRgn(dest, region) <= 1) throw new Exception("Cannot clip capture DC");
                Capture(p, panel, dest);
            } finally { RestoreDC(dest, state); }
        } finally {
            if (old != IntPtr.Zero) SetThreadDpiAwarenessContext(old);
            DeleteObject(region);
        }
    }
    // The clear button sits beside the player, or at the right edge without it.
    // Locate the divider at both ends, outside text, glyphs and hover effects.
    public static int ClearCenter(Panel panel, Func<int,int,int> pixel) {
        int paper = pixel(panel.Px(348),panel.Px(14));
        foreach (int divider in new[] { 385, 584 }) {
            for (int x = panel.Px(divider)-1; x <= panel.Px(divider)+1; x++) {
                int line = pixel(x,panel.Px(15));
                if (line >= 0 && line != paper && line == pixel(x,panel.Px(45)))
                    return divider - 8 - 14;
            }
        }
        return 612;
    }
    // A direct query has no toolbar. After an explicit mode change, app
    // results stay beneath a toolbar even when the query is cleared.
    public static bool Matches(Process p, Panel panel, string state) {
        Check(p, panel);
        if (state == "home" ? !panel.Single : !panel.Expanded || panel.Height <= panel.Px(121)) return false;
        IntPtr old = SetThreadDpiAwarenessContext((IntPtr)(-4));
        var dc = GetDC(panel.Handle);
        try {
            if (dc == IntPtr.Zero) return false;
            int Pixel(int x, int y) => GetPixel(dc, panel.Px(x), panel.Px(y));
            int paper = Pixel(348,14);
            if (state == "home") return Logo(Pixel);
            // Centered 492x296 settings sheet. Check both the switch and save
            // button before directing input at any part of the sheet.
            if (state == "pinyin-on" || state == "pinyin-off") {
                int top = (int)Math.Round(panel.Height * 48.0 / panel.Dpi) - 148;
                return top >= 0 && Pixel(490,top+268) == 0xe48221
                    && Pixel(407,top+268) == 0xf5f3f1
                    && Pixel(520,top+70) == (state == "pinyin-on" ? 0xe48221 : 0xffffff);
            }
            if (paper != 0xf8f6f4 && paper != 0x2d2924) return false;
            bool dark = paper == 0x2d2924;
            int selected = dark ? 0x5f3d19 : 0xfff5e7;
            bool AppsActive(int y) => Pixel(484,y) == (dark ? 0x4e4039 : 0xffffff)
                && Pixel(511,y) == (dark ? 0x3f3a34 : 0xf2ede8);
            int bottom = (int)Math.Round(panel.Height * 96.0 / panel.Dpi) - 18;
            switch (state) {
                case "prompt": return Pixel(15,121) == paper && Pixel(23,121) == selected;
                case "selected": return Selected(Pixel(15,121),dark);
                case "first": return Selected(Pixel(15,89),dark);
                case "appearance": return Pixel(131,161) == (dark ? 0x221e1a : 0xffffff)
                    && Pixel(109,161) == selected;
                case "mode-settings": return !dark && Pixel(131,237) == 0xffffff
                    && Pixel(109,237) == selected && Pixel(525,119) == 0xe48221;
                case "settings":
                    return Pixel(131,121) == (dark ? 0x221e1a : 0xffffff) &&
                        (Pixel(109,121) == selected ||
                        (panel.Height > panel.Px(161) && Pixel(109,161) == selected));
                case "browse":
                case "results":
                    if (!AppsActive(73) && !AppsActive(bottom)) return false;
                    goto case "blank";
                case "direct":
                    if (AppsActive(73) || AppsActive(bottom)) return false;
                    goto case "edited";
                case "blank":
                case "edited":
                    // The clear glyph is only present with committed input.
                    // Check the intersection of its strokes, not the button hover.
                    int center = ClearCenter(panel,(x,y) => GetPixel(dc,x,y));
                    int ink = 0;
                    for (int y=panel.Px(27); y<=panel.Px(33); ++y)
                        for (int x=panel.Px(center-3); x<=panel.Px(center+3); ++x) {
                            int pixel = GetPixel(dc,x,y);
                            if (pixel < 0) return false;
                            int red = pixel & 255;
                            if (dark ? red > 75 : red < 200) ink++;
                        }
                    return (ink > 3) == (state == "results" || state == "direct" || state == "edited");
                default: throw new ArgumentException("Unsupported panel state");
            }
        } finally {
            if (dc != IntPtr.Zero) ReleaseDC(panel.Handle, dc);
            if (old != IntPtr.Zero) SetThreadDpiAwarenessContext(old);
        }
    }
    public static bool SelectedResult(Process p, Panel panel) => Matches(p, panel, "first");

    [StructLayout(LayoutKind.Sequential)] struct GuiThread {
        public int size, flags;
        public IntPtr active, focus, capture, menu, moving, caret;
        public Rect box;
    }
    [DllImport("user32")] static extern bool GetGUIThreadInfo(uint thread, ref GuiThread info);
    [DllImport("user32")] static extern bool IsChild(IntPtr parent, IntPtr child);
    [DllImport("user32", CharSet=CharSet.Unicode)]
    static extern int GetClassNameW(IntPtr w, System.Text.StringBuilder name, int count);
    static IntPtr NoteEditor(Process p, Panel panel) {
        Check(p, panel);
        var info = new GuiThread { size = Marshal.SizeOf<GuiThread>() };
        var name = new System.Text.StringBuilder(64);
        uint thread = GetWindowThreadProcessId(panel.Handle, out _);
        if (thread == 0 || !GetGUIThreadInfo(thread, ref info) || info.active != panel.Handle ||
            !Owned(p,info.focus) || !IsChild(panel.Handle,info.focus) || !IsWindowVisible(info.focus) ||
            GetClassNameW(info.focus,name,name.Capacity) <= 0 ||
            !name.ToString().Equals("RICHEDIT50W",StringComparison.OrdinalIgnoreCase)) return IntPtr.Zero;
        return info.focus;
    }
    public static bool NoteFocused(Process p, Panel panel) => NoteEditor(p, panel) != IntPtr.Zero;
    // A parent-directed Tab would bypass the native editor's forwarding path.
    public static void NoteTab(Process p, Panel panel) {
        var editor = NoteEditor(p, panel);
        if (editor == IntPtr.Zero) throw new Exception("Missing owned, focused note editor");
        foreach (int modifier in new[] { 16, 17, 18, 91, 92 })
            if (GetAsyncKeyState(modifier) < 0) throw new Exception("Release modifiers before testing");
        int code = (MapVirtualKeyW(9,0) << 16) | 1;
        if (!PostMessageW(editor,0x100,(IntPtr)9,(IntPtr)code) ||
            !Owned(p,editor) || !IsChild(panel.Handle,editor) ||
            !PostMessageW(editor,0x101,(IntPtr)9,(IntPtr)(code | unchecked((int)0xc0000000))))
            throw new Exception("Tab to note editor failed");
    }
    static void Post(Process p, Panel panel, int msg, int wp, int lp) {
        Check(p, panel);
        if (!PostMessageW(panel.Handle, msg, (IntPtr)wp, (IntPtr)lp))
            throw new Exception("Directed message failed");
    }
    public static void Close(Process p, Panel panel) => Post(p, panel, 0x10, 0, 0);
    public static void Wake(Process p) {
        var w = FindWindowW(Class, null);
        if (!Owned(p, w) || !PostMessageW(w, 0x8001, IntPtr.Zero, IntPtr.Zero))
            throw new Exception("Missing owned resident window");
    }
    public static void Key(Process p, Panel panel, int vk) {
        if (vk != 0x70 && vk != 0x1b && vk != 0x56 && vk != 8 && vk != 0x27 && vk != 0x28)
            throw new ArgumentException("Only F1, Esc, V, Backspace, Right and Down are allowed");
        foreach (int modifier in new[] { 16, 17, 18, 91, 92 })
            if (GetAsyncKeyState(modifier) < 0) throw new Exception("Release keyboard modifiers before testing");
        int code = (MapVirtualKeyW(vk, 0) << 16) | 1;
        if (vk == 0x27 || vk == 0x28) code |= 1 << 24; // Dedicated arrow, not the numeric keypad.
        Post(p, panel, 0x100, vk, code);
        Post(p, panel, 0x101, vk, unchecked((int)0xc0000000) | code);
    }

    // Client DC only. Do not capture the desktop, neighbouring windows or tray.
    public static void Capture(Process p, Panel panel, IntPtr dest) {
        Check(p, panel);
        IntPtr old = SetThreadDpiAwarenessContext((IntPtr)(-4));
        IntPtr dc = GetDC(panel.Handle);
        try {
            if (dc == IntPtr.Zero || !BitBlt(dest, 0, 0, panel.Width, panel.Height, dc, 0, 0, 0x00cc0020))
                throw new Exception("Cannot capture the test panel");
        } finally {
            if (dc != IntPtr.Zero) ReleaseDC(panel.Handle, dc);
            if (old != IntPtr.Zero) SetThreadDpiAwarenessContext(old);
        }
    }

    // Confirm the selected sidebar tab before opening app details or choosing
    // the dark segment. Never click the first row on the general page.
    public static void ToggleFirstSetting(Process p, Panel panel, bool searchTab) {
        Check(p, panel);
        var current = Visible(p);
        int tabY = searchTab ? 237 : 161;
        if (current == null || current.Handle != panel.Handle || !current.Expanded
            || current.Height < current.Px(tabY + 12))
            throw new Exception("Settings geometry changed");
        IntPtr old = SetThreadDpiAwarenessContext((IntPtr)(-4));
        IntPtr dc = GetDC(current.Handle);
        try {
            if (dc == IntPtr.Zero ||
                GetPixel(dc, current.Px(109), current.Px(tabY)) != 0xfff5e7 ||
                GetPixel(dc, current.Px(131), current.Px(tabY)) != 0xffffff ||
                (searchTab && GetPixel(dc,current.Px(525),current.Px(119)) != 0xe48221))
                throw new Exception("Settings tab not confirmed; click refused");
        } finally {
            if (dc != IntPtr.Zero) ReleaseDC(current.Handle, dc);
            if (old != IntPtr.Zero) SetThreadDpiAwarenessContext(old);
        }
        ClickSetting(p,current,580,121);
    }
    public static void DisablePinyin(Process p, Panel panel, bool save) {
        if (!Matches(p,panel,save ? "pinyin-off" : "pinyin-on"))
            throw new Exception("Pinyin detail sheet not confirmed; click refused");
        int top = (int)Math.Round(panel.Height * 48.0 / panel.Dpi) - 148;
        ClickSetting(p,panel,save ? 490 : 520,top + (save ? 268 : 70));
    }
    static void ClickSetting(Process p, Panel current, int x, int y) {
        int point = current.Px(x) | (current.Px(y) << 16);
        Post(p, current, 0x200, 0, point);
        Post(p, current, 0x201, 1, point);
        Post(p, current, 0x202, 0, point);
    }
}
