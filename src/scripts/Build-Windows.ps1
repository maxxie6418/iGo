#requires -Version 7.0
[CmdletBinding(DefaultParameterSetName='Dictionary')]
param(
    [switch]$Offline,
    [switch]$Verify,
    [switch]$IndexServicePreview,
    [Parameter(ParameterSetName='Dictionary')][switch]$WithDictionary,
    [Parameter(ParameterSetName='Lite')][switch]$Lite
)
$ErrorActionPreference='Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) {throw 'Use a Windows x64 host'}
$repo=[IO.Path]::GetFullPath("$PSScriptRoot/../..")
$manifest=Join-Path $repo 'src/Cargo.toml'
$common=@('--manifest-path',$manifest,'--locked')
if($Offline){$common+='--offline'}
$dictionary=Join-Path $repo '.tmp/dictionary'
if(!$Lite){
    # Reuse an existing verified pack, including on an offline machine. The
    # original -WithDictionary switch still requests an explicit rebuild.
    if($WithDictionary -or !(Test-Path -LiteralPath "$dictionary/zh-en.isd" -PathType Leaf)){
        & "$PSScriptRoot/Build-Dictionary.ps1" -Offline:$Offline | Out-Host
    }
    $digest=(Get-FileHash -LiteralPath "$dictionary/zh-en.isd" -Algorithm SHA256).Hash
    if([IO.File]::ReadAllLines("$dictionary/NOTICE.txt") -notcontains "zh-en.isd SHA-256 $digest"){
        throw 'Word pack and notice mismatch. Rebuild with -WithDictionary.'
    }
}
$info=cargo metadata @common --format-version 1 --no-deps | ConvertFrom-Json
if($LASTEXITCODE){throw 'Cannot read the locked workspace'}
$previousIndexer=$env:IGO_BUNDLED_INDEXER
try {
    # Keep the privileged path out of regular builds pending service acceptance.
    $env:IGO_BUNDLED_INDEXER=$null
    if($IndexServicePreview){
        cargo build @common --release -p igo-indexer
        if($LASTEXITCODE){throw 'Index helper build failed'}
        $env:IGO_BUNDLED_INDEXER=Join-Path $info.target_directory 'release/igo-indexer.exe'
    }
    cargo build @common --release -p igo-desktop
    if($LASTEXITCODE){throw 'Release build failed'}
    cargo test @common --release --workspace
    if($LASTEXITCODE){throw 'Workspace tests failed'}
} finally {
    $env:IGO_BUNDLED_INDEXER=$previousIndexer
}
$binary=Join-Path $info.target_directory 'release/iGo.exe'
if($Verify){
    pwsh -NoProfile -File "$PSScriptRoot/Verify-Windows.ps1" -Exe $binary -Extended
    if($LASTEXITCODE){throw 'Windows verification failed'}
    pwsh -NoProfile -File "$PSScriptRoot/Verify-Files.ps1" -Exe $binary
    if($LASTEXITCODE){throw 'File mode verification failed'}
}
# A lite build must not inherit a dictionary staged by a previous full build.
$out=Join-Path $repo ($Lite ? '.tmp/stage-lite' : '.tmp/stage-d')
[void][IO.Directory]::CreateDirectory($out)
$copy=Join-Path $out 'iGo.exe'
Copy-Item -LiteralPath $binary -Destination $copy
if((Get-FileHash $binary).Hash -ne (Get-FileHash $copy).Hash){throw 'Development copy mismatch'}
if(!$Lite){
    [void][IO.Directory]::CreateDirectory("$out/dictionary")
    Copy-Item -LiteralPath "$dictionary/zh-en.isd","$dictionary/NOTICE.txt" -Destination "$out/dictionary"
    if((Get-FileHash -LiteralPath "$out/dictionary/zh-en.isd").Hash -ne $digest){throw 'Staged dictionary mismatch'}
}
if($Verify){
    pwsh -NoProfile -File "$PSScriptRoot/Verify-Language.ps1" -Exe $copy
    if($LASTEXITCODE){throw 'Language mode verification failed'}
    if(!$Lite){
        pwsh -NoProfile -File "$PSScriptRoot/Verify-Dictionary.ps1" -Exe $copy
        if($LASTEXITCODE){throw 'Dictionary verification failed'}
    }
}
Write-Output $copy
