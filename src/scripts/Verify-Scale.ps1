#requires -Version 7.0
# Override Slint's *process-local* scale. Exercises real Skia layout, not a
# change to Windows display settings or a physical cross-monitor transition.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $Exe,
    [ValidateSet(100,125,150,175,200)][int[]] $Percent = @(100,125,150,175,200)
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Windows x64 required' }
$binary = Get-Item -LiteralPath $Exe
if ($binary.Name -ine 'iGo.exe' -or ($binary.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Expected iGo.exe'
}
Add-Type -Path "$PSScriptRoot/WindowProbe.cs"
Add-Type -Path "$PSScriptRoot/FileProbe.cs"
Add-Type -AssemblyName System.Drawing
$base = [IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp")
[void][IO.Directory]::CreateDirectory($base)
if ([IO.File]::GetAttributes($base) -band [IO.FileAttributes]::ReparsePoint) { throw 'Linked test root' }
$run = Join-Path $base ('scale-' + [guid]::NewGuid().ToString('N'))
Write-Host "Isolated scale verification: $run"

function Save-ScaleFrame($Panel, [string]$Label) {
    $bmp = [Drawing.Bitmap]::new($Panel.Width,$Panel.Height,[Drawing.Imaging.PixelFormat]::Format24bppRgb)
    try {
        $graphics = [Drawing.Graphics]::FromImage($bmp)
        try {
            $dc = $graphics.GetHdc()
            try { [WindowProbe]::Capture($app,$Panel,$dc) } finally { $graphics.ReleaseHdc($dc) }
        } finally { $graphics.Dispose() }
        $bmp.Save("$run/$case-$Label.png",[Drawing.Imaging.ImageFormat]::Png)
    } finally { $bmp.Dispose() }
}
function Confirm-ScaleFrame([string]$Label, [int]$Index) {
    $isSettings = $Label.StartsWith('settings-')
    $single = $Label -eq 'single'
    if ($single) {
        $x=348; $y=14
        $expected = if ($dark) {0x24292d} else {0xf4f6f8}
    } elseif ($Label -in 'settings-quick','settings-hints','settings-scroll') {
        # Keyboard navigation reveals the selected row if the work area is short.
        $x=430; $y=[Math]::Min([double](121 + 46*$Index),$settingsHeight / $scale - 24)
        $expected = if ($dark) {0x253849} else {0xf1f8ff}
    } elseif ($isSettings) {
        $x=109; $y=121 + $Index*40
        $expected = if ($dark) {0x193d5f} else {0xe7f5ff}
    } else {
        $x=484 + $Index*27; $y=73
        $expected = if ($dark) {0x39404e} else {0xffffff}
    }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 70
        if ($app.HasExited) { throw "Exited during $case $Label" }
        $panel = [WindowProbe]::Visible($app)
        if (!$panel -or ![WindowProbe]::Resident($app)) { continue }
        $height = if ($single) {[WindowProbe]::SingleHeight} else {[WindowProbe]::ExpandedHeight}
        $correctSize = [Math]::Abs($panel.Width - 640*$scale) -le 1 -and
            [Math]::Abs($panel.Height - [Math]::Min([double]$panel.Space,$height*$scale)) -le 1
        if (!$correctSize) { continue }
        $pixel = [FileProbe]::Pixel($app,$panel.Handle,[int]($x*$scale),[int]($y*$scale))
        if ($pixel -ne $expected) { continue }
        if ($Label -eq 'apps') {
            # A fresh profile has an empty prompt after the first Down.
            $prompt = if ($dark) {0x193d5f} else {0xe7f5ff}
            if ([FileProbe]::Pixel($app,$panel.Handle,[int](23*$scale),[int](121*$scale)) -ne $prompt) { continue }
        }
        if ($Label -eq 'settings-3') {
            # All four public modes are enabled and media is disabled.
            $enabled = 0
            foreach ($row in 0..4) {
                if ([FileProbe]::Pixel($app,$panel.Handle,[int](525*$scale),[int]((119 + 46*$row)*$scale)) -eq 0x2182e4) { $enabled++ }
            }
            if ($enabled -ne 4) { continue }
        }
        if ($Label -in 'settings-quick','settings-hints') {
            # Both switches are off in this fixture. Confirm the thumb on the left.
            if ([FileProbe]::Pixel($app,$panel.Handle,[int](592*$scale),[int]($y*$scale)) -ne 0xffffff) { continue }
        }
        if ($Label -eq 'note' -and ![WindowProbe]::NoteFocused($app,$panel)) { continue }
        if (!$isSettings -and !$single) {
            # The settings background can match a selected segment. Require an
            # inactive segment too, especially when returning to translation.
            $otherX = if ($Index -eq 0) {511} else {484}
            $idle = if ($dark) {0x343a3f} else {0xe8edf2}
            if ([FileProbe]::Pixel($app,$panel.Handle,[int]($otherX*$scale),[int](73*$scale)) -ne $idle) { continue }
        }
        if ($anchor -and ($panel.Left -ne $anchor.Left -or $panel.Top -ne $anchor.Top)) {
            throw "Moved from $($anchor.Left),$($anchor.Top) to $($panel.Left),$($panel.Top) during $case $Label"
        }
        if ($isSettings -and $settingsHeight -and $settingsHeight -ne $panel.Height) {
            throw "Settings changed height during $case $Label"
        }
        $frame = [WindowProbe]::Frame($app,$panel)
        Save-ScaleFrame $panel $Label
        [pscustomobject]@{ case=$case; stage=$Label; dpi=$panel.Dpi; x=$panel.Left; y=$panel.Top
            width=$panel.Width; height=$panel.Height; frame=$frame } |
            Export-Csv -LiteralPath "$run/results.csv" -Append -UseQuotes AsNeeded
        return $panel
    } while ($clock.ElapsedMilliseconds -lt 5500)
    if ($panel) { Save-ScaleFrame $panel "failed-$Label" }
    throw "Unexpected panel size or active control in $case $Label"
}
foreach ($value in ($Percent | Select-Object -Unique)) {
    $scale = $value / 100.0
    foreach ($dark in $false,$true) {
        if ([WindowProbe]::Busy()) { throw 'Active instance detected; no messages sent' }
        $case = "$value-" + $(if($dark){'dark'}else{'light'})
        $profileRoot = Join-Path $run $case
        $store = Join-Path $profileRoot 'iGo/rewrite'
        [void][IO.Directory]::CreateDirectory($store)
        $prefs = @{dark=$dark; icons=$false; hide_on_blur=$false; tools=@{media=$false}
            files=@{enabled=$true;standard=@($false,$false,$false);extra=@()}}
        $data = @{version=1;data=$prefs} | ConvertTo-Json -Compress -Depth 6
        [IO.File]::WriteAllText("$store/settings.json",$data)
        [IO.File]::WriteAllText("$store/panel.json",'{"version":1,"data":{"status":false}}')
        [IO.File]::WriteAllText("$store/interaction.json",'{"version":1,"data":{"frost":false,"search_hints":false}}')
        $options = [Diagnostics.ProcessStartInfo]::new($binary.FullName)
        $options.UseShellExecute=$false
        $options.CreateNoWindow=$true
        $options.WorkingDirectory=$profileRoot
        $options.Environment['LOCALAPPDATA']=$profileRoot
        $options.Environment['SLINT_SCALE_FACTOR']=$scale.ToString([Globalization.CultureInfo]::InvariantCulture)
        $anchor=$null
        $settingsHeight=0
        $app=[Diagnostics.Process]::Start($options)
        try {
            $anchor=Confirm-ScaleFrame 'single' 0
            [WindowProbe]::Key($app,$anchor,0x28)
            $anchor=Confirm-ScaleFrame 'apps' 0
            $panel=$anchor
            foreach($i in 1..2) {
                [FileProbe]::Key($app,$panel.Handle,9)
                $panel=Confirm-ScaleFrame (@('apps','files','translation')[$i]) $i
            }
            [WindowProbe]::Key($app,$panel,0x70)
            foreach($i in 0..4) {
                if ($i) { [WindowProbe]::Key($app,$panel,0x27) }
                $panel=Confirm-ScaleFrame "settings-$i" $i
                $settingsHeight=$panel.Height
                if ($i -eq 0) {
                    foreach ($step in 1..2) { [FileProbe]::Key($app,$panel.Handle,0x28) }
                    $panel=Confirm-ScaleFrame 'settings-quick' 1
                } elseif ($i -eq 1) {
                    foreach ($step in 1..3) { [FileProbe]::Key($app,$panel.Handle,0x28) }
                    $panel=Confirm-ScaleFrame 'settings-hints' 2
                } elseif ($i -eq 2) {
                    foreach ($step in 1..11) { [FileProbe]::Key($app,$panel.Handle,0x28) }
                    $panel=Confirm-ScaleFrame 'settings-scroll' 10
                }
            }
            [WindowProbe]::Key($app,$panel,0x1b)
            $panel=Confirm-ScaleFrame 'return' 2
            [FileProbe]::Key($app,$panel.Handle,9)
            $panel=Confirm-ScaleFrame 'note' 3
            [WindowProbe]::NoteTab($app,$panel)
            $panel=Confirm-ScaleFrame 'wrap' 0
            [WindowProbe]::Close($app,$panel)
            if (!$app.WaitForExit(5000) -or $app.ExitCode -ne 0) { throw "Exit failed during $case" }
            Write-Host "Verified $case, settings height $settingsHeight px"
        } finally {
            if (!$app.HasExited) {
                $owned = [WindowProbe]::Visible($app)
                if ($owned) { [WindowProbe]::Close($app,$owned) }
                if (!$app.WaitForExit(3000)) { throw "Isolated scale test process still active: $($app.Id)" }
            }
            $app.Dispose()
        }
    }
}
