#requires -Version 7.0
# Test B in a fresh profile using only a freshly generated tree. All key messages
# and control clicks are directed to our own panel. No Enter, global keys or file opens.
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
$interaction = Join-Path $store 'interaction.json'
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
# Keep the default split toolbar, with a deterministic opaque background.
[IO.File]::WriteAllText($interaction,'{"version":1,"data":{"frost":false}}')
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
function Invoke-FileButton([string]$Action) {
    Confirm-FileProfile
    $p = [WindowProbe]::Visible($app)
    if (!$p -or !$p.Expanded -or ![WindowProbe]::Resident($app)) { throw 'Missing owned expanded file panel' }
    if ($Action -eq 'clear' -and ![WindowProbe]::Matches($app,$p,'edited')) { throw 'Missing clear control' }
    [FileProbe]::Button($app,$p.Handle,$p.Dpi,$p.Height,$Action)
    Start-Sleep -Milliseconds 80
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
function Get-SelectedRows($Panel,[bool]$Dark,[bool]$Single=$false) {
    if ($Panel.Height -ge $Panel.Px(425)) {
        $start, $stride, $last = if ($Single) { 115,32,8 } else { 117,42,6 }
        foreach ($i in 0..$last) {
            if ([FileProbe]::Selected((Read-FilePixel $Panel 15 ($start+$stride*$i)),$Dark)) { $i }
        }
    } else {
        # A short work area scrolls the seven hits. Locate each highlighted
        # band without assuming that the first hit is still visible.
        $inside = $false
        for ($y=101; $Panel.Px($y+32) -lt $Panel.Height; $y+=10) {
            $hit = [FileProbe]::Selected((Read-FilePixel $Panel 15 $y),$Dark)
            if ($hit -and !$inside) { -1 }
            $inside = $hit
        }
    }
}
function Wait-FilePanel([string]$Stage,[string]$Mode,[int]$Rows=0,[switch]$Save,[switch]$Single,[switch]$Preview) {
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
        if ($Mode -in 'modes','detail','enabled','disabled','roots','single','double') {
            if (![FileProbe]::Settings($app,$p.Handle,$p.Dpi,$p.Height,$Mode)) { continue }
        } elseif ($Mode -in 'apps','appearance','browse') {
            $state = if ($Mode -eq 'apps') { 'home' } else { $Mode }
            if (![WindowProbe]::Matches($app,$p,$state)) { continue }
        } else {
            if (![FileProbe]::Files($app,$p.Handle,$p.Dpi,$p.Height)) { continue }
            $blank = $Mode -in 'blank','blank-folders'
            $state = if ($blank) { 'blank' } else { 'edited' }
            if (![WindowProbe]::Matches($app,$p,$state)) { continue }
            # Sample left padding, clear of the label and chevron.
            if (((Read-FilePixel $p 18 76) -eq 0xe7f5ff) -ne ($Mode -in 'folders','blank-folders')) { continue }
            if ([FileProbe]::Preview($app,$p.Handle,$p.Dpi) -ne [bool]$Preview) { continue }
            if (![FileProbe]::Rows($app,$p.Handle,$p.Dpi,$p.Height,$Rows,$Single)) { continue }
            # A stale snapshot may first show a valid row which moves down
            # as new hits arrive. The selection follows the item, not slot 0.
            $indices=@(Get-SelectedRows $p $false $Single)
            if ($blank) {
                if ($indices.Count) { continue }
                $script:previewIndex = -1
            } else {
                if ($indices.Count -ne 1) { continue }
                $script:previewIndex = $indices[0]
            }
        }
        if (!$anchor) { $script:anchor = $p }
        if ($Save) {
            if ($Mode -in 'apps','browse') { throw 'Cannot capture real application results' }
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

function Open-FileSettings([string]$Prefix) {
    Send-FileKey 0x70
    foreach ($i in 1..3) { Send-FileKey 0x27 }
    Wait-FilePanel "$Prefix-modes" modes
    Invoke-FileButton 'detail'
    Wait-FilePanel "$Prefix-settings" detail -Save
}
function Set-PreviewOption([bool]$Enabled,[string]$Prefix) {
    $before,$after = if ($Enabled) { 'disabled','enabled' } else { 'enabled','disabled' }
    Wait-FilePanel "$Prefix-before" $before
    Invoke-FileButton 'preview'
    Wait-FilePanel "$Prefix-after" $after -Save
    Invoke-FileButton 'save'
    Wait-FilePanel "$Prefix-saved" modes
    $path=Join-Path $store 'preview.json'
    for($attempt=0;$attempt -lt 80;$attempt++) {
        Start-Sleep -Milliseconds 50
        if([IO.File]::Exists($path) -and (([IO.File]::ReadAllText($path)|ConvertFrom-Json).data -eq $Enabled)){return}
    }
    throw "Preview preference was not persisted"
}
function Set-FileLayout([string]$Prefix,[bool]$Single) {
    Open-FileSettings $Prefix
    $before,$after = if ($Single) { 'double','single' } else { 'single','double' }
    Wait-FilePanel "$Prefix-before" $before
    Invoke-FileButton $after
    Wait-FilePanel "$Prefix-after" $after -Save
    Invoke-FileButton 'save'
    Wait-FilePanel "$Prefix-saved" modes
    for($attempt=0;$attempt -lt 80;$attempt++) {
        Start-Sleep -Milliseconds 50
        $prefs=([IO.File]::ReadAllText($interaction)|ConvertFrom-Json -AsHashtable).data
        if (!$prefs.frost -and [bool]$prefs['compact_files'] -eq $Single) {
            Send-FileKey 0x1b
            return
        }
    }
    throw "File layout was not persisted"
}
function Test-FilePreview {
    Open-FileSettings '12'
    Set-PreviewOption $true '13'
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
    Invoke-FileButton 'expand'
    Wait-FilePanel '15-open' files 7 -Preview
    $initial=$previewIndex
    # Save changes through the real file settings while the preview is open.
    Set-FileLayout '15-single' $true
    Wait-FilePanel '15-compact' files 7 -Single -Preview -Save
    if ($previewIndex -ne $initial) { throw 'Selection changed on switch to single rows' }
    Set-FileLayout '15-double' $false
    Wait-FilePanel '15-expanded' files 7 -Preview -Save
    if ($previewIndex -ne $initial) { throw 'Selection changed on switch to double rows' }
    $seenImage=$false
    for($i=0;$i -lt 7;$i++) {
        Start-Sleep -Milliseconds 330
        $p=[WindowProbe]::Visible($app)
        if(!$p -or !$p.Expanded -or $anchor.Top -ne $p.Top -or $anchor.Left -ne $p.Left){throw "Layout changed at preview $i"}
        if (![FileProbe]::Preview($app,$p.Handle,$p.Dpi)) { throw "Preview did not open at $i" }
        $indices=@(Get-SelectedRows $p $false)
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
    Invoke-FileButton 'expand'
    Wait-FilePanel '17-reopened' files 7 -Preview
    Invoke-FileButton 'clear'
    Wait-FilePanel '17-cleared' blank -Save
    Send-FileKey 0x56
    Wait-FilePanel '17-new-query' files 7
    Open-FileSettings '18'
    Set-PreviewOption $false '18'
    Send-FileKey 0x1b
    Wait-FilePanel '19-search-without-preview' files 7 -Save
    Confirm-FileProfile
    # Use the same seven known items after a theme change. Re-enable
    # explicitly and confirm settings did not reopen content automatically.
    Open-FileSettings '20'
    Set-PreviewOption $true '20'
    Send-FileKey 0x1b
    Wait-FilePanel '21-reenabled' files 7
    Send-FileKey 0x70
    Send-FileKey 0x27
    Wait-FilePanel '21-appearance' appearance
    $p=[WindowProbe]::Visible($app)
    [WindowProbe]::ToggleFirstSetting($app,$p,$false)
    Start-Sleep -Milliseconds 350
    Send-FileKey 0x1b
    Start-Sleep -Milliseconds 450
    $p=[WindowProbe]::Visible($app)
    if(!$p.Expanded -or (Read-FilePixel $p 348 14) -ne 0x24292d -or [FileProbe]::Preview($app,$p.Handle,$p.Dpi)){throw 'Unexpected dark file layout'}
    Invoke-FileButton 'expand'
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
        if (!$p -or !$p.Expanded -or [FileProbe]::Preview($app,$p.Handle,$p.Dpi)) {continue}
        # A transient empty list during refresh is not proof of deselection.
        if (![FileProbe]::Rows($app,$p.Handle,$p.Dpi,$p.Height,7,$false)) {continue}
        $selected=@(Get-SelectedRows $p $true)
        if (!$selected.Count -and (Read-FilePixel $p 348 14) -eq 0x24292d) {break}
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
            if ($p -and $p.Expanded -and [FileProbe]::Files($app,$p.Handle,$p.Dpi,$p.Height) -and
                [FileProbe]::Selected((Read-FilePixel $p 15 117),$true) -and
                [FileProbe]::Preview($app,$p.Handle,$p.Dpi) -eq $preview -and
                [FileProbe]::Rows($app,$p.Handle,$p.Dpi,$p.Height,4,$false)) { break }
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
                foreach ($y in 119..133) {
                    foreach ($x in 61..208) {
                        $r=[int]$bmp.GetPixel($p.Px($x),$p.Px($y+42*$i)).R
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
        if (!$preview) { Invoke-FileButton 'expand' }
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
    # Confirm the service and all three actual standard path toggles before
    # switching modes. Entering file mode warms the index even before typing.
    Open-FileSettings $Prefix
    foreach ($i in 1..6) { Send-FileKey 0x28 }
    Wait-FilePanel "$Prefix-roots" roots -Save
    Send-FileKey 0x1b
    Wait-FilePanel "$Prefix-closed" modes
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
    $start = [Diagnostics.Stopwatch]::StartNew()
    Send-FileKey 9
    Confirm-FileSnapshot 3
    Wait-FilePanel '02-tab' blank -Save
    Send-FileKey 0x56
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
    Wait-FilePanel '06-back' blank -Save
    # An index refresh and keyboard navigation must not restore a stale hit.
    [IO.File]::WriteAllText($added,'')
    Confirm-FileSnapshot 4
    Send-FileKey 0x28
    Wait-FilePanel '06-refreshed' blank
    [IO.File]::Delete($added)
    Confirm-FileSnapshot 3
    Send-FileKey 8
    Wait-FilePanel '06-empty-back' blank
    Send-FileKey 0x1b
    Wait-FilePanel '07-exit' browse
    Send-FileKey 0xbf
    Wait-FilePanel '08-prefix' blank
    Send-FileKey 0xbf
    Wait-FilePanel '08-folder-prefix' blank-folders
    Send-FileKey 0x56
    Wait-FilePanel '08-folders' folders 1 -Save
    Invoke-FileButton 'clear'
    Wait-FilePanel '09-clear' blank-folders -Save
    Send-FileKey 0x56
    Wait-FilePanel '09-query' folders 1
    Send-FileKey 0x1b
    Wait-FilePanel '09-cleared' blank-folders
    Send-FileKey 0x1b
    Wait-FilePanel '09-unfiltered' blank
    Send-FileKey 0x1b
    Wait-FilePanel '09-released' browse
    Stop-FileInstance
    if ([WindowProbe]::Busy()) { throw 'Resident not released' }
    $hash = (Get-FileHash -LiteralPath $snapshot).Hash
    Start-FileInstance '10'
    Send-FileKey 9
    Wait-FilePanel '10-tab' blank
    Send-FileKey 0x56
    Wait-FilePanel '11-restored' files 2 -Save
    Confirm-FileSnapshot 3
    if ((Get-FileHash -LiteralPath $snapshot).Hash -ne $hash) { throw 'Snapshot changed unexpectedly' }
    Confirm-FileProfile
    Test-FilePreview
} finally { Stop-FileInstance }
if ([WindowProbe]::Busy()) { throw 'Resident not released on exit' }
Write-Host 'Verified isolated blank searches, live changes, clearing and scope, restart, single and double rows, preview, preferences and exit.'
