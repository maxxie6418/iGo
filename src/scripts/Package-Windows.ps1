#requires -Version 7.0
# Package only the named files from the verified build. The optional lite
# edition must never include the local dictionary, settings or logs.
[CmdletBinding(DefaultParameterSetName='Dictionary')]
param(
    [string] $Exe,
    [Parameter(ParameterSetName='Dictionary')][string] $Dictionary,
    [Parameter(ParameterSetName='Lite')][switch] $Lite,
    [Parameter(ParameterSetName='Lite')][string] $ReleaseDir,
    [switch] $Verify
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Use Windows x64 PowerShell 7' }
if ($ReleaseDir -and (!$Lite -or !$Verify -or $Exe)) {
    throw 'For a public release run Build-Windows.ps1 -Lite, then Package-Windows.ps1 -Lite -Verify -ReleaseDir <dir>'
}
if (!$Exe) {
    $stage = $Lite ? 'stage-lite' : 'stage-d'
    $Exe = "$PSScriptRoot/../../.tmp/$stage/iGo.exe"
}
$binary = (Resolve-Path -LiteralPath $Exe).ProviderPath
if ([IO.Path]::GetFileName($binary) -ine 'iGo.exe') { throw 'Expected a Windows release build of iGo.exe' }
if ($ReleaseDir) {
    $pe = [Reflection.PortableExecutable.PEReader]::new([IO.File]::OpenRead($binary))
    try {
        if ($pe.PEHeaders.CoffHeader.Machine -ne 'Amd64') { throw 'Expected an x64 application for this release' }
    } finally { $pe.Dispose() }
}
if (!$Lite) {
    if (!$Dictionary) { $Dictionary = Join-Path ([IO.Path]::GetDirectoryName($binary)) 'dictionary' }
    $pack = Join-Path $Dictionary 'zh-en.isd'
    $notice = Join-Path $Dictionary 'NOTICE.txt'
    if (!(Test-Path -LiteralPath $pack -PathType Leaf) -or !(Test-Path -LiteralPath $notice -PathType Leaf)) {
        throw 'Missing local dictionary or NOTICE.txt. Run Build-Windows.ps1 or specify -Dictionary.'
    }
    $pack = (Resolve-Path -LiteralPath $pack).ProviderPath
    $notice = (Resolve-Path -LiteralPath $notice).ProviderPath
    $digest = (Get-FileHash -LiteralPath $pack -Algorithm SHA256).Hash
    if ([IO.File]::ReadAllLines($notice) -notcontains "zh-en.isd SHA-256 $digest") {
        throw 'Dictionary and NOTICE digests differ'
    }
}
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
$signer = $null
if ($ReleaseDir -and $env:IGO_WINDOWS_SIGN_THUMBPRINT) {
    $thumbprint = $env:IGO_WINDOWS_SIGN_THUMBPRINT
    if ($thumbprint -notmatch '^[0-9A-Fa-f]{40}$') { throw 'Expected a certificate thumbprint' }
    $signer = Get-Item -LiteralPath "Cert:\CurrentUser\My\$thumbprint"
    if (!$signer.HasPrivateKey) { throw 'Signing certificate has no private key' }
    # Keep the build output unchanged. Verify-Delivery checks the actual
    # signed bytes included in both the ZIP and the installer payload.
    [IO.File]::Copy($binary, (Join-Path $work 'iGo.exe'))
    $binary = Join-Path $work 'iGo.exe'
}
function Set-ReleaseSignature([string] $Path) {
    if (!$signer) { return }
    $options = @{ LiteralPath = $Path; Certificate = $signer; HashAlgorithm = 'SHA256' }
    if ($env:IGO_WINDOWS_TIMESTAMP_URL) { $options.TimestampServer = $env:IGO_WINDOWS_TIMESTAMP_URL }
    $null = Set-AuthenticodeSignature @options
    $check = Get-AuthenticodeSignature -LiteralPath $Path
    if ($check.Status -ne 'Valid' -or $check.SignerCertificate.Thumbprint -ne $signer.Thumbprint -or
        ($env:IGO_WINDOWS_TIMESTAMP_URL -and !$check.TimeStamperCertificate)) {
        throw "Authenticode verification failed: $Path"
    }
}
Set-ReleaseSignature $binary
$appHash = (Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash
$code = Join-Path $PSScriptRoot 'delivery'
$common = @('/nologo','/target:winexe','/platform:x64','/codepage:65001','/warnaserror','/optimize+',
    '/r:System.IO.Compression.dll','/r:System.Windows.Forms.dll','/r:System.Drawing.dll','/r:Microsoft.CSharp.dll',
    "/win32icon:$workspace\desktop\assets\iGo.ico", "/win32manifest:$code\asInvoker.manifest")
$source = @("$code\Deployment.cs","$code\UserEntries.cs","$code\DesktopShortcut.cs","$code\Setup.cs")
$uninstaller = Join-Path $work 'Uninstall.exe'
& $csc @common /define:UNINSTALL "/resource:$code\Finish-Uninstall.ps1,Finish.ps1" "/out:$uninstaller" @source
if ($LASTEXITCODE) { throw 'Uninstaller compilation failed' }
Set-ReleaseSignature $uninstaller

$edition = $Lite ? 'lite' : 'dictionary'
$name = "iGo-v$version-windows-x64-$edition"
$portable = Join-Path $packages "$name-portable.zip"
$setup = Join-Path $packages "$name-setup.exe"
$description = $Lite ? '无本地词包' : '含本地词包'
$dictionaryNote = if ($Lite) {
    '精简版不含本地词包。需要离线查词时，请使用含本地词包的版本。'
} else {
    '已包含本地中英词包，可输入 #Light 或 #开 离线查词。请保留 dictionary 目录及其中的 NOTICE.txt。'
}
$readme = Join-Path $work "Readme-$edition.txt"
$noticeText = if ($ReleaseDir) {
    $signature = $signer ? '已通过 Windows 代码签名校验。' : '未附 Windows 代码签名。'
    "官方发布页 https://github.com/maxxie6418/iGo/releases  $signature"
} else {
    '仅限本地开发试用。当前程序未签名，词包及服务分发条件尚未核清，请勿转发。'
}
@"
iGo $version · Windows x64 · $description
$noticeText

便携版解压后运行 iGo.exe。按 Ctrl+Shift+Space 呼出，按 F1 设置，更换便携版前按 Ctrl+Q 退出。
安装版更新会自动退出正在运行的旧版，完成后恢复后台运行。提醒保留原定时间，期间到期的提醒会在恢复后弹出。
首次安装可输入父目录或点「浏览」选择文件夹，安装位置会显示完整的 iGo 子目录。更新和修复沿用原路径。
安装包为当前用户添加开始菜单入口，可选登录时静默运行。通过 Windows 已安装应用卸载。
安装时可查看进度。安装完成后选择是否立即打开 iGo 或创建桌面快捷方式，再点击「完成」。
安装版可在「设置 → 常规 → 登录时启动」开关自启。便携版不提供此开关。
在收起的空白搜索框中，第一次按 Tab 展开应用页，再按 Tab 切换模式。
文件搜索清空关键词后保留当前类型，按 Esc 依次收起预览、清空关键词、清除筛选、返回应用。
单击文件工具栏的「更多搜索操作 → 文件搜索设置」，可切换单排或双排、设置搜索范围和预览权限。
点击「设置 → 常规 → 检查更新」可联网检查 GitHub 发布版本，选择下载并校验后确认安装。
两种版本均使用同一份已校验的更新安装包。安装版通过向导更新。
便携版仅在原位置替换 iGo.exe 并重启，不登记安装或自启。请保留原文件名，并放在本机固定磁盘的可写目录。
应用内更新保留已有本地词包。需要手动下载时，可从设置打开发布页。
安装版和免安装版共用 %LOCALAPPDATA%\iGo\rewrite 及本机 Windows 凭据管理器中的服务密钥。
若仅有旧版 %LOCALAPPDATA%\iSpace\rewrite，则沿用该目录和对应凭据。两者并存时优先使用 iGo。
若已安装 iSpace，请先卸载旧版并选择「仅卸载程序，保留设置与数据」，再安装 iGo。
复制程序目录不会带走设置、索引或凭据。完整卸载将一并清除本机免安装版的共享数据。
$dictionaryNote
按 F1 打开「服务连接」，可编辑「AI 详译提示词」或恢复默认。
在线翻译会提交原文，AI 详译还会发送提示词。请勿在提示词中写入密钥。
"@ | Set-Content -LiteralPath $readme -Encoding utf8BOM
$members = [ordered]@{ 'iGo.exe' = $binary; 'Readme.txt' = $readme }
if (!$Lite) {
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
& $csc @common "/resource:$portable,Portable.zip" "/resource:$uninstaller,Uninstall.exe" "/out:$setup" `
    "/resource:$workspace\desktop\assets\iGo.png,iGo.png" @source "$code\InstallForm.cs" "$code\RunningApp.cs" $versionSource
if ($LASTEXITCODE) { throw "$edition installer compilation failed" }
Set-ReleaseSignature $setup
Write-Host "$name embedded ZIP $((Get-FileHash -LiteralPath $portable).Hash)"
if ($Verify) {
    & "$PSScriptRoot/Verify-Delivery.ps1" -Packages $packages -Exe $binary
}
Write-Host "iGo.exe SHA-256 $appHash"
if ($ReleaseDir) {
    $outputDirectory = [IO.Directory]::CreateDirectory([IO.Path]::GetFullPath($ReleaseDir))
    if ($outputDirectory.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Refusing linked release directory' }
    foreach ($file in @($setup, $portable)) {
        $destination = Join-Path $outputDirectory.FullName ([IO.Path]::GetFileName($file))
        [IO.File]::Copy($file, $destination)
        if ((Get-FileHash -LiteralPath $file).Hash -ne (Get-FileHash -LiteralPath $destination).Hash) {
            throw 'Release copy verification failed'
        }
    }
    Write-Output $outputDirectory.FullName
    return
}
Write-Output $packages
