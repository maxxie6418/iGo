#requires -Version 7.0
# Run on an unlocked Windows desktop. Keep the panel unobstructed and do not type
# during the check. Local screenshots under .tmp may show app names and now-playing media.
# -Extended checks two seeded favorites states. No app tile or result row is clicked.
[CmdletBinding()]
param([string]$Exe = "$PSScriptRoot/../target/release/iGo.exe", [switch]$Extended)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Use Windows x64 PowerShell 7' }
if (!('WindowProbe' -as [type])) { Add-Type -Path "$PSScriptRoot/WindowProbe.cs" }
if ([WindowProbe]::Busy()) { throw 'Existing iGo-rewrite instance. No messages sent.' }
Add-Type -AssemblyName System.Drawing
$binary = (Resolve-Path -LiteralPath $Exe).ProviderPath
if (![IO.File]::Exists($binary)) { throw 'Expected a release executable' }

$base = [IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp")
[void][IO.Directory]::CreateDirectory($base)
if ([IO.File]::GetAttributes($base) -band [IO.FileAttributes]::ReparsePoint) {
    throw 'Refusing a linked test workspace'
}
$run = Join-Path $base ("verify-igo-" + [guid]::NewGuid().ToString('N'))
$profiles = Join-Path $run 'profile'
$store = Join-Path $profiles 'iGo/rewrite'
$cache = Join-Path $store 'cache/applications.json'
$preferences = Join-Path $store 'settings.json'
$resources = Join-Path $run 'resources.csv'
New-Item -Path $run -ItemType Directory | Out-Null
[void][IO.Directory]::CreateDirectory($store)
[IO.File]::WriteAllText("$store/interaction.json",'{"version":1,"data":{"frost":false}}')
Write-Host "Local verification directory: $run"

$children = [Collections.Generic.List[Diagnostics.Process]]::new()
$samples = [Collections.Generic.List[object]]::new()
$anchor = $null
$count = 0

function Start-TestInstance([Diagnostics.Process]$Existing, [switch]$Login, [string]$Executable = $binary) {
    $options = [Diagnostics.ProcessStartInfo]::new($Executable)
    $options.UseShellExecute = $false
    $options.CreateNoWindow = $true
    $options.WorkingDirectory = $run
    $options.Environment['LOCALAPPDATA'] = $profiles
    if($Login){$options.ArgumentList.Add('--login')}
    if ($null -ne $Existing) {
        if (![WindowProbe]::Resident($Existing)) { throw 'Lost the test resident before second launch' }
    } elseif ([WindowProbe]::Busy()) {
        throw 'An existing instance appeared before startup'
    }
    $instance = [Diagnostics.Process]::Start($options)
    $children.Add($instance)
    return $instance
}

function Wait-TestPanel([Diagnostics.Process]$App, [string]$State) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($App.HasExited) { throw "Test process exited while waiting for $State" }
        $frame = [WindowProbe]::Visible($App)
        if ($State -eq 'hidden' -and !$frame -and [WindowProbe]::Resident($App)) { return }
        if ($frame -and $State -ne 'hidden' -and
            ($State -eq 'visible' -or [WindowProbe]::Matches($App,$frame,$State))) { return $frame }
        Start-Sleep -Milliseconds 12
    } while ($timer.ElapsedMilliseconds -lt 6000)
    throw "Timeout waiting for panel state $State"
}

function Read-TestDocument([string]$Path, [int]$MaxSeconds = 6) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while (![IO.File]::Exists($Path)) {
        if ($timer.Elapsed.TotalSeconds -ge $MaxSeconds) { throw 'Timed out waiting for isolated data' }
        Start-Sleep -Milliseconds 50
    }
    try {
        $doc = [IO.File]::ReadAllText($Path) | ConvertFrom-Json -Depth 12
        if ($doc.version -ne 1 -or $null -eq $doc.data) { throw 'Invalid version' }
        return $doc
    } catch { throw 'Invalid isolated JSON document' }
}

function Test-Catalog {
    $apps = (Read-TestDocument $cache 45).data
    if ($apps -isnot [array] -or !$apps.Count) { throw 'Expected a nonempty application cache' }
    $ids = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($app in $apps) {
        if ([string]::IsNullOrWhiteSpace($app.id) -or [string]::IsNullOrWhiteSpace($app.name) -or
            [string]::IsNullOrWhiteSpace($app.source) -or $app.kind -cnotin 'Shortcut','Packaged' -or
            !$ids.Add($app.id)) { throw 'Incomplete or duplicate application identity' }
    }
    return $ids.Count
}

