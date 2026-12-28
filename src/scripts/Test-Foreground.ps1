#requires -Version 7.0
# Use an unlocked, unobstructed Windows test desktop. Leave the keyboard and
# mouse untouched. The only SendInput events are a paired, unmodified F24
# down/up for the dedicated Rust integration harness. All other keys are
# directed window messages. Never pass a production launcher.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Exe,
    [ValidateRange(1, 500)][int]$Cycles = 100,
    [switch]$Chinese
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Use Windows x64 PowerShell 7' }
$binary = Get-Item -LiteralPath $Exe
if ($binary -isnot [IO.FileInfo] -or $binary.Name -notmatch '^desktop-[0-9a-f]{16}\.exe$' -or
    ($binary.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Expected the standalone desktop integration test executable built by Cargo'
}
if (!('DesktopForegroundProbe' -as [type])) {
    Add-Type -Path @("$PSScriptRoot/WindowProbe.cs", "$PSScriptRoot/ForegroundProbe.cs")
}
$base = [IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp")
[void][IO.Directory]::CreateDirectory($base)
if ([IO.File]::GetAttributes($base) -band [IO.FileAttributes]::ReparsePoint) {
    throw 'Refusing a linked test workspace'
}
$name = 'foreground-' + [guid]::NewGuid().ToString('N')
$run = Join-Path $base $name
[void](New-Item -Path $run -ItemType Directory)
$profileRoot = Join-Path $run 'profile'
[void][IO.Directory]::CreateDirectory($profileRoot)
$file = Join-Path $run 'trials.csv'
Write-Host "Results under .tmp/$name/trials.csv"
[DesktopForegroundProbe]::Run($binary.FullName, $profileRoot, $file, $Cycles, $Chinese.IsPresent)
$trials = @(Import-Csv -LiteralPath $file)
if ($trials.Count -ne $Cycles) { throw 'Incomplete foreground series' }
$trials | Group-Object status | Select-Object Name, Count
foreach ($column in 'visible_ms', 'shown_ms', 'focus_ms', 'query_ms') {
    $values = @($trials | Where-Object { $_.$column -ne '' } |
        ForEach-Object { [double]::Parse($_.$column, [Globalization.CultureInfo]::InvariantCulture) } |
        Sort-Object)
    if ($values.Length) {
        $p50 = $values[[Math]::Ceiling(.50 * $values.Length)-1]
        $p95 = $values[[Math]::Ceiling(.95 * $values.Length)-1]
        "$column N=$($values.Length), P50=$p50, P95=$p95"
    }
}
