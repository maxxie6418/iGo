#requires -Version 7.0
# Application-cache cold and warm pairs. The Windows filesystem cache stays intact.
param([Parameter(Mandatory)][string]$Exe, [ValidateRange(1,100)][int]$Pairs=10)
$ErrorActionPreference='Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Use a Windows x64 host' }
Add-Type -Path "$PSScriptRoot/WindowProbe.cs"
$base=[IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp")
[void][IO.Directory]::CreateDirectory($base)
if ([IO.File]::GetAttributes($base) -band [IO.FileAttributes]::ReparsePoint) {throw 'Linked workspace'}
$root=Join-Path $base ('startup-'+[guid]::NewGuid().ToString('N'))
Write-Host $root
$start=[Diagnostics.ProcessStartInfo]::new((Resolve-Path -LiteralPath $Exe).Path)
$start.UseShellExecute=$false
$start.CreateNoWindow=$true
$log=Join-Path $root 'results.csv'
for($i=1;$i -le $Pairs;$i++){
    $profileDir=Join-Path $root $i
    [void][IO.Directory]::CreateDirectory($profileDir)
    $start.Environment['LOCALAPPDATA']=$profileDir
    $start.WorkingDirectory=$profileDir
    $cache=Join-Path $profileDir 'iGo/rewrite/cache/applications.json'
    foreach($mode in 'cold','warm'){
        if([WindowProbe]::Busy()){throw 'Existing iGo instance'}
        if(($mode -eq 'warm') -ne (Test-Path -LiteralPath $cache)){throw 'Unexpected cache state'}
        $panel=$null
        $visible=$null
        $status='timeout'
        $result=$null
        $clock=[Diagnostics.Stopwatch]::StartNew()
        $app=[Diagnostics.Process]::Start($start)
        try {
            while($clock.ElapsedMilliseconds -lt 8000){
                if($app.HasExited){throw 'Unexpected exit'}
                $panel=[WindowProbe]::Visible($app)
                if($panel -and $null -eq $visible -and [WindowProbe]::Resident($app)){
                    $visible=[Math]::Round($clock.Elapsed.TotalMilliseconds,3)
                    [WindowProbe]::Key($app,$panel,86)
                }
                if($panel -and [WindowProbe]::SelectedResult($app,$panel)){
                    $result=[Math]::Round($clock.Elapsed.TotalMilliseconds,3)
                    $status='ok'
                    break
                }
                [Threading.Thread]::Sleep(2)
            }
            if($status -ne 'ok'){throw "No V results in $mode run $i"}
            while(!(Test-Path -LiteralPath $cache) -and $clock.ElapsedMilliseconds -lt 8000){Start-Sleep -Milliseconds 25}
        } finally {
            [pscustomobject]@{mode=$mode;pair=$i;window_ms=$visible;result_ms=$result;status=$status} |
                Export-Csv -LiteralPath $log -Append -UseQuotes AsNeeded
            if(!$app.HasExited) {
                $owned=[WindowProbe]::Visible($app)
                if($owned){[WindowProbe]::Close($app,$owned)}
                if(!$app.WaitForExit(2500)){$app.Kill();throw 'Child failed to exit normally'}
            }
            $app.Dispose()
        }
    }
}
Import-Csv -LiteralPath $log | Group-Object mode | ForEach-Object {
    $t=@($_.Group | ForEach-Object {[double]$_.result_ms} | Sort-Object)
    "$($_.Name) N=$($t.Count) P50=$($t[[Math]::Ceiling($t.Count*.5)-1]) P95=$($t[[Math]::Ceiling($t.Count*.95)-1])"
}
