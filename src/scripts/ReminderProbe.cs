using System;
using System.Text;
using System.Diagnostics;
using System.Runtime.InteropServices;
public static class ReminderProbe {
    [DllImport("user32",CharSet=CharSet.Unicode)] static extern IntPtr FindWindowExW(IntPtr parent,IntPtr after,string cls,string title);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr w,out uint pid);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr w);
    [DllImport("user32")] static extern uint GetDpiForWindow(IntPtr w);
    [DllImport("user32")] static extern bool GetClientRect(IntPtr w,out Rect rect);
    [DllImport("user32")] static extern bool PostMessageW(IntPtr w,int msg,IntPtr wp,IntPtr lp);
    [DllImport("user32")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [StructLayout(LayoutKind.Sequential)] struct Rect { public int left,top,width,height; }
    static bool Owned(Process child, IntPtr w) => w!=IntPtr.Zero && !child.HasExited &&
        GetWindowThreadProcessId(w, out uint owner)!=0 && owner==child.Id && IsWindowVisible(w);
    public static ulong Anchor(string text){
        ulong value=14695981039346656037UL;
        foreach(byte c in Encoding.UTF8.GetBytes(text))value=unchecked((value^c)*1099511628211UL);
        return value;
    }
    public static int[] Alarm(Process child, out IntPtr handle){
        var before=SetThreadDpiAwarenessContext((IntPtr)(-4));
        try{
            handle=IntPtr.Zero;
            while ((handle=FindWindowExW(IntPtr.Zero,handle,null,"iGo · 便签提醒"))!=IntPtr.Zero) {
                if (!Owned(child,handle) || !GetClientRect(handle,out Rect r))continue;
                return new[]{r.width,r.height,(int)GetDpiForWindow(handle)};
            }
            return null;
        }finally{if(before!=IntPtr.Zero)SetThreadDpiAwarenessContext(before);}
    }
    public static void Click(Process child,IntPtr w,int x,int y){
        int dpi=(int)GetDpiForWindow(w);
        int point=(x*dpi+48)/96|(((y*dpi+48)/96)<<16);
        foreach(int m in new[]{0x200,0x201,0x202,0x200}){
            if(!Owned(child,w)||!PostMessageW(w,m,(IntPtr)(m==0x201?1:0),(IntPtr)point))
                throw new Exception("Lost reminder window");
            if(m==0x202)point=4|(4<<16);
        }
    }
}
