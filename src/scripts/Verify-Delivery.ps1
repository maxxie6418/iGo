#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Packages,
    [Parameter(Mandatory)] [string] $Exe
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Use Windows x64 PowerShell 7' }
$code = Join-Path $PSScriptRoot 'delivery'
$csc = Join-Path ([Environment]::GetFolderPath('Windows')) 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$root = [IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp")
[void][IO.Directory]::CreateDirectory($root)
if ([IO.File]::GetAttributes($root) -band [IO.FileAttributes]::ReparsePoint) { throw 'Refusing linked test root' }
$scratch = Join-Path $root ("verify-delivery-" + [guid]::NewGuid().ToString('N'))
[void](New-Item -ItemType Directory -Path $scratch)
$probe = Join-Path $scratch 'Verify.exe'
$source = @("$code\Deployment.cs", "$code\UserEntries.cs", "$code\DesktopShortcut.cs", "$code\RunningApp.cs", "$code\Verify.cs")
& $csc /nologo /target:exe /platform:x64 /warnaserror /codepage:65001 "/out:$probe" /r:System.IO.Compression.dll @source
if ($LASTEXITCODE) { throw 'Failed to compile delivery checks' }
$outside = Join-Path $scratch 'outside'
$profile = Join-Path $scratch 'links/iGo/rewrite'
[void](New-Item -ItemType Directory -Path $outside,$profile)
[IO.File]::WriteAllText((Join-Path $outside 'files.bin'), 'protected')
[void](New-Item -ItemType Junction -Path (Join-Path $profile 'cache') -Target $outside)
$files = @(Get-ChildItem -LiteralPath $Packages -File)
$lite = @($files | Where-Object Name -clike 'iGo-v*-windows-x64-lite-setup.exe')
$full = @($files | Where-Object Name -clike 'iGo-v*-windows-x64-dictionary-setup.exe')
if ($lite.Count -gt 1 -or $full.Count -gt 1 -or !$files.Count -or $files.Count -ne 2 * ($lite.Count + $full.Count)) {
    throw 'Unexpected package directory contents'
}
$checks = @($scratch, (Get-FileHash -LiteralPath $Exe).Hash)
if ($lite.Count) { $checks += $lite[0].FullName }
if ($full.Count) { $checks += $full[0].FullName }
& $probe @checks
if ($LASTEXITCODE) { throw "Delivery verification failed ($LASTEXITCODE) in $scratch" }

# Exercise only the path-restricted function on the synthetic helper. Do not
# invoke the production entry point, application mutex, vault or registry.
. "$code/Finish-Uninstall.ps1"
function New-FixtureRecord([string] $Install, [string] $Hash) {
    return @{
        InstallLocation = $Install
        UninstallString = '"' + [IO.Path]::Combine($Install, 'Uninstall.exe') + '"'
        OwnedFiles = @(('iGo.exe|' + ('0' * 64)), ('Uninstall.exe|' + $Hash))
    }
}
function Assert-RemovalRefused([string] $Install, [string] $Hash, [scriptblock] $Read, [string] $Expected) {
    $reason = ''
    try { Remove-VerifiedUninstaller $Install $Hash $Read }
    catch { $reason = $_.Exception.Message }
    if ($reason -cne $Expected -or ![IO.File]::Exists([IO.Path]::Combine($Install, 'Uninstall.exe'))) {
        throw "Expected removal to fail with '$Expected', got '$reason'"
    }
}

$local = Join-Path $scratch 'profile'
$dir = Join-Path $local 'Programs/iGo'
$helper = Join-Path $dir 'Uninstall.exe'
$oldDir = Join-Path $local 'Programs/iSpace-Rewrite'
[void](New-Item -ItemType Directory -Path $oldDir)
$oldHelper = Join-Path $oldDir 'Uninstall.exe'
[IO.File]::WriteAllText($oldHelper, 'old helper')
$digest = (Get-FileHash -LiteralPath $helper).Hash
$fixture = New-FixtureRecord $dir $digest
$reader = { $fixture }
Assert-RemovalRefused $dir ('0' * 64) $reader 'Invalid installation record'
$failed = $false
try { Remove-VerifiedUninstaller $dir $digest $reader '' { throw 'Simulated registration failure' } }
catch { $failed = $_.Exception.Message -eq 'Simulated registration failure' }
if (!$failed -or (Get-FileHash -LiteralPath $helper).Hash -cne $digest) { throw 'Retry helper was not restored' }
Remove-VerifiedUninstaller $dir $digest $reader
if ((Test-Path -LiteralPath $helper) -or !(Test-Path -LiteralPath "$dir/custom.txt")) { throw 'Helper removal failed' }
if ([IO.File]::ReadAllText($oldHelper) -cne 'old helper') { throw 'Legacy uninstaller changed' }

$custom = Join-Path $scratch '我的应用\iGo 自选位置'
[void][IO.Directory]::CreateDirectory($custom)
$customHelper = Join-Path $custom 'Uninstall.exe'
$other = Join-Path $custom '用户文件.txt'
[IO.File]::WriteAllText($other, 'keep')
[IO.File]::WriteAllText($customHelper, 'isolated helper')
$customDigest = (Get-FileHash -LiteralPath $customHelper).Hash
foreach ($unsafe in @([IO.Path]::GetPathRoot($custom), '..\iGo', "$custom\..\iGo", "$custom\NUL",
    [Environment]::GetFolderPath('Programs', 'DoNotVerify'),
    [IO.Path]::Combine([Environment]::GetFolderPath('LocalApplicationData'), 'iGo', 'rewrite'))) {
    $reason = ''
    try { Assert-InstallLocation $unsafe } catch { $reason = $_.Exception.Message }
    if ($reason -notin 'Invalid install location', 'Protected install location') {
        throw "Unsafe location did not fail validation: $unsafe"
    }
}
$fixture = New-FixtureRecord $custom $customDigest
$fixture.InstallLocation = $dir
Assert-RemovalRefused $custom $customDigest $reader 'Invalid installation record'
$fixture.InstallLocation = $custom
$fixture.UninstallString += ' --unexpected'
Assert-RemovalRefused $custom $customDigest $reader 'Invalid installation record'
$fixture = New-FixtureRecord $custom $customDigest
$fixture.OwnedFiles += 'Uninstall.exe|' + ('0' * 64)
Assert-RemovalRefused $custom $customDigest $reader 'Invalid installation record'
$fixture = New-FixtureRecord $custom $customDigest
$fixture.ReadCount = 0
Assert-RemovalRefused $custom $customDigest {
    if (++$fixture.ReadCount -eq 2) { $fixture.InstallLocation = $oldDir }
    $fixture
} 'Invalid installation record'
if ($fixture.ReadCount -ne 2) { throw 'Changed registration was not rechecked' }
$fixture = New-FixtureRecord $custom $customDigest
[IO.File]::WriteAllText($customHelper, 'changed helper')
Assert-RemovalRefused $custom $customDigest $reader 'Uninstaller identity changed'
[IO.File]::WriteAllText($customHelper, 'isolated helper')
$junction = Join-Path $scratch 'linked-location'
[void](New-Item -ItemType Junction -Path $junction -Target $custom)
$fixture = New-FixtureRecord $junction $customDigest
Assert-RemovalRefused $junction $customDigest $reader 'Unexpected install root'
$fixture = New-FixtureRecord $custom $customDigest
Remove-VerifiedUninstaller $custom $customDigest $reader
if ([IO.File]::Exists($customHelper) -or [IO.File]::ReadAllText($other) -cne 'keep') {
    throw 'Custom location cleanup changed unrelated files'
}
$empty = Join-Path $scratch 'preexisting'
[void][IO.Directory]::CreateDirectory($empty)
[IO.File]::WriteAllText((Join-Path $empty 'Uninstall.exe'), 'isolated helper')
$fixture = New-FixtureRecord $empty $customDigest
Remove-VerifiedUninstaller $empty $customDigest $reader
if (![IO.Directory]::Exists($empty) -or (Get-ChildItem -LiteralPath $empty -Force)) {
    throw 'A pre-existing custom directory must remain empty'
}
Write-Host "Isolated uninstaller identity and preservation checks passed in $scratch"
