#requires -Version 7.0
# Input is a previously verified release build. Never include the stage directory
# wholesale: a portable package must not inherit a dictionary, settings or logs.
[CmdletBinding()]
param(
    [string] $Exe = "$PSScriptRoot/../../.tmp/stage-d/iGo.exe",
    [string] $Dictionary,
    [switch] $Verify
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Use Windows x64 PowerShell 7' }
$binary = (Resolve-Path -LiteralPath $Exe).ProviderPath
if ([IO.Path]::GetFileName($binary) -ine 'iGo.exe') { throw 'Expected a Windows release build of iGo.exe' }
$appHash = (Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash
$csc = Join-Path ([Environment]::GetFolderPath('Windows')) 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
if (!(Test-Path -LiteralPath $csc -PathType Leaf)) { throw 'Missing .NET Framework 4.x compiler' }
$workspace = [IO.Path]::GetFullPath("$PSScriptRoot/..")
$meta = cargo metadata --offline --manifest-path "$workspace/Cargo.toml" --locked --no-deps --format-version 1 | ConvertFrom-Json
if ($LASTEXITCODE) { throw 'Cannot read Cargo workspace' }
$version = ($meta.packages | Where-Object name -eq 'igo-desktop').version
if ($version -cnotmatch '^\d+\.\d+\.\d+([+-][A-Za-z0-9.-]+)?$') { throw 'Unexpected workspace version' }
$root = [IO.Path]::GetFullPath("$workspace/../.tmp")
[void][IO.Directory]::CreateDirectory($root)
if ([IO.File]::GetAttributes($root) -band [IO.FileAttributes]::ReparsePoint) { throw 'Refusing linked output directory' }
$run = Join-Path $root ("delivery-" + [guid]::NewGuid().ToString('N'))
$work = Join-Path $run 'build'
$packages = Join-Path $run 'packages'
[void](New-Item -ItemType Directory -Path $work,$packages)
$code = Join-Path $PSScriptRoot 'delivery'
$common = @('/nologo','/target:winexe','/platform:x64','/codepage:65001','/warnaserror','/optimize+',
    '/r:System.IO.Compression.dll','/r:System.Windows.Forms.dll','/r:System.Drawing.dll','/r:Microsoft.CSharp.dll',
    "/win32icon:$workspace\desktop\assets\iGo.ico", "/win32manifest:$code\asInvoker.manifest")
$source = @("$code\Deployment.cs","$code\UserEntries.cs","$code\Setup.cs")
$uninstaller = Join-Path $work 'Uninstall.exe'
& $csc @common /define:UNINSTALL "/resource:$code\Finish-Uninstall.ps1,Finish.ps1" "/out:$uninstaller" @source
if ($LASTEXITCODE) { throw 'Uninstaller compilation failed' }

$editions = @('lite')
if ($Dictionary) {
    $pack = (Resolve-Path -LiteralPath (Join-Path $Dictionary 'zh-en.isd')).ProviderPath
    $notice = (Resolve-Path -LiteralPath (Join-Path $Dictionary 'NOTICE.txt')).ProviderPath
    $digest = (Get-FileHash -LiteralPath $pack -Algorithm SHA256).Hash
    if (![IO.File]::ReadAllText($notice).Contains("zh-en.isd SHA-256 $digest")) {
        throw 'Dictionary and NOTICE digests differ'
    }
    $editions += 'dictionary'
}
foreach ($edition in $editions) {
    $name = "iGo-v$version-windows-x64-$edition"
    $portable = Join-Path $packages "$name-portable.zip"
    $setup = Join-Path $packages "$name-setup.exe"
    $description = if ($edition -eq 'dictionary') { '含本地词包' } else { '无本地词包' }
    $readme = Join-Path $work "Readme-$edition.txt"
    @"
iGo $version · Windows x64 · $description
仅限本地开发试用。当前程序未签名，词包及服务分发条件尚未核清，请勿转发。

解压后运行 iGo.exe。按 Ctrl+Shift+Space 呼出，按 F1 设置，按 Ctrl+Q 完全退出后换版。
安装包为当前用户添加开始菜单入口，可选登录时静默运行。通过 Windows 已安装应用卸载。
安装版和免安装版共用 %LOCALAPPDATA%\iGo\rewrite 及本机 Windows 凭据管理器中的服务密钥。
若仅有旧版 %LOCALAPPDATA%\iSpace\rewrite，则沿用该目录和对应凭据。两者并存时优先使用 iGo。
若已安装 iSpace，请先卸载旧版并选择「仅卸载程序，保留设置与数据」，再安装 iGo。
复制程序目录不会带走设置、索引或凭据。完整卸载将一并清除本机免安装版的共享数据。
本地词包需要 dictionary\zh-en.isd 和配套的 NOTICE.txt。无词包时仍可使用其余功能。
仅手动选择在线翻译、AI 详译或对话时才会提交相应内容到所选服务。
"@ | Set-Content -LiteralPath $readme -Encoding utf8BOM
    $members = [ordered]@{ 'iGo.exe' = $binary; 'Readme.txt' = $readme }
    if ($edition -eq 'dictionary') {
        $members['dictionary/zh-en.isd'] = $pack
        $members['dictionary/NOTICE.txt'] = $notice
    }
    $zip = [IO.Compression.ZipFile]::Open($portable, 'Create')
    try {
        foreach ($member in $members.GetEnumerator()) {
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $member.Value, $member.Key)
        }
    } finally { $zip.Dispose() }
    $versionSource = Join-Path $work "Build-$edition.cs"
    @"
namespace IGoDelivery {
    static class Build {
        public const string Version = "$version";
        public const string Edition = "$description";
    }
}
"@ | Set-Content -LiteralPath $versionSource -Encoding utf8
    & $csc @common "/resource:$portable,Portable.zip" "/resource:$uninstaller,Uninstall.exe" "/out:$setup" @source $versionSource
    if ($LASTEXITCODE) { throw "$edition installer compilation failed" }
    Write-Host "$name embedded ZIP $((Get-FileHash -LiteralPath $portable).Hash)"
}
if ($Verify) {
    & "$PSScriptRoot/Verify-Delivery.ps1" -Packages $packages -Exe $binary
}
Write-Host "iGo.exe SHA-256 $appHash"
Write-Output $packages
