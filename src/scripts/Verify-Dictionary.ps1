#requires -Version 7.0
# Exercise the actual on-disk dictionary with two fresh, offline profiles.
# No Enter, global input, clipboard operations, model requests or desktop captures.
[CmdletBinding()]
param([string]$Exe = "$PSScriptRoot/../../.tmp/stage-d/iGo.exe",
      [ValidateSet('Light','Dark','Both')][string]$Theme = 'Both')
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Use Windows x64 PowerShell 7' }
foreach ($type in 'WindowProbe','LanguageProbe','FileProbe') {
    if (!($type -as [type])) { Add-Type -Path "$PSScriptRoot/$type.cs" }
}
Add-Type -AssemblyName System.Drawing
if (!('DictionaryInput' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
public static class DictionaryInput {
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32")] static extern bool PostMessageW(IntPtr hwnd,int msg,IntPtr wp,IntPtr lp);
    [DllImport("user32")] static extern short GetAsyncKeyState(int vk);
    static void Post(Process child, IntPtr hwnd, int msg, int w, int l) {
        if(child.HasExited || hwnd == IntPtr.Zero || !IsWindowVisible(hwnd) ||
           GetWindowThreadProcessId(hwnd, out uint owner)==0 || owner != child.Id)
            throw new Exception("Lost owned dictionary window");
        foreach (int key in new[]{1,2,16,17,18,91,92})
            if (GetAsyncKeyState(key) < 0) throw new Exception("Release mouse buttons and modifiers");
        if(!PostMessageW(hwnd,msg,(IntPtr)w,(IntPtr)l)) throw new Exception("Directed input failed");
    }
    // Winit needs a printable scan code to pair a Unicode packet with WM_CHAR.
    // Use only these committed fixtures, without touching the system IME.
    [DllImport("user32")] static extern int MapVirtualKeyW(int key,int mode);
    public static void TypeWord(Process child, IntPtr hwnd, string word) {
        if (word != "Light" && word != "开") throw new ArgumentException("Unsupported dictionary word");
        if (word=="Light") {
            foreach (char letter in word) {
                int key=char.ToUpperInvariant(letter);
                int code=(MapVirtualKeyW(key,0)<<16)|1;
                Post(child,hwnd,0x100,key,code);
                // Allow the owned message loop to translate each key before the next one.
                System.Threading.Thread.Sleep(40);
                Post(child,hwnd,0x101,key,code|unchecked((int)0xc0000000));
            }
            return;
        }
        Post(child,hwnd,0x100,0xe7,(MapVirtualKeyW(0x4b,0)<<16)|1);
        foreach (char letter in word) Post(child,hwnd,0x102,letter,1);
        Post(child,hwnd,0x101,0xe7,(MapVirtualKeyW(0x4b,0)<<16)|unchecked((int)0xc0000001));
    }
    public static void Act(Process child, IntPtr hwnd, int dpi, int left, int top, int height, string action) {
        int Px(int n) => (n*dpi+48)/96;
        int Pair(int x,int y) => (x & 65535) | ((y & 65535)<<16);
        int panel = (int)Math.Round(height * 96.0 / dpi);
        int Picker(int dialog) => (panel - dialog) / 2 + 65;
        (int x, int y) = action switch {
            "clear" => (613,30),
            "model" => (318,167), "cloud" => (318,121), "scroll" => (290,Math.Min(240,panel-14)),
            "drag-top" => (634,panel-14), "neutral" => (8,75),
            "google" => (319,Picker(296)), "baidu" => (460,Picker(296)), "mimo" => (428,Picker(296)),
            _ => throw new ArgumentException("Unsupported pointer target")
        };
        int point = Pair(Px(x),Px(y));
        Post(child,hwnd,0x200,0,point);
        if (action=="neutral") return;
        if(action=="scroll") {
            Post(child,hwnd,0x20A,(-1200)<<16,Pair(left+Px(x),top+Px(y)));
        } else if(action=="drag-top") {
            Post(child,hwnd,0x201,1,point);
            int topOfTrack = Pair(Px(x),Px(100));
            Post(child,hwnd,0x200,1,topOfTrack);
            Post(child,hwnd,0x202,0,topOfTrack);
            Post(child,hwnd,0x200,0,Pair(Px(625),Px(102)));
        } else {
            Post(child,hwnd,0x201,1,point);
            Post(child,hwnd,0x202,0,point);
            Post(child,hwnd,0x200,0,Pair(Px(8),Px(75)));
        }
    }
}
'@
}
$binary = (Get-Item -LiteralPath $Exe).FullName
if ([IO.Path]::GetExtension($binary) -ine '.exe') { throw 'Expected a Windows executable' }
$pack = Join-Path ([IO.Path]::GetDirectoryName($binary)) 'dictionary/zh-en.isd'
if (![IO.File]::Exists($pack)) { throw 'Missing dictionary/zh-en.isd next to the tested executable' }
$base = [IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp")
[void][IO.Directory]::CreateDirectory($base)
if ([IO.File]::GetAttributes($base) -band [IO.FileAttributes]::ReparsePoint) { throw 'Linked workspace refused' }
$run = Join-Path $base ('dictionary-ui-' + [guid]::NewGuid().ToString('N'))
[void](New-Item -Path $run -ItemType Directory)
Write-Host "Isolated dictionary verification: $run"
$report = Join-Path $run 'states.csv'
Get-FileHash -LiteralPath $binary,$pack | Select-Object @{n='file';e={[IO.Path]::GetFileName($_.Path)}},Hash |
    Export-Csv -LiteralPath (Join-Path $run 'build.csv') -UseQuotes AsNeeded

function Get-DictionaryPixel($Panel,[int]$X,[int]$Y) {
    [FileProbe]::Pixel($app,$Panel.Handle,$Panel.Px($X),$Panel.Px($Y))
}
function Get-DictionaryPanel([string]$Stage) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $geometry = ''
    do {
        Start-Sleep -Milliseconds 35
        if ($app.HasExited) { throw "Unexpected exit at $Stage" }
        $p = [WindowProbe]::Visible($app)
        if (!$p -or !$p.Dpi -or ![WindowProbe]::Resident($app)) { continue }
        if ($Stage -ne 'home' -and !$p.Expanded) { continue }
        $geometry = "$($p.Width)x$($p.Height), DPI $($p.Dpi)"
        if ($anchor -and ($p.Top -ne $anchor.Top -or $p.Left -ne $anchor.Left)) { throw "Input moved at $Stage" }
        if ($Stage -eq 'home') {
            if ([WindowProbe]::Matches($app,$p,'home')) { return $p }
            continue
        }
        if ($Stage -eq 'apps') {
            if ([WindowProbe]::Matches($app,$p,'blank')) { return $p }
            continue
        }
        if ($Stage -in 'empty','word','scrolled','detail') {
            $x = if ($Stage -eq 'detail') { 74 } else { 30 }
            if ((Get-DictionaryPixel $p $x 90) -ne $underline) { continue }
            if (!$dark -and $x -eq 30 -and ![LanguageProbe]::Match($app,$p.Handle,$p.Dpi,'local')) { continue }
            $editor = if ($Stage -eq 'empty') { 'blank' } else { 'edited' }
            if (![WindowProbe]::Matches($app,$p,$editor)) { continue }
            if ($Stage -eq 'word' -and (Get-DictionaryPixel $p 539 110) -ne $accent) { continue }
            if ($Stage -eq 'scrolled' -and ((Get-DictionaryPixel $p 539 110) -eq $accent -or
                (Get-DictionaryPixel $p 634 100) -ne $paper)) { continue }
            if ($Stage -eq 'detail' -and (Get-DictionaryPixel $p 519 116) -ne $accent) { continue }
            return $p
        }
        if ($Stage -in 'model','cloud','baidu','google','mimo') {
            # connection.slint centers the sheet in the actual client area.
            $sheet = 296
            $top = [math]::Floor(($p.Height * 96.0 / $p.Dpi - $sheet) / 2)
            $y = $top + $sheet - 31
            $choice = $top + 65
            $selectedColor = if ($dark) {0x404d61} else {0xffffff}
            if ($Stage -eq 'google' -and (Get-DictionaryPixel $p 264 $choice) -ne $selectedColor) { continue }
            if ($Stage -eq 'mimo' -and (Get-DictionaryPixel $p 338 $choice) -ne $selectedColor) { continue }
            # The desktop pointer may already be over Save when the dialog opens.
            # Accept only Palette.solid and Palette.primary-hover, plus the overlay.
            if ((Get-DictionaryPixel $p 485 $y) -in 0x228be6,0x1c7ed6 -and
                (Get-DictionaryPixel $p 8 78) -ne $paper) { return $p }
            continue
        }
        if ($Stage -match '^tab([0-4])$') {
            $y = 121 + 40 * [int]$Matches[1]
            if ((Get-DictionaryPixel $p 16 $y) -eq $accent -and (Get-DictionaryPixel $p 131 $y) -eq $surface) { return $p }
        }
    } while ($clock.ElapsedMilliseconds -lt 6000)
    throw "Could not confirm $Stage controls ($geometry). No unverified picture saved."
}
function Save-DictionaryPanel([string]$Name,[string]$Stage) {
    if ($Stage -notin 'empty','word','scrolled','detail','tab3','tab4','model','cloud','google','baidu','mimo') { throw 'Unexpected screenshot mode' }
    # The last pointer position can underline a clickable definition. Set
    # the same neutral hover before comparing restored bodies pixel by pixel.
    if ($Stage -in 'word','scrolled') {
        $target = Get-DictionaryPanel $Stage
        [DictionaryInput]::Act($app,$target.Handle,$target.Dpi,$target.Left,$target.Top,$target.Height,'neutral')
    }
    Start-Sleep -Milliseconds 280
    $p = Get-DictionaryPanel $Stage
    $bmp = [Drawing.Bitmap]::new($p.Width,$p.Height,[Drawing.Imaging.PixelFormat]::Format24bppRgb)
    try {
        $g = [Drawing.Graphics]::FromImage($bmp)
        try {
            $dc = $g.GetHdc()
            try { [WindowProbe]::Capture($app,$p,$dc) } finally { $g.ReleaseHdc($dc) }
        } finally { $g.Dispose() }
        $null = Get-DictionaryPanel $Stage
        $bmp.Save((Join-Path $run "$color-$Name.png"),[Drawing.Imaging.ImageFormat]::Png)
    } finally { $bmp.Dispose() }
    [pscustomobject]@{theme=$color;stage=$Name;left=$p.Left;top=$p.Top;width=$p.Width;height=$p.Height;dpi=$p.Dpi} |
        Export-Csv -LiteralPath $report -Append -UseQuotes AsNeeded
    Write-Host "Verified $color $Name"
}
function Assert-DictionaryBody([string]$Before,[string]$After) {
    # Compare the actual text, including the scroll position. Exclude the
    # editor caret, scroll bar and border, which may repaint on focus.
    $first = [Drawing.Bitmap]::new((Join-Path $run "$color-$Before.png"))
    $second = [Drawing.Bitmap]::new((Join-Path $run "$color-$After.png"))
    try {
        if ($first.Width -ne $second.Width -or $first.Height -ne $second.Height) { throw "Changed panel size at $After" }
        for ($y=$anchor.Px(96);$y -lt $first.Height-$anchor.Px(14);$y+=2) {
            for ($x=$anchor.Px(18);$x -lt $first.Width-$anchor.Px(28);$x+=2) {
                if ($first.GetPixel($x,$y).ToArgb() -ne $second.GetPixel($x,$y).ToArgb()) {
                    throw "Dictionary body changed at $After ($x,$y)"
                }
            }
        }
    } finally { $first.Dispose(); $second.Dispose() }
}
function Send-DictionaryWord([ValidateSet('Light','开')][string]$Word) {
    # VK_PACKET may be consumed before WM_CHAR is queued. Retry only if
    # the owned editor still shows its placeholder after the repaint.
    foreach ($attempt in 1..3) {
        $p = Get-DictionaryPanel 'empty'
        [DictionaryInput]::TypeWord($app,$p.Handle,$Word)
        Start-Sleep -Milliseconds 350
        if ([WindowProbe]::Matches($app,$p,'edited')) { return }
    }
    throw 'Directed text did not reach the dictionary editor'
}
function Send-DictionaryControl([string]$Stage,[string]$Action) {
    $p = Get-DictionaryPanel $Stage
    switch ($Action) {
        'tab' { [LanguageProbe]::Key($app,$p.Handle,9) }
        'down' { [LanguageProbe]::Key($app,$p.Handle,0x28) }
        'settings' { [WindowProbe]::Key($app,$p,0x70) }
        'right' { [WindowProbe]::Key($app,$p,0x27) }
        'escape' { [WindowProbe]::Key($app,$p,0x1b) }
        default {
            if ("$Stage/$Action" -notin 'word/scroll','scrolled/drag-top','word/clear','tab4/cloud','tab4/model','cloud/google','google/baidu','model/mimo') {
                throw 'Unapproved pointer operation'
            }
            [DictionaryInput]::Act($app,$p.Handle,$p.Dpi,$p.Left,$p.Top,$p.Height,$Action)
        }
    }
    Start-Sleep -Milliseconds 140
}

foreach ($color in 'light','dark') {
    if ($Theme -ne 'Both' -and $Theme -ne $color) { continue }
    $dark = $color -eq 'dark'
    $underline = if ($dark) { 0x74c0fc } else { 0x1971c2 }
    $accent = if ($dark) { 0x193d5f } else { 0xe7f5ff }
    $surface = if ($dark) { 0x1b1e24 } else { 0xf8f9fa }
    $paper = if ($dark) { 0x20232a } else { 0xffffff }
    $profiles = Join-Path $run "$color-profile"
    $store = Join-Path $profiles 'iGo/rewrite'
    [void][IO.Directory]::CreateDirectory($store)
    $settings = Join-Path $store 'settings.json'
    $tools = @{media=$false;local=$true;detail=$true;cloud=$false;preferred='Local';endpoint='';model='';cloud_endpoint=''}
    $files = @{enabled=$false;standard=@($false,$false,$false)}
    $json = @{version=1;data=@{dark=$dark;tools=$tools;files=$files;icons=$false;hide_on_blur=$false}} | ConvertTo-Json -Depth 6 -Compress
    [IO.File]::WriteAllText($settings,$json)
    $app = $null
    $anchor = $null
    try {
        if ([WindowProbe]::Busy()) { throw 'An instance already exists. No messages sent.' }
        $options = [Diagnostics.ProcessStartInfo]::new($binary)
        $options.UseShellExecute = $false
        $options.CreateNoWindow = $true
        $options.WorkingDirectory = $run
        $options.Environment['LOCALAPPDATA'] = $profiles
        $app = [Diagnostics.Process]::Start($options)
        Start-Sleep -Milliseconds 650
        $anchor = Get-DictionaryPanel 'home'
        Send-DictionaryControl 'home' 'tab'
        Send-DictionaryControl 'apps' 'tab'
        Save-DictionaryPanel '01-empty' 'empty'
        Send-DictionaryWord 'Light'
        Save-DictionaryPanel '02-light' 'word'
        Send-DictionaryControl 'word' 'scroll'
        Save-DictionaryPanel '03-forms' 'scrolled'
        Send-DictionaryControl 'scrolled' 'settings'
        Send-DictionaryControl 'tab0' 'escape'
        Save-DictionaryPanel '03-restored' 'scrolled'
        Assert-DictionaryBody '03-forms' '03-restored'
        Send-DictionaryControl 'scrolled' 'drag-top'
        Save-DictionaryPanel '03-drag-top' 'word'
        Assert-DictionaryBody '02-light' '03-drag-top'
        Send-DictionaryControl 'word' 'clear'
        Send-DictionaryWord '开'
        Save-DictionaryPanel '04-open' 'word'
        Send-DictionaryControl 'word' 'down'
        Save-DictionaryPanel '05-detail' 'detail'
        Send-DictionaryControl 'detail' 'settings'
        foreach ($tab in 0..3) { Send-DictionaryControl "tab$tab" 'right' }
        Save-DictionaryPanel '06-translation-settings' 'tab4'
        Send-DictionaryControl 'tab4' 'cloud'
        Save-DictionaryPanel '07-cloud' 'cloud'
        Send-DictionaryControl 'cloud' 'google'
        Save-DictionaryPanel '07-google' 'google'
        Send-DictionaryControl 'google' 'baidu'
        Save-DictionaryPanel '07-baidu' 'baidu'
        Send-DictionaryControl 'baidu' 'escape'
        Save-DictionaryPanel '08-ai-settings' 'tab4'
        Send-DictionaryControl 'tab4' 'model'
        Save-DictionaryPanel '09-model' 'model'
        Send-DictionaryControl 'model' 'mimo'
        Save-DictionaryPanel '09-mimo' 'mimo'
        Send-DictionaryControl 'mimo' 'escape'
        Send-DictionaryControl 'tab4' 'escape'
        # Returning from settings preserves AI detail until the user
        # explicitly switches back to the local dictionary.
        Save-DictionaryPanel '10-restored' 'detail'
        Assert-DictionaryBody '05-detail' '10-restored'
        Send-DictionaryControl 'detail' 'down'
        Save-DictionaryPanel '11-local-again' 'word'
        Assert-DictionaryBody '04-open' '11-local-again'
        if ([IO.File]::Exists((Join-Path $store 'cache/files.bin'))) { throw 'Disabled file index was created' }
        [WindowProbe]::Close($app,(Get-DictionaryPanel 'word'))
        if (!$app.WaitForExit(5000) -or [WindowProbe]::Busy()) { throw 'Resident handle retained' }
    } finally {
        if ($app) {
            try {
                if (!$app.HasExited) {
                    $owned = [WindowProbe]::Visible($app)
                    if ($owned) { [WindowProbe]::Close($app,$owned) }
                    if (!$app.WaitForExit(2500) -and !$app.HasExited) { $app.Kill(); [void]$app.WaitForExit(1000) }
                }
            } finally { $app.Dispose() }
        }
    }
}
