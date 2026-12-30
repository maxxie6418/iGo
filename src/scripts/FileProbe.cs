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
    static bool Near(int rgb, int expected) {
        if (rgb < 0) return false;
        for (int shift=0; shift<=16; shift+=8)
            if (Math.Abs(((rgb>>shift)&255) - ((expected>>shift)&255)) > 2) return false;
        return true;
    }
    public static bool Selected(int rgb, bool dark) =>
        Near(rgb, dark ? 0x3e4246 : 0xe6eaed);

    // This isolated profile uses the default split layout with four modes.
    // Pixel() returns RGB, unlike the COLORREF used inside WindowProbe.
    public static bool Files(Process child, IntPtr w, int dpi, int height) {
        int Px(int n) => (n*dpi+48)/96;
        if (dpi <= 0 || height < Px(296)) return false;
        int active = Pixel(child,w,Px(511),height-Px(18));
        int other = Pixel(child,w,Px(484),height-Px(18));
        return (active == 0xffffff && other == 0xe8edf2) ||
               (active == 0x39404e && other == 0x343a3f);
    }
    public static bool Preview(Process child, IntPtr w, int dpi) {
        int Px(int n) => (n*dpi+48)/96;
        // Avoid a 1px separator whose physical coverage depends on DPI.
        int paper = Pixel(child,w,Px(348),Px(14));
        int pane = Pixel(child,w,Px(410),Px(100));
        return paper == 0xf4f6f8 ? Near(pane,0xeaedf1) :
               paper == 0x24292d && Near(pane,0x323639);
    }
    public static bool Settings(Process child, IntPtr w, int dpi, int height, string page) {
        if (dpi <= 0 || height < (296*dpi+48)/96) return false;
        int Px(int n) => (n*dpi+48)/96;
        int PixelAt(int x, int y) => Pixel(child,w,Px(x),y);
        int Row(int index) => height/2+Px(70+44*index)-Px(148);
        bool On(int i) => PixelAt(518,Row(i)) == 0x2182e4;
        bool Off(int i) => PixelAt(520,Row(i)) == 0xffffff && PixelAt(536,Row(i)) != 0xffffff;
        if (page == "modes")
            return PixelAt(109,Px(237)) == 0xe7f5ff && PixelAt(131,Px(237)) == 0xffffff &&
                   PixelAt(524,Px(164)) == 0x2182e4;
        if (PixelAt(485,height/2+Px(120)) != 0x2182e4) return false;
        // After six Down keys the top four visible rows are service and
        // the three standard directories. No changes are made in this view.
        if (page == "roots") return On(0) && Off(1) && Off(2) && Off(3);
        if (!On(1) || !On(3)) return false;
        bool single = PixelAt(401,Row(0)) == 0xffffff && PixelAt(476,Row(0)) == 0xe8edf2;
        bool two = PixelAt(401,Row(0)) == 0xe8edf2 && PixelAt(476,Row(0)) == 0xffffff;
        if (!single && !two) return false;
        switch (page) {
            case "detail": return true;
            case "single": return single;
            case "double": return two;
            case "enabled": return On(2);
            case "disabled": return Off(2);
            default: throw new ArgumentException("Unknown file settings page");
        }
    }
    // Only these settings, toolbar and clear controls may receive clicks.
    // Never click inside the results or the preview pane.
    public static void Button(Process child, IntPtr w, int dpi, int height, string action) {
        Check(child,w);
        if (dpi <= 0) throw new Exception("Invalid DPI");
        int Px(int n) => (n*dpi+48)/96;
        int x,y;
        switch(action) {
            case "clear": case "expand":
                if (!Files(child,w,dpi,height)) throw new Exception("Not a split file panel");
                x=Px(action=="expand"?155:612); y=Px(action=="expand"?76:30);
                break;
            case "detail":
                if (!Settings(child,w,dpi,height,"modes")) throw new Exception("Not on the modes tab");
                x=Px(586); y=Px(164);
                break;
            case "save": case "preview": case "single": case "double":
                if (!Settings(child,w,dpi,height,"detail")) throw new Exception("Not in file settings");
                x=Px(action=="save"?510:action=="preview"?525:action=="single"?431:506);
                y=height/2+(action=="save"?Px(120):action=="preview"?Px(10):-Px(78));
                break;
            default: throw new ArgumentException("Unknown file button");
        }
        int point = x | (y<<16);
        foreach(int msg in new[]{0x200,0x201,0x202}) {
            Check(child,w);
            if(!PostMessageW(w,msg,(IntPtr)(msg==0x201?1:0),(IntPtr)point))
                throw new Exception("File control click not delivered");
        }
    }

    // The fixture uses extension glyphs, not OS thumbnails. Sample opaque
    // colored parts of each badge/folder independently of the row highlight.
    public static bool Rows(Process child, IntPtr w, int dpi, int height, int count, bool single) {
        Check(child,w);
        int Px(int dip) => (dip*dpi+48)/96;
        for (int row=0; row<=count; ++row) {
            int y = single ? 115 + row*32 : 117 + row*42;
            if (Px(y) >= height - Px(32)) return row > 0;
            bool icon = false;
            for (int dy=-3; dy<=3 && !icon; dy+=3)
            for (int x=24; x<=41; x++) {
                int rgb = Pixel(child,w,Px(x),Px(y+dy));
                if (rgb < 0) return false;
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
