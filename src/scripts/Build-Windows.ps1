#requires -Version 7.0
[CmdletBinding()]
param([switch]$Offline,[switch]$Verify,[switch]$WithDictionary)
$ErrorActionPreference='Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) {throw 'Use a Windows x64 host'}
$repo=[IO.Path]::GetFullPath("$PSScriptRoot/../..")
$manifest=Join-Path $repo 'src/Cargo.toml'
$common=@('--manifest-path',$manifest,'--locked')
if($Offline){$common+='--offline'}
if($WithDictionary){
    & "$PSScriptRoot/Build-Dictionary.ps1" -Offline:$Offline
}
$info=cargo metadata @common --format-version 1 --no-deps | ConvertFrom-Json
if($LASTEXITCODE){throw 'Cannot read the locked workspace'}
cargo build @common --release -p igo-desktop
if($LASTEXITCODE){throw 'Release build failed'}
cargo test @common --release --workspace
if($LASTEXITCODE){throw 'Workspace tests failed'}
$binary=Join-Path $info.target_directory 'release/iGo.exe'
if($Verify){
    pwsh -NoProfile -File "$PSScriptRoot/Verify-Windows.ps1" -Exe $binary -Extended
    if($LASTEXITCODE){throw 'Windows verification failed'}
    pwsh -NoProfile -File "$PSScriptRoot/Verify-Files.ps1" -Exe $binary
    if($LASTEXITCODE){throw 'File mode verification failed'}
}
$out=Join-Path $repo '.tmp/stage-d'
[void][IO.Directory]::CreateDirectory($out)
$copy=Join-Path $out 'iGo.exe'
Copy-Item -LiteralPath $binary -Destination $copy
if((Get-FileHash $binary).Hash -ne (Get-FileHash $copy).Hash){throw 'Development copy mismatch'}
$dictionary=Join-Path $repo '.tmp/dictionary'
if(Test-Path -LiteralPath "$dictionary/zh-en.isd"){
    $digest=(Get-FileHash -LiteralPath "$dictionary/zh-en.isd").Hash
    if(!([IO.File]::ReadAllText("$dictionary/NOTICE.txt").Contains("zh-en.isd SHA-256 $digest"))){ throw "Word pack and notice mismatch" }
    [void][IO.Directory]::CreateDirectory("$out/dictionary")
    Copy-Item -LiteralPath "$dictionary/zh-en.isd","$dictionary/NOTICE.txt" -Destination "$out/dictionary"
} elseif (!(Test-Path -LiteralPath "$out/dictionary/zh-en.isd")){
    Write-Warning "No local word pack. Use -WithDictionary to prepare the development dictionary."
}
if($Verify){
    pwsh -NoProfile -File "$PSScriptRoot/Verify-Language.ps1" -Exe $copy
    if($LASTEXITCODE){throw 'Language mode verification failed'}
    if(Test-Path -LiteralPath "$out/dictionary/zh-en.isd"){
        pwsh -NoProfile -File "$PSScriptRoot/Verify-Dictionary.ps1" -Exe $copy
        if($LASTEXITCODE){throw 'Dictionary verification failed'}
    }
}
Write-Output $copy