function Test-Preferences {
    $prefs = (Read-TestDocument $preferences).data
    if ($prefs.dark -isnot [bool] -or !$prefs.dark -or $prefs.shortcut -ne 'Ctrl+Shift+Space' -or
        !$prefs.search.pinyin -or !$prefs.search.prefer_recent -or !$prefs.search.prefer_favorites -or
        $prefs.usage.recent.Count -or $prefs.usage.favorites.Count) {
        throw 'Unexpected saved theme, shortcut, search policy, or launch history'
    }
}

# Icon loading is disabled in the fixtures. Check only the placeholder artwork,
# never labels or real icons. The last favorite is missing, then comes the plus.
function Test-FavoriteTiles($Bitmap, $Frame, [int]$FavoriteCount) {
    if (!$Frame.Expanded -or $Frame.Height -lt $Frame.Px(165)) { throw 'Expected one favorites row' }
    for ($i = 0; $i -le $FavoriteCount; $i++) {
        $center = 61 + 103 * $i
        $accent = $muted = $longest = $vertical = 0
        for ($y = $Frame.Px(145); $y -le $Frame.Px(162); $y++) {
            $line = 0
            $onAxis = $false
            for ($x = $Frame.Px($center-17); $x -le $Frame.Px($center+17); $x++) {
                $pixel = $Bitmap.GetPixel($x, $y)
                $blue = [int]$pixel.B - $pixel.R
                if ($i -eq $FavoriteCount) {
                    # The add glyph is muted at rest and blue on hover. Check both
                    # strokes inside the dashed border, independent of that state.
                    $distance = [math]::Abs($x - $Frame.Px($center))
                    if ($distance -le $Frame.Px(10) -and $pixel.R -lt 218 -and $blue -ge 8) {
                        $line++
                        if ($line -gt $longest) { $longest = $line }
                        if ($distance -le $Frame.Px(3)) { $onAxis = $true }
                    } else { $line = 0 }
                    continue
                }
                if ($blue -gt 70) {
                    $accent++
                } else {
                    if ($pixel.R -lt 180 -and $blue -ge 15 -and $blue -le 45) { $muted++ }
                }
            }
            if ($onAxis) { $vertical++ }
        }
        if ($i -eq $FavoriteCount) {
            if ($longest -lt $Frame.Px(8) -or $vertical -lt $Frame.Px(8)) { throw 'Missing plus in the expected add column' }
        } elseif ($i -eq $FavoriteCount-1) {
            if ($muted -lt 8 -or $accent) { throw 'Missing favorite placeholder was lost' }
        } elseif ($accent -lt 8) { throw 'Installed favorite placeholder was lost' }
    }
}

function Save-TestSample([Diagnostics.Process]$App, [string]$Stage, [string]$State, [bool]$Dark,
                         [int]$FavoriteCount = 0, [string]$PinyinState = '') {
    Start-Sleep -Milliseconds 180
    $frame = Wait-TestPanel $App $State
    if ($frame) {
        $corners = [WindowProbe]::Frame($App, $frame)
        if ($corners -eq 'default') { throw "Corner preference was not applied at $Stage" }
        if ($anchor -and ($frame.Left -ne $anchor.Left -or $frame.Top -ne $anchor.Top -or
            $frame.Width -ne $anchor.Width -or $frame.Dpi -ne $anchor.Dpi)) {
            throw "Input anchor moved at $Stage"
        }
        $bitmap = [Drawing.Bitmap]::new($frame.Width, $frame.Height, [Drawing.Imaging.PixelFormat]::Format24bppRgb)
        try {
            $graphics = [Drawing.Graphics]::FromImage($bitmap)
            try {
                $dc = $graphics.GetHdc()
                try { [WindowProbe]::Capture($App, $frame, $dc) } finally { $graphics.ReleaseHdc($dc) }
            } finally { $graphics.Dispose() }
            $bitmap.Save((Join-Path $run "$Stage.png"), [Drawing.Imaging.ImageFormat]::Png)
            $background = $bitmap.GetPixel($frame.Px(348), $frame.Px(14)).ToArgb() -band 0xffffff
            $expected = if ($Dark) { 0x24292d } else { 0xf4f6f8 }
            if ($PinyinState) {
                if (![WindowProbe]::Matches($App,$frame,"pinyin-$PinyinState")) { throw 'Unexpected pinyin toggle state' }
                return $frame
            }
            if ($background -ne $expected) { throw "Unexpected theme pixels at $Stage" }
            if ($FavoriteCount) { Test-FavoriteTiles $bitmap $frame $FavoriteCount }
            elseif ($State -eq 'home' -and !$frame.Single) { throw "Expected a single search bar at $Stage" }
            # The clear glyph exists only when the editor contains a query.
            $center = [WindowProbe]::ClearCenter($frame,{param($x,$y) $bitmap.GetPixel($x,$y).ToArgb() -band 0xffffff})
            $ink = 0
            for ($x=$frame.Px($center-9); $x -le $frame.Px($center+9); $x++) {
                for ($y=$frame.Px(21); $y -le $frame.Px(39); $y++) {
                    if (($bitmap.GetPixel($x,$y).ToArgb() -band 0xffffff) -ne $background) { $ink++ }
                }
            }
            if (($ink -gt 3) -ne ($State -eq 'direct')) { throw "Unexpected editor state at $Stage" }
            if ($State -eq 'direct' -and (Read-TestDocument $cache).data.Where({$_.name -like '*v*'},'First').Count) {
                if (![WindowProbe]::SelectedResult($App,$frame)) { throw 'First result is not selected' }
            }
        } finally { $bitmap.Dispose() }
    }
    $App.Refresh()
    $samples.Add([pscustomobject]@{
        stage = $Stage; pid = $App.Id; app_count = $count
        corners = if ($frame) { $corners }
        left_px = if ($frame) { $frame.Left }
        top_px = if ($frame) { $frame.Top }
        width_px = if ($frame) { $frame.Width }
        height_px = if ($frame) { $frame.Height }
        dpi = if ($frame) { $frame.Dpi }
        private_working_set_bytes = [WindowProbe]::PrivateWorkingSet($App)
        total_working_set_bytes = $App.WorkingSet64
        private_commit_bytes = $App.PrivateMemorySize64
        process_cpu_ms = [math]::Round($App.TotalProcessorTime.TotalMilliseconds, 2)
        handles = $App.HandleCount
    })
    return $frame
}

