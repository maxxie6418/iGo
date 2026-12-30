#requires -Version 7.0
# Run exactly one ordinary-user benchmark at a time. Outputs aggregate metrics only.
[CmdletBinding()]
param(
    [ValidateSet('Fixture','Scan','Idle')][string]$Mode='Fixture',
    [ValidateRange(1,10)][int]$Runs=1
)
$ErrorActionPreference='Stop'
if (!$IsWindows) { throw 'Windows process counters required' }
if ($env:IGO_BUNDLED_INDEXER) { throw 'Use a regular build without IGO_BUNDLED_INDEXER' }
$manifest=[IO.Path]::GetFullPath("$PSScriptRoot/../Cargo.toml")
$build=cargo test --manifest-path $manifest --locked --release -p igo-desktop --bin iGo --no-run --message-format=json
if ($LASTEXITCODE) { throw 'Test build failed' }
$exe=$build | ForEach-Object { $_ | ConvertFrom-Json } |
    Where-Object { $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'iGo' -and $_.profile.test } |
    Select-Object -ExpandProperty executable -Last 1
if (!$exe) { throw 'Missing iGo test executable' }
$test=@{Fixture='local_index_latency';Scan='full_local_latency';Idle='full_worker_idle'}[$Mode]
Get-FileHash -LiteralPath $exe | Select-Object -ExpandProperty Hash
for($run=1;$run -le $Runs;$run++) {
    $start=[Diagnostics.ProcessStartInfo]::new($exe)
    $start.UseShellExecute=$false
    $start.CreateNoWindow=$true
    $start.RedirectStandardOutput=$true
    $start.Environment['IGO_RUN_FULL_PROBE']='1'
    foreach($arg in @("files::measure::$test",'--exact','--ignored','--nocapture')) {
        $start.ArgumentList.Add($arg)
    }
    $p=[Diagnostics.Process]::Start($start)
    try {
        $passed=$false
        $lines=@()
        $peakPrivate=0
        $peakWorking=0
        $idle=$null
        $read=$p.StandardOutput.ReadLineAsync()
        while ($true) {
            if ($read.Wait(500)) {
                $line=$read.Result
                if ($null -eq $line) { break }
                $line
                if ($line -like 'test result: ok. 1 passed;*') { $passed=$true }
                if ($line -like 'idle_start *') { $idle=[Diagnostics.Stopwatch]::StartNew() }
                if ($line -like 'idle_end *') { $idle=$null }
                $read=$p.StandardOutput.ReadLineAsync()
            }
            $p.Refresh()
            if ($p.HasExited) { continue }
            $peakPrivate=[Math]::Max([long]$peakPrivate,$p.PrivateMemorySize64)
            $peakWorking=[Math]::Max([long]$peakWorking,$p.PeakWorkingSet64)
            if ($idle) {
                $lines += [pscustomobject]@{Sec=$idle.Elapsed.TotalSeconds;Cpu=$p.TotalProcessorTime.TotalSeconds
                    WorkingMiB=$p.WorkingSet64/1MB;PrivateMiB=$p.PrivateMemorySize64/1MB}
            }
        }
        $p.WaitForExit()
        if ($p.ExitCode) { throw "Benchmark exited with code $($p.ExitCode)" }
        if (!$passed) { throw 'Expected one passing benchmark' }
        "run=$run peak_working_mib=$($peakWorking/1MB) sampled_peak_private_mib=$($peakPrivate/1MB)"
        if ($Mode -eq 'Idle') {
            if ($lines.Count -lt 2) { throw 'Missing idle samples' }
            $seconds=$lines[-1].Sec-$lines[0].Sec
            $cpu=100*($lines[-1].Cpu-$lines[0].Cpu)/$seconds/[Environment]::ProcessorCount
            "sampled_seconds=$seconds cpu_percent=$cpu"
            $lines | Measure-Object WorkingMiB,PrivateMiB -Average -Maximum
        }
    } finally {
        $p.Dispose()
    }
}
