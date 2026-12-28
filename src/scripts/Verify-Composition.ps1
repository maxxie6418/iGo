#requires -Version 7.0
# DWM's backdrop may extend past an otherwise correct window region. Read the
# composed rectangle directly, without SelectClipRgn, alpha masking or retouching.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Exe,
    [switch]$RequireFrost,
    [switch]$RequireShadow,
    [switch]$CheckStability,
    [ValidateSet('solid','frost')][string[]]$Materials = @('solid','frost'),
    [ValidateSet('closed','expanded','pin','tab')][string[]]$Scenes = @('closed','expanded','pin','tab')
)
Set-StrictMode -Version Latest
$ErrorActionPreference='Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) {throw 'Requires Windows x64'}
Add-Type -AssemblyName System.Drawing
if (!('WindowProbe' -as [type])) {Add-Type -Path "$PSScriptRoot/WindowProbe.cs"}
if (!('ReminderProbe' -as [type])) {Add-Type -Path "$PSScriptRoot/ReminderProbe.cs"}
if (!('CompositionProbe' -as [type])) {
Add-Type -TypeDefinition @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading;
public static class CompositionProbe {
    [StructLayout(LayoutKind.Sequential)] struct Rect {public int l,t,r,b;}
    [StructLayout(LayoutKind.Sequential)] struct Point {public int x,y;}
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
    [DllImport("user32")] static extern bool SetWindowPos(IntPtr w,IntPtr after,int x,int y,int width,int height,uint flags);
    [DllImport("user32")] static extern bool GetWindowRect(IntPtr w,out Rect r);
    [DllImport("user32")] static extern IntPtr GetWindow(IntPtr w,uint cmd);
    [DllImport("user32")] static extern IntPtr WindowFromPoint(Point point);
    [DllImport("user32")] static extern IntPtr MonitorFromWindow(IntPtr w,uint flags);
    [DllImport("user32")] static extern bool GetMonitorInfoW(IntPtr m,ref Monitor monitor);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr w);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr w,out uint pid);
    [DllImport("user32")] static extern int FillRect(IntPtr dc, ref Rect rect, IntPtr brush);
    [DllImport("user32")] static extern IntPtr GetDC(IntPtr w);
    [DllImport("user32")] static extern int ReleaseDC(IntPtr w,IntPtr dc);
    [DllImport("gdi32")] static extern bool BitBlt(IntPtr dest,int x,int y,int width,int height,IntPtr src,int sx,int sy,int op);
    [DllImport("dwmapi")] static extern int DwmFlush();
    [DllImport("dwmapi")] static extern int DwmGetWindowAttribute(IntPtr w,int key,out int value,int bytes);
    static bool Visible(IntPtr w) => IsWindowVisible(w) &&
        (DwmGetWindowAttribute(w,14,out int cloaked,4)<0 || cloaked==0);

    [DllImport("user32")] static extern uint GetWindowLongW(IntPtr w,int index);
    // Z-order is panel -> optional backdrop -> optional shadow. An expanded
    // backdrop may own its shadow in one no-redirection layered window.
    public sealed class Layers {
        public IntPtr Frost, Shadow;
        public bool HasFrost => Frost!=IntPtr.Zero;
        public bool HasShadow => Shadow!=IntPtr.Zero;
        public IntPtr Last(IntPtr panel) => HasShadow ? Shadow : HasFrost ? Frost : panel;
    }
    public static bool LayerVisible(Process app,IntPtr layer) =>
        layer!=IntPtr.Zero && GetWindowThreadProcessId(layer,out uint id)!=0 && id==app.Id && Visible(layer);
    [DllImport("gdi32")] static extern uint GetPixel(IntPtr dc,int x,int y);
    [DllImport("user32")] static extern bool PostMessageW(IntPtr w,uint msg,IntPtr wp,IntPtr lp);
    [DllImport("user32")] static extern uint GetCaretBlinkTime();

    public static void ClickField(Process app, IntPtr panel, int x, int y) {
        if(!LayerVisible(app,panel))throw new Exception("Input window changed");
        foreach(uint msg in new uint[]{512,513,514})
            if(!PostMessageW(panel,msg,new IntPtr(msg==513?1:0),new IntPtr((y<<16)+x)))
                throw new Exception("Directed input failed");
    }

    // Also sample the shadow outside the clickable region. Capture only on
    // our own solid backdrop and verify ownership throughout the series.
    static void CheckCorners(Process app,IntPtr panel,IntPtr bg,int x,int y,int w,int h,
                             int pad,Layers layers,IntPtr dest,IntPtr dc) {
        int side=pad+(pad*20+12)/24;
        var baseline=new uint[4*side*side];
        var peak=new int[4];
        int frames=0, changes=0;
        int[] samples=new int[3], delays={1,17,49};
        uint previous=0, blink=GetCaretBlinkTime();
        var clock=Stopwatch.StartNew();
        do {
            Guard(app,panel,bg,x,y,w,h,pad,layers);
            if(!BitBlt(dest,0,0,w+pad*2,h+pad*2,dc,x-pad,y-pad,0x40cc0020))
                throw new Exception("Cannot capture stability sample");
            for(int k=0;k<4;k++){
                for(int i=0;i<side*side;i++){
                    int px=(k%2==0)?i%side:w+2*pad-1-i%side;
                    int py=(k<2)?i/side:h+2*pad-1-i/side;
                    uint color=GetPixel(dest,px,py);
                    if(color==uint.MaxValue) throw new Exception("Unreadable corner");
                    int ix=k*side*side+i;
                    if(frames==0) baseline[ix]=color;
                    for(int shift=0;shift<24;shift+=8){
                        int delta=(int)((baseline[ix]>>shift)&255)-(int)((color>>shift)&255);
                        peak[k]=Math.Max(peak[k],Math.Abs(delta));
                    }
                }
            }
            uint line=0;
            for(int sx=pad*3;sx<pad*4;sx++)
                line=unchecked(31*line+GetPixel(dest,sx,pad+h/2));
            if(frames>0 && line!=previous)changes++;
            previous=line;
            frames++;
            int phase=Math.Min(2,(int)(clock.ElapsedMilliseconds/1800));
            samples[phase]++;
            Thread.Sleep(delays[phase]);
        }while(clock.ElapsedMilliseconds<5400);
        Console.WriteLine($"Black background: {frames} frames (1/17/49 ms waits: {string.Join("/",samples)}), {changes} input changes, TL/TR/BL/BR max RGB delta {string.Join("/",peak)}");
        if(Array.Exists(samples,n=>n<4) || Array.Exists(peak,v=>v>2))throw new Exception("Unstable window edge or insufficient samples");
        if(blink>0 && blink<=1500 && changes<2)throw new Exception("Caret blink not observed; inconclusive stability test");
    }

    static Layers ReadLayers(Process app, IntPtr panel, Rect p, int pad) {
        const uint passive=0x080000a0, redirectOff=0x00200000, layered=0x00080000;
        var layers=new Layers();
        int count=0;
        for(IntPtr w=GetWindow(panel,2); w!=IntPtr.Zero; w=GetWindow(w,2)) {
            if(++count>4096)throw new Exception("Unstable z-order");
            if(!Visible(w))continue;
            if(!LayerVisible(app,w))break;
            uint ex=GetWindowLongW(w,-20);
            if((ex&(redirectOff|layered))==0)break;
            if((ex&passive)!=passive || !GetWindowRect(w,out Rect r))
                throw new Exception("Unexpected backing window styles");
            bool frost=(ex&redirectOff)!=0, shadow=(ex&layered)!=0;
            if(layers.HasShadow || (layers.HasFrost && frost))
                throw new Exception("Misordered or duplicated backing windows");
            int expand=shadow ? pad : 0;
            if(p.l-expand!=r.l || p.t-expand!=r.t || p.r+expand!=r.r || p.b+expand!=r.b)
                throw new Exception($"Offset layer ex={ex:x}, ltrb={r.l},{r.t},{r.r},{r.b}, panel={p.l},{p.t},{p.r},{p.b}, pad={expand}");
            if(frost)layers.Frost=w;
            if(shadow)layers.Shadow=w;
        }
        return layers;
    }
    static void Guard(Process app,IntPtr panel,IntPtr bg,int x,int y,int width,int height,int pad,Layers layers) {
        if(app.HasExited || GetWindowThreadProcessId(panel,out uint id)==0 || app.Id!=id ||
           !Visible(panel) || !GetWindowRect(panel,out Rect p) ||
           p.l!=x || p.t!=y || p.r!=x+width || p.b!=y+height ||
           GetWindowThreadProcessId(bg,out uint owner)==0 || owner!=Environment.ProcessId ||
           !Visible(bg) || !GetWindowRect(bg,out Rect b) || b.l>p.l-pad || b.r<p.r+pad || b.t>p.t-pad || b.b<p.b+pad)
            throw new Exception("Test windows moved or changed ownership");
        var current=ReadLayers(app,panel,p,pad);
        if(layers.Frost!=current.Frost || layers.Shadow!=current.Shadow)
            throw new Exception("Backing windows changed before capture completed");
        var monitor=new Monitor {bytes=Marshal.SizeOf<Monitor>()};
        if(!GetMonitorInfoW(MonitorFromWindow(panel,0),ref monitor) ||
           monitor.bounds.l>p.l-pad || monitor.bounds.r<p.r+pad || monitor.bounds.t>p.t-pad || monitor.bounds.b<p.b+pad)
            throw new Exception("Test area extends beyond its monitor");
        bool found=false;
        int count=0;
        for(IntPtr item=GetWindow(bg,3);item!=IntPtr.Zero;item=GetWindow(item,3)) {
            if(++count>4096) throw new Exception("Unstable z-order");
            if(item==panel){found=true;continue;}
            if(item==layers.Frost || item==layers.Shadow || !Visible(item))continue;
            if(!GetWindowRect(item,out Rect a) || (a.l<p.r+pad && a.r>p.l-pad && a.t<p.b+pad && a.b>p.t-pad))
                throw new Exception("Foreign window overlaps the test area; no capture saved");
        }
        if(!found)throw new Exception("Panel is behind test background");
    }

    // A passive layer must leave the test surface as the mouse target.
    // WindowFromPoint performs hit testing without moving or clicking the mouse.
    static void PassThrough(IntPtr bg,int x,int y,int width,int height,int pad,int lift) {
        void Check(int a,int b) {
            if(WindowFromPoint(new Point{x=x+a,y=y+b})!=bg)
                throw new Exception($"Backing window intercepted hit test at {a},{b}");
        }
        Check(width/2,-pad/4); Check(width/2,height+pad/4);
        Check(-pad/4,height-1); Check(width+pad/4,height-1);
        Check(0,lift); Check(width-1,lift);
        Check(0,height-1); Check(width-1,height-1);
        if(lift>0) {Check(0,lift/2);Check(width-1,lift/2);}
        if(lift==2*pad)Check(width/2,lift-pad/6);
    }
    public static Layers Capture(Process app,IntPtr panel,int x,int y,int width,int height,int pad,int lift,IntPtr dest,string pattern) {
        var dpi=SetThreadDpiAwarenessContext((IntPtr)(-4));
        var cls=new Class {name="iGo.Composition."+Guid.NewGuid().ToString("N"),
            instance=GetModuleHandleW(IntPtr.Zero), brush=GetStockObject(pattern=="white" ? 0 : 4),
            proc=GetProcAddress(GetModuleHandleW("user32.dll"),"DefWindowProcW")};
        IntPtr bg=IntPtr.Zero;
        try {
            if(cls.proc==IntPtr.Zero || cls.brush==IntPtr.Zero || RegisterClassW(ref cls)==0)
                throw new Exception("Could not register solid test surface");
            if(!LayerVisible(app,panel) || !GetWindowRect(panel,out Rect p))
                throw new Exception("Missing isolated panel");
            var layers=ReadLayers(app,panel,p,pad);
            int margin=pad+96;
            bg=CreateWindowExW(0x08000088,cls.name,"",0x80000000,x-margin,y-margin,width+2*margin,height+2*margin,
                IntPtr.Zero,IntPtr.Zero,cls.instance,IntPtr.Zero);
            if(bg==IntPtr.Zero || !SetWindowPos(bg,layers.Last(panel),0,0,0,0,0x53))
                throw new Exception("Could not position solid test surface");
            UpdateWindow(bg);
            if(pattern=="bars") {
                // A narrow white stripe and a wide white field distinguish
                // real blur from a transparent tint and from a solid fallback.
                var backing=GetDC(bg);
                try {
                    foreach(var span in new[]{(316,324),(410,590)}) {
                        var rect=new Rect {l=margin+span.Item1*width/640,r=margin+span.Item2*width/640,b=height+2*margin};
                        if(backing==IntPtr.Zero || FillRect(backing,ref rect,GetStockObject(0))==0)
                            throw new Exception("Could not paint test bars");
                    }
                } finally {if(backing!=IntPtr.Zero)ReleaseDC(bg,backing);}
            }
            Thread.Sleep(450);
            if(DwmFlush()<0)throw new Exception("DWM unavailable");
            Guard(app,panel,bg,x,y,width,height,pad,layers);
            PassThrough(bg,x,y,width,height,pad,lift);
            var dc=GetDC(IntPtr.Zero);
            try {
                if(pattern=="steady")CheckCorners(app,panel,bg,x,y,width,height,pad,layers,dest,dc);
                if(dc==IntPtr.Zero || !BitBlt(dest,0,0,width+2*pad,height+2*pad,dc,x-pad,y-pad,0x40cc0020))
                    throw new Exception("Cannot read composited pixels");
            } finally {if(dc!=IntPtr.Zero)ReleaseDC(IntPtr.Zero,dc);}
            Guard(app,panel,bg,x,y,width,height,pad,layers);
            return layers;
        } finally {
            if(bg!=IntPtr.Zero)DestroyWindow(bg);
            UnregisterClassW(cls.name,cls.instance);
            if(dpi!=IntPtr.Zero)SetThreadDpiAwarenessContext(dpi);
        }
    }
}
'@
}