function Stop-TestInstance([Diagnostics.Process]$App) {
    $frame = Wait-TestPanel $App 'visible'
    [WindowProbe]::Close($App, $frame)
    if (!$App.WaitForExit(8000) -or $App.ExitCode -ne 0) { throw 'WM_CLOSE did not exit cleanly' }
    if ([WindowProbe]::Busy()) { throw 'Resident still present after exit' }
    if ($shortcutFree -and ![WindowProbe]::ShortcutFree()) { throw 'Shortcut still held after exit' }
}

function Invoke-ExtendedChecks([string]$Output, [string]$InstalledId) {
    # Scoped paths keep the default nine samples and their profile untouched.
    $run = $Output
    New-Item -Path $run -ItemType Directory | Out-Null
    $samples = [Collections.Generic.List[object]]::new()
    $report = [Collections.Generic.List[object]]::new()
    $missing = 'fixture:missing-' + [guid]::NewGuid().ToString('N')
    try {
        foreach ($case in 'with-installed','missing-only') {
            $profiles = Join-Path $run $case
            $store = Join-Path $profiles 'iGo/rewrite'
            $cache = Join-Path $store 'cache/applications.json'
            $preferences = Join-Path $store 'settings.json'
            [void][IO.Directory]::CreateDirectory($store)
            [IO.File]::WriteAllText("$store/interaction.json",'{"version":1,"data":{"frost":false}}')
            $ids = @($missing)
            if ($case -eq 'with-installed') { $ids = @($InstalledId, $missing) }
            $seed = @{ version = 1; data = @{
                icons = $false; usage = @{ favorites = $ids; recent = @() }
                search = @{ pinyin = $true; prefer_favorites = $true; prefer_recent = $true }
            }}
            $json = $seed | ConvertTo-Json -Compress -Depth 6
            $file = [IO.File]::Open($preferences, [IO.FileMode]::CreateNew)
            try { $file.Write([Text.Encoding]::UTF8.GetBytes($json)) } finally { $file.Dispose() }

            $app = Start-TestInstance
            $count = Test-Catalog
            $all = (Read-TestDocument $cache).data.id
            if ($all -cnotcontains $InstalledId -or $all -ccontains $missing) {
                throw 'The live catalog cannot validate these fixtures'
            }
            Start-Sleep -Milliseconds 600
            [WindowProbe]::Key($app,(Wait-TestPanel $app 'home'),0x28)
            $panel = Save-TestSample $app "$case-01-home" browse $false -FavoriteCount $ids.Count
            [WindowProbe]::Key($app, $panel, 0x70)
            $panel = Save-TestSample $app "$case-02-general" settings $false
            foreach ($i in 1..3) { [WindowProbe]::Key($app, $panel, 0x27) }
            $panel = Wait-TestPanel $app 'mode-settings'
            [WindowProbe]::ToggleFirstSetting($app, $panel, $true)
            $panel = Save-TestSample $app "$case-03-search" pinyin-on $false -PinyinState on
            [WindowProbe]::DisablePinyin($app,$panel,$false)
            $panel = Save-TestSample $app "$case-04-disabled" pinyin-off $false -PinyinState off
            [WindowProbe]::DisablePinyin($app,$panel,$true)
            [void](Wait-TestPanel $app 'mode-settings')
            Stop-TestInstance $app
            $app = Start-TestInstance
            [void](Wait-TestPanel $app 'home')
            Start-Sleep -Milliseconds 600
            [WindowProbe]::Key($app,(Wait-TestPanel $app 'home'),0x28)
            $panel = Save-TestSample $app "$case-05-restart" browse $false -FavoriteCount $ids.Count
            [WindowProbe]::Key($app, $panel, 0x70)
            $panel = Wait-TestPanel $app 'settings'
            foreach ($i in 1..3) { [WindowProbe]::Key($app, $panel, 0x27) }
            [WindowProbe]::ToggleFirstSetting($app, (Wait-TestPanel $app 'mode-settings'), $true)
            [void](Save-TestSample $app "$case-06-reloaded" pinyin-off $false -PinyinState off)
            [WindowProbe]::Key($app,$panel,0x1b)
            [void](Wait-TestPanel $app 'mode-settings')
            Stop-TestInstance $app
            $saved = (Read-TestDocument $preferences).data
            if ($saved.search.pinyin -isnot [bool] -or $saved.search.pinyin -or
                !$saved.search.prefer_recent -or !$saved.search.prefer_favorites -or
                $saved.icons -or $saved.usage.recent.Count -or $saved.usage.favorites.Count -ne $ids.Count) {
                throw 'Unexpected policy or usage after restart'
            }
            for ($i = 0; $i -lt $ids.Count; $i++) {
                if ($saved.usage.favorites[$i] -cne $ids[$i]) { throw 'Favorite identity or order changed' }
            }
            $report.Add([pscustomobject]@{
                scenario = $case; favorites_source = 'seeded'; star_click_tested = $false
                favorites = $ids.Count; missing_retained = $true; add_column = $ids.Count + 1
                pinyin_before = $true; pinyin_after_restart = $false; launches_recorded = 0
            })
        }
        Write-Output 'Verified two seeded favorites states and policy persistence. No result clicks.'
    } finally {
        if ($samples.Count) { $samples | Export-Csv -LiteralPath (Join-Path $run 'resources.csv') }
        if ($report.Count) { $report | Export-Csv -LiteralPath (Join-Path $run 'checks.csv') }
    }
}

