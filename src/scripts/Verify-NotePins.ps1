#requires -Version 7.0
# Isolated Windows launcher + real RichEdit. Never use global input or the clipboard.
[CmdletBinding()]
param([string]$Exe="$PSScriptRoot/../target/release/iGo.exe",[switch]$SplitSolid)
$ErrorActionPreference='Stop'
Add-Type -Path "$PSScriptRoot/WindowProbe.cs"
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
public static class PinProbe {
    [StructLayout(LayoutKind.Sequential)] struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32")] static extern bool GetClientRect(IntPtr hwnd,out Rect rect);
    [DllImport("user32")] static extern int MapWindowPoints(IntPtr from,IntPtr to,ref Rect rect,uint count);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32")] static extern IntPtr GetDC(IntPtr hwnd);
    [DllImport("user32")] static extern int ReleaseDC(IntPtr hwnd,IntPtr dc);
    [DllImport("gdi32")] static extern bool BitBlt(IntPtr dest,int x,int y,int w,int h,IntPtr src,int sx,int sy,int op);
    [DllImport("gdi32")] static extern int GetPixel(IntPtr dc,int x,int y);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr h,out uint id);
    [DllImport("user32")] static extern bool PostMessageW(IntPtr h,int msg,IntPtr w,IntPtr l);
    [DllImport("user32")] static extern int MapVirtualKeyW(int key,int mode);
    [DllImport("user32",CharSet=CharSet.Unicode)] static extern IntPtr FindWindowExW(IntPtr h,IntPtr other,string cls,string title);
    [DllImport("user32",CharSet=CharSet.Unicode)] static extern IntPtr SendMessageW(IntPtr h,int msg,IntPtr w,string text);
    static void Check(Process p,IntPtr h){
        if(p.HasExited||h==IntPtr.Zero||GetWindowThreadProcessId(h,out uint id)==0||id!=p.Id)throw new Exception("Lost the isolated note");
    }
    public static void Click(Process p,IntPtr h,int x,int y){
        Check(p,h);
        IntPtr l=(IntPtr)(x|(y<<16));
        foreach(int m in new int[]{512,513,514})if(!PostMessageW(h,m,(IntPtr)(m==513?1:0),l))throw new Exception("Directed click failed");
        PostMessageW(h,512,IntPtr.Zero,(IntPtr)(8|(50<<16)));
    }
    static IntPtr Body(Process p,IntPtr h){
        Check(p,h);
        IntPtr child=FindWindowExW(h,IntPtr.Zero,"RICHEDIT50W",null);
        Check(p,child);
        if(!IsWindowVisible(child))throw new Exception("Expected the visible note editor");
        return child;
    }
    // The launcher clips its native children. Capture the owned RichEdit
    // separately, then look for a red stroke inside it, never the toolbar.
    public static bool CaptureBody(Process p,IntPtr h,IntPtr dest,int dpi){
        IntPtr edit=Body(p,h);
        IntPtr old=SetThreadDpiAwarenessContext((IntPtr)(-4));
        IntPtr dc=GetDC(edit);
        try{
            if(dc==IntPtr.Zero || !GetClientRect(edit,out Rect r))throw new Exception("Missing editor DC");
            MapWindowPoints(edit,h,ref r,2);
            if(!BitBlt(dest,r.Left,r.Top,r.Right-r.Left,r.Bottom-r.Top,dc,0,0,0x00cc0020))
                throw new Exception("Could not capture the note body");
            // All fixture paragraphs are short. Allow for font metrics,
            // fractional scaling, dark mode and the caret crossing the line.
            int minRun=Math.Max(8,16*dpi/96);
            for(int y=r.Top;y<Math.Min(r.Bottom,r.Top+180*dpi/96);y++){
                int run=0;
                for(int x=r.Left;x<Math.Min(r.Right,r.Left+260*dpi/96);x++){
                    int c=GetPixel(dest,x,y),red=c&255;
                    run=red>((c>>8)&255)+50 && red>((c>>16)&255)+50 ? run+1 : 0;
                    if(run>=minRun)return true;
                }
            }
            return false;
        }finally{
            if(dc!=IntPtr.Zero)ReleaseDC(edit,dc);
            if(old!=IntPtr.Zero)SetThreadDpiAwarenessContext(old);
        }
    }
    public static void Insert(Process p, IntPtr h){
        SendMessageW(Body(p,h),0xc2,(IntPtr)1,"下午三点核对发布清单");
    }
    public static void Commit(Process p,IntPtr h){
        Check(p,h);
        int code=(MapVirtualKeyW(13,0)<<16)|1;
        if(!PostMessageW(h,0x100,(IntPtr)13,(IntPtr)code) ||
           !PostMessageW(h,0x101,(IntPtr)13,(IntPtr)(code|unchecked((int)0xc0000000))))
            throw new Exception("Could not submit using Enter");
    }
    public static void TypeLine(Process p,IntPtr h,string text){
        Check(p,h);
        int scan=(MapVirtualKeyW(0x4b,0)<<16)|1;
        foreach(char c in text){
            if(!PostMessageW(h,0x100,(IntPtr)0xe7,(IntPtr)scan) ||
               !PostMessageW(h,0x102,(IntPtr)c,(IntPtr)1) ||
               !PostMessageW(h,0x101,(IntPtr)0xe7,(IntPtr)(scan|unchecked((int)0xc0000000))))
                throw new Exception("Could not enter fixture text");
            System.Threading.Thread.Sleep(35);
        }
    }
}
"@
$binary=(Get-Item -LiteralPath $Exe).FullName
$profileDir=[IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp/pins-$([guid]::NewGuid().ToString('N'))")
$store=Join-Path $profileDir 'iGo/rewrite'
[void][IO.Directory]::CreateDirectory($store)
[IO.File]::WriteAllText("$store/settings.json",'{"version":1,"data":{"hide_on_blur":false,"tools":{"media":false}}}')
# BitBlt cannot capture the compositor backdrop. The solid variant
# compares the same content to V2 with frost disabled. The four modes
# currently use the footer in both variants.
function Set-PinFixture([bool]$Tab) {
    $prefs=@{version=1;data=@{pin_tab=$Tab;frost=!$SplitSolid}}
    [IO.File]::WriteAllText("$store/interaction.json",($prefs | ConvertTo-Json -Compress))
}
if($SplitSolid){
    [IO.File]::WriteAllText("$store/panel.json",'{"version":1,"data":{"status":true}}')
    Set-PinFixture $false
}
Write-Host $profileDir
function Start-PinCheck {
    if ([WindowProbe]::Busy()) {throw 'An instance already exists'}
    $options=[Diagnostics.ProcessStartInfo]::new($binary)
    $options.UseShellExecute=$false
    $options.Environment['LOCALAPPDATA']=$profileDir
    $options.WorkingDirectory=$profileDir
    $script:app=[Diagnostics.Process]::Start($options)
    Start-Sleep -Milliseconds 1000
}
function Get-PinPanel {
    $p=[WindowProbe]::Visible($app)
    if(!$p -or !$p.Fits($p.Height * 96 / $p.Dpi) -or $p.Width -ne $p.Px(640)){throw 'Missing launcher'}
    return $p
}
function Invoke-PinClick([int]$X,[int]$Y) {
    $p=Get-PinPanel
    [PinProbe]::Click($app,$p.Handle,$p.Px($X),$p.Px($Y))
    Start-Sleep -Milliseconds 550
}
function Save-PinPanel([string]$Name,[string]$Shape='main',[Nullable[bool]]$Marked=$null) {
    $p=Get-PinPanel
    $bmp=[Drawing.Bitmap]::new($p.Width,$p.Height,[Drawing.Imaging.PixelFormat]::Format24bppRgb)
    try {
        $g=[Drawing.Graphics]::FromImage($bmp)
        try {
            $g.Clear([Drawing.Color]::FromArgb(228,234,243))
            $dc=$g.GetHdc()
            try {
                [WindowProbe]::CaptureRounded($app,$p,$dc,$Shape)
                if($null -ne $Marked) {
                    $found=[PinProbe]::CaptureBody($app,$p.Handle,$dc,$p.Dpi)
                }
            }finally{$g.ReleaseHdc($dc)}
        }finally{$g.Dispose()}
        $bmp.Save("$profileDir/$Name.png",[Drawing.Imaging.ImageFormat]::Png)
    }finally{$bmp.Dispose()}
    Write-Host "$Name $($p.Width)x$($p.Height)"
    if($null -ne $Marked -and $found -ne $Marked){throw "Unexpected paragraph underline in $Name, expected=$Marked"}
}
function Submit-PinLine {
    [PinProbe]::Commit($app,(Get-PinPanel).Handle)
    Start-Sleep -Milliseconds 700
}
function Stop-PinCheck {
    [WindowProbe]::Close($app,(Get-PinPanel))
    if(!$app.WaitForExit(5000)){throw 'Shutdown timed out'}
    $app.Dispose()
    $script:app=$null
}
function Get-PinLabel {
    return (Get-Content -LiteralPath "$store/note-marks.json" -Raw | ConvertFrom-Json).data.label
}
try {
    Start-PinCheck
    Invoke-PinClick 30 30
    Save-PinPanel '00-split'
    $p=Get-PinPanel
    if(!$p.Expanded){throw 'The mode bar did not open'}
    Invoke-PinClick 575 ([int]($p.Height * 96 / $p.Dpi) - 16)
    Save-PinPanel '00-empty'
    $p=Get-PinPanel
    [PinProbe]::Insert($app,$p.Handle)
    Start-Sleep -Milliseconds 600
    Save-PinPanel '00-body' -Marked $false
    Invoke-PinClick 28 76
    Save-PinPanel '01-note' -Marked $true
    $top=(Get-PinPanel).Top
    if((Get-PinLabel) -ne '下午三点核对发布清单'){throw 'Manual pin failed'}
    Invoke-PinClick 28 76
    Save-PinPanel '01-unpinned' -Marked $false
    if(Get-PinLabel){throw 'Toolbar unpin failed'}
    Invoke-PinClick 28 76
    Invoke-PinClick 30 30
    Save-PinPanel '02-home' 'B'
    $p=Get-PinPanel
    if([Math]::Abs($p.Top+$p.Px(48)-$top) -gt 1){throw 'Input anchor moved'}
    Stop-PinCheck
    # Both styles must restore the same label and leave the field anchored.
    Set-PinFixture $true
    Start-PinCheck
    Save-PinPanel '02-tab' 'A'
    $p=Get-PinPanel
    if(!$p.Fits(100) -or [Math]::Abs($p.Top+$p.Px(40)-$top) -gt 1){throw 'Tab shape or field anchor incorrect'}
    Invoke-PinClick 94 20
    if(![WindowProbe]::NoteFocused($app,(Get-PinPanel))){throw 'Tab did not focus the editor'}
    Save-PinPanel '02-reopened' -Marked $true
    Invoke-PinClick 30 30
    Stop-PinCheck
    Set-PinFixture $false
    Start-PinCheck
    Save-PinPanel '03-restored' 'B'
    if(!(Get-PinPanel).Fits(108)){throw 'Pin did not reopen'}
    Invoke-PinClick 218 22
    if(![WindowProbe]::NoteFocused($app,(Get-PinPanel))){throw 'Pin did not focus the editor'}
    Invoke-PinClick 30 30
    Invoke-PinClick 161 20
    if(Get-PinLabel){throw 'Unpin failed'}
    [PinProbe]::TypeLine($app,(Get-PinPanel).Handle,'：明早整理需求文档')
    Start-Sleep -Milliseconds 400
    Save-PinPanel '04-draft'
    if(!(Get-PinPanel).Fits(60)){throw 'Quick prefix did not enter note mode'}
    Submit-PinLine
    Save-PinPanel '05-quick' 'B'
    if((Get-PinLabel) -ne '明早整理需求文档'){throw 'Quick pin failed'}
    Invoke-PinClick 221 20
    Save-PinPanel '06-body' -Marked $true
    # Pin directly from the note field, without a header action button.
    Invoke-PinClick 155 30
    [PinProbe]::TypeLine($app,(Get-PinPanel).Handle,':便签页快速置顶')
    Submit-PinLine
    Save-PinPanel '06-pinned' -Marked $true
    if((Get-PinLabel) -ne '便签页快速置顶'){throw 'Note prefix did not pin the appended paragraph'}
    # Append an ordinary line in the title field, without changing the pin.
    Invoke-PinClick 155 30
    $p=Get-PinPanel
    [WindowProbe]::Key($app,$p,0x56)
    Start-Sleep -Milliseconds 200
    Submit-PinLine
    Save-PinPanel '07-append' -Marked $true
    if((Get-PinLabel) -ne '便签页快速置顶'){throw 'Appending changed the pin'}
    Invoke-PinClick 28 76
    if((Get-PinLabel) -ine 'v'){throw 'Title input did not append a separate paragraph'}
    Save-PinPanel '08-retired'
    Stop-PinCheck
}finally{
    if($app){try{if(!$app.HasExited){[WindowProbe]::Close($app,(Get-PinPanel));[void]$app.WaitForExit(3000)}}finally{$app.Dispose()}}
}
