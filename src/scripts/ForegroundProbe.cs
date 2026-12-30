// Only F24 is submitted to the system input queue. Escape, V and Backspace
// are directed to a verified HWND of the dedicated Rust integration test.
using System;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;

public static class DesktopForegroundProbe {
    [StructLayout(LayoutKind.Sequential)] struct Rect { public int left, top, right, bottom; }
    [StructLayout(LayoutKind.Sequential)] struct Info {
        public int size, flags;
        public IntPtr active, focus, capture, menu, moving, caret;
        public Rect box;
    }
    [StructLayout(LayoutKind.Sequential)] struct Message {
        public IntPtr window;
        public uint message;
        public IntPtr wparam, lparam;
        public uint time;
        public int x, y;
        public uint reserved;
    }
    [StructLayout(LayoutKind.Sequential)] struct Keyboard {
        public ushort vk, scan;
        public uint flags, time;
        public UIntPtr extra;
    }
    [StructLayout(LayoutKind.Sequential)] struct Mouse {
        public int x,y;
        public uint data, flags, time;
        public UIntPtr extra;
    }
    [StructLayout(LayoutKind.Explicit)] struct Payload {
        [FieldOffset(0)] public Keyboard keyboard;
        [FieldOffset(0)] public Mouse mouse;
    }
    [StructLayout(LayoutKind.Sequential)] struct Input {
        public uint type;
        public Payload payload;
    }
    [DllImport("user32")] static extern uint SendInput(uint count, [In] Input[] inputs, int size);
    [DllImport("user32")] static extern short GetAsyncKeyState(int vk);
    [DllImport("kernel32")] static extern uint GetCurrentThreadId();
    [DllImport("kernel32")] static extern uint GetCurrentProcessId();
    [DllImport("user32")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr value);
    [DllImport("user32", CharSet=CharSet.Unicode)] static extern IntPtr CreateWindowExW(
        int ex, string cls, string title, uint style, int x, int y, int width, int height,
        IntPtr parent, IntPtr menu, IntPtr instance, IntPtr args);
    [DllImport("user32")] static extern bool DestroyWindow(IntPtr w);
    [DllImport("user32")] static extern bool ShowWindow(IntPtr w, int command);
    [DllImport("user32")] static extern bool SetForegroundWindow(IntPtr w);
    [DllImport("user32")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32")] static extern bool GetGUIThreadInfo(uint thread, ref Info info);
    [DllImport("user32")] static extern bool PeekMessageW(out Message msg, IntPtr w, uint first, uint last, uint remove);
    [DllImport("user32")] static extern IntPtr DispatchMessageW(ref Message msg);
    [DllImport("user32")] static extern bool PostMessageW(IntPtr w, int m, IntPtr key, IntPtr l);
    [DllImport("user32")] static extern bool GetClientRect(IntPtr w, out Rect r);
    [StructLayout(LayoutKind.Sequential)] struct Point { public int x, y; }
    [DllImport("user32")] static extern bool ClientToScreen(IntPtr w, ref Point point);
    [DllImport("user32")] static extern IntPtr WindowFromPoint(Point point);
    [DllImport("user32")] static extern bool IsIconic(IntPtr w);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr w,out uint pid);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr w);
    [DllImport("user32")] static extern uint MapVirtualKeyW(uint key,uint type);
    [DllImport("user32",CharSet=CharSet.Unicode)] static extern IntPtr FindWindowExW(IntPtr parent,IntPtr after,string cls,string title);
    [DllImport("user32")] static extern IntPtr GetDC(IntPtr w);
    [DllImport("user32")] static extern int ReleaseDC(IntPtr w,IntPtr dc);
    [DllImport("gdi32")] static extern uint GetPixel(IntPtr dc,int x,int y);
    [DllImport("winmm")] static extern int timeBeginPeriod(int ms);
    [DllImport("winmm")] static extern int timeEndPeriod(int ms);
    static readonly IntPtr Zero = IntPtr.Zero;

    static void Pump() {
        while (PeekMessageW(out Message msg,Zero,0,0,1)) DispatchMessageW(ref msg);
        Thread.Sleep(1);
    }

    static bool Wait(Func<bool> ready, int maxMs) {
        var watch = Stopwatch.StartNew();
        do {
            Pump();
            if (ready()) return true;
        } while (watch.ElapsedMilliseconds < maxMs);
        return false;
    }

    const string Class = "iSpace.Resident.iGo-test-foreground";
    const int Escape = 0x1b, Backspace = 8, V = 0x56, F24 = 0x87;

    static void Require(bool ok, string reason) {
        if (!ok) throw new InvalidOperationException(reason);
    }

    static bool Owns(Process child, IntPtr w) =>
        w != Zero && !child.HasExited && GetWindowThreadProcessId(w, out uint pid) != 0 && pid == child.Id;

    static IntPtr Resident() => FindWindowExW(Zero, Zero, Class, null);

    static IntPtr Panel(Process child) {
        var w = Zero;
        while ((w = FindWindowExW(Zero, w, null, "iGo")) != Zero) {
            if (Owns(child, w)) return w;
        }
        return Zero;
    }

    static bool HostReady(IntPtr host) =>
        IsWindowVisible(host) && !IsIconic(host) &&
        GetWindowThreadProcessId(host, out uint pid) == GetCurrentThreadId() &&
        pid == GetCurrentProcessId() && GetForegroundWindow() == host;

    static bool Focused(IntPtr w) {
        var info = new Info { size = Marshal.SizeOf<Info>() };
        return GetForegroundWindow() == w && GetGUIThreadInfo(0, ref info)
            && info.active == w && info.focus == w;
    }

    static void CheckKeys() {
        foreach (int vk in new[]{0x10,0x11,0x12,0x5b,0x5c,0xa0,0xa1,0xa2,0xa3,0xa4,0xa5,
                                 Escape, Backspace, V, F24, 1, 2, 4}) {
            Require(GetAsyncKeyState(vk) >= 0, "key_held");
        }
    }

    static void Directed(Process child, IntPtr w, int vk) {
        Require(vk == Escape || vk == V || vk == Backspace, "unexpected_key");
        CheckKeys();
        int code = ((int)MapVirtualKeyW((uint)vk, 0) << 16) | 1;
        Require(Owns(child, w) && IsWindowVisible(w) && !IsIconic(w) &&
                (vk == Escape || Focused(w)), "focus_lost");
        Require(PostMessageW(w, 0x100, (IntPtr)vk, (IntPtr)code) && Owns(child, w) &&
                PostMessageW(w, 0x101, (IntPtr)vk, (IntPtr)(unchecked((int)0xc0000000) | code)),
                "message_failed");
    }

    static void Dispatch(Process child, IntPtr listener, IntPtr host, IntPtr w, Stopwatch clock) {
        Input Key(uint flags) => new Input { type = 1, payload = new Payload {
            keyboard = new Keyboard { vk = F24, flags = flags } } };
        var pair = new[]{Key(0), Key(2)};
        int size = Marshal.SizeOf<Input>();
        Require(size == 40, "input_layout");
        // READY certifies successful registration. It is valid only for the
        // lifetime of the original resident HWND in this specific child.
        Require(Resident() == listener && Owns(child, listener) && !IsWindowVisible(listener)
                && Panel(child) == w && Owns(child, w) && !IsWindowVisible(w), "listener_lost");
        CheckKeys();
        Require(Owns(child, listener) && !IsWindowVisible(w) && HostReady(host), "host_lost");
        clock.Restart();
        // Never retry a partial call or synthesize an additional key.
        Require(SendInput(2, pair, size) == 2, "input_failed");
    }

    static double Height(IntPtr w) {
        if (!GetClientRect(w, out Rect r) || r.right <= 0) return -1;
        return r.bottom * 640.0 / r.right;
    }

    // Early GetDC(w) reads during show can retain the pre-paint background.
    // Sample only points still owned by this window. Typing directly into
    // the single search bar expands results without a toolbar.
    static bool Painted(Process child, WindowProbe.Panel frame, bool home, bool chinese = false) {
        var w = frame.Handle;
        var expectedHeight = frame.Px(home ? WindowProbe.SingleHeight : WindowProbe.ExpandedHeight);
        if (!Owns(child, w) || !IsWindowVisible(w) || !GetClientRect(w, out Rect r)
            || r.right != frame.Width || Math.Abs(r.bottom - Math.Min(frame.Space,expectedHeight)) > 2) return false;
        var dc = GetDC(Zero);
        if (dc == Zero) return false;
        int Pixel(int x, int y) {
            var point = new Point { x = frame.Px(x), y = frame.Px(y) };
            if (point.y >= r.bottom || !ClientToScreen(w, ref point) || WindowFromPoint(point) != w) return -1;
            int color = unchecked((int)GetPixel(dc,point.x,point.y));
            return WindowFromPoint(point) == w ? color : -1;
        }
        try {
            if (home) return Pixel(348,14) == 0xf8f6f4 && WindowProbe.Logo(Pixel);
            if (!WindowProbe.Selected(Pixel(15,89),false)) return false;
            // Icons are disabled in this fixture. A second placeholder is
            // visible for V, while the committed Chinese query has one hit.
            return frame.Px(135) >= r.bottom || Pixel(23,135) == (chinese ? 0xf8f6f4 : 0xffffff);
        } finally { ReleaseDC(Zero, dc); }
    }

    static string Ms(double n) => n < 0 ? "" : n.ToString("F3", CultureInfo.InvariantCulture);

    // Test one already-committed Han character, not an IME candidate selection.
    static void Committed(Process child, IntPtr listener, IntPtr w) {
        CheckKeys();
        Require(Owns(child,w) && Focused(w) && IsWindowVisible(w), "focus_lost");
        Require(listener == Resident() && Owns(child,listener) &&
                PostMessageW(listener,0x8000+24,Zero,Zero),
                "committed_input_failed");
    }

    static void Trial(Process child, IntPtr listener, IntPtr host, WindowProbe.Panel frame, StreamWriter file, int round, bool chinese) {
        var w = frame.Handle;
        double visible = -1, shown = -1, focus = -1, query = -1, height = -1;
        bool ready = false, atPaint = false;
        string status = "interrupted";
        try {
            Require(Resident() == listener && Owns(child, listener) && Owns(child, w), "listener_lost");
            Require(GetForegroundWindow() == w || HostReady(host), "foreign_foreground");
            Directed(child, w, Escape);
            Require(Wait(() => !IsWindowVisible(w), 1200), "hide_timeout");
            // Let Windows restore the host naturally. No retries or focus grants.
            ready = Wait(() => HostReady(host), 400);
            Require(ready, "host_missing");
            Thread.Sleep(60);
            Pump();
            var clock = new Stopwatch();
            Dispatch(child, listener, host, w, clock);
            while (clock.ElapsedMilliseconds < 1500) {
                Pump();
                Require(Owns(child, listener) && Owns(child, w), "listener_lost");
                var current = GetForegroundWindow();
                Require(current == Zero || current == host || current == w, "foreign_foreground");
                if (!IsWindowVisible(w)) continue;
                if (visible < 0) visible = clock.Elapsed.TotalMilliseconds;
                if (focus < 0 && Focused(w)) focus = clock.Elapsed.TotalMilliseconds;
                if (shown < 0 && Painted(child, frame, true)) {
                    shown = clock.Elapsed.TotalMilliseconds;
                    atPaint = Focused(w);
                }
                if (shown >= 0 && focus >= 0) break;
            }
            Require(visible >= 0, "visible_timeout");
            Require(focus >= 0 && Focused(w), "focus_timeout");
            Require(shown >= 0, "paint_timeout");
            clock.Restart();
            if (chinese) Committed(child, listener, w); else Directed(child, w, V);
            Require(Wait(() => {
                Require(Owns(child, w) && Focused(w), "focus_lost");
                return Painted(child, frame, false, chinese);
            }, 1000), "query_timeout");
            query = clock.Elapsed.TotalMilliseconds;
            height = Height(w);
            Directed(child, w, Backspace);
            Require(Wait(() => {
                Require(Owns(child, w) && Focused(w), "focus_lost");
                return Painted(child, frame, true);
            }, 1000), "restore_timeout");
            status = atPaint ? "ok" : "late_focus";
        } catch (InvalidOperationException e) {
            if (System.Text.RegularExpressions.Regex.IsMatch(e.Message, "^[a-z_]+$")) status = e.Message;
            throw;
        } finally {
            bool owned = Owns(child, w) && IsWindowVisible(w);
            if (height < 0 && owned) height = Height(w);
            file.WriteLine($"{round},{(ready ? 1 : 0)},{Ms(visible)},{Ms(shown)},{Ms(focus)}," +
                $"{(atPaint ? 1 : 0)},{Ms(query)},{Ms(height)},{(owned && Focused(w) ? 1 : 0)},{status}");
        }
    }

    public static void Run(string exe, string profile, string output, int cycles, bool chinese) {
        Require(System.Text.RegularExpressions.Regex.IsMatch(Path.GetFileName(exe),
                @"^desktop-[0-9a-fA-F]{16}\.exe$") && !File.GetAttributes(exe).HasFlag(FileAttributes.ReparsePoint)
                && cycles > 0 && cycles <= 500, "invalid_harness");
        Require(Resident() == Zero, "harness_busy");
        var oldDpi = SetThreadDpiAwarenessContext(new IntPtr(-4));
        var host = Zero;
        Process child = null;
        bool timer = timeBeginPeriod(1) == 0;
        try {
            using var file = new StreamWriter(output) { AutoFlush = true };
            file.WriteLine("round,host_foreground,visible_ms,shown_ms,focus_ms,focused_at_paint," +
                           "query_ms,query_or_timeout_height_lp,end_focus,status");
            host = CreateWindowExW(0, chinese ? "EDIT" : "STATIC", "iGo foreground test", 0x00c00000,
                18, 18, 240, 84, Zero, Zero, Zero, Zero);
            Require(host != Zero, "host_creation_failed");
            ShowWindow(host, 5);
            SetForegroundWindow(host);
            Pump();
            var start = new ProcessStartInfo(exe, "--foreground-probe") {
                UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true,
                WorkingDirectory = Path.GetDirectoryName(output)
            };
            start.Environment["LOCALAPPDATA"] = profile;
            // The harness also creates its test Store under std::env::temp_dir().
            start.Environment["TMP"] = profile;
            start.Environment["TEMP"] = profile;
            child = Process.Start(start);
            Require(child != null, "launch_failed");
            var line = child.StandardOutput.ReadLineAsync();
            Require(Wait(() => line.IsCompleted || child.HasExited, 8000)
                && line.IsCompletedSuccessfully && line.Result == "READY" && !child.HasExited, "not_ready");
            var listener = Resident();
            Require(Owns(child, listener) && !IsWindowVisible(listener), "listener_missing");
            Require(Wait(() => IsWindowVisible(Panel(child)), 3000), "window_missing");
            var settle = Stopwatch.StartNew();
            while (settle.ElapsedMilliseconds < 1000) Pump();
            // Measure the work-area limit outside the timed activation path.
            var frame = WindowProbe.Visible(child);
            Require(frame != null && frame.Single, "wrong_panel_size");
            Require(Wait(() => Painted(child, frame, true), 2000), "home_missing");
            for (int i = 1; i <= cycles; ++i) Trial(child, listener, host, frame, file, i, chinese);
        } finally {
            try {
                if (child != null) {
                    using (child) {
                        var w = Panel(child);
                        if (Owns(child, w)) PostMessageW(w, 0x10, Zero, Zero);
                        if (!child.WaitForExit(2500) && !child.HasExited) {
                            child.Kill();
                            child.WaitForExit(1500);
                        }
                    }
                }
            } finally {
                if (host != Zero) DestroyWindow(host);
                if (timer) timeEndPeriod(1);
                if (oldDpi != Zero) SetThreadDpiAwarenessContext(oldDpi);
            }
        }
    }
}
