#requires -Version 7.0
# Isolated, directed test. Never send system input, open a file, or access the clipboard.
[CmdletBinding()]
param([string]$Exe="$PSScriptRoot/../../.tmp/stage-d/iGo.exe",[Alias('OpenFixture')][switch]$OpenCheck)
Set-StrictMode -Version Latest
$ErrorActionPreference='Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Use Windows x64 PowerShell 7' }
foreach($name in 'WindowProbe','FileProbe'){
    if(!($name -as [type])){Add-Type -Path "$PSScriptRoot/$name.cs"}
}
if([WindowProbe]::Busy()){throw 'An instance is running, no input sent'}
Add-Type -AssemblyName System.Drawing
if(!('FavoriteInput' -as [type])){
Add-Type -TypeDefinition @"
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
public static class FavoriteInput {
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr h,out uint pid);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32")] static extern bool PostMessageW(IntPtr h,int msg,IntPtr wp,IntPtr lp);
    [DllImport("user32")] static extern short GetAsyncKeyState(int vk);
    [DllImport("user32",CharSet=CharSet.Unicode)] static extern IntPtr FindWindowExW(IntPtr parent,IntPtr after,string cls,string text);
    public static bool CancelDirectory(Process p){
        IntPtr h=IntPtr.Zero;
        while((h=FindWindowExW(IntPtr.Zero,h,"#32770","选择本地文件夹"))!=IntPtr.Zero){
            if(p.HasExited || !IsWindowVisible(h) || GetWindowThreadProcessId(h,out uint owner)==0 || owner!=p.Id)continue;
            return PostMessageW(h,0x10,IntPtr.Zero,IntPtr.Zero);
        }
        return false;
    }
    public static void Point(Process p,IntPtr h,int x,int y,int msg,int state){
        if (p.HasExited || !IsWindowVisible(h) || GetWindowThreadProcessId(h,out uint owner)==0 || owner!=p.Id)
            throw new Exception("Lost owned test window");
        foreach(int vk in new[]{1,2,16,17,18,91,92}) if(GetAsyncKeyState(vk)<0)throw new Exception("Release mouse and modifiers");
        if(msg<0x200 || msg>0x205 || !PostMessageW(h,msg,(IntPtr)state,(IntPtr)(x|(y<<16))))throw new Exception("Directed pointer failure");
    }
}
"@
}
$base=[IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp")
[void][IO.Directory]::CreateDirectory($base)
if([IO.File]::GetAttributes($base) -band [IO.FileAttributes]::ReparsePoint){throw 'Linked workspace refused'}
$run=Join-Path $base ("favorites-"+[guid]::NewGuid().ToString('N'))
$profileDir=Join-Path $run 'profile'
$store=Join-Path $profileDir 'iGo/rewrite'
$tree=Join-Path $run 'tree'
$sample=Join-Path $tree 'V2 设计资料'
$other=Join-Path $run '本周交付'
$missing=Join-Path $run '旧项目'
$stamp=Join-Path $sample 'readme.txt'
foreach($dir in $store,$sample,$other){[void][IO.Directory]::CreateDirectory($dir)}
[IO.File]::WriteAllText($stamp,'isolated test')
# WindowProbe compares exact opaque RGB values. DWM is checked separately.
[IO.File]::WriteAllText("$store/interaction.json",'{"version":1,"data":{"frost":false}}')
$settings=Join-Path $store 'settings.json'
$book=Join-Path $store 'folder-favorites.json'
$data=@{icons=$false;hide_on_blur=$false;numbers=$true;files=@{enabled=$true;standard=@($false,$false,$false);extra=@($tree)};tools=@{media=$false}}
[IO.File]::WriteAllText($settings,(@{version=1;data=$data}| ConvertTo-Json -Depth 6 -Compress))
[IO.File]::WriteAllText($book,(@{version=1;data=@{order=@("folder:$other","folder:$missing");folders=@{"folder:$other"="本周交付";"folder:$missing"="旧项目"}}}| ConvertTo-Json -Depth 6 -Compress))
$binary=(Get-Item -LiteralPath $Exe).FullName
if([IO.Path]::GetExtension($binary) -ine '.exe'){ throw 'Expected exe' }
$info=[Diagnostics.ProcessStartInfo]::new($binary)
$info.UseShellExecute=$false
$info.CreateNoWindow=$true
$info.Environment['LOCALAPPDATA']=$profileDir
$info.WorkingDirectory=$run
Write-Host "Isolated folder favorites $run"
function Get-BookmarkPanel {
    $clock=[Diagnostics.Stopwatch]::StartNew()
    do {
        if($app.HasExited){throw 'Premature exit'}
        $panel=[WindowProbe]::Visible($app)
        if($panel -and $panel.Width -eq $panel.Px(640) -and [WindowProbe]::Resident($app)){ return $panel }
        Start-Sleep -Milliseconds 40
    }while($clock.ElapsedMilliseconds -lt 5000)
    throw 'Missing owned panel'
}
function Save-BookmarkPanel([string]$name){
    Start-Sleep -Milliseconds 250
    $p=Get-BookmarkPanel
    if(!$p.Expanded){throw 'Missing expanded view'}
    $img=[Drawing.Bitmap]::new($p.Width,$p.Height)
    try {
        $g=[Drawing.Graphics]::FromImage($img)
        try{
            $dc=$g.GetHdc()
            try{[WindowProbe]::Capture($app,$p,$dc)}finally{$g.ReleaseHdc($dc)}
        }finally{$g.Dispose()}
        $img.Save("$run/$name.png",[Drawing.Imaging.ImageFormat]::Png)
    }finally{$img.Dispose()}
    Write-Host "Captured $name"
}
function Send-BookmarkPoint([int]$x,[int]$y,[string]$kind='click',[int]$target=0) {
    $p=Get-BookmarkPanel
    if(!$p.Expanded){throw 'Unexpected collapsed window'}
    $right=$kind -eq 'right'
    $down=if($right){0x204}else{0x201}
    $buttons=if($right){2}else{1}
    [FavoriteInput]::Point($app,$p.Handle,$p.Px($x),$p.Px($y),0x200,0)
    [FavoriteInput]::Point($app,$p.Handle,$p.Px($x),$p.Px($y),$down,$buttons)
    if($target){
        Start-Sleep -Milliseconds 150
        [FavoriteInput]::Point($app,$p.Handle,$p.Px($target),$p.Px($y),0x200,$buttons)
        $x=$target
        Start-Sleep -Milliseconds 100
    }
    [FavoriteInput]::Point($app,$p.Handle,$p.Px($x),$p.Px($y),($down+1),0)
    [FavoriteInput]::Point($app,$p.Handle,$p.Px(8),$p.Px(75),0x200,0)
    Start-Sleep -Milliseconds 180
}
function Assert-Bookmarks([string[]]$Order){
    $clock=[Diagnostics.Stopwatch]::StartNew()
    do{
        $actual=([IO.File]::ReadAllText($book)|ConvertFrom-Json -AsHashtable).data
        if(($actual.order -join '|') -ceq ($Order -join '|')){return}
        Start-Sleep -Milliseconds 50
    }while ($clock.ElapsedMilliseconds -lt 2500)
    throw 'Unexpected serialized bookmark order'
}
foreach($round in 1..3){
    if([WindowProbe]::Busy()){throw 'Another instance is running'}
    if($round -eq 2){
        $data.files.enabled=$false
        [IO.File]::WriteAllText($settings,(@{version=1;data=$data}| ConvertTo-Json -Depth 6 -Compress))
    }
    $app=[Diagnostics.Process]::Start($info)
    try{
        Start-Sleep -Milliseconds 850
        $p=Get-BookmarkPanel
        if(!$p.Single){throw 'Unexpected initial view'}
        if($round -eq 1){
            [FileProbe]::Key($app,$p.Handle,9)
            Start-Sleep -Milliseconds 300
            $p=Get-BookmarkPanel
            if(!$p.Expanded){throw 'First Tab did not expand apps'}
            [FileProbe]::Key($app,$p.Handle,9)
            Start-Sleep -Milliseconds 300
            [WindowProbe]::Key($app,(Get-BookmarkPanel),0x56)
            Start-Sleep -Milliseconds 1200
            $p=Get-BookmarkPanel
            if(![WindowProbe]::Matches($app,$p,'edited')){throw 'No isolated query'}
            $cache=[IO.File]::ReadAllBytes((Join-Path $store 'cache/files.bin'))
            $end=[array]::IndexOf($cache,[byte]10)
            $configured=[Text.Encoding]::UTF8.GetString($cache,8,$end-8)|ConvertFrom-Json -NoEnumerate
            if($configured.Count -ne 1 -or $configured[0] -cne $tree){throw 'Wrong file scope'}
            Send-BookmarkPoint 76 120 'right'
            Save-BookmarkPanel '01-file-menu'
            # Click the fourth action, below open, locate and copy.
            Send-BookmarkPoint 256 ([int]($p.Height*48/$p.Dpi)+53)
            Assert-Bookmarks @("folder:$other","folder:$missing","folder:$sample")
        } else {
            [WindowProbe]::Key($app,$p,0x28)
            Start-Sleep -Milliseconds 450
            if($round -eq 2){
                Save-BookmarkPanel '02-home'
                Send-BookmarkPoint 264 155 'drag' 57
                Save-BookmarkPanel '03-sorted'
                Assert-Bookmarks @("folder:$sample","folder:$other","folder:$missing")
                Send-BookmarkPoint 58 155 'right'
                Save-BookmarkPanel '04-folder-menu'
                $center=[int]((Get-BookmarkPanel).Height*48/(Get-BookmarkPanel).Dpi)
                Send-BookmarkPoint 250 ($center)
                Save-BookmarkPanel '05-rename'
                [WindowProbe]::Key($app,(Get-BookmarkPanel),0x56)
                Start-Sleep -Milliseconds 180
                Send-BookmarkPoint 472 ($center+63)
                $saved=([IO.File]::ReadAllText($book)|ConvertFrom-Json -AsHashtable).data
                if($saved.folders["folder:$sample"] -ine 'v'){throw 'Display name not saved'}
            }else{
                Assert-Bookmarks @("folder:$sample","folder:$other","folder:$missing")
                Save-BookmarkPanel '06-reopened'
                if(Test-Path -LiteralPath $missing){throw 'Offline fixture unexpectedly present'}
                Send-BookmarkPoint 264 155
                Save-BookmarkPanel '07-unavailable'
                Assert-Bookmarks @("folder:$sample","folder:$other","folder:$missing")
                $center=[int]((Get-BookmarkPanel).Height*48/(Get-BookmarkPanel).Dpi)
                Send-BookmarkPoint 250 ($center+36)
                $clock=[Diagnostics.Stopwatch]::StartNew()
                while(![FavoriteInput]::CancelDirectory($app)){
                    if($clock.ElapsedMilliseconds -gt 3500){throw 'Missing owned directory picker'}
                    Start-Sleep -Milliseconds 40
                }
                Start-Sleep -Milliseconds 400
                Assert-Bookmarks @("folder:$sample","folder:$other","folder:$missing")
                Send-BookmarkPoint 264 155 'right'
                Send-BookmarkPoint 250 ($center+71)
                Assert-Bookmarks @("folder:$sample","folder:$other")
                if($OpenCheck){
                    # Only a newly created Explorer window at this exact, unique
                    # fixture directory may be closed. Never adjust a reused tab.
                    $shell=New-Object -ComObject Shell.Application
                    $existing=@($shell.Windows() | ForEach-Object { $_.HWND })
                    Send-BookmarkPoint 58 155
                    $clock=[Diagnostics.Stopwatch]::StartNew()
                    $opened=$false
                    do {
                        Start-Sleep -Milliseconds 180
                        foreach($view in $shell.Windows()){
                            if($view.HWND -in $existing){continue}
                            try{
                                if($view.Document.Folder.Self.Path -ceq $sample){
                                    $opened=$true
                                    $view.Quit()
                                    break
                                }
                            } catch { continue }
                        }
                    }while(!$opened -and $clock.ElapsedMilliseconds -lt 7000)
                    if(!$opened){throw 'Could not confirm an independent Explorer window for the fixture'}
                    Write-Host 'Confirmed Explorer at the exact bookmark path'
                    if(![WindowProbe]::Visible($app)){[WindowProbe]::Wake($app)}
                    Start-Sleep -Milliseconds 450
                }
                if([IO.File]::ReadAllText($stamp) -cne 'isolated test'){throw 'Folder contents changed'}
            }
        }
        [WindowProbe]::Close($app,(Get-BookmarkPanel))
        if(!$app.WaitForExit(5000)){throw 'Shutdown timed out'}
        Write-Host "Verified round $round"
    }finally{
        if(!$app.HasExited){
            $p=[WindowProbe]::Visible($app)
            if($p){[WindowProbe]::Close($app,$p)}
            if(!$app.WaitForExit(3000)){$app.Kill(); [void]$app.WaitForExit(1000)}
        }
        $app.Dispose()
    }
}
