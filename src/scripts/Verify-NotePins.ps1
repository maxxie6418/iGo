#requires -Version 7.0
# Isolated Windows launcher + real RichEdit. Never use global input or the clipboard.
[CmdletBinding()]
param([string]$Exe="$PSScriptRoot/../../.tmp/v2-windows/iGo.exe",[switch]$SplitSolid)
$ErrorActionPreference='Stop'
Add-Type -Path "$PSScriptRoot/WindowProbe.cs"
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
public static class PinProbe {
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
    public static void Insert(Process p, IntPtr h){
        IntPtr child=FindWindowExW(h,IntPtr.Zero,"RICHEDIT50W",null);
        Check(p,child);
        SendMessageW(child,0xc2,(IntPtr)1,"下午三点核对发布清单");
    }
    public static void Commit(Process p,IntPtr h){
        Check(p,h);
        int code=(MapVirtualKeyW(13,0)<<16)|1;
        PostMessageW(h,0x100,(IntPtr)13,(IntPtr)code);
        PostMessageW(h,0x101,(IntPtr)13,(IntPtr)(code|unchecked((int)0xc0000000)));
    }
    public static void Quick(Process p,IntPtr h){
        Check(p,h);
        int scan=(MapVirtualKeyW(0x4b,0)<<16)|1;
        foreach(char c in "：明早整理需求文档"){
            PostMessageW(h,0x100,(IntPtr)0xe7,(IntPtr)scan);
            PostMessageW(h,0x102,(IntPtr)c,(IntPtr)1);
            PostMessageW(h,0x101,(IntPtr)0xe7,(IntPtr)(scan|unchecked((int)0xc0000000)));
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
# compares the same content to V2 with frost disabled and modes in the footer.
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
function Save-PinPanel([string]$Name,[string]$Shape='main') {
    $p=Get-PinPanel
    $bmp=[Drawing.Bitmap]::new($p.Width,$p.Height,[Drawing.Imaging.PixelFormat]::Format24bppRgb)
    try {
        $g=[Drawing.Graphics]::FromImage($bmp)
        try {
            $g.Clear([Drawing.Color]::FromArgb(228,234,243))
            $dc=$g.GetHdc()
            try {[WindowProbe]::CaptureRounded($app,$p,$dc,$Shape)}finally{$g.ReleaseHdc($dc)}
        }finally{$g.Dispose()}
        $bmp.Save("$profileDir/$Name.png",[Drawing.Imaging.ImageFormat]::Png)
    }finally{$bmp.Dispose()}
    Write-Host "$Name $($p.Width)x$($p.Height)"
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
    if($SplitSolid) {
        Save-PinPanel '00-split'
        Invoke-PinClick 575 410
    } else {
        Invoke-PinClick 575 76
    }
    Save-PinPanel '00-empty'
    $p=Get-PinPanel
    [PinProbe]::Insert($app,$p.Handle)
    Start-Sleep -Milliseconds 600
    Save-PinPanel '00-body'
    Invoke-PinClick 249 76
    Save-PinPanel '01-note'
    $top=(Get-PinPanel).Top
    if((Get-PinLabel) -ne '下午三点核对发布清单'){throw 'Manual pin failed'}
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
    [PinProbe]::Quick($app,(Get-PinPanel).Handle)
    Start-Sleep -Milliseconds 400
    Save-PinPanel '04-draft'
    if(!(Get-PinPanel).Fits(60)){throw 'Quick prefix did not enter note mode'}
    Invoke-PinClick 539 30
    Save-PinPanel '05-quick' 'B'
    if((Get-PinLabel) -ne '明早整理需求文档'){throw 'Quick pin failed'}
    Invoke-PinClick 221 20
    Save-PinPanel '06-body'
    # Append an ordinary line in the title field, without changing the pin.
    Invoke-PinClick 155 30
    $p=Get-PinPanel
    [WindowProbe]::Key($app,$p,0x56)
    Start-Sleep -Milliseconds 200
    [PinProbe]::Commit($app,$p.Handle)
    Start-Sleep -Milliseconds 700
    Save-PinPanel '07-append'
    if((Get-PinLabel) -ne '明早整理需求文档'){throw 'Appending changed the pin'}
    Invoke-PinClick 249 76
    if((Get-PinLabel) -ine 'v'){throw 'Title input did not append a separate paragraph'}
    Save-PinPanel '08-retired'
    Stop-PinCheck
}finally{
    if($app){try{if(!$app.HasExited){[WindowProbe]::Close($app,(Get-PinPanel));[void]$app.WaitForExit(3000)}}finally{$app.Dispose()}}
}
