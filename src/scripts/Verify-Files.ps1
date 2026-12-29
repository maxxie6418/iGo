#requires -Version 7.0
# Test B in a fresh profile using only a freshly generated tree. All key messages
# are directed to our own panel. Only the two preview controls receive clicks. No Enter, global keys or file opens.
[CmdletBinding()]
param([string]$Exe = "$PSScriptRoot/../target/release/iGo.exe",
      [ValidateRange(0,10000)][int]$SampleFiles=0)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Use Windows x64 PowerShell 7' }
if (!('WindowProbe' -as [type])) { Add-Type -Path "$PSScriptRoot/WindowProbe.cs" }
if (!('FileProbe' -as [type])) { Add-Type -Path "$PSScriptRoot/FileProbe.cs" }
Add-Type -AssemblyName System.Drawing
if ([WindowProbe]::Busy()) { throw 'An instance already exists. No messages sent.' }
$binary = (Get-Item -LiteralPath $Exe).FullName
if (![IO.File]::Exists($binary) -or [IO.Path]::GetExtension($binary) -ine '.exe') { throw 'Invalid test executable' }
$base = [IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp")
[void][IO.Directory]::CreateDirectory($base)
if ([IO.File]::GetAttributes($base) -band [IO.FileAttributes]::ReparsePoint) { throw 'Linked workspace refused' }
$run = Join-Path $base ('bcheck-' + [guid]::NewGuid().ToString('N'))
$tree = Join-Path $run 'tree'
$profiles = Join-Path $run 'profile'
$store = Join-Path $profiles 'iGo/rewrite'
$settings = Join-Path $store 'settings.json'
$snapshot = Join-Path $store 'cache/files.bin'
[void](New-Item -Path $run -ItemType Directory)
[void][IO.Directory]::CreateDirectory($store)
[void][IO.Directory]::CreateDirectory((Join-Path $tree 'view'))
[IO.File]::WriteAllText((Join-Path $tree 'view.txt'),'')
[IO.File]::WriteAllText((Join-Path $tree 'notes.txt'),'')
for($i=0;$i -lt $SampleFiles;$i++){
    [IO.File]::WriteAllText((Join-Path $tree ('样本-{0:D5}.txt' -f $i)),'')
}
$files = @{ enabled=$true; standard=@($false,$false,$false); extra=@($tree) }
$json = @{ version=1; data=@{icons=$false;hide_on_blur=$false;files=$files;tools=@{media=$false}} } | ConvertTo-Json -Depth 6 -Compress
[IO.File]::WriteAllText($settings,$json)
$anchor = $null
$app = $null
$report = Join-Path $run 'states.csv'
Write-Host "Isolated file verification: $run"

function Confirm-FileProfile {
    $prefs = [IO.File]::ReadAllText($settings) | ConvertFrom-Json
    $f = $prefs.data.files
    if ($prefs.version -ne 1 -or $prefs.data.icons -or !$f.enabled -or
        $f.standard.Count -ne 3 -or ($f.standard -contains $true) -or
        $f.extra.Count -ne 1 -or $f.extra[0] -cne $tree -or
        ([IO.File]::GetAttributes($tree) -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Refusing to enter file mode outside the isolated tree'
    }
}

function Confirm-FileSnapshot([int]$Rows) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($app.HasExited) { throw 'Unexpected exit waiting for snapshot' }
        if ([IO.File]::Exists($snapshot)) {
            $info = Get-Item -LiteralPath $snapshot
            if ($info.Length -gt (65536 + $SampleFiles*64) -or ($info.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw 'Unexpected snapshot size or link'
            }
            $bytes = [IO.File]::ReadAllBytes($snapshot)
            $end = [Array]::IndexOf($bytes,[byte]10)
            if ($end -lt 10 -or [Text.Encoding]::ASCII.GetString($bytes,0,8) -cne 'ISFSB001') {
                throw 'Snapshot header mismatch'
            }
            $configured = [Text.Encoding]::UTF8.GetString($bytes,8,$end-8) | ConvertFrom-Json -NoEnumerate
            if ($configured.Count -ne 1 -or $configured[0] -cne $tree) { throw 'Unexpected search scope' }
            # One root, fingerprint and frame length, followed by the core index.
            $frame = $end + 17
            if ([BitConverter]::ToUInt64($bytes,$frame-8) -ne ($bytes.Length-$frame) -or
                [Text.Encoding]::ASCII.GetString($bytes,$frame,8) -cne 'ISPF0001') {
                throw 'File index frame mismatch'
            }
            if ([BitConverter]::ToUInt32($bytes,$frame+8) -eq ($Rows+$SampleFiles)) { return }
        }
        Start-Sleep -Milliseconds 40
    } while ($clock.ElapsedMilliseconds -lt 8000)
    throw "Missing expected snapshot with $Rows rows"
}

function Send-FileKey([int]$Code) {
    $p = [WindowProbe]::Visible($app)
    if (!$p -or ![WindowProbe]::Resident($app)) { throw 'No visible owned test panel' }
    if ($Code -in 9,0xbf,0x56) { Confirm-FileProfile }
    if ($Code -in 9,0xbf,0x28) {
        [FileProbe]::Key($app,$p.Handle,$Code)
    } else { [WindowProbe]::Key($app,$p,$Code) }
    Start-Sleep -Milliseconds 50
}
function Read-FilePixel($Panel,[int]$X,[int]$Y) {
    [FileProbe]::Pixel($app,$Panel.Handle,$Panel.Px($X),$Panel.Px($Y))
}
function Save-FilePanel($Panel,[string]$Stage) {
    $bmp = [Drawing.Bitmap]::new($Panel.Width,$Panel.Height,[Drawing.Imaging.PixelFormat]::Format24bppRgb)
    try {
        $graphics = [Drawing.Graphics]::FromImage($bmp)
        try {
            $dc = $graphics.GetHdc()
            try { [WindowProbe]::Capture($app,$Panel,$dc) } finally { $graphics.ReleaseHdc($dc) }
        } finally { $graphics.Dispose() }
        $bmp.Save((Join-Path $run "$Stage.png"),[Drawing.Imaging.ImageFormat]::Png)
    } finally { $bmp.Dispose() }
}
function Get-SelectedRows($Panel,[int]$Color) {
    if ($Panel.Height -ge $Panel.Px(420)) {
        foreach ($i in 0..6) {
            if ((Read-FilePixel $Panel 15 (121+46*$i)) -eq $Color) { $i }
        }
    } else {
        # A short work area scrolls the seven hits. Locate each highlighted
        # band without assuming that the first hit is still visible.
        $inside = $false
        for ($y=100; $Panel.Px($y) -lt $Panel.Height; $y+=10) {
            $hit = (Read-FilePixel $Panel 15 $y) -eq $Color
            if ($hit -and !$inside) { -1 }
            $inside = $hit
        }
    }
}
function Wait-FilePanel([string]$Stage,[string]$Mode,[int]$Rows=0,[switch]$Save) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $visible = ''
    do {
        Start-Sleep -Milliseconds 25
        if ($app.HasExited) { throw "Unexpected exit at $Stage" }
        $p = [WindowProbe]::Visible($app)
        if (!$p -or ![WindowProbe]::Resident($app) -or $p.Dpi -le 0) { continue }
        $visible = "$($p.Width)x$($p.Height) dpi=$($p.Dpi)"
        if ($Mode -ne 'apps' -and !$p.Expanded) { continue }
        if ($anchor -and ($anchor.Left -ne $p.Left -or $anchor.Top -ne $p.Top)) { throw "Anchor moved at $Stage" }
        if ($Mode -eq 'settings') {
            if ((Read-FilePixel $p 109 201) -ne 0xe7f5ff) { continue }
            # Confirm the file tab is enabled and ALL three actual standard folder
            # switches are off before the first non-empty query can create a worker.
            if ((Read-FilePixel $p 555 121) -ne 0x228be6) { continue }
            $disabled = 0
            foreach ($y in 213,259,305) {
                if ((Read-FilePixel $p 576 $y) -eq 0xdee2e6) { $disabled++ }
            }
            if ($disabled -ne 3) { continue }
        } elseif ($Mode -in 'apps','query','browse') {
            $state = switch ($Mode) { 'apps' { 'home' } 'browse' { 'browse' } 'query' { 'results' } }
            if (![WindowProbe]::Matches($app,$p,$state)) { continue }
        } else {
            if ((Read-FilePixel $p 484 73) -ne 0xffffff -or (Read-FilePixel $p 457 73) -ne 0xf1f3f5) { continue }
            if ($Mode -eq 'empty') {
                if (![WindowProbe]::Matches($app,$p,'prompt') -or ![WindowProbe]::Matches($app,$p,'blank')) { continue }
            } elseif ($Rows -eq 7) {
                if ((Read-FilePixel $p 400 100) -eq 0xe9ecef) { continue }
                if ($p.Height -ge $p.Px(420) -and ![FileProbe]::Rows($app,$p.Handle,$p.Dpi,$p.Height,7)) { continue }
                # A stale snapshot may first show a valid row which moves down
                # as new hits arrive. The selection follows the item, not slot 0.
                $indices=@(Get-SelectedRows $p 0xe7f5ff)
                if($indices.Count -ne 1){continue}
                $script:previewIndex=$indices[0]
            } elseif (![WindowProbe]::Matches($app,$p,'selected') -or
                    ![FileProbe]::Rows($app,$p.Handle,$p.Dpi,$p.Height,$Rows)) { continue }
            if ($Mode -eq 'folders' -and (Read-FilePixel $p 48 69) -ne 0xe7f5ff) { continue }
        }
        if (!$anchor) { $script:anchor = $p }
        if ($Save) {
            if ($Mode -in 'apps','query','browse') { throw 'Cannot capture real application results' }
            Save-FilePanel $p $Stage
        }
        $app.Refresh()
        [pscustomobject]@{stage=$Stage;mode=$Mode;left=$p.Left;top=$p.Top;width=$p.Width;height=$p.Height
            dpi=$p.Dpi;handles=$app.HandleCount;private_ws=[WindowProbe]::PrivateWorkingSet($app)
            total_ws=$app.WorkingSet64;commit=$app.PrivateMemorySize64} | Export-Csv -LiteralPath $report -Append -UseQuotes AsNeeded
        return
    } while ($clock.ElapsedMilliseconds -lt 8000)
    throw "Timeout at $Stage ($visible), expected mode=$Mode rows=$Rows"
}