$binary=(Get-Item -LiteralPath $Exe).FullName
$base=[IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp")
[void][IO.Directory]::CreateDirectory($base)
if ([IO.File]::GetAttributes($base) -band [IO.FileAttributes]::ReparsePoint) {throw 'Linked test root'}
$run=Join-Path $base ("composition-"+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($run)
Write-Host "Composited windows $run"

function Save-ComposedFrame($app,$scene,$material,[string]$pattern='black') {
    $lift=if($scene -eq 'pin'){48}elseif($scene -eq 'tab'){40}else{0}
    $height=if($scene -eq 'expanded'){426}else{60+$lift}
    # Pin restoration and expansion can span several frames on a cold start.
    $wait=[Diagnostics.Stopwatch]::StartNew()
    while($true){
        if($app.HasExited){throw "Process exited before $scene capture"}
        $panel=[WindowProbe]::Visible($app)
        if($panel -and $panel.Fits($height) -and $panel.Width -eq $panel.Px(640)){break}
        if($wait.ElapsedMilliseconds -gt 3000){
            $actual=if($panel){"$($panel.Width)x$($panel.Height) at $($panel.Dpi) DPI"}else{'no visible panel'}
            throw "Unexpected $scene geometry. Expected 640x$height DIP, got $actual"
        }
        Start-Sleep -Milliseconds 50
    }
    $pad=$panel.Px(24)
    $top=$panel.Px($lift)
    $image=[Drawing.Bitmap]::new(($panel.Width+2*$pad),($panel.Height+2*$pad),[Drawing.Imaging.PixelFormat]::Format24bppRgb)
    try {
        $graphics=[Drawing.Graphics]::FromImage($image)
        try {
            $dc=$graphics.GetHdc()
            try {
                $layers=[CompositionProbe]::Capture($app,$panel.Handle,$panel.Left,$panel.Top,$panel.Width,$panel.Height,$pad,$top,$dc,$pattern)
            } finally {$graphics.ReleaseHdc($dc)}
        } finally {$graphics.Dispose()}
        $label="$material-$scene"
        if($pattern -ne 'black'){$label+="-$pattern"}
        $image.Save("$run/$label.png",[Drawing.Imaging.ImageFormat]::Png)
        $ok=$true
        if($material -eq 'solid' -and $layers.HasFrost){$ok=$false}
        if($material -eq 'frost' -and $RequireFrost -and !$layers.HasFrost){$ok=$false}
        if($material -eq 'frost' -and $RequireShadow -and !$layers.HasShadow){$ok=$false}
        if($scene -eq 'expanded'){
            # Compare empty background above and below the rows. A shadow
            # inherited by a glass layer can incorrectly darken its interior.
            $x=$pad+$panel.Px(348)
            $header=$image.GetPixel($x,($pad+$panel.Px(10)))
            $center=$image.GetPixel($x,($pad+$panel.Px(240)))
            foreach($channel in 'R','G','B'){
                if([Math]::Abs([int]$header.$channel-[int]$center.$channel) -gt 4){$ok=$false}
            }
            Write-Host "Expanded surface header=$($header.R) center=$($center.R)"
        }
        if($pattern -eq 'white'){
            # On white, a drop shadow must be darker near the body than near
            # the outer boundary. Reject a solid rectangle or a clipped tail.
            $cx=$pad+[int]($panel.Width/2)
            $bottom=$pad+$panel.Height
            $edge=255-$image.GetPixel($cx,($bottom+$panel.Px(2))).R
            $mid=255-$image.GetPixel($cx,($bottom+$panel.Px(12))).R
            $tail=255-$image.GetPixel($cx,($image.Height-1)).R
            $corners=0
            foreach($x in 0,($image.Width-1)){
                foreach($y in 0,($image.Height-1)){
                    $corners=[Math]::Max($corners,(255-$image.GetPixel($x,$y).R))
                }
            }
            $arc=0
            foreach($x in $pad,($pad+$panel.Width-1)){
                foreach($y in ($pad+$top),($bottom-1)){
                    $arc=[Math]::Max($arc,(255-$image.GetPixel($x,$y).R))
                }
            }
            $gap=if($scene -eq 'pin'){255-$image.GetPixel($cx,($pad+$panel.Px(44))).R}else{0}
            $ok=$ok -and $corners -le 12 -and $arc -le 100 -and $gap -le 100
            if($layers.HasShadow){
                $ok=$ok -and [Math]::Max($edge,$mid) -gt ($tail+2) -and $tail -le 28
            }
            Write-Host "$label DPI=$($panel.Dpi) shadow=$($layers.HasShadow) edge/mid/tail=$edge/$mid/$tail corner=$corners arc=$arc gap=$gap ok=$ok"
            if(!$ok){$script:failures+=$label}
            return $layers
        }
        $radius=15*$panel.Dpi/96.0
        $outside=0; $leaks=0; $max=0
        # Allow one physical pixel of antialiasing. The launcher colour must
        # not extend into the test background beyond the arc.
        for($y=0;$y -lt $radius;$y++){
            for($x=0;$x -lt $radius;$x++){
                $dx=$radius-$x-0.5;$dy=$radius-$y-0.5
                if($dx*$dx+$dy*$dy -le ($radius+1)*($radius+1)){continue}
                foreach($xx in $x,($panel.Width-1-$x)){
                    foreach($yy in ($top+$y),($panel.Height-1-$y)){
                        $c=$image.GetPixel(($pad+$xx),($pad+$yy))
                        $outside++
                        $peak=[Math]::Max($c.R,[Math]::Max($c.G,$c.B))
                        if($peak -gt 32){$leaks++}
                        $max=[Math]::Max($max,[int]$peak)
                    }
                }
            }
        }
        $gap=0
        if($lift){
            # Both sides, the top corners of the note and the whole floating gap.
            $left=if($scene -eq 'pin'){140}else{16}
            foreach($x in 3,$left,($left+359),630) {
                $gap=[Math]::Max([int]$gap,[int]$image.GetPixel(($pad+$panel.Px($x)),$pad).R)
            }
            if($scene -eq 'pin'){
                for($x=0;$x -lt $panel.Width;$x++){
                    $gap=[Math]::Max([int]$gap,[int]$image.GetPixel(($pad+$x),($pad+$panel.Px(44))).R)
                }
            }
        }
        $body=$image.GetPixel(($pad+$panel.Px(348)),($pad+$top+$panel.Px(14))).R
        $ok=$ok -and $outside -gt 0 -and $leaks -eq 0 -and $gap -le 32 -and $body -ge 140
        if($pattern -eq 'bars') {
            $black=$image.GetPixel(($pad+$panel.Px(225)),($pad+$panel.Px(24))).R
            $thin=$image.GetPixel(($pad+$panel.Px(320)),($pad+$panel.Px(24))).R
            $wide=$image.GetPixel(($pad+$panel.Px(500)),($pad+$panel.Px(24))).R
            $ok=$ok -and $layers.HasFrost -and $wide-$black -gt 40 -and $thin-$black -ge 2 -and $wide-$thin -gt 20
            Write-Host "Bar samples black=$black thin=$thin wide=$wide"
        }
        Write-Host "$label DPI=$($panel.Dpi) frost=$($layers.HasFrost) shadow=$($layers.HasShadow) outer=$leaks/$outside peak=$max gap=$gap body=$body ok=$ok"
        if(!$ok){$script:failures+=$label}
        return $layers
    } finally {$image.Dispose()}
}

$failures=@()
foreach($material in $Materials){
    foreach($mode in 'main','pin','tab'){
        $pin=$mode -ne 'main'
        if($pin -and $mode -notin $Scenes){continue}
        if(!$pin -and 'closed' -notin $Scenes -and 'expanded' -notin $Scenes){continue}
        if([WindowProbe]::Busy()){throw 'Existing instance detected; no input sent'}
        $profile=Join-Path $run ([guid]::NewGuid().ToString('N'))
        $store=Join-Path $profile 'iGo/rewrite'
        [void][IO.Directory]::CreateDirectory($store)
        [IO.File]::WriteAllText("$store/settings.json",'{"version":1,"data":{"hide_on_blur":false,"tools":{"media":false}}}')
        $pref=@{version=1;data=@{frost=($material -eq 'frost');pin_tab=($mode -eq 'tab')}}
        [IO.File]::WriteAllText("$store/interaction.json",($pref | ConvertTo-Json -Compress))
        if($pin){
            $line='V2 Note'
            [IO.File]::WriteAllText("$store/note.rtf",'{\rtf1\ansi V2 Note}')
            $marks=@{next=1;anchors=@(,@(0,[ReminderProbe]::Anchor($line),'p1'));pin='p1';label=$line;quick=$false}
            [IO.File]::WriteAllText("$store/note-marks.json",(@{version=1;data=$marks}|ConvertTo-Json -Depth 6 -Compress))
        }
        $info=[Diagnostics.ProcessStartInfo]::new($binary)
        $info.UseShellExecute=$false
        $info.WorkingDirectory=$profile
        $info.Environment['LOCALAPPDATA']=$profile
        $app=[Diagnostics.Process]::Start($info)
        try {
            Start-Sleep -Milliseconds 1100
            if($pin){
                $null=Save-ComposedFrame $app $mode $material
                $null=Save-ComposedFrame $app $mode $material 'white'
            }
            else {
                if('closed' -in $Scenes){
                    $null=Save-ComposedFrame $app 'closed' $material
                    $old=Save-ComposedFrame $app 'closed' $material 'white'
                    if($RequireFrost -and $material -eq 'frost'){
                        $old=Save-ComposedFrame $app 'closed' $material 'bars'
                    }
                    if($CheckStability -and $material -eq 'frost'){
                        $panel=[WindowProbe]::Visible($app)
                        [CompositionProbe]::ClickField($app,$panel.Handle,$panel.Px(140),$panel.Px(30))
                        Start-Sleep -Milliseconds 550
                        $old=Save-ComposedFrame $app 'closed' $material 'steady'
                    }
                    $main=[WindowProbe]::Visible($app)
                    [WindowProbe]::Key($app,$main,0x1b)
                    Start-Sleep -Milliseconds 420
                    if([WindowProbe]::Visible($app) -or [CompositionProbe]::LayerVisible($app,$old.Frost) -or
                       [CompositionProbe]::LayerVisible($app,$old.Shadow)){
                        throw 'Panel or backing window still visible after Esc'
                    }
                    [WindowProbe]::Wake($app)
                    Start-Sleep -Milliseconds 800
                    $null=Save-ComposedFrame $app 'reopened' $material
                    $null=Save-ComposedFrame $app 'reopened' $material 'white'
                }
                if('expanded' -in $Scenes){
                    [WindowProbe]::Key($app,[WindowProbe]::Visible($app),0x28)
                    Start-Sleep -Milliseconds 650
                    $null=Save-ComposedFrame $app 'expanded' $material
                    $null=Save-ComposedFrame $app 'expanded' $material 'white'
                }
            }
        } finally {
            try {
                if(!$app.HasExited){
                    $p=[WindowProbe]::Visible($app)
                    if($p){[WindowProbe]::Close($app,$p)}
                    if(!$app.WaitForExit(5000)){throw "Isolated process still running: $($app.Id)"}
                }
                if($app.ExitCode -ne 0){throw "Application exited with code $($app.ExitCode)"}
            } finally {$app.Dispose()}
        }
    }
}
if($failures.Count){throw "Desktop composition mismatch: $failures"}
