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
$source = @("$code\Deployment.cs", "$code\UserEntries.cs", "$code\Verify.cs")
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
if ($lite.Count -ne 1 -or $full.Count -gt 1 -or $files.Count -ne 2 * (1 + $full.Count)) {
    throw 'Unexpected package directory contents'
}
$checks = @($scratch, (Get-FileHash -LiteralPath $Exe).Hash, $lite[0].FullName)
if ($full.Count) { $checks += $full[0].FullName }
& $probe @checks
if ($LASTEXITCODE) { throw "Delivery verification failed ($LASTEXITCODE) in $scratch" }

# Exercise only the path-restricted function on the synthetic helper. Do not
# invoke the production entry point, application mutex, vault or registry.
. "$code/Finish-Uninstall.ps1"
$local = Join-Path $scratch 'profile'
$dir = Join-Path $local 'Programs/iGo-Rewrite'
$helper = Join-Path $dir 'Uninstall.exe'
$oldDir = Join-Path $local 'Programs/iSpace-Rewrite'
[void](New-Item -ItemType Directory -Path $oldDir)
$oldHelper = Join-Path $oldDir 'Uninstall.exe'
[IO.File]::WriteAllText($oldHelper, 'old helper')
$digest = (Get-FileHash -LiteralPath $helper).Hash
$rejected = $false
try { Remove-VerifiedUninstaller $local ('0' * 64) } catch { $rejected = $true }
if (!$rejected -or !(Test-Path -LiteralPath $helper)) { throw 'Unexpected helper identity was accepted' }
$failed = $false
try { Remove-VerifiedUninstaller $local $digest '' { throw 'Simulated registration failure' } }
catch { $failed = $_.Exception.Message -eq 'Simulated registration failure' }
if (!$failed -or (Get-FileHash -LiteralPath $helper).Hash -cne $digest) { throw 'Retry helper was not restored' }
Remove-VerifiedUninstaller $local $digest
if ((Test-Path -LiteralPath $helper) -or !(Test-Path -LiteralPath "$dir/custom.txt")) { throw 'Helper removal failed' }
if ([IO.File]::ReadAllText($oldHelper) -cne 'old helper') { throw 'Legacy uninstaller changed' }
Write-Host "Isolated uninstaller identity and preservation checks passed in $scratch"
