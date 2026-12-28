#requires -Version 7.0
# Measure query painting in an isolated process. For activation use Test-Foreground.ps1.
param([string]$Exe = "$PSScriptRoot/../target/release/iGo.exe",
      [ValidateRange(1,500)][int]$Rounds=100,
      [ValidateRange(0,3600)][int]$IdleSeconds=0,
      [switch]$Minimal,[switch]$DisableFiles)
$ErrorActionPreference='Stop'
if (-not $IsWindows -or ![Environment]::Is64BitProcess) {throw 'Windows x64 required'}
if (!('WindowProbe' -as [type])) { Add-Type -Path "$PSScriptRoot/WindowProbe.cs" }
if ([WindowProbe]::Busy()) {throw 'Close the existing instance first'}
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class SamplePixel {
    [StructLayout(LayoutKind.Sequential)] struct FocusInfo {
        public int Size, Flags;
        public IntPtr Active, Focus, Capture, Menu, Sizing, Caret;
        public int L, T, R, B;
    }
    [DllImport("user32")] static extern IntPtr GetDC(IntPtr w);
    [DllImport("user32")] static extern int ReleaseDC(IntPtr w, IntPtr dc);
    [DllImport("user32")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32")] public static extern uint GetGuiResources(IntPtr process, uint flags);
    [StructLayout(LayoutKind.Sequential)] struct Perf {
        public int size;
        public UIntPtr used, limit, peak, physical, available, cache, kernel, paged, nonpaged, pageSize;
        public uint handles, processes, threads;
    }
    [DllImport("psapi")] static extern bool GetPerformanceInfo(out Perf p, int bytes);
    public static double AvailableCommit() {
        if (!GetPerformanceInfo(out var p,Marshal.SizeOf<Perf>())) return -1;
        return Math.Round(((double)p.limit.ToUInt64()-p.used.ToUInt64())*p.pageSize.ToUInt64()/1048576,1);
    }
    [DllImport("user32")] static extern bool GetGUIThreadInfo(uint id,ref FocusInfo f);
    [DllImport("gdi32")] static extern int GetPixel(IntPtr dc,int x,int y);
    [DllImport("winmm")] public static extern uint timeBeginPeriod(uint n);
    [DllImport("winmm")] public static extern uint timeEndPeriod(uint n);
    public static int Read(IntPtr w,int x,int y) {
        var dc=GetDC(w);
        if(dc==IntPtr.Zero)return -1;
        try {return GetPixel(dc,x,y);} finally {ReleaseDC(w,dc);}
    }
    public static bool Focused(IntPtr w) {
        var f=new FocusInfo { Size=Marshal.SizeOf<FocusInfo>() };
        return GetForegroundWindow()==w && GetGUIThreadInfo(0,ref f) && f.Active==w && f.Focus==w;
    }
}
'@
$dir=[IO.Path]::GetFullPath("$PSScriptRoot/../../.tmp")
[void][IO.Directory]::CreateDirectory($dir)
if ([IO.File]::GetAttributes($dir) -band [IO.FileAttributes]::ReparsePoint) {throw 'Linked workspace'}
$run=Join-Path $dir ('measure-windows-'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($run)
Write-Output $run
$start=[Diagnostics.ProcessStartInfo]::new((Resolve-Path -LiteralPath $Exe).Path)
$start.UseShellExecute=$false
$start.CreateNoWindow=$true
$start.RedirectStandardError=$true
$start.Environment['LOCALAPPDATA']=$run
$start.WorkingDirectory=$run
if($Minimal -or $DisableFiles){
    # Only this fresh profile changes. Use the same literal V query in both runs.
    $store=Join-Path $run 'iGo/rewrite'
    [void][IO.Directory]::CreateDirectory($store)
    $data=@{}
    if($Minimal){
        $data.icons=$false
        $data.search=@{pinyin=$false;prefer_recent=$false;prefer_favorites=$false}
    }
    if($DisableFiles){$data.files=@{enabled=$false}}
    [IO.File]::WriteAllText((Join-Path $store 'settings.json'),
        (@{version=1;data=$data}|ConvertTo-Json -Depth 4 -Compress))
}
$clock=[Diagnostics.Stopwatch]::new()
$samples=[Collections.Generic.List[object]]::new()
function Wait-Frame([string]$State) {
    $clock.Restart()
    do {
        if($process.HasExited) {throw 'Unexpected early exit'}
        $panel=[WindowProbe]::Visible($process)
        if($State -eq 'hidden' -and !$panel) {return}
        if($panel) {
            if($State -eq 'home' -and [WindowProbe]::Matches($process,$panel,'home')) {return $panel}
            if($State -eq 'results' -and [WindowProbe]::SelectedResult($process,$panel)) {return $panel}
        }
        [Threading.Thread]::Sleep(1)
    } while ($clock.ElapsedMilliseconds -lt 3000)
    if ($panel) {
        $colors=13,30,89 | Where-Object { $panel.Px($_) -lt $panel.Height } | ForEach-Object { [SamplePixel]::Read($panel.Handle,$panel.Px(55),$panel.Px($_)).ToString('x') }
        throw "Timeout waiting for $State. Panel $($panel.Width) / $($panel.Height), colors $colors, round $n"
    }
    throw "Timeout waiting for $State, no visible panel, round $n"
}
function Save-Memory([string]$Stage) {
    $process.Refresh()
    [pscustomobject]@{
        stage=$Stage
        private_mib=[Math]::Round([WindowProbe]::PrivateWorkingSet($process)/1MB,3)
        commit_mib=[Math]::Round($process.PrivateMemorySize64/1MB,3)
        total_mib=[Math]::Round($process.WorkingSet64/1MB,3)
        cpu_ms=$process.TotalProcessorTime.TotalMilliseconds
        handles=$process.HandleCount
    } |Export-Csv -LiteralPath "$run/memory.csv" -Append -UseQuotes AsNeeded
}
$process=[Diagnostics.Process]::Start($start)
$stderr=$process.StandardError.ReadToEndAsync()
try {
    # These are warm queries. Avoid sampling the client's DC while Winit
    # is still creating its first software surface.
    Start-Sleep -Milliseconds 420
    $panel=Wait-Frame home
    Start-Sleep -Milliseconds 600
    Save-Memory home
    if (![WindowProbe]::Resident($process)) {throw 'Unexpected resident'}
    [void][SamplePixel]::timeBeginPeriod(1)
    try {
        $time=[Diagnostics.Stopwatch]::new()
        for($n=1;$n -le $Rounds;$n++) {
            $focus=[SamplePixel]::Focused($panel.Handle)
            $gdi=[SamplePixel]::GetGuiResources($process.Handle,0)
            $available=[SamplePixel]::AvailableCommit()
            [Threading.Thread]::Sleep(21)
            $time.Restart()
            [WindowProbe]::Key($process,$panel,86)
            $panel=Wait-Frame results
            $result=$time.Elapsed.TotalMilliseconds
            $samples.Add([pscustomobject]@{
                round=$n;focused=$focus;result_ms=[math]::Round($result,3)
                gdi=$gdi;available_commit_mib=$available
            })
            [WindowProbe]::Key($process,$panel,8)
            $panel=Wait-Frame home
        }
    } finally {[void][SamplePixel]::timeEndPeriod(1)}
    $ms=@($samples.result_ms | Sort-Object)
    "result_ms P50=$($ms[[math]::Ceiling($Rounds*0.50)-1]) P95=$($ms[[math]::Ceiling($Rounds*0.95)-1])"
    "Foreground $(@($samples | Where-Object focused).Count) / $Rounds"
    Save-Memory used
    if(Test-Path -LiteralPath (Join-Path $run 'iGo/rewrite/cache/files.bin')){
        throw 'Unexpected file index in application-only measurements'
    }
    if($IdleSeconds){
        [WindowProbe]::Key($process,$panel,27)
        Wait-Frame hidden
        Save-Memory hidden
        $timer=[Diagnostics.Stopwatch]::StartNew()
        foreach($s in 10,60,300,$IdleSeconds|Sort-Object -Unique|Where-Object {$_ -le $IdleSeconds}){
            Start-Sleep -Milliseconds ([Math]::Max(0L,1000L*$s-$timer.ElapsedMilliseconds))
            if($process.HasExited -or [WindowProbe]::Visible($process)) { throw 'Idle interrupted' }
            Save-Memory "hidden-$s"
        }
        [WindowProbe]::Wake($process)
        Start-Sleep -Milliseconds 500
    }
} finally {
    $samples | Export-Csv -LiteralPath "$run/frames.csv" -UseQuotes AsNeeded
    if(!$process.HasExited) {
        if(![WindowProbe]::Visible($process) -and [WindowProbe]::Resident($process)){
            [WindowProbe]::Wake($process)
            Start-Sleep -Milliseconds 500
        }
        $owned=[WindowProbe]::Visible($process)
        if($owned){[WindowProbe]::Close($process,$owned)}
        if(!$process.WaitForExit(4000)){$process.Kill();throw 'Test instance did not stop normally'}
    }
    # Keep only diagnostic categories. Raw stderr can contain personal paths.
    $exit=$process.ExitCode
    $diagnostics=if ($stderr.Wait(1000)) { $stderr.Result } else { $null }
    [pscustomobject]@{
        exit_code=$exit
        frames=$samples.Count
        available_commit_mib=[SamplePixel]::AvailableCommit()
        bitmap_assertion=if ($null -ne $diagnostics) {
            $diagnostics.Contains('!bitmap.is_null()') -and $diagnostics.Contains('softbuffer')
        }
    } | Export-Csv -LiteralPath "$run/exit.csv" -UseQuotes AsNeeded
    $process.Dispose()
    if($exit -ne 0){throw "Unexpected process exit $exit. Check exit.csv and frames.csv."}
}
