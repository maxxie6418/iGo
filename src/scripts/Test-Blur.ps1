#requires -Version 7.0
# Requires an unlocked idle desktop. Only the probe host and its isolated child
# exchange focus. Foreground activation is not a physical mouse click. A denied
# activation fails the test. Use -Trigger minimize for the separate older path.
# Run -Cases near-deadline to recover at 29s, or -Cases expired for a full 30s wait.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Exe,
    [ValidateSet('default','quick','settings','disabled','near-deadline','expired','settings-expired')]
    [string[]]$Cases=@('default','quick','settings','disabled','expired'),
    [ValidateSet('foreground','minimize')][string]$Trigger='foreground')
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Use Windows x64 PowerShell 7' }
$binary = Get-Item -LiteralPath $Exe
if ($binary -isnot [IO.FileInfo] -or $binary.Name -ine 'iGo.exe' -or
    ($binary.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Expected the development build of iGo.exe'
}
if (!('BlurProbe' -as [type])) {
    Add-Type -Path @("$PSScriptRoot/WindowProbe.cs", "$PSScriptRoot/BlurProbe.cs")
}
if ([WindowProbe]::Busy()) { throw 'Existing iGo-rewrite instance. No messages sent.' }
$base = [IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp")
[void][IO.Directory]::CreateDirectory($base)
if ([IO.File]::GetAttributes($base) -band [IO.FileAttributes]::ReparsePoint) {
    throw 'Refusing a linked test workspace'
}
$run = Join-Path $base ('blur-' + [guid]::NewGuid().ToString('N'))
[void](New-Item -Path $run -ItemType Directory)
$log = Join-Path $run 'results.csv'
Write-Host "Local results: $log"
foreach ($case in ($Cases.ToLowerInvariant() | Select-Object -Unique)) {
    $profileRoot = Join-Path $run $case
    $store = Join-Path $profileRoot 'iGo/rewrite'
    [void][IO.Directory]::CreateDirectory($store)
    $data = @{
        icons=$false
        files=@{enabled=$false;standard=@($false,$false,$false)}
        tools=@{media=$false;local=$false;cloud=$false;detail=$false;chat=$false}
    }
    # Only opt-in cases get the independent 30-second restore preference.
    if ($case -eq 'disabled') { $data.hide_on_blur = $false }
    if ($case -in 'quick','settings','near-deadline','expired','settings-expired') {
        [IO.File]::WriteAllText((Join-Path $store 'quick-restore.json'),'{"version":1,"data":true}')
    }
    $json = @{version=1;data=$data} | ConvertTo-Json -Depth 6 -Compress
    [IO.File]::WriteAllText((Join-Path $store 'settings.json'),$json)
    $result = $null
    try {
        $result = [BlurProbe]::Run($binary.FullName, $profileRoot, $case, ($Trigger -eq 'minimize'))
    } finally {
        [pscustomobject]@{
            scenario = $case
            trigger = $Trigger
            status = if ($result) { $result.Status } else { 'failed' }
            hidden_ms = if ($result) { $result.HiddenMs }
            observed_ms = if ($result) { $result.ObservedMs }
        } | Export-Csv -LiteralPath $log -Append -UseQuotes AsNeeded
    }
}
Import-Csv -LiteralPath $log
