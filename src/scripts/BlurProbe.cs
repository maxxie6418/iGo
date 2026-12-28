// Run synchronously, so the blank STATIC host and its message pump share an OS
// thread. Activation must leave the owned iGo window.
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading;

public static class BlurProbe {
    [StructLayout(LayoutKind.Sequential)] struct Message {
        public IntPtr window;
        public uint message;
        public IntPtr wparam, lparam;
        public uint time;
        public int x, y;
        public uint reserved;
    }
    [DllImport("user32", CharSet=CharSet.Unicode)] static extern IntPtr CreateWindowExW(
        int exStyle, string cls, string title, uint style, int x, int y, int width, int height,
        IntPtr parent, IntPtr menu, IntPtr instance, IntPtr args);
    [DllImport("user32")] static extern bool DestroyWindow(IntPtr w);
    [DllImport("user32")] static extern bool ShowWindow(IntPtr w, int command);
    [DllImport("user32")] static extern bool ShowWindowAsync(IntPtr w, int command);
    [DllImport("user32")] static extern bool IsIconic(IntPtr w);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr w);
    [DllImport("user32")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32")] static extern bool SetForegroundWindow(IntPtr w);
    [DllImport("user32")] static extern bool AllowSetForegroundWindow(uint pid);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr w, out uint pid);
    [DllImport("kernel32")] static extern uint GetCurrentThreadId();
    [DllImport("kernel32")] static extern uint GetCurrentProcessId();
    [DllImport("user32")] static extern bool PeekMessageW(out Message m, IntPtr w, uint first, uint last, uint remove);
    [DllImport("user32")] static extern IntPtr DispatchMessageW(ref Message m);
    [DllImport("user32")] static extern IntPtr GetDC(IntPtr w);
    [DllImport("user32")] static extern int ReleaseDC(IntPtr w, IntPtr dc);
    [DllImport("gdi32")] static extern int GetPixel(IntPtr dc, int x, int y);
    static readonly IntPtr Zero = IntPtr.Zero;

    static void Require(bool ok, string why) {
        if (!ok) throw new InvalidOperationException(why);
    }
    static bool OwnHost(IntPtr w) => w != Zero &&
        GetWindowThreadProcessId(w, out uint pid) == GetCurrentThreadId() && pid == GetCurrentProcessId();
    static bool OwnApp(Process app, IntPtr w) => w != Zero && !app.HasExited &&
        GetWindowThreadProcessId(w, out uint pid) != 0 && pid == app.Id;

    static void Pump(IntPtr host) {
        Require(OwnHost(host) && IsWindowVisible(host), "host_lost");
        while (PeekMessageW(out Message m, host, 0, 0, 1)) DispatchMessageW(ref m);
        Thread.Sleep(3);
    }

    static bool Settings(Process app, WindowProbe.Panel p) {
        if (!OwnApp(app, p.Handle) || !p.Expanded || p.Height <= p.Px(121)) return false;
        var dc = GetDC(p.Handle);
        if (dc == Zero) return false;
        try {
            return GetPixel(dc, p.Px(109), p.Px(121)) == 0xfff5e7 &&
                   GetPixel(dc, p.Px(131), p.Px(121)) == 0xfaf9f8;
        } finally { ReleaseDC(p.Handle, dc); }
    }

    static bool Search(Process app, WindowProbe.Panel p) =>
        !Settings(app, p) && WindowProbe.Matches(app, p, "direct");

    // Only sample the isolated process. Require a stable frame so a transient
    // empty window during recreation cannot pass as an expired search.
    static WindowProbe.Panel WaitFor(Process app, IntPtr host, string reason,
        Func<WindowProbe.Panel, bool> matches, int timeout = 3500, int settle = 140) {
        var clock = Stopwatch.StartNew();
        long since = -1;
        while (clock.ElapsedMilliseconds < timeout) {
            Pump(host);
            Require(!app.HasExited, "child_exited");
            var front = GetForegroundWindow();
            Require(front == Zero || front == host || OwnApp(app, front), "foreground_changed");
            var p = WindowProbe.Visible(app);
            if (p == null || p.Handle != front || IsIconic(p.Handle) || !WindowProbe.Resident(app)
                || !matches(p)) { since = -1; continue; }
            if (since < 0) since = clock.ElapsedMilliseconds;
            if (clock.ElapsedMilliseconds - since >= settle) return p;
        }
        throw new TimeoutException(reason);
    }

    static WindowProbe.Panel Prepare(Process app, IntPtr host, bool settings) {
        var home = WaitFor(app, host, "no_foreground_home", p => WindowProbe.Matches(app, p, "home"), 8000, 600);
        WindowProbe.Key(app, home, 0x56);
        var query = WaitFor(app, host, "missing_query", p => Search(app, p));
        if (!settings) return query;
        WindowProbe.Key(app, query, 0x70);
        return WaitFor(app, host, "missing_settings", p => Settings(app, p));
    }

    public sealed class Result {
        public double? HiddenMs { get; set; }
        public double ObservedMs { get; set; }
        public string Status { get; set; }
    }

    static Result Observe(Process app, IntPtr host, WindowProbe.Panel p, string scenario, bool minimize) {
        Require(OwnHost(host) && IsWindowVisible(host) && !IsIconic(host)
            && OwnApp(app, p.Handle) && !IsIconic(p.Handle) && GetForegroundWindow() == p.Handle,
            "foreground_changed_before_test");
        bool disabled = scenario == "disabled";
        bool expired = scenario == "expired" || scenario == "settings-expired";
        bool settings = scenario == "settings" || scenario == "settings-expired";
        var clock = Stopwatch.StartNew();
        if (minimize) {
            Require(ShowWindowAsync(p.Handle, 6), "minimize_request_failed"); // SW_MINIMIZE
        } else {
            // No simulated mouse, thread attachment, or implicit minimization
            // fallback. Denied foreground access is a separate test outcome.
            Require(SetForegroundWindow(host), "host_activation_denied");
        }
        while (GetForegroundWindow() == Zero || GetForegroundWindow() == p.Handle) {
            Pump(host);
            Require(clock.ElapsedMilliseconds < 800, "no_activation_change");
        }
        Require(GetForegroundWindow() == host, "unexpected_foreground");
        clock.Restart();
        bool minimized = false;
        double hidden = -1;
        do {
            Pump(host);
            Require(GetForegroundWindow() == host && WindowProbe.Resident(app), "lost_activation_change");
            bool visible = OwnApp(app, p.Handle) && IsWindowVisible(p.Handle);
            if (!visible) {
                Require(!disabled, "unexpected_hide");
                Require(WindowProbe.Visible(app) == null, "window_replaced");
                if (hidden < 0) hidden = clock.Elapsed.TotalMilliseconds;
            } else {
                Require(hidden < 0, "unexpected_reshow");
                minimized |= IsIconic(p.Handle);
            }
        } while (clock.ElapsedMilliseconds < 500);
        Require(minimized == minimize, "unexpected_minimize_state");
        var result = new Result();
        if (disabled) {
            result.ObservedMs = Math.Round(clock.Elapsed.TotalMilliseconds, 3);
            if (minimize) {
                Require(AllowSetForegroundWindow((uint)app.Id), "restore_permission_denied");
                Require(ShowWindowAsync(p.Handle, 9), "restore_request_failed"); // SW_RESTORE
                WaitFor(app, host, "view_changed_after_restore", q => q.Handle == p.Handle && Search(app, q));
            } else {
                var view = WindowProbe.Visible(app);
                Require(view != null && view.Handle == p.Handle && Search(app, view), "view_changed_on_blur");
            }
            result.Status = "kept_query";
            return result;
        }
        Require(hidden >= 0, "did_not_hide");
        result.HiddenMs = Math.Round(hidden, 3);
        int waitMs = expired ? 30500 : scenario == "near-deadline" ? 29000 : 0;
        while (clock.Elapsed.TotalMilliseconds - hidden < waitMs) {
            Thread.Sleep(50);
            Pump(host);
            Require(GetForegroundWindow() == host && WindowProbe.Resident(app)
                && WindowProbe.Visible(app) == null, "hidden_wait_interrupted");
        }
        result.ObservedMs = Math.Round(clock.Elapsed.TotalMilliseconds - hidden, 3);
        Require(expired || result.ObservedMs < 30000, "missed_resume_deadline");
        Require(AllowSetForegroundWindow((uint)app.Id), "wake_permission_denied");
        WindowProbe.Wake(app);
        // Wait for the first composited frame before sampling the client DC.
        // Early GetDC calls can pick up pixels from behind a re-shown HWND.
        var settle = Stopwatch.StartNew();
        while (settle.ElapsedMilliseconds < 220) Pump(host);
        if (expired || scenario == "default") {
            WaitFor(app, host, expired ? "expired_view_not_blank" : "default_view_not_blank",
                q => WindowProbe.Matches(app, q, "home"), 4000, 500);
            result.Status = expired ? "expired_to_home" : "cleared_to_home";
        } else {
            if (settings) {
                var restored = WaitFor(app, host, "settings_not_restored", q => Settings(app, q));
                WindowProbe.Key(app, restored, 0x1b);
            }
            var query = WaitFor(app, host, "query_not_restored", q => Search(app, q));
            WindowProbe.Key(app, query, 8);
            WaitFor(app, host, "restored_query_not_editable", q => WindowProbe.Matches(app, q, "home"));
            result.Status = settings ? "restored_settings_and_query" : "restored_query";
        }
        return result;
    }

    static void Stop(Process app, IntPtr host) {
        try {
            if (app.HasExited) return;
            var view = WindowProbe.Visible(app);
            if (view == null && OwnHost(host) && WindowProbe.Resident(app)) {
                WindowProbe.Wake(app);
                var wait = Stopwatch.StartNew();
                while (wait.ElapsedMilliseconds < 1500 && !app.HasExited && view == null) {
                    Pump(host);
                    view = WindowProbe.Visible(app);
                }
            }
            if (view != null) WindowProbe.Close(app, view);
            Require(app.WaitForExit(4000) && app.ExitCode == 0, "child_shutdown_failed");
        } finally {
            if (!app.HasExited) {
                app.Kill();
                app.WaitForExit(2000);
            }
        }
    }

    public static Result Run(string exe, string profile, string scenario, bool minimize) {
        Require(!WindowProbe.Busy(), "existing_instance");
        var host = CreateWindowExW(8, "STATIC", "iGo blur test", 0x00c00000,
            18, 18, 200, 70, Zero, Zero, Zero, Zero);
        Require(OwnHost(host), "host_creation_failed");
        try {
            ShowWindow(host, 5);
            SetForegroundWindow(host);
            Pump(host);
            Require(GetForegroundWindow() == host, "initial_host_activation_denied");
            // Reserve focus for just our own host while we are foreground.
            // Real user input can revoke this grant, in which case abort.
            if (!minimize) Require(AllowSetForegroundWindow(GetCurrentProcessId()), "host_grant_denied");
            var start = new ProcessStartInfo(exe) {
                WorkingDirectory = profile, UseShellExecute = false, CreateNoWindow = true
            };
            start.Environment["LOCALAPPDATA"] = profile;
            start.Environment["TMP"] = profile;
            start.Environment["TEMP"] = profile;
            Require(!WindowProbe.Busy(), "existing_instance");
            using var app = Process.Start(start);
            Require(app != null, "child_not_started");
            try {
                var p = Prepare(app, host, scenario == "settings" || scenario == "settings-expired");
                return Observe(app, host, p, scenario, minimize);
            } finally { Stop(app, host); }
        } finally {
            if (OwnHost(host)) DestroyWindow(host);
        }
    }
}