try {
    $shortcutFree = [WindowProbe]::ShortcutFree()
    if (!$shortcutFree) { Write-Warning 'Shortcut initially occupied. Release check unavailable.' }
    $first = Start-TestInstance
    $count = Test-Catalog
    Start-Sleep -Milliseconds 600
    if (![WindowProbe]::Resident($first)) { throw 'Startup resident missing' }
    if ($shortcutFree -and [WindowProbe]::ShortcutFree()) { throw 'Default shortcut was not registered' }
    $anchor = Save-TestSample $first '01-home' home $false
    [WindowProbe]::Key($first, $anchor, 0x70)
    $panel = Save-TestSample $first '02-settings' settings $false
    [WindowProbe]::Key($first, $panel, 0x27)
    $panel = Wait-TestPanel $first 'appearance'
    [WindowProbe]::ToggleFirstSetting($first, $panel, $false)
    Test-Preferences
    $panel = Save-TestSample $first '03-dark' settings $true
    [WindowProbe]::Key($first, $panel, 0x1b)
    $panel = Save-TestSample $first '04-back' home $true
    [WindowProbe]::Key($first, $panel, 0x56)
    $panel = Save-TestSample $first '05-query' direct $true
    [WindowProbe]::Key($first, $panel, 8)
    $panel = Save-TestSample $first '06-cleared' home $true
    [WindowProbe]::Key($first, $panel, 0x1b)
    Save-TestSample $first '07-hidden' hidden $true
    $second = Start-TestInstance $first
    if (!$second.WaitForExit(8000) -or $second.ExitCode -ne 0) { throw 'Second instance failed to exit' }
    [void](Save-TestSample $first '08-restored' home $true)
    Stop-TestInstance $first
    Test-Preferences

    $restart = Start-TestInstance
    [void](Wait-TestPanel $restart 'home')
    Start-Sleep -Milliseconds 600
    if (![WindowProbe]::Resident($restart)) { throw 'Restart resident missing' }
    if ($shortcutFree -and [WindowProbe]::ShortcutFree()) { throw 'Shortcut was not reacquired' }
    [void](Save-TestSample $restart '09-restart' home $true)
    Stop-TestInstance $restart
    Test-Preferences
    [void](Test-Catalog)
    Write-Output "Verified $count application identities and $($samples.Count) states. Hotkey release verified: $shortcutFree"
    if ($Extended) {
        $login = Start-TestInstance -Login
        Wait-TestPanel $login hidden
        Start-Sleep -Milliseconds 600
        if ([WindowProbe]::Visible($login)) { throw 'Login displayed a window' }
        if (![WindowProbe]::ProfileProtected()) {throw 'Account data lock not found by the installer protocol'}
        $repeatLogin = Start-TestInstance $login -Login
        if (!$repeatLogin.WaitForExit(8000) -or $repeatLogin.ExitCode -ne 0 -or [WindowProbe]::Visible($login)) {
            throw 'Duplicate login did not stay silent'
        }
        $other = Join-Path $run 'other-copy'
        [void](New-Item -ItemType Directory -Path $other)
        $copy = Join-Path $other 'iGo.exe'
        Copy-Item -LiteralPath $binary -Destination $copy
        if ((Get-FileHash -LiteralPath $binary).Hash -ne (Get-FileHash -LiteralPath $copy).Hash) {
            throw 'Second directory copy differs'
        }
        $foreign = Start-TestInstance $login -Executable $copy
        $elapsed = [Diagnostics.Stopwatch]::StartNew()
        while (![WindowProbe]::DismissOtherDirectoryError($foreign)) {
            if ($foreign.HasExited -or $elapsed.ElapsedMilliseconds -gt 8000) {
                throw 'Missing the other-directory warning on the isolated copy'
            }
            Start-Sleep -Milliseconds 25
        }
        if (!$foreign.WaitForExit(8000) -or ![WindowProbe]::Resident($login) -or [WindowProbe]::Visible($login)) {
            throw 'The other directory woke or replaced the current resident'
        }
        $manual = Start-TestInstance $login
        if (!$manual.WaitForExit(8000) -or $manual.ExitCode -ne 0) { throw 'Could not wake hidden instance' }
        [void](Wait-TestPanel $login home)
        Stop-TestInstance $login
        if ([WindowProbe]::ProfileProtected()) { throw 'Account data lock not released' }
        Test-Preferences
        Write-Host 'Verified hidden --login, silent duplicate, refusal of another directory and manual wake.'
        $interrupted = Start-TestInstance
        [void](Wait-TestPanel $interrupted home)
        if (!$children.Contains($interrupted) -or ![WindowProbe]::Resident($interrupted)) {
            throw 'Refusing to interrupt an unowned process'
        }
        # Only this isolated child is interrupted, using the original process
        # handle. Exercise OS cleanup of its mutex and shortcut without Ctrl+Q.
        $interrupted.Kill()
        if (!$interrupted.WaitForExit(8000) -or [WindowProbe]::Busy()) {
            throw 'Resident was not released after an abnormal exit'
        }
        $recovered = Start-TestInstance
        [void](Wait-TestPanel $recovered home)
        if (![WindowProbe]::Resident($recovered) -or ($shortcutFree -and [WindowProbe]::ShortcutFree())) {
            throw 'Resident or hotkey did not recover after an abnormal exit'
        }
        Stop-TestInstance $recovered
        Test-Preferences
        Write-Host 'Verified recovery after interrupting an isolated instance.'
        $installed = (Read-TestDocument $cache).data[0].id
        Invoke-ExtendedChecks (Join-Path $run 'extended') $installed
    }
} finally {
    # Never find or terminate a process by name. Only our own Process handles.
    foreach ($app in $children) {
        try {
            if (!$app.HasExited) {
                $panel = [WindowProbe]::Visible($app)
                if (!$panel -and [WindowProbe]::Resident($app)) {
                    [WindowProbe]::Wake($app)
                    Start-Sleep -Milliseconds 250
                    $panel = [WindowProbe]::Visible($app)
                }
                if ($panel) { [WindowProbe]::Close($app, $panel) }
            }
        } catch { Write-Warning 'Could not close an isolated test window normally.' }
        finally {
            if (!$app.WaitForExit(2500)) {
                $app.Kill()
                [void]$app.WaitForExit(3000)
            }
            $app.Dispose()
        }
    }
    if ($samples.Count) { $samples | Export-Csv -LiteralPath $resources }
}
