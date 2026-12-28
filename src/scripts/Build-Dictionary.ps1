#requires -Version 7.0
# Local development only. Keep the pack and its source copies out of Git and releases.
[CmdletBinding()]
param(
    [switch]$Offline,
    [ValidatePattern('^[0-9a-fA-F]{64}$')]
    [string]$CedictSha256 = '88c6ce86e77ebb8c53bafd25c1ecf0be8b4977e14cbc70c98a69abcd9a669f60'
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = [IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp/dictionary")
$cache = Join-Path $root 'source'
[void][IO.Directory]::CreateDirectory($cache)

function Get-DictionarySource([string]$name, [string]$url, [string]$sha) {
    $path = Join-Path $cache $name
    if (Test-Path -LiteralPath $path) {
        if ((Get-FileHash -LiteralPath $path).Hash -ne $sha) {
            throw "Cached $name has an unexpected SHA-256. Check the original before rebuilding."
        }
        return $path
    }
    if ($Offline) { throw "Missing verified input $name. Prepare this snapshot before using -Offline." }
    $part = Join-Path $cache ([guid]::NewGuid().ToString('N') + '.part')
    try {
        Invoke-WebRequest -Uri $url -OutFile $part -TimeoutSec 180
        $actual = (Get-FileHash -LiteralPath $part).Hash
        if ($actual -ne $sha) {
            if ($name.EndsWith('.gz')) {
                throw "MDBG's rolling snapshot has changed. SHA-256 $actual. Verify the new snapshot and licence before explicitly passing -CedictSha256 or supply the pinned $name in $cache."
            }
            throw "Invalid $name SHA-256 $actual."
        }
        [IO.File]::Move($part, $path)
    } finally {
        if (Test-Path -LiteralPath $part) { Remove-Item -LiteralPath $part }
    }
    return $path
}

$commit = '39cfb9672c0906b63569e0453c2e6abfb9ab182a'
$base = "https://raw.githubusercontent.com/skywind3000/ECDICT/$commit"
$ecdictSha = 'd1ecbdf9ee2b920afb6f430ca6b6bb9f559588cf0dff86e04bd255f9390843cc'
$licenseSha = 'f8552dd246f61a4e064569eae6194a01c6b3d63b03bf27c6ca863593c549ed0f'
$csv = Get-DictionarySource 'ecdict.csv' "$base/ecdict.csv" $ecdictSha
$license = Get-DictionarySource 'LICENSE' "$base/LICENSE" $licenseSha
$cedictSha256 = $CedictSha256.ToLowerInvariant()
$gz = Get-DictionarySource "cedict-$cedictSha256.gz" 'https://www.mdbg.net/chinese/export/cedict/cedict_1_0_ts_utf-8_mdbg.txt.gz' $cedictSha256

Add-Type -Path "$PSScriptRoot/dictionary/DictionaryPack.cs"
$temp = Join-Path $root ([guid]::NewGuid().ToString('N') + '.part')
$target = Join-Path $root 'zh-en.isd'
try {
    $header = [DictionaryPack]::Build($csv, $gz, $temp)
    $hash = (Get-FileHash -LiteralPath $temp).Hash
    $notice = @"
iGo local dictionary, format 1
For local development only. Source redistribution rights have not been fully reviewed.
zh-en.isd SHA-256 $hash

English to Chinese
https://github.com/skywind3000/ECDICT/tree/$commit
ecdict.csv SHA-256 $ecdictSha
Selected records with 0 < frq <= 30000. Parsed CSV fields and indexed headwords and inflections.
The repository includes the following licence.
$([IO.File]::ReadAllText($license).Trim())

Chinese to English
https://www.mdbg.net/chinese/dictionary?page=cedict
cedict_1_0_ts_utf-8_mdbg.txt.gz SHA-256 $cedictSha256
Reformatted records, indexed traditional and simplified forms, no definitions added.
The CC-CEDICT component and its adapted data remain licensed under CC BY-SA 4.0.
$header
"@
    [IO.File]::WriteAllText("$temp.txt", $notice.Replace("`r`n", "`n") + "`n")
    [IO.File]::Move($temp, $target, $true)
    [IO.File]::Move("$temp.txt", "$root/NOTICE.txt", $true)
    Get-FileHash -LiteralPath $target
} finally {
    foreach ($file in $temp, "$temp.txt") {
        if (Test-Path -LiteralPath $file) { Remove-Item -LiteralPath $file }
    }
}
