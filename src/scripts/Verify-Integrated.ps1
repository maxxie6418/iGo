#requires -Version 7.0
# Rebuild from a clean source copy. Change only the activation channel so a
# developer's running copy never receives messages or a second launch.
[CmdletBinding()]
param([switch]$Offline, [switch]$Scale, [string]$Dictionary="$PSScriptRoot/../../.tmp/dictionary")
Set-StrictMode -Version Latest
$ErrorActionPreference='Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Use Windows x64 PowerShell 7' }
$base=[IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp")
[void][IO.Directory]::CreateDirectory($base)
if ([IO.File]::GetAttributes($base) -band [IO.FileAttributes]::ReparsePoint) {throw 'Linked workspace refused'}
$id=[guid]::NewGuid().ToString("N")
$root=Join-Path $base "integrated-$id"
$stage=Join-Path $root 'trial'
$src=Join-Path $root 'src'
$source=[IO.Path]::GetFullPath("$PSScriptRoot/..")
[void](New-Item -ItemType Directory -Path $src)
[void](New-Item -ItemType Directory -Path $stage)
Write-Host "Isolated integration run $root"
foreach($part in 'core','desktop','scripts','Cargo.toml','Cargo.lock') {
    Copy-Item -LiteralPath (Join-Path $source $part) -Destination $src -Recurse
}
foreach($part in 'desktop/src/main.rs','scripts/WindowProbe.cs') {
    $file=Join-Path $src $part
    $original=[IO.File]::ReadAllText($file)
    if ([regex]::Matches($original,'iSpace-rewrite').Count -ne 1) { throw "Unexpected endpoint in $part" }
    [IO.File]::WriteAllText($file,$original.Replace('iSpace-rewrite',"iGo-check-$id"))
}
# Keep the normal build output untouched even when sharing CARGO_TARGET_DIR.
$manifest=Join-Path $src 'desktop/Cargo.toml'
$text=[IO.File]::ReadAllText($manifest)
if(!$text.Contains('name = "iGo"')){throw 'Unexpected desktop binary name'}
[IO.File]::WriteAllText($manifest,$text.Replace('name = "iGo"','name = "iGo-check"'))
$common=@('--manifest-path',"$src/Cargo.toml",'--locked')
if($Offline){$common+='--offline'}
$info=cargo metadata @common --format-version 1 --no-deps | ConvertFrom-Json
if($LASTEXITCODE){throw 'Cannot resolve workspace'}
cargo build @common --release -p igo-desktop
if($LASTEXITCODE){throw 'Isolated build failed'}
$exe=Join-Path $stage 'iGo.exe'
Copy-Item -LiteralPath (Join-Path $info.target_directory 'release/iGo-check.exe') -Destination $exe
if(Test-Path -LiteralPath "$Dictionary/zh-en.isd"){
    $hash=(Get-FileHash -LiteralPath "$Dictionary/zh-en.isd").Hash
    if(![IO.File]::ReadAllText("$Dictionary/NOTICE.txt").Contains("zh-en.isd SHA-256 $hash")){throw 'Mismatched word pack'}
    [void][IO.Directory]::CreateDirectory("$stage/dictionary")
    Copy-Item -LiteralPath "$Dictionary/zh-en.isd","$Dictionary/NOTICE.txt" -Destination "$stage/dictionary"
}
$failed=@()
$checks=@('Windows','Files','Language','Dictionary')
if($Scale){$checks+='Scale'}
foreach($name in $checks){
    if($name -eq 'Dictionary' -and !(Test-Path -LiteralPath "$stage/dictionary/zh-en.isd")){
        Write-Warning 'No dictionary supplied. Skipping dictionary verification.'
        continue
    }
    $params=@('-Exe',$exe)
    if($name -eq 'Windows'){$params+='-Extended'}
    pwsh -NoProfile -File "$src/scripts/Verify-$name.ps1" @params
    if($LASTEXITCODE){$failed+=$name}
}
if($failed.Count){throw "Failed checks: $($failed -join ', ')"}
