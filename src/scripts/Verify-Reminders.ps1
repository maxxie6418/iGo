#requires -Version 7.0
# Only target windows of an isolated child. No desktop capture or global input.
[CmdletBinding()]
param([string]$Exe="$PSScriptRoot/../../.tmp/stage-d/iGo.exe",[switch]$Solid)
$ErrorActionPreference='Stop'
Set-StrictMode -Version Latest
if(!$IsWindows -or ![Environment]::Is64BitProcess){throw 'Requires Windows x64'}
if(!('WindowProbe' -as [type])){Add-Type -Path "$PSScriptRoot/WindowProbe.cs"}
if(!('ReminderProbe' -as [type])){Add-Type -Path "$PSScriptRoot/ReminderProbe.cs"}
if([WindowProbe]::Busy()){throw 'An existing instance is active'}
Add-Type -AssemblyName System.Drawing
$base=[IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp")
[void][IO.Directory]::CreateDirectory($base)
if([IO.File]::GetAttributes($base) -band [IO.FileAttributes]::ReparsePoint){throw 'Linked workspace refused'}
$run=Join-Path $base ('reminders-'+[guid]::NewGuid().ToString('N'))
$store=Join-Path $run 'iGo/rewrite'
[void][IO.Directory]::CreateDirectory($store)
$exePath=(Get-Item -LiteralPath $Exe).FullName
if([IO.Path]::GetExtension($exePath) -ine '.exe'){throw 'Invalid executable'}
$opts=[Diagnostics.ProcessStartInfo]::new($exePath)
$opts.UseShellExecute=$false
$opts.WorkingDirectory=$run
$opts.Environment['LOCALAPPDATA']=$run
$opts.ArgumentList.Add('--login')
function Write-TestDocument([string]$name,$data){
    [IO.File]::WriteAllText("$store/$name.json",(@{version=1;data=$data}|ConvertTo-Json -Depth 9 -Compress))
}
function Get-ReminderPanel([int]$height){
    $timer=[Diagnostics.Stopwatch]::StartNew()
    do{
        Start-Sleep -Milliseconds 60
        if($child.HasExited){throw 'Child exited'}
        $handle=[IntPtr]::Zero
        $size=[ReminderProbe]::Alarm($child,[ref]$handle)
        if(!$size){continue}
        if([Math]::Abs($size[1]*96/$size[2]-$height) -gt 2){continue}
        $expectedWidth=if($height -eq 121){304}else{300}
        if([Math]::Abs($size[0]*96/$size[2]-$expectedWidth) -gt 1){throw "Unexpected dialog width $($size[0])"}
        $panel=[WindowProbe+Panel]::new()
        $panel.Width=$size[0];$panel.Height=$size[1];$panel.Dpi=$size[2];$panel.Handle=$handle
        return $panel
    }while($timer.ElapsedMilliseconds -lt 8000)
    $current=[WindowProbe]::Visible($child)
    if($current){Save-ReminderCapture $current 'unmatched-editor' 'diagnostic'}
    throw "Missing reminder panel ($height)"
}
function Save-ReminderCapture($panel,[string]$name,[string]$shape='reminder'){
    Start-Sleep -Milliseconds 240
    $image=[Drawing.Bitmap]::new($panel.Width,$panel.Height,[Drawing.Imaging.PixelFormat]::Format24bppRgb)
    try{
        $g=[Drawing.Graphics]::FromImage($image)
        try{
            $g.Clear([Drawing.Color]::FromArgb(228,234,243))
            $dc=$g.GetHdc()
            try{
                # Preserve the original timeout even when the unexpected window has another shape.
                if($shape -eq 'diagnostic'){[WindowProbe]::Capture($child,$panel,$dc)}
                else{[WindowProbe]::CaptureRounded($child,$panel,$dc,$shape)}
            }finally{$g.ReleaseHdc($dc)}
        }finally{$g.Dispose()}
        $image.Save("$run/$name.png",[Drawing.Imaging.ImageFormat]::Png)
    }finally{$image.Dispose()}
    Write-Host "Verified $name"
}
function Invoke-ReminderClick($panel,[int]$x,[int]$y){
    [ReminderProbe]::Click($child,$panel.Handle,$x,$y)
    Start-Sleep -Milliseconds 400
}
function Read-ReminderDeadline{
    $entries=(Get-Content -Raw "$store/reminders.json"|ConvertFrom-Json).data
    if(!$entries.Count){return 0}
    if($entries.Count -ne 1 -or $entries[0].id -ne 'p1'){throw 'Lost paragraph association'}
    return $entries[0].at
}
function Assert-Deadline([long]$anchor,[int]$delta){
    $actual=Read-ReminderDeadline
    if($actual -lt $anchor+$delta -or $actual -gt $anchor+$delta+3){throw "Unexpected reminder time $actual"}
}
$text='把评审稿发给小林'
$body=($text.ToCharArray()|ForEach-Object{'\u'+[int][BitConverter]::ToInt16([BitConverter]::GetBytes([char]$_),0)+'?'}) -join ''
[IO.File]::WriteAllText("$store/note.rtf",'{\rtf1\ansi\uc1 '+$body+'}')
$hash=(Get-FileHash "$store/note.rtf").Hash
Write-TestDocument 'note-marks' @{next=1;anchors=@(,@(0,[ReminderProbe]::Anchor($text),'p1'));pin='p1';label=$text;quick=$false}
Write-TestDocument 'settings' @{hide_on_blur=$false;tools=@{media=$false}}
# The window DC excludes the desktop backdrop. Use solid material for color comparisons.
if($Solid){ Write-TestDocument 'interaction' @{frost=$false} }
$at=[DateTimeOffset]::UtcNow.ToUnixTimeSeconds()+4
Write-TestDocument 'reminders' @(@{id='p1';text=$text;at=$at})
Write-Host "Isolated windows $run"
$child=[Diagnostics.Process]::Start($opts)
try{
    Start-Sleep -Milliseconds 900
    if([WindowProbe]::Visible($child)){throw 'Expected hidden launch'}
    $alert=Get-ReminderPanel 121
    if([WindowProbe]::Visible($child) -or [DateTimeOffset]::UtcNow.ToUnixTimeSeconds() -lt $at){throw 'Unexpected early activation'}
    Save-ReminderCapture $alert '01-due'
    $now=[DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    Invoke-ReminderClick $alert 81 92
    Assert-Deadline $now 300
    $first=Read-ReminderDeadline
    [WindowProbe]::Wake($child)
    # The first visible frame can still be restoring the floating pin.
    $timer=[Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 80
        $main=[WindowProbe]::Visible($child)
        if($main -and $main.Fits(108) -and $main.Width -eq $main.Px(640)){break}
        if($timer.ElapsedMilliseconds -gt 5000){throw 'Floating pin did not reach 640 x 108'}
    } while ($true)
    Save-ReminderCapture $main '02-countdown' 'B'
    Invoke-ReminderClick $main 515 ([int][Math]::Round($main.Height*96/$main.Dpi)-30)
    $manage=Get-ReminderPanel 220
    Save-ReminderCapture $manage '03-manage'
    Invoke-ReminderClick $manage 150 114
    Assert-Deadline $first 900
    $note=[WindowProbe]::Visible($child)
    Save-ReminderCapture $note '04-note' 'main'
    if(!$note.Expanded){throw 'Did not return to the paragraph'}
    Invoke-ReminderClick $note 279 75
    Invoke-ReminderClick (Get-ReminderPanel 220) 150 195
    Assert-Deadline 0 0
    Invoke-ReminderClick $note 279 75
    $picker=Get-ReminderPanel 195
    Save-ReminderCapture $picker '05-new'
    $now=[DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    Invoke-ReminderClick $picker 57 87
    Assert-Deadline $now 300
    Invoke-ReminderClick $note 279 75
    Invoke-ReminderClick (Get-ReminderPanel 220) 260 156
    $changed=Read-ReminderDeadline
    if($changed%60 -ne 0 -or $changed -le $now){throw 'Failed to apply custom time'}
    Invoke-ReminderClick $note 279 75
    Invoke-ReminderClick (Get-ReminderPanel 220) 150 195
    Assert-Deadline 0 0
    [WindowProbe]::Close($child,$note)
    if(!$child.WaitForExit(5000)){throw 'Failed to exit'}
    if((Get-FileHash "$store/note.rtf").Hash -ne $hash -or (Get-Content -Raw "$store/note-marks.json"|ConvertFrom-Json).data.pin -ne 'p1'){throw 'Changed original note or Pin'}
    Write-Host 'Verified deadline, delays, change, removal and intact note with pin.'
}finally{
    if(!$child.HasExited){
        $panel=[WindowProbe]::Visible($child)
        if($panel){[WindowProbe]::Close($child,$panel)}
        if(!$child.WaitForExit(2000) -and !$child.HasExited){$child.Kill()}
    }
    $child.Dispose()
}
