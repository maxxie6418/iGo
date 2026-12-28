// Additional, tightly scoped input for Verify-Files.ps1. No global keyboard input.
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
public static class FileProbe {
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr w, out uint pid);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr w);
    [DllImport("user32")] static extern bool PostMessageW(IntPtr w,int msg,IntPtr wp,IntPtr lp);
    [DllImport("user32")] static extern short GetAsyncKeyState(int key);
    [DllImport("user32")] static extern int MapVirtualKeyW(int key,int mode);
    [DllImport("user32")] static extern IntPtr GetDC(IntPtr w);
    [DllImport("user32")] static extern int ReleaseDC(IntPtr w,IntPtr dc);
    [DllImport("gdi32")] static extern int GetPixel(IntPtr dc,int x,int y);
    [DllImport("user32")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);

    static void Check(Process child,IntPtr w) {
        if (child.HasExited || w == IntPtr.Zero || !IsWindowVisible(w) ||
            GetWindowThreadProcessId(w,out uint owner) == 0 || owner != child.Id)
            throw new Exception("Lost the visible test window");
    }
    public static void Key(Process child,IntPtr w,int key) {
        if (key != 9 && key != 0xbf && key != 0x28) throw new ArgumentException("Only Tab, Down and slash are supported");
        foreach (int mod in new[]{16,17,18,91,92})
            if (GetAsyncKeyState(mod) < 0) throw new Exception("Release modifiers before testing");
        int code = (MapVirtualKeyW(key,0) << 16) | 1;
        if (key==0x28) code |= 1<<24;
        for (int i=0;i<2;i++) {
            Check(child,w);
            if (!PostMessageW(w,0x100+i,(IntPtr)key,(IntPtr)code))
                throw new Exception("Directed key failed");
            code |= unchecked((int)0xc0000000);
        }
    }
    // Directed only to the current test panel. Neither target can open a result.
    public static void PreviewButton(Process child, IntPtr w, int dpi, bool settings) {
        Check(child,w);
        if (dpi <= 0) throw new Exception("Invalid DPI");
        Func<int,int> px = n => (int)Math.Round(n*dpi/96.0);
        if (settings) {
            if (Pixel(child,w,px(109),px(201))!=0xe7f5ff ||
                Pixel(child,w,px(555),px(121))!=0x228be6)
                throw new Exception("Scope tab not active");
        } else {
            int active = Pixel(child,w,px(484),px(73));
            int other = Pixel(child,w,px(457),px(73));
            if (!((active == 0xffffff && other == 0xf1f3f5) ||
                  (active == 0x404d61 && other == 0x2d313a)))
                throw new Exception("Not a file panel");
        }
        int point = px(settings?566:378) | (px(settings?167:76)<<16);
        foreach(int msg in new[]{0x200,0x201,0x202}) {
            Check(child,w);
            if(!PostMessageW(w,msg,(IntPtr)(msg==0x201?1:0),(IntPtr)point))
                throw new Exception("Preview click not delivered");
        }
    }

    // The fixture uses extension glyphs, not OS thumbnails. Sample opaque
    // colored parts of each badge/folder independently of the row highlight.
    public static bool Rows(Process child, IntPtr w, int dpi, int height, int count) {
        Check(child,w);
        int Px(int dip) => (dip*dpi+48)/96;
        for (int row=0; row<=count; ++row) {
            int y = Px(129 + row*46);
            if (y >= height) return row == count;
            bool icon = false;
            for (int x=24; x<=42; x+=3) {
                int rgb = Pixel(child,w,Px(x),y);
                if (rgb < 0) return false;
                if (rgb == 0x193d5f || rgb == 0xe7f5ff) continue;
                int r = rgb >> 16, g = (rgb >> 8) & 255, b = rgb & 255;
                if (Math.Max(r,Math.Max(g,b))-Math.Min(r,Math.Min(g,b)) > 32) {
                    icon = true;
                    break;
                }
            }
            if (icon != (row < count)) return false;
        }
        return true;
    }

    // Return RGB, not Windows COLORREF. Only examine the client's own DC.
    public static int Pixel(Process child,IntPtr w,int x,int y) {
        Check(child,w);
        var old = SetThreadDpiAwarenessContext((IntPtr)(-4));
        var dc = GetDC(w);
        try {
            if (dc == IntPtr.Zero) return -1;
            int c=GetPixel(dc,x,y);
            return c == -1 ? -1 : ((c & 255)<<16) | (c & 0xff00) | ((c>>16)&255);
        } finally {
            if (dc != IntPtr.Zero) ReleaseDC(w,dc);
            if (old != IntPtr.Zero) SetThreadDpiAwarenessContext(old);
        }
    }
}
