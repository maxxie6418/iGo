#requires -Version 7.0
# Isolated profile and synthetic loopback data. All input directed to our child.
[CmdletBinding()]
param(
    [string]$Exe = "$PSScriptRoot/../target/release/iGo.exe",
    # Only for a build that already exposes chat. Does not change product availability.
    [switch]$WithChat
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Use Windows x64 PowerShell 7' }
if (!('WindowProbe' -as [type])) { Add-Type -Path "$PSScriptRoot/WindowProbe.cs" }
if (!('LanguageProbe' -as [type])) { Add-Type -Path "$PSScriptRoot/LanguageProbe.cs" }
Add-Type -AssemblyName System.Drawing
if ([WindowProbe]::Busy()) { throw 'Close the existing iGo instance before testing' }
$binary = (Get-Item -LiteralPath $Exe).FullName
if (![IO.File]::Exists($binary) -or [IO.Path]::GetExtension($binary) -ine '.exe') { throw 'Invalid executable' }
$base = [IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp")
[void][IO.Directory]::CreateDirectory($base)
if ([IO.File]::GetAttributes($base) -band [IO.FileAttributes]::ReparsePoint) { throw 'Linked workspace refused' }
$run = Join-Path $base ('language-' + [guid]::NewGuid().ToString('N'))
[void](New-Item -Path $run -ItemType Directory)
# Simulate a missing pack even when the build ships one. Verify-Dictionary tests real data.
$trial = Join-Path $run 'iGo.exe'
Copy-Item -LiteralPath $binary -Destination $trial
$profiles = Join-Path $run 'profile'
$store = Join-Path $profiles 'iGo/rewrite'
[void][IO.Directory]::CreateDirectory($store)
$settings = Join-Path $store 'settings.json'
$report = Join-Path $run 'states.csv'
Write-Host "Isolated language verification: $run"
$app = $null
$anchor = $null
$server = [LanguageProbe]::new()
$translationPrompt = "按技术文档的语气翻译。`n保留变量名。"
$chatPrompt = "请简明地回答追问。`n必要时举例。"

function Get-LanguagePanel([string]$Stage) {
    $matchStage = if ($WithChat -and $Stage -in 'apps','note') { "$Stage-chat" } else { $Stage }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 25
        if ($app.HasExited) { throw "Unexpected exit at $Stage" }
        $p = [WindowProbe]::Visible($app)
        if (!$p -or ![WindowProbe]::Resident($app) -or $p.Dpi -le 0) { continue }
        if ($Stage -ne 'home' -and !$p.Expanded) { continue }
        if ($anchor -and ($anchor.Left -ne $p.Left -or $anchor.Top -ne $p.Top)) { throw "Search anchor moved at $Stage" }
        if ($Stage -eq 'home') {
            if ([WindowProbe]::Matches($app,$p,'home')) { return $p }
        } elseif ($Stage -eq 'note' -and ![WindowProbe]::NoteFocused($app,$p)) {
            continue
        } elseif ($Stage -eq 'local-empty' -and ![WindowProbe]::Matches($app,$p,'blank')) {
            continue
        } elseif ([LanguageProbe]::Match($app,$p.Handle,$p.Dpi,$matchStage)) {
            return $p
        }
    } while ($clock.ElapsedMilliseconds -lt 6000)
    throw "Timeout waiting for verified $Stage controls"
}

function Save-LanguagePanel([string]$Name,[string]$Stage) {
    Start-Sleep -Milliseconds 360
    $p = Get-LanguagePanel $Stage
    if ($Stage -notin 'local','cloud','detail','send','chat') { throw 'Unexpected screenshot mode' }
    $image = [Drawing.Bitmap]::new($p.Width,$p.Height,[Drawing.Imaging.PixelFormat]::Format24bppRgb)
    try {
        $g = [Drawing.Graphics]::FromImage($image)
        try {
            $dc = $g.GetHdc()
            try { [WindowProbe]::Capture($app,$p,$dc) } finally { $g.ReleaseHdc($dc) }
        } finally { $g.Dispose() }
        $image.Save((Join-Path $run "$Name.png"),[Drawing.Imaging.ImageFormat]::Png)
    } finally { $image.Dispose() }
    [pscustomobject]@{stage=$Name;mode=$Stage;left=$p.Left;top=$p.Top;width=$p.Width;height=$p.Height;dpi=$p.Dpi} |
        Export-Csv -LiteralPath $report -Append -UseQuotes AsNeeded
    $server.Idle()
    Write-Host "Verified $Name"
}

function Get-ChatThumb([string]$Name) {
    $image = [Drawing.Bitmap]::new((Join-Path $run "$Name.png"))
    try {
        $x = $anchor.Px(634)
        $pixels = @(for ($y=$anchor.Px(95);$y -lt $image.Height-$anchor.Px(3);$y++) {
            if ($image.GetPixel($x,$y).R -lt 240) { $y }
        })
        if ($pixels.Count -lt $anchor.Px(15)) { throw "Missing chat scrollbar at $Name" }
        return [pscustomobject]@{Top=$pixels[0];Bottom=$pixels[-1];Height=$pixels.Count}
    } finally { $image.Dispose() }
}

function Send-LanguageKey([string]$Stage,[int]$Code) {
    $p = Get-LanguagePanel $Stage
    $server.Idle()
    if ($Stage -eq 'note' -and $Code -eq 9) {
        [WindowProbe]::NoteTab($app,$p)
    } elseif ($Code -eq 13) {
        [LanguageProbe]::Enter($app,$p.Handle,$p.Dpi)
    } else {
        [LanguageProbe]::Key($app,$p.Handle,$Code)
    }
    Start-Sleep -Milliseconds 100
}

function Invoke-ProbeTranslation([string]$Stage) {
    $null = Get-LanguagePanel $Stage
    $p = Get-LanguagePanel 'run'
    $server.Idle()
    [LanguageProbe]::RunTranslation($app,$p.Handle,$p.Dpi)
}

function Send-ModelFixture([string]$Step,[string]$Reply) {
    $data = $server.Request('/v1/chat/completions') | ConvertFrom-Json
    if ($data.model -cne 'igo-test' -or !$data.stream) { throw 'Model or stream mismatch' }
    if ($data.messages.Count -lt 2 -or $data.messages[0].role -cne 'system') {
        throw "Missing initial system message in $Step"
    }
    $system = $data.messages[0].content
    if ($Step -eq 'detail') {
        if ($data.messages.Count -ne 2 -or !$system.Contains($translationPrompt) -or
            $system.Contains($chatPrompt) -or !$system.Contains('翻译为简体中文') -or
            !$system.Contains('【译文说明】') -or $data.messages[1].role -cne 'user' -or
            $data.messages[1].content -ine 'v') {
            throw 'Detailed translation received unexpected context'
        }
    } else {
        if ($system -cne $chatPrompt) { throw "Unexpected chat instructions in $Step" }
        $expected = @(switch ($Step) {
            'chat' { 'v' }
            'interrupted' { 'v'; $firstAnswer; 'v' }
            'follow' { 'v'; $firstAnswer; 'v' }
            'draft' { 'v'; $firstAnswer; 'v'; $secondAnswer; 'vv' }
            { $_ -in 'stop','empty','recovered' } { 'v'; $firstAnswer; 'v'; $secondAnswer; 'vv'; $thirdAnswer; 'v' }
            'long' { 'v'; $firstAnswer; 'v'; $secondAnswer; 'vv'; $thirdAnswer; 'v'; $recovered; 'v' }
            default { throw 'Unknown model fixture' }
        })
        if ($data.messages.Count -ne ($expected.Count + 1)) { throw 'Unexpected number of messages' }
        for ($i=0; $i -lt $expected.Count; $i++) {
            $role = if ($i % 2) { 'assistant' } else { 'user' }
            $message = $data.messages[$i + 1]
            if ($message.role -cne $role -or $message.content -ine $expected[$i]) {
                throw "Wrong context or draft in $Step at $i"
            }
        }
    }
    if ($Step -in 'stop','long') { return }
    if ($Step -eq 'empty') {
        $server.Reply("data: [DONE]`n`n",$true)
        return
    }
    $frames = foreach ($chunk in @($Reply.Substring(0,1),$Reply.Substring(1))) {
        'data: ' + (@{ choices=@(@{delta=@{content=$chunk}}) } | ConvertTo-Json -Depth 6 -Compress)
    }
    $nl = [char]10
    $gap = "$nl$nl"
    $stream = ($frames -join $gap) + $gap
    if ($Step -ne 'interrupted') { $stream += 'data: [DONE]' + $gap }
    $server.Reply($stream,$true)
}

try {
    $tools = @{media=$false;model='igo-test';endpoint=$server.Origin + '/v1';cloud=$true;cloud_service='Libre';cloud_endpoint=$server.Origin + '/translate';preferred=$null;last='Local'}
    $tools.translation_prompt = $translationPrompt
    $tools.chat_prompt = $chatPrompt
    $files = @{enabled=$false;standard=@($false,$false,$false)}
    $json = @{version=1;data=@{tools=$tools;files=$files;icons=$false;hide_on_blur=$false}} | ConvertTo-Json -Depth 6 -Compress
    [IO.File]::WriteAllText($settings,$json)
    # The pixel probe samples the solid top toolbar, not the wallpaper or footer.
    [IO.File]::WriteAllText("$store/panel.json",'{"version":1,"data":{"status":false}}')
    [IO.File]::WriteAllText("$store/interaction.json",'{"version":1,"data":{"frost":false}}')
    if ([WindowProbe]::Busy()) { throw 'An instance appeared before startup' }
    $options = [Diagnostics.ProcessStartInfo]::new($trial)
    $options.UseShellExecute = $false
    $options.CreateNoWindow = $true
    $options.WorkingDirectory = $run
    $options.Environment['LOCALAPPDATA'] = $profiles
    $app = [Diagnostics.Process]::Start($options)
    Start-Sleep -Milliseconds 700
    $anchor = Get-LanguagePanel 'home'
    Send-LanguageKey 'home' 9
    Send-LanguageKey 'apps' 9
    Send-LanguageKey 'local-empty' 0x56
    $p = Get-LanguagePanel 'missing'
    Save-LanguagePanel '01-missing' 'local'
    [LanguageProbe]::SwitchToCloud($app,$p.Handle,$p.Dpi)
    Save-LanguagePanel '01-cloud-switch' 'cloud'
    # A temporary switch must not change "remember last" or submit text.
    Send-LanguageKey 'cloud' 9
    if ($WithChat) { Send-LanguageKey 'send' 9 }
    Send-LanguageKey 'note' 9
    Send-LanguageKey 'apps' 9
    $p = Get-LanguagePanel 'missing'
    $server.Idle()
    [LanguageProbe]::SwitchToCloud($app,$p.Handle,$p.Dpi)
    Save-LanguagePanel '02-cloud-before' 'cloud'
    Invoke-ProbeTranslation 'cloud'
    $q = $server.Request('/translate') | ConvertFrom-Json
    if ($q.q -ine 'v' -or $q.source -ne 'en' -or $q.target -ne 'zh' -or $q.format -ne 'text') { throw 'Translation request mismatch' }
    [WindowProbe]::Key($app,(Get-LanguagePanel 'cloud'),0x70)
    $server.ExpectCancelled()
    [WindowProbe]::Key($app,(Get-LanguagePanel 'settings'),0x1b)
    $null = Get-LanguagePanel 'run'
    Save-LanguagePanel '02-cloud-resumed' 'cloud'
    Invoke-ProbeTranslation 'cloud'
    $resumed = $server.Request('/translate') | ConvertFrom-Json
    if ($resumed.q -cne $q.q -or $resumed.source -ne $q.source -or $resumed.target -ne $q.target) { throw 'Resumed translation mismatch' }
    $server.Reply('{"translatedText":"字母 V（回环测试）"}',$false)
    Save-LanguagePanel '03-cloud-result' 'cloud'
    Send-LanguageKey 'cloud' 0x28
    Save-LanguagePanel '04-detail-before' 'detail'
    Invoke-ProbeTranslation 'detail'
    Send-ModelFixture 'detail' (@('字母 V','【译文说明】','它是英语字母表的第二十二个字母。') -join [char]10)
    Save-LanguagePanel '05-detail-result' 'detail'
    Send-LanguageKey 'detail' 9
    if (!$WithChat) {
        # A saved chat prompt must neither add a Tab stop nor start a request.
        Send-LanguageKey 'note' 9
        $p = Get-LanguagePanel 'apps'
    } else {
        Save-LanguagePanel '06-draft' 'send'
        Send-LanguageKey 'send' 13
        $firstAnswer = '已收到第一个问题。（回环测试）'
        Send-ModelFixture 'chat' $firstAnswer
        Save-LanguagePanel '07-first' 'chat'
        Send-LanguageKey 'chat' 0x56
        Send-LanguageKey 'send' 13
        Send-ModelFixture 'interrupted' '断流片段'
        Save-LanguagePanel '07-interrupted' 'chat'
        Send-LanguageKey 'chat' 0x56
        Send-LanguageKey 'send' 0x56
        Save-LanguagePanel '07-draft-before-retry' 'send'
        $p = Get-LanguagePanel 'send'
        [LanguageProbe]::Retry($app,$p.Handle,$p.Dpi,$p.Height,$false)
        $secondAnswer = '已收到追问和上一轮内容。（回环测试）'
        Send-ModelFixture 'follow' $secondAnswer
        Save-LanguagePanel '08-follow' 'send'
        Send-LanguageKey 'send' 13
        $thirdAnswer = '已收到保留的草稿。（回环测试）'
        Send-ModelFixture 'draft' $thirdAnswer
        Save-LanguagePanel '09-draft-sent' 'chat'
        Send-LanguageKey 'chat' 0x56
        Send-LanguageKey 'send' 13
        Send-ModelFixture 'stop' ''
        [WindowProbe]::Key($app,(Get-LanguagePanel 'send'),0x1b)
        $server.ExpectCancelled()
        Save-LanguagePanel '10-stopped' 'chat'
        Send-LanguageKey 'chat' 0x56
        $recovered = '重试成功，草稿仍保留。'
        foreach ($step in 'empty','recovered') {
            $p = Get-LanguagePanel 'send'
            [LanguageProbe]::Retry($app,$p.Handle,$p.Dpi,$p.Height,$true)
            Send-ModelFixture $step $recovered
            Save-LanguagePanel "11-$step" 'send'
        }
        # First follow a long stream, then scroll back to the first turn. Later
        # chunks must grow the answer without pulling the viewport to the bottom.
        Send-LanguageKey 'send' 13
        Send-ModelFixture 'long' ''
        $lines = (1..28 | ForEach-Object { "第 $_ 段文字。 Reading an earlier reply." }) -join [char]10
        $frame = @{choices=@(@{delta=@{content=$lines}})} | ConvertTo-Json -Depth 6 -Compress
        $server.StreamPart($frame,$true)
        Save-LanguagePanel '12-stream-bottom' 'send'
        $p = Get-LanguagePanel 'send'
        $bottom = Get-ChatThumb '12-stream-bottom'
        if (!$p.Expanded -or $bottom.Bottom -lt $p.Height-$p.Px(10)) { throw 'Chat did not follow the long answer' }
        [LanguageProbe]::ReadEarlierReplies($app,$p.Handle,$p.Dpi)
        Save-LanguagePanel '13-scroll-top' 'send'
        $top = Get-ChatThumb '13-scroll-top'
        if ($top.Top -gt $p.Px(100)) { throw 'Earlier replies are not reachable' }
        $server.StreamPart($frame,$false)
        Send-LanguageKey 'send' 0x56
        Save-LanguagePanel '14-stream-grew' 'send'
        $grown = Get-ChatThumb '14-stream-grew'
        if ($grown.Top -ne $top.Top -or $grown.Height -ge $top.Height) { throw 'Stream growth disturbed the reading position' }
        [WindowProbe]::Key($app,(Get-LanguagePanel 'send'),0x70)
        $server.ExpectCancelled()
        [WindowProbe]::Key($app,(Get-LanguagePanel 'settings'),0x1b)
        Save-LanguagePanel '15-chat-restored' 'send'
        $restored = Get-ChatThumb '15-chat-restored'
        if ($restored.Top -ne $grown.Top) { throw 'Chat reading position lost on settings return' }
        $p = Get-LanguagePanel 'send'
    }
    if ([IO.File]::Exists((Join-Path $store 'cache/files.bin'))) { throw 'Disabled file index was created' }
    $exitTimer = [Diagnostics.Stopwatch]::StartNew()
    [WindowProbe]::Close($app,$p)
    if (!$app.WaitForExit(5000)) { throw 'Normal shutdown did not complete' }
    $exitTimer.Stop()
    if ($app.ExitCode -ne 0) { throw "Unexpected exit code $($app.ExitCode)" }
    if ([WindowProbe]::Busy()) { throw 'Resident handle retained' }
    $server.Idle()
    $saved = [IO.File]::ReadAllText($settings)
    if ($saved.Contains('断流片段') -or $saved.Contains('回环测试')) { throw 'User content saved in preferences' }
    $persisted = ($saved | ConvertFrom-Json).data.tools
    if ($persisted.translation_prompt -cne $translationPrompt -or $persisted.chat_prompt -cne $chatPrompt) {
        throw 'Custom prompts were lost or mixed while updating preferences'
    }
    $coverage = if ($WithChat) { 'chat prompts, retry, long stream, draft and stop' } else { 'chat excluded from mode cycling, saved chat prompt preserved' }
    Write-Host "Verified missing-pack switch, cloud translation, AI translation, settings cancellation, $coverage and shutdown ($($exitTimer.ElapsedMilliseconds) ms)."
} finally {
    $server.Dispose()
    if ($app) {
        try {
            if (!$app.HasExited) {
                $p = [WindowProbe]::Visible($app)
                if ($p) { [WindowProbe]::Close($app,$p) }
                if (!$app.WaitForExit(2500) -and !$app.HasExited) { $app.Kill(); [void]$app.WaitForExit(1000) }
            }
        } finally { $app.Dispose() }
    }
}