function Set-PreviewOption([bool]$Enabled) {
    $p=[WindowProbe]::Visible($app)
    [FileProbe]::PreviewButton($app,$p.Handle,$p.Dpi,$true)
    $path=Join-Path $store 'preview.json'
    for($attempt=0;$attempt -lt 80;$attempt++) {
        Start-Sleep -Milliseconds 50
        if([IO.File]::Exists($path) -and (([IO.File]::ReadAllText($path)|ConvertFrom-Json).data -eq $Enabled)){return}
    }
    throw "Preview preference was not persisted"
}
function Test-FilePreview {
    Send-FileKey 0x70
    Send-FileKey 0x27
    Send-FileKey 0x27
    Wait-FilePanel '12-preview-off' settings -Save
    Set-PreviewOption $true
    Wait-FilePanel '13-preview-enabled' settings -Save
    Stop-FileInstance
    [IO.File]::WriteAllText((Join-Path $tree 'view.txt'),"川西自驾路线  ·  第一天 前往新都桥。第二天清晨沿河谷出发。")
    foreach ($name in 'v-旅行预算.xlsx','v-清单.pdf','v-川西行程.docx','v-预算复核.csv') {
        [IO.File]::WriteAllText((Join-Path $tree $name),'sample')
    }
    $bitmap=[Drawing.Bitmap]::new(320,180)
    try {
        $canvas=[Drawing.Graphics]::FromImage($bitmap)
        try {
            $canvas.Clear([Drawing.Color]::FromArgb(36,130,184))
            $canvas.FillEllipse([Drawing.Brushes]::Wheat,224,22,36,36)
            $canvas.FillPolygon([Drawing.Brushes]::SteelBlue,[Drawing.Point[]]@(
                [Drawing.Point]::new(0,140),[Drawing.Point]::new(80,60),[Drawing.Point]::new(210,180),[Drawing.Point]::new(0,180)))
        } finally { $canvas.Dispose() }
        $bitmap.Save((Join-Path $tree 'v-湖光.png'),[Drawing.Imaging.ImageFormat]::Png)
    } finally { $bitmap.Dispose() }
    Start-FileInstance '14'
    Send-FileKey 9
    Send-FileKey 0x56
    Confirm-FileSnapshot 8
    Wait-FilePanel '15-closed' files 7 -Save
    $p=[WindowProbe]::Visible($app)
    [FileProbe]::PreviewButton($app,$p.Handle,$p.Dpi,$false)
    $seenImage=$false
    for($i=0;$i -lt 7;$i++) {
        Start-Sleep -Milliseconds 330
        $p=[WindowProbe]::Visible($app)
        if(!$p -or !$p.Expanded -or $anchor.Top -ne $p.Top -or $anchor.Left -ne $p.Left){throw "Layout changed at preview $i"}
        if ((Read-FilePixel $p 400 100) -ne 0xe9ecef) { throw "Preview did not open at $i" }
        $indices=@(Get-SelectedRows $p 0xe7f5ff)
        if ($indices.Count -ne 1 -or ($previewIndex -ge 0 -and $indices[0] -ne ($previewIndex+$i)%7)) {
            throw "Missing selection $i"
        }
        if ((Read-FilePixel $p 530 150) -eq 0x2482b8) { $seenImage=$true }
        Save-FilePanel $p "16-preview-$i"
        Send-FileKey 0x28
    }
    if(!$seenImage){throw 'Decoded sample image was not visible'}
    Send-FileKey 0x1b
    Wait-FilePanel '17-closed' files 7 -Save
    Send-FileKey 0x70
    Send-FileKey 0x27
    Send-FileKey 0x27
    Wait-FilePanel '18-settings' settings
    Set-PreviewOption $false
    Send-FileKey 0x1b
    Wait-FilePanel '19-search-without-preview' files 7 -Save
    Confirm-FileProfile
    # Use the same seven known items after a theme change. Re-enable
    # explicitly and confirm settings did not reopen content automatically.
    Send-FileKey 0x70
    Send-FileKey 0x27
    Send-FileKey 0x27
    Wait-FilePanel '20-settings' settings
    Set-PreviewOption $true
    Send-FileKey 0x1b
    Wait-FilePanel '21-reenabled' files 7
    Send-FileKey 0x70
    Start-Sleep -Milliseconds 300
    $p=[WindowProbe]::Visible($app)
    [WindowProbe]::ToggleFirstSetting($app,$p,$false)
    Start-Sleep -Milliseconds 350
    Send-FileKey 0x1b
    Start-Sleep -Milliseconds 450
    $p=[WindowProbe]::Visible($app)
    if(!$p.Expanded -or (Read-FilePixel $p 530 150) -ne 0x20232a){throw 'Unexpected dark file layout'}
    [FileProbe]::PreviewButton($app,$p.Handle,$p.Dpi,$false)
    $seenImage=$false
    for($i=0;$i -lt 7;$i++){
        Start-Sleep -Milliseconds 320
        $p=[WindowProbe]::Visible($app)
        if ((Read-FilePixel $p 530 150) -eq 0x2482b8) {
            Save-FilePanel $p '22-dark'
            $seenImage=$true
            break
        }
        Send-FileKey 0x28
    }
    if(!$seenImage){throw 'Missing image in dark preview'}
    Confirm-FileProfile
    # Rename only the PNG created by this run. The same-name new file must
    # not inherit selection, content, or a pending action from its predecessor.
    $image=Join-Path $tree 'v-湖光.png'
    [IO.File]::Move($image,(Join-Path $tree 'changed.png'))
    [IO.File]::WriteAllText($image,'replacement')
    Confirm-FileSnapshot 9
    for($i=0;$i -lt 70;$i++){
        Start-Sleep -Milliseconds 100
        $p=[WindowProbe]::Visible($app)
        if (!$p -or !$p.Expanded -or (Read-FilePixel $p 400 100) -eq 0x333843) {continue}
        # A transient empty list during refresh is not proof of deselection.
        if ($p.Height -ge $p.Px(420) -and ![FileProbe]::Rows($app,$p.Handle,$p.Dpi,$p.Height,7)) {continue}
        $selected=@(Get-SelectedRows $p 0x193d5f)
        if (!$selected.Count -and (Read-FilePixel $p 530 150) -eq 0x20232a) {break}
    }
    if ($i -ge 70) {throw 'Replacement retained selection or prior preview'}
    Save-FilePanel $p '23-replaced'
    Confirm-FileProfile
    Test-FileParentHints
}
function Test-FileParentHints {
    # Same name and long trailing folders, varying by both year and branch.
    # The isolated fixture is already in dark mode with preview enabled.
    $suffix = '年度项目资料/产品及服务规划/视觉设计与开发记录/原型与产品设计验收/预算汇总'
    foreach ($year in '2025','2026') {
        foreach ($branch in '杭州分部','成都分部') {
            $dir = Join-Path $tree "$year/$branch/$suffix"
            [void][IO.Directory]::CreateDirectory($dir)
            [IO.File]::WriteAllText((Join-Path $dir 'vv-年度预算.xlsx'),'sample')
        }
    }
    Confirm-FileSnapshot 39
    Send-FileKey 0x56
    foreach ($stage in '24-names-full','25-names-preview') {
        $preview = $stage -eq '25-names-preview'
        for ($attempt = 0; $attempt -lt 70; $attempt++) {
            Start-Sleep -Milliseconds 100
            $p = [WindowProbe]::Visible($app)
            if ($p -and $p.Expanded -and (Read-FilePixel $p 484 73) -eq 0x404d61 -and
                (Read-FilePixel $p 15 121) -eq 0x193d5f -and
                ((Read-FilePixel $p 400 100) -eq 0x333843) -eq $preview -and
                [FileProbe]::Rows($app,$p.Handle,$p.Dpi,$p.Height,4)) { break }
        }
        if ($attempt -eq 70 -or $p.Top -ne $anchor.Top -or $p.Left -ne $anchor.Left) {
            throw "Unexpected same-name layout at $stage"
        }
        Save-FilePanel $p $stage
        $bmp = [Drawing.Bitmap]::new((Join-Path $run "$stage.png"))
        try {
            # Compare only muted path lines. Ignore selection background,
            # icons, filenames and trailing actions. All six pairs must differ.
            $lines = @()
            foreach ($i in 0..3) {
                $line = [Collections.Generic.List[int]]::new()
                $ink = 0
                foreach ($y in 123..138) {
                    foreach ($x in 61..208) {
                        $r=[int]$bmp.GetPixel($p.Px($x),$p.Px($y+46*$i)).R
                        if ($r -gt 120) { $ink++ }
                        $line.Add($r)
                    }
                }
                if ($ink -lt 30) { throw "Missing parent hint $i at $stage" }
                foreach ($other in $lines) {
                    $different=0
                    for ($k=0; $k -lt $line.Count; $k++) {
                        if ([Math]::Abs($line[$k]-$other[$k]) -gt 60) { $different++ }
                    }
                    if ($different -lt 8) { throw "Indistinguishable parent hint $i at $stage" }
                }
                $lines += ,$line
            }
        } finally { $bmp.Dispose() }
        if (!$preview) { [FileProbe]::PreviewButton($app,$p.Handle,$p.Dpi,$false) }
    }
    Write-Host 'Verified four distinct year and branch hints before and after preview expansion.'
}
function Start-FileInstance([string]$Prefix) {
    Confirm-FileProfile
    if ([WindowProbe]::Busy()) { throw 'An instance appeared before startup' }
    $options = [Diagnostics.ProcessStartInfo]::new($binary)
    $options.UseShellExecute = $false
    $options.CreateNoWindow = $true
    $options.WorkingDirectory = $run
    $options.Environment['LOCALAPPDATA'] = $profiles
    $script:app = [Diagnostics.Process]::Start($options)
    Start-Sleep -Milliseconds 700
    Wait-FilePanel "$Prefix-home" apps
    Send-FileKey 0x70
    Send-FileKey 0x27
    Send-FileKey 0x27
    Wait-FilePanel "$Prefix-settings" settings -Save
    Send-FileKey 0x1b
    Wait-FilePanel "$Prefix-ready" apps
    Send-FileKey 9
    Wait-FilePanel "$Prefix-first-tab" browse
}
function Stop-FileInstance {
    if (!$app) { return }
    try {
        if (!$app.HasExited) {
            $p = [WindowProbe]::Visible($app)
            if ($p) { [WindowProbe]::Close($app,$p) }
            if (!$app.WaitForExit(5000)) {
                if (!$app.HasExited) { $app.Kill(); [void]$app.WaitForExit(1500) }
                throw 'Test process did not exit normally'
            }
        }
    } finally { $app.Dispose(); $script:app = $null }
}
try {
    Start-FileInstance '01'
    if ([IO.File]::Exists($snapshot)) { throw 'File index created before entering file mode' }
    Send-FileKey 9
    Start-Sleep -Milliseconds 350
    Wait-FilePanel '02-tab' empty -Save
    if ([IO.File]::Exists($snapshot)) { throw 'File index created by an empty file query' }
    $start = [Diagnostics.Stopwatch]::StartNew()
    Send-FileKey 0x56
    Confirm-FileSnapshot 3
    Wait-FilePanel '03-query' files 2 -Save
    Write-Host "New snapshot and first results sampled after $($start.ElapsedMilliseconds) ms, $($SampleFiles+3) entries, includes probe waits and capture."
    $added = Join-Path $tree 'vzz-new.txt'
    [IO.File]::WriteAllText($added,'')
    Wait-FilePanel '04-added' files 3 -Save
    Confirm-FileSnapshot 4
    $renamed = Join-Path $tree 'other.txt'
    [IO.File]::Move($added,$renamed)
    Wait-FilePanel '05-renamed' files 2
    [IO.File]::Delete($renamed)
    Confirm-FileSnapshot 3
    Send-FileKey 8
    Start-Sleep -Milliseconds 350
    Wait-FilePanel '06-back' query
    Send-FileKey 0x1b
    Wait-FilePanel '07-clear' browse
    Send-FileKey 0xbf
    Send-FileKey 0xbf
    Send-FileKey 0x56
    Wait-FilePanel '08-folders' folders 1 -Save
    Send-FileKey 8
    Start-Sleep -Milliseconds 350
    Wait-FilePanel '09-released' query
    Stop-FileInstance
    if ([WindowProbe]::Busy()) { throw 'Resident not released' }
    $hash = (Get-FileHash -LiteralPath $snapshot).Hash
    Start-FileInstance '10'
    Send-FileKey 9
    Wait-FilePanel '10-tab' empty
    Send-FileKey 0x56
    Wait-FilePanel '11-restored' files 2 -Save
    Confirm-FileSnapshot 3
    if ((Get-FileHash -LiteralPath $snapshot).Hash -ne $hash) { throw 'Snapshot changed unexpectedly' }
    Confirm-FileProfile
    Test-FilePreview
} finally { Stop-FileInstance }
if ([WindowProbe]::Busy()) { throw 'Resident not released on exit' }
Write-Host 'Verified isolated file mode, live changes, folder restriction, restart, preview, independent preference and exit.'
