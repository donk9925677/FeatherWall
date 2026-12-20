param(
    [ValidateSet('idle','tray','apply','video','scene','web','sleep')]
    [string[]] $Mode = @('idle','video','scene','sleep'),
    [string] $Exe = "$PSScriptRoot\..\.publish\FeatherWall-0.8.1\FeatherWall.exe",
    [switch] $TraceSamples
)
$ErrorActionPreference = 'Stop'
foreach ($case in $Mode) {
    if($case -in 'tray','apply'){
        $prior=$env:FEATHERWALL_QA
        $report=Join-Path $env:TEMP ("FeatherWall-{0}.json" -f [guid]::NewGuid().ToString('N'))
        try{
            $env:FEATHERWALL_QA=$report
            $p = Start-Process -FilePath $Exe -ArgumentList "--ui-$case" -WindowStyle Normal -PassThru
        }finally{$env:FEATHERWALL_QA=$prior}
    }else{
        $p = Start-Process -FilePath $Exe -ArgumentList "--probe-$case" -WindowStyle Hidden -PassThru
    }
    Start-Sleep -Seconds 5
    if ($p.HasExited) {
        if ($case -eq 'apply' -and (Test-Path $report)){Get-Content $report -Encoding UTF8}
        throw "Startup failed ($case) $($p.ExitCode)"
    }
    $p.Refresh()
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $initial = $p.TotalProcessorTime
    $last = $initial
    $previous = 0
    [double]$peak = 0
    for ($i=0; $i -lt 25; $i++) {
        Start-Sleep -Seconds 1
        $p.Refresh()
        if ($p.HasExited) { throw "Early exit ($case) $($p.ExitCode)" }
        $elapsed = $watch.Elapsed.TotalSeconds
        $now = $p.TotalProcessorTime
        $cpu = [double](($now-$last).TotalSeconds * 100 / ($elapsed-$previous) / [Environment]::ProcessorCount)
        $peak = [math]::Max($peak, $cpu)
        if($TraceSamples) {
            '{0,2}s  {1:F4}%  WS {2:F1} MiB  Private {3:F1} MiB  Threads {4}' -f ($i+1),$cpu,($p.WorkingSet64/1MB),($p.PrivateMemorySize64/1MB),$p.Threads.Count
        }
        $last = $now
        $previous = $elapsed
    }
    $ws = $p.WorkingSet64
    $privateBytes = $p.PrivateMemorySize64
    if (!$p.WaitForExit(45000)) { throw "Probe timeout ($case)" }
    $code = $p.ExitCode
    [pscustomobject]@{
        Mode = $case
        Seconds = [math]::Round($elapsed,2)
        TotalSeconds = [math]::Round($watch.Elapsed.TotalSeconds+5,2)
        AvgCPUPercent = [math]::Round(($now-$initial).TotalSeconds * 100 / $elapsed / [Environment]::ProcessorCount,4)
        Peak1sPercent = [math]::Round($peak,4)
        WorkingSetMiB = [math]::Round($ws/1MB,2)
        PrivateMiB = [math]::Round($privateBytes/1MB,2)
        ExitCode = $code
    } | Format-List
    if($case -eq 'apply'){
        $result=Get-Content $report -Raw -Encoding UTF8 | ConvertFrom-Json
        $result | Format-List
        if(!$result.passed){throw "Desktop apply check failed"}
    }
    if (($case -in 'idle','tray','apply' -and $code -ne 0) -or
        ($case -eq 'sleep' -and $code -ne 21) -or
        ($case -in 'video','scene','web' -and !($code -ge 10 -and $code -le 19))) {
        throw "Probe failed ($case) $code"
    }
}
