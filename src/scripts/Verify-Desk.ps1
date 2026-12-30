#requires -Version 7.0
[CmdletBinding()]
param([string]$Exe="$PSScriptRoot/../target/release/iGo.exe", [switch]$CheckComposition)
$ErrorActionPreference='Stop'
Set-StrictMode -Version Latest
if (!$IsWindows) {throw 'Windows required'}
if (!('WindowProbe' -as [type])) {Add-Type -Path "$PSScriptRoot/WindowProbe.cs"}
if ([WindowProbe]::Busy()) { throw 'Existing iGo detected' }
Add-Type -AssemblyName System.Drawing
if (!('DeskProbe' -as [type])) {
Add-Type -TypeDefinition @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
public static class DeskProbe{
    [StructLayout(LayoutKind.Sequential)] struct Rect{public int X,Y,R,B;}
    [DllImport("user32",CharSet=CharSet.Unicode)] static extern IntPtr FindWindowExW(IntPtr root,IntPtr prev,string cls,string title);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr w);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr w, out uint id);
    [DllImport("user32")] static extern uint GetDpiForWindow(IntPtr w);
    [DllImport("user32")] static extern bool GetWindowRect(IntPtr w,out Rect r);
    [DllImport("user32")] static extern bool GetClientRect(IntPtr w,out Rect r);
    [DllImport("user32")] static extern long GetWindowLongPtrW(IntPtr w,int n);
    [DllImport("user32")] static extern bool PostMessageW(IntPtr w,int msg,IntPtr wp,IntPtr lp);
    [DllImport("user32",CharSet=CharSet.Unicode)] static extern IntPtr SendMessageTimeoutW(IntPtr w,int msg,UIntPtr wp,[Out] StringBuilder text,uint flags,uint timeout,out UIntPtr n);
    static bool Owned(Process p, IntPtr w)=>!p.HasExited && w!=IntPtr.Zero && IsWindowVisible(w) && GetWindowThreadProcessId(w,out uint owner)!=0 && owner==p.Id;
    public static IntPtr Find(Process p,IntPtr parent){
        bool paper=parent==IntPtr.Zero;
        var w=IntPtr.Zero;
        while ((w=FindWindowExW(parent,w,paper?null:"RICHEDIT50W",paper?"iGo · 桌面便签":null))!=IntPtr.Zero)
            if(Owned(p,w))return w;
        return IntPtr.Zero;
    }
    public static int[] Size(Process p,IntPtr w){
        if(!Owned(p,w)||!GetClientRect(w,out Rect rect))throw new Exception("No owned note window");
        return new[]{rect.R,rect.B,(int)GetDpiForWindow(w)};
    }
    [DllImport("user32")] static extern int GetWindowRgn(IntPtr w,IntPtr region);
    [DllImport("gdi32")] static extern IntPtr CreateRectRgn(int x,int y,int r,int b);
    [DllImport("gdi32")] static extern bool PtInRegion(IntPtr region,int x,int y);
    [DllImport("gdi32")] static extern bool DeleteObject(IntPtr region);
    [DllImport("gdi32")] static extern int SelectClipRgn(IntPtr dc,IntPtr region);
    public static void Clip(Process p,IntPtr w,IntPtr dc){
        if(!Owned(p,w))throw new Exception("Missing owned paper");
        var region=CreateRectRgn(0,0,0,0);
        try{if(GetWindowRgn(w,region)>1)SelectClipRgn(dc,region);}
        finally{DeleteObject(region);}
    }
    public static void CheckArcs(Process p,IntPtr w,bool folded){
        var a=Size(p,w);
        double radius=(folded?8:5)*a[2]/96.0;
        var region=CreateRectRgn(0,0,0,0);
        try{
            if(GetWindowRgn(w,region)!=3)throw new Exception("Missing paper shape");
            for(int y=0;y<=radius;y++)for(int x=0;x<=radius;x++){
                double dx=Math.Max(0,radius-x-0.5),dy=Math.Max(0,radius-y-0.5);
                bool inside=dx*dx+dy*dy<=radius*radius;
                // Left-docked tabs have a straight left edge. The unfolded
                // paper's bottom right is tested separately as a diagonal.
                if(PtInRegion(region,x,y)!=(folded||inside) ||
                   PtInRegion(region,x,a[1]-1-y)!=(folded||inside) ||
                   PtInRegion(region,a[0]-1-x,y)!=inside ||
                   (folded && PtInRegion(region,a[0]-1-x,a[1]-1-y)!=inside))
                    throw new Exception($"Incorrect paper corner ({x},{y}), folded={folded}");
            }
        }finally{DeleteObject(region);}
    }
    public static bool FoldCorner(Process p,IntPtr w){
        var a=Size(p,w);
        var region=CreateRectRgn(0,0,0,0);
        int x=a[0]-1, y=a[1]-1, offset=13*a[2]/96;
        try{
            return GetWindowRgn(w,region)>0 && PtInRegion(region,x-offset,y-offset) && !PtInRegion(region,x-2,y-2);
        }finally{DeleteObject(region);}
    }
    [DllImport("user32")] static extern bool SetWindowPos(IntPtr w,IntPtr after,int x,int y,int cx,int cy,uint flags);
    [DllImport("user32")] static extern bool SystemParametersInfoW(uint action,uint param,out Rect area,uint flags);
    // Stage only this test sheet on the primary work area's boundary. A
    // posted drag cannot keep the physical cursor in sync with a moving HWND.
    public static void AtEdge(Process p,IntPtr w){
        if(!Owned(p,w)||!SystemParametersInfoW(48,0,out Rect a,0)||
           !SetWindowPos(w,IntPtr.Zero,a.X+2,a.Y+40,0,0,0x15))
            throw new Exception("Cannot stage owned paper at work area edge");
    }
    public static int Left(Process p,IntPtr w) {
        if(!Owned(p,w)||!GetWindowRect(w,out Rect rect))throw new Exception("Missing paper");
        return rect.X;
    }
    static void Post(Process p,IntPtr w,int msg,int a,int b){
        if(!Owned(p,w)||!PostMessageW(w,msg,(IntPtr)a,(IntPtr)b))throw new Exception("Lost owned note window");
    }
    public static bool Front(Process p,IntPtr w)=> Owned(p,w)&&(GetWindowLongPtrW(w,-20)&8)!=0;
    public static bool OffTaskbar(Process p,IntPtr w){
        const long TOOLWINDOW=0x80, APPWINDOW=0x40000, NOACTIVATE=0x8000000;
        return Owned(p,w) && (GetWindowLongPtrW(w,-20)&(TOOLWINDOW|APPWINDOW|NOACTIVATE))==TOOLWINDOW;
    }
    public static void Hover(Process p,IntPtr w,int x,int y){
        int dpi=Size(p,w)[2];
        Post(p,w,512,0,(((y*dpi+48)/96)<<16)|((x*dpi+48)/96));
    }
    public static void Grip(Process p,IntPtr w,bool down){
        int dpi=Size(p,w)[2];
        int point=(((14*dpi+48)/96)<<16)|((152*dpi+48)/96);
        if(down)Post(p,w,512,0,point);
        Post(p,w,down?513:514,down?1:0,point);
    }
    public static void Click(Process p,IntPtr w,int x,int y){
        int dpi=Size(p,w)[2];
        int point=(((y*dpi+48)/96)<<16)|((x*dpi+48)/96);
        Post(p,w,512,0,point); Post(p,w,513,1,point); Post(p,w,514,0,point); Post(p,w,512,0,0);
    }
    public static void Drag(Process p,IntPtr w,int x,int y,int dx,int dy){
        int dpi=Size(p,w)[2];
        int Pair(int a,int b)=>(((b*dpi+48)/96)<<16)|(((a*dpi+48)/96)&65535);
        int start=Pair(x,y), end=Pair(x+dx,y+dy);
        Post(p,w,512,0,start); Post(p,w,513,1,start);
        System.Threading.Thread.Sleep(140);
        Post(p,w,512,1,end);
        System.Threading.Thread.Sleep(250);
        Post(p,w,514,0,start); Post(p,w,512,0,0);
    }
    public static void Tab(Process p,IntPtr w){
        Post(p,w,256,9,0xf0001);Post(p,w,257,9,unchecked((int)0xc00f0001));
    }
    public static string Text(Process p,IntPtr w){
        var s=new StringBuilder(4096);
        if(!Owned(p,w)||SendMessageTimeoutW(w,13,(UIntPtr)4096,s,2,1500,out _)==IntPtr.Zero)throw new Exception("Missing owned editor");
        return s.ToString();
    }
    [StructLayout(LayoutKind.Sequential)] struct Monitor {public int bytes; public Rect bounds,work; public uint flags;}
    [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] struct Class {
        public uint style;
        public IntPtr proc;
        public int classExtra, windowExtra;
        public IntPtr instance, icon, cursor, brush, menu;
        public string name;
    }
    [DllImport("user32")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("kernel32")] static extern IntPtr GetModuleHandleW(IntPtr name);
    [DllImport("kernel32",ExactSpelling=true)] static extern IntPtr GetProcAddress(IntPtr lib,string name);
    [DllImport("kernel32",CharSet=CharSet.Unicode)] static extern IntPtr GetModuleHandleW(string name);
    [DllImport("gdi32")] static extern IntPtr GetStockObject(int i);
    [DllImport("user32")] static extern ushort RegisterClassW(ref Class cls);
    [DllImport("user32",CharSet=CharSet.Unicode)] static extern bool UnregisterClassW(string name,IntPtr instance);
    [DllImport("user32",CharSet=CharSet.Unicode)] static extern IntPtr CreateWindowExW(uint ex,string cls,string text,
        uint style,int x,int y,int w,int h,IntPtr parent,IntPtr menu,IntPtr instance,IntPtr param);
    [DllImport("user32")] static extern bool DestroyWindow(IntPtr w);
    [DllImport("user32")] static extern bool UpdateWindow(IntPtr w);
    [DllImport("user32")] static extern IntPtr GetWindow(IntPtr w,uint cmd);
    [DllImport("user32")] static extern IntPtr MonitorFromWindow(IntPtr w,uint flags);
    [DllImport("user32")] static extern bool GetMonitorInfoW(IntPtr m,ref Monitor monitor);
    [DllImport("user32")] static extern int FillRect(IntPtr dc, ref Rect rect, IntPtr brush);
    [DllImport("user32")] static extern IntPtr GetDC(IntPtr w);
    [DllImport("user32")] static extern int ReleaseDC(IntPtr w,IntPtr dc);
    [DllImport("gdi32")] static extern bool BitBlt(IntPtr dest,int x,int y,int width,int height,IntPtr src,int sx,int sy,int op);
    [DllImport("dwmapi")] static extern int DwmFlush();
    [DllImport("dwmapi")] static extern int DwmGetWindowAttribute(IntPtr w,int key,out int value,int bytes);
    static bool Visible(IntPtr w) => IsWindowVisible(w) &&
        (DwmGetWindowAttribute(w,14,out int cloaked,4)<0 || cloaked==0);

    static void Guard(Process app,IntPtr panel,IntPtr bg,int x,int y,int width,int height,int pad) {
        if(app.HasExited || GetWindowThreadProcessId(panel,out uint id)==0 || app.Id!=id ||
           !Visible(panel) || !GetWindowRect(panel,out Rect p) ||
           p.X!=x || p.Y!=y || p.R!=x+width || p.B!=y+height ||
           GetWindowThreadProcessId(bg,out uint owner)==0 || owner!=Environment.ProcessId ||
           !Visible(bg) || !GetWindowRect(bg,out Rect b) || b.X>p.X-pad || b.R<p.R+pad || b.Y>p.Y-pad || b.B<p.B+pad)
            throw new Exception("Test windows moved or changed ownership");
        var monitor=new Monitor {bytes=Marshal.SizeOf<Monitor>()};
        if(!GetMonitorInfoW(MonitorFromWindow(panel,0),ref monitor) ||
           monitor.bounds.X>p.X-pad || monitor.bounds.R<p.R+pad || monitor.bounds.Y>p.Y-pad || monitor.bounds.B<p.B+pad)
            throw new Exception("Test area extends beyond its monitor");
        bool found=false;
        int count=0;
        for(IntPtr item=GetWindow(bg,3);item!=IntPtr.Zero;item=GetWindow(item,3)) {
            if(++count>4096) throw new Exception("Unstable z-order");
            if(item==panel){found=true;continue;}
            if(!Visible(item))continue;
            if(!GetWindowRect(item,out Rect a) || (a.X<p.R+pad && a.R>p.X-pad && a.Y<p.B+pad && a.B>p.Y-pad))
                throw new Exception("Foreign window overlaps the test area; no capture saved");
        }
        if(!found)throw new Exception("Panel is behind test background");
    }

    // Capture only the isolated test paper and a small rim of our own
    // inert, non-activating black/white surface. Never repaint the editor.
    public static void MakeRoom(Process app,IntPtr panel) {
        var dpi=SetThreadDpiAwarenessContext((IntPtr)(-4));
        try {
            var m=new Monitor {bytes=Marshal.SizeOf<Monitor>()};
            if(!Owned(app,panel)||!GetWindowRect(panel,out Rect r)||
               !GetMonitorInfoW(MonitorFromWindow(panel,0),ref m))
                throw new Exception("Missing isolated monitor");
            // Leave room for the test rim and the subsequent +36/+22 DIP drag.
            int gap=(int)Math.Ceiling(10*GetDpiForWindow(panel)/96.0);
            int right=m.work.R-(r.R-r.X)-5*gap, bottom=m.work.B-(r.B-r.Y)-4*gap;
            if(right<m.work.X+gap || bottom<m.work.Y+gap)
                throw new Exception("Not enough room for the paper test");
            int x=Math.Clamp(r.X,m.work.X+gap,right), y=Math.Clamp(r.Y,m.work.Y+gap,bottom);
            if((x!=r.X || y!=r.Y) && !SetWindowPos(panel,IntPtr.Zero,x,y,0,0,0x15))
                throw new Exception("Cannot stage isolated paper inside its work area");
        } finally { if(dpi!=IntPtr.Zero)SetThreadDpiAwarenessContext(dpi); }
    }
    public static int[] Position(Process app,IntPtr panel) {
        var dpi=SetThreadDpiAwarenessContext((IntPtr)(-4));
        try {
            if(!Owned(app,panel)||!GetWindowRect(panel,out Rect r))
                throw new Exception("Missing paper");
            return new[]{r.X,r.Y,r.R-r.X,r.B-r.Y,(int)GetDpiForWindow(panel)};
        } finally { if(dpi!=IntPtr.Zero)SetThreadDpiAwarenessContext(dpi); }
    }
    public static void Compose(Process app,IntPtr panel,IntPtr editor,int[] bounds,int pad,IntPtr dest,bool reverse) {
        var dpi=SetThreadDpiAwarenessContext((IntPtr)(-4));
        var cls=new Class {name="iGo.Paper."+Guid.NewGuid().ToString("N"),
            instance=GetModuleHandleW(IntPtr.Zero), brush=GetStockObject(reverse ? 0 : 4),
            proc=GetProcAddress(GetModuleHandleW("user32.dll"),"DefWindowProcW")};
        int x=bounds[0],y=bounds[1],w=bounds[2],h=bounds[3];
        IntPtr bg=IntPtr.Zero;
        try {
            if(!Owned(app,panel) || Find(app,panel)!=editor || !Owned(app,editor) ||
               !GetWindowRect(editor,out Rect e) || e.X>x+w/5 || e.R<x+4*w/5 || e.Y>y+2*h/3 || e.B<y+4*h/5)
                throw new Exception("Paper sample bands must lie inside the controlled editor");
            if(cls.proc==IntPtr.Zero || cls.brush==IntPtr.Zero || RegisterClassW(ref cls)==0)
                throw new Exception("Could not register paper test surface");
            int margin=pad+24;
            bg=CreateWindowExW(0x08000088,cls.name,"",0x80000000,x-margin,y-margin,w+2*margin,h+2*margin,
                IntPtr.Zero,IntPtr.Zero,cls.instance,IntPtr.Zero);
            if(bg==IntPtr.Zero || !SetWindowPos(bg,panel,0,0,0,0,0x53))
                throw new Exception("Could not position paper test surface");
            UpdateWindow(bg);
            var backing=GetDC(bg);
            try {
                var rect=new Rect {X=margin+w/2,R=w+2*margin,B=h+2*margin};
                if(backing==IntPtr.Zero || FillRect(backing,ref rect,GetStockObject(reverse ? 4 : 0))==0)
                    throw new Exception("Could not paint paper test surface");
            } finally { if(backing!=IntPtr.Zero)ReleaseDC(bg,backing); }
            System.Threading.Thread.Sleep(340);
            if(DwmFlush()<0)throw new Exception("DWM unavailable");
            Guard(app,panel,bg,x,y,w,h,pad);
            var dc=GetDC(IntPtr.Zero);
            try {
                if(dc==IntPtr.Zero || !BitBlt(dest,0,0,w+2*pad,h+2*pad,dc,x-pad,y-pad,0x40cc0020))
                    throw new Exception("Cannot read composited paper");
            } finally { if(dc!=IntPtr.Zero)ReleaseDC(IntPtr.Zero,dc); }
            Guard(app,panel,bg,x,y,w,h,pad);
            if(Find(app,panel)!=editor)throw new Exception("Editor changed during capture");
        } finally {
            if(bg!=IntPtr.Zero)DestroyWindow(bg);
            UnregisterClassW(cls.name,cls.instance);
            if(dpi!=IntPtr.Zero)SetThreadDpiAwarenessContext(dpi);
        }
    }
    public static void Edit(Process p,IntPtr w){
        if(!Text(p,w).Contains("项目清单"))throw new Exception("Missing Chinese RTF");
        Post(p,w,0xb1,0,0);
        foreach(char ch in "OK  ")Post(p,w,258,ch,1);
    }
}
'@
}
$root=[IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp")
[void][IO.Directory]::CreateDirectory($root)
if ([IO.File]::GetAttributes($root) -band [IO.FileAttributes]::ReparsePoint) { throw 'Linked test path refused' }
$run=Join-Path $root ('desk-'+[guid]::NewGuid().ToString('N'))
$store="$run/profile/iGo/rewrite"
[void][IO.Directory]::CreateDirectory($store)
Write-Host "Isolated paper test $run"
[IO.File]::WriteAllText("$store/panel.json",'{"version":1,"data":{"files":false,"translation":false,"chat":false}}')
[IO.File]::WriteAllText("$store/settings.json",'{"version":1,"data":{"hide_on_blur":false,"icons":false}}')
$fixture='{\rtf1\ansi\deff0{\fonttbl{\f0\fnil Microsoft YaHei UI;}}\uc1\f0\fs29\b V2 项目清单\b0\fs23\par\par 10:30　整理设计稿\par 14:00　和团队同步进展\par 16:30　复核交互细节}'
$fixture=[regex]::Replace($fixture,'[^\x00-\x7F]',{param($m) '\u'+(([int]$m.Value[0]+32768)%65536-32768)+'?'})
[IO.File]::WriteAllText("$store/note.rtf",$fixture)
$info=[Diagnostics.ProcessStartInfo]::new((Get-Item -LiteralPath $Exe).FullName)
$info.UseShellExecute=$false
$info.CreateNoWindow=$true
$info.WorkingDirectory=$run
$info.Environment['LOCALAPPDATA']="$run/profile"
function Get-Paper { [DeskProbe]::Find($app,[IntPtr]::Zero) }
function Get-Editor([IntPtr]$W) {[DeskProbe]::Find($app,$W)}
function Wait-Paper([scriptblock]$Test,[string]$Step) {
    foreach ($i in 1..80) {
        Start-Sleep -Milliseconds 55
        if ($app.HasExited) {throw "Exited at $Step"}
        if (& $Test) {Write-Host "Verified $Step"; return}
    }
    throw "Failed $Step"
}
function Save-Paper([IntPtr]$W,[string]$Name) {
    Start-Sleep -Milliseconds 300
    if($Name -in '02-paper','04-resized','06-fold'){
        [DeskProbe]::CheckArcs($app,$W,($Name -eq '06-fold'))
    }
    $a=[DeskProbe]::Size($app,$W)
    $p=[WindowProbe+Panel]::new()
    $p.Handle=$W;$p.Width=$a[0];$p.Height=$a[1];$p.Dpi=$a[2]
    $bmp=[Drawing.Bitmap]::new($p.Width,$p.Height)
    try {
        $g=[Drawing.Graphics]::FromImage($bmp)
        try {
            $g.Clear([Drawing.Color]::FromArgb(228,235,244))
            $dc=$g.GetHdc()
            try {[DeskProbe]::Clip($app,$W,$dc);[WindowProbe]::Capture($app,$p,$dc)}finally{$g.ReleaseHdc($dc)}
        }finally{$g.Dispose()}
        $bmp.Save("$run/$Name.png",[Drawing.Imaging.ImageFormat]::Png)
    }finally{$bmp.Dispose()}
}
# The fixture has five short lines. Its lower margin should be empty paper.
# Compare logical sample bands, leaving font and icon rasterization to the host.
function Test-PaperChrome([string]$Name,[bool]$Hover) {
    $image=[Drawing.Bitmap]::new("$run/$Name.png")
    try {
        $scale=$image.Width/336
        $head=0
        $footer=0
        $pin=0
        $reminder=0
        foreach ($x in 6..265) {
            $px=[int]($x*$scale)
            foreach ($y in 5..22) {
                if ($image.GetPixel($px,[int]($y*$scale)).R -lt 180) {
                    $head++
                    if ($x -in 37..55) { $pin++ }
                    if ($x -in 66..84) { $reminder++ }
                }
                if ($image.GetPixel($px,[int](($y+286)*$scale)).R -lt 180) { $footer++ }
            }
        }
        if (($Hover -and $head -lt 20) -or (!$Hover -and $head -gt 0)) {throw "Unexpected header visibility in $Name"}
        if ($Hover -and ($pin -lt 5 -or $reminder -lt 5)) {throw "Missing pin or reminder in $Name"}
        if ($footer -gt 0 -or $image.GetPixel([int](280*$scale),[int](300*$scale)).B -gt 205) {throw "Unexpected formatting toolbar or missing paper background in $Name"}
        Write-Host "Verified $Name header and clear paper footer"
    }finally{$image.Dispose()}
}

function Test-ComposedPaper([string]$Stage) {
    $bounds=[DeskProbe]::Position($app,$desk)
    $pad=[int][Math]::Ceiling(8*$bounds[4]/96)
    $colors=@()
    foreach ($reverse in $false,$true) {
        $bmp=[Drawing.Bitmap]::new(($bounds[2]+2*$pad),($bounds[3]+2*$pad),[Drawing.Imaging.PixelFormat]::Format24bppRgb)
        try {
            $g=[Drawing.Graphics]::FromImage($bmp)
            try {
                $dc=$g.GetHdc()
                try {[DeskProbe]::Compose($app,$desk,$edit,$bounds,$pad,$dc,$reverse)}finally{$g.ReleaseHdc($dc)}
            }finally{$g.Dispose()}
            $left=$bmp.GetPixel([int]($bmp.Width/4),1).R
            $right=$bmp.GetPixel([int](3*$bmp.Width/4),1).R
            if ($reverse) {$left,$right=$right,$left}
            if ($left -gt 24 -or $right -lt 225) {throw "Black/white backing unavailable at $Stage"}
            $suffix=if ($reverse) {'white-black'}else{'black-white'}
            $bmp.Save("$run/$Stage-$suffix.png",[Drawing.Imaging.ImageFormat]::Png)
            foreach ($x in 25,42,58,75) {
                foreach ($y in 69,73,77) {
                    $colors+=$bmp.GetPixel(($pad+[int]($bounds[2]*$x/100)),($pad+[int]($bounds[3]*$y/100)))
                }
            }
        }finally{$bmp.Dispose()}
    }
    $peak=0
    $errorMax=0
    $paper=[Drawing.Color]::FromArgb(255,245,189)
    foreach ($channel in 'R','G','B') {
        $stats=$colors | Measure-Object -Property $channel -Minimum -Maximum
        $peak=[Math]::Max([double]$peak,($stats.Maximum-$stats.Minimum))
        $errorMax=[Math]::Max([double]$errorMax,[Math]::Max([Math]::Abs($stats.Maximum-$paper.$channel),[Math]::Abs($stats.Minimum-$paper.$channel)))
    }
    Write-Host "$Stage composited editor RGB spread=$peak maximum deviation from #fff5bd=$errorMax"
    if ($peak -gt 3 -or $errorMax -gt 5) {$script:paperFailure=$true}
}
$paperFailure=$false
foreach ($round in 1,2) {
    if ([WindowProbe]::Busy()) {throw 'Existing instance'}
    $app=[Diagnostics.Process]::Start($info)
    try {
        Wait-Paper { [WindowProbe]::Visible($app) -and [WindowProbe]::Resident($app) } 'main'
        Start-Sleep -Milliseconds 600
        $main=[WindowProbe]::Visible($app)
        $w=$main.Handle
        [DeskProbe]::Tab($app,$w)
        Wait-Paper { [WindowProbe]::Visible($app).Expanded } 'apps on first Tab'
        if ($round -eq 1) {
            [DeskProbe]::Tab($app,$w)
            Wait-Paper { (Get-Editor $w) -ne [IntPtr]::Zero } 'editor'
            $edit=Get-Editor $w
            Save-Paper $w '01-main'
            [DeskProbe]::Click($app,$w,406,76)
            Wait-Paper {(Get-Paper) -ne [IntPtr]::Zero} 'detach'
            $desk=Get-Paper
            Wait-Paper {(Get-Editor $desk) -eq $edit} 'desktop editor retained'
            Wait-Paper {[DeskProbe]::OffTaskbar($app,$desk)} 'editable paper without a taskbar button'
            Wait-Paper {(Get-Editor $w) -ne [IntPtr]::Zero -and (Get-Editor $w) -ne $edit} 'editable Launcher mirror'
            Wait-Paper {[DeskProbe]::FoldCorner($app,$desk)} 'native fold cutout'
            Save-Paper $desk '02-paper'
            Save-Paper $w '03-preview'
            [DeskProbe]::Grip($app,$desk,$true)
            try {Save-Paper $desk '04-hover'} finally {[DeskProbe]::Grip($app,$desk,$false)}
            [DeskProbe]::Hover($app,$desk,285,298)
            Save-Paper $desk '04-idle'
            Test-PaperChrome '04-hover' $true
            Test-PaperChrome '04-idle' $false
            [DeskProbe]::Click($app,$desk,288,14)
            Wait-Paper {[DeskProbe]::Front($app,$desk)} 'topmost'
            Wait-Paper {[DeskProbe]::OffTaskbar($app,$desk)} 'topmost paper off taskbar'
            if ($CheckComposition) {
                [DeskProbe]::MakeRoom($app,$desk)
                Test-ComposedPaper '02-detached'
            }
            $before=[DeskProbe]::Size($app,$desk)
            # Shrink inside the work area even when the sheet opens at the right edge.
            [DeskProbe]::Drag($app,$desk,319,299,-24,-24)
            Wait-Paper {([DeskProbe]::Size($app,$desk))[0] -lt $before[0]} 'resize'
            Wait-Paper {[DeskProbe]::FoldCorner($app,$desk)} 'resized fold cutout'
            Save-Paper $desk '04-resized'
            $origin=[DeskProbe]::Left($app,$desk)
            [DeskProbe]::Drag($app,$desk,172,15,36,22)
            Wait-Paper {[DeskProbe]::Left($app,$desk) -ne $origin} 'drag'
            if ($CheckComposition) {
                Test-ComposedPaper '04-moved'
                if ($paperFailure) {throw 'Composited editor color differs from the paper'}
            }
            [DeskProbe]::Edit($app,$edit)
            Wait-Paper {[DeskProbe]::Text($app,$edit).StartsWith('OK')} 'edit'
            Wait-Paper {[DeskProbe]::Text($app,(Get-Editor $w)) -eq [DeskProbe]::Text($app,$edit)} 'live Launcher mirror'
            Start-Sleep -Milliseconds 710
            Save-Paper $w '04-live'
            Wait-Paper {(Get-Content "$store/note.rtf" -Raw).Contains('OK')} 'save'
            [DeskProbe]::Click($app,$desk,18,14)
            Wait-Paper {(Get-Paper) -eq [IntPtr]::Zero -and (Get-Editor $w) -eq $edit} 'merge'
            if (![DeskProbe]::Text($app,$edit).StartsWith('OK')) {throw 'Merge lost changes'}
            Save-Paper $w '05-merge'
            [DeskProbe]::Click($app,$w,406,76)
            Wait-Paper {(Get-Paper) -ne [IntPtr]::Zero} 'reopen'
            Start-Sleep -Milliseconds 350
            $desk=Get-Paper
            $edit=Get-Editor $desk
            [DeskProbe]::AtEdge($app,$desk)
            Start-Sleep -Milliseconds 300
            $dpi=([DeskProbe]::Size($app,$desk))[2]
            [DeskProbe]::Click($app,$desk,152,14)
            Wait-Paper {([DeskProbe]::Size($app,$desk))[0] -lt $dpi} 'fold'
            Save-Paper $desk '06-fold'
            Wait-Paper {[DeskProbe]::OffTaskbar($app,$desk)} 'folded paper off taskbar'
            [DeskProbe]::Click($app,$desk,11,33)
            Wait-Paper {(Get-Editor $desk) -eq $edit} 'unfold'
            [WindowProbe]::Wake($app)
            Start-Sleep -Milliseconds 180
            [DeskProbe]::Click($app,$w,30,30)
            Start-Sleep -Milliseconds 380
            [WindowProbe]::Key($app,$main,27)
            Start-Sleep -Milliseconds 350
            if ([WindowProbe]::Visible($app)) { [WindowProbe]::Key($app,$main,27) }
            Wait-Paper {![WindowProbe]::Visible($app)} 'hide launcher'
            Wait-Paper {[DeskProbe]::OffTaskbar($app,$desk)} 'paper alone off taskbar'
            [DeskProbe]::Edit($app,$edit)
            Wait-Paper {[DeskProbe]::Text($app,$edit).StartsWith('OK  OK')} 'hidden launcher editing'
            Start-Sleep -Milliseconds 700
            [DeskProbe]::Click($app,$desk,18,14)
            Wait-Paper {[WindowProbe]::Visible($app) -and (Get-Paper) -eq [IntPtr]::Zero} 'restore launcher from paper'
            $w=[WindowProbe]::Visible($app).Handle
            Wait-Paper {(Get-Editor $w) -eq $edit} 'original editor retained'
            [DeskProbe]::Click($app,$w,406,76)
            Wait-Paper {(Get-Paper) -ne [IntPtr]::Zero} 'detach again'
            Start-Sleep -Milliseconds 550
        } else {
            Wait-Paper {(Get-Paper) -ne [IntPtr]::Zero} 'restore'
            $desk=Get-Paper
            Wait-Paper {[DeskProbe]::OffTaskbar($app,$desk)} 'restored paper off taskbar'
            if (![DeskProbe]::Front($app,$desk) -or ![DeskProbe]::Text($app,(Get-Editor $desk)).StartsWith('OK')) {throw 'Restore lost changes'}
            $size=[DeskProbe]::Size($app,$desk)
            $closeX=[int]($size[0]*96/$size[2])-18
            [DeskProbe]::Click($app,$desk,$closeX,14)
            Wait-Paper {(Get-Paper) -eq [IntPtr]::Zero} 'close'
            [DeskProbe]::Tab($app,$w)
            Wait-Paper {(Get-Editor $w) -ne [IntPtr]::Zero} 'open after close'
            if (![DeskProbe]::Text($app,(Get-Editor $w)).StartsWith('OK')) {throw 'Close lost changes'}
        }
        [WindowProbe]::Close($app,[WindowProbe]::Visible($app))
        if (!$app.WaitForExit(5000)) {throw 'Shutdown timeout'}
    }finally{
        if (!$app.HasExited) {
            $panel=[WindowProbe]::Visible($app)
            if ($panel) {[WindowProbe]::Close($app,$panel)}
            if (!$app.WaitForExit(2500) -and !$app.HasExited) {$app.Kill();[void]$app.WaitForExit(1000)}
        }
        $app.Dispose()
    }
}
