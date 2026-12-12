# Runs each probe variant idle and with PROBE_ANIM, reports private RAM and CPU of the whole process tree.
$d = $PSScriptRoot
function Get-Tree([int]$root) {
    $all = Get-CimInstance Win32_Process
    $ids = New-Object System.Collections.Generic.List[int]; $ids.Add($root)
    for ($i = 0; $i -lt $ids.Count; $i++) {
        foreach ($c in ($all | Where-Object { $_.ParentProcessId -eq $ids[$i] })) { $ids.Add([int]$c.ProcessId) }
    }
    $ids | ForEach-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue }
}
$cases = @(
    @{n = 'webview'; e = "$d\blitz-probe\probe-webview.exe"; b = $null },
    @{n = 'blitz08-gpu-dx12'; e = "$d\blitz-probe-08\probe08-gpu.exe"; b = 'dx12' },
    @{n = 'blitz08-cpu'; e = "$d\blitz-probe-08\probe08-cpu.exe"; b = $null })
foreach ($anim in @($false, $true)) {
    if ($anim) { $env:PROBE_ANIM = '1' } else { Remove-Item Env:PROBE_ANIM -ErrorAction SilentlyContinue }
    foreach ($c in $cases) {
        if ($c.b) { $env:WGPU_BACKEND = $c.b } else { Remove-Item Env:WGPU_BACKEND -ErrorAction SilentlyContinue }
        $p = Start-Process $c.e -PassThru; Start-Sleep 6
        $t0 = ((Get-Tree $p.Id) | ForEach-Object { $_.TotalProcessorTime.TotalSeconds } | Measure-Object -Sum).Sum
        Start-Sleep 10
        $procs = Get-Tree $p.Id
        $t1 = ($procs | ForEach-Object { $_.TotalProcessorTime.TotalSeconds } | Measure-Object -Sum).Sum
        $mem = ($procs | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB
        "{0,-18} anim={1,-5} procs={2} private={3,6:N0} MB  cpu={4,5:N1}% of one core" -f $c.n, $anim, $procs.Count, $mem, (($t1 - $t0) / 10 * 100)
        Stop-Process -Id $p.Id -Force; Start-Sleep 2
    }
}
Remove-Item Env:PROBE_ANIM, Env:WGPU_BACKEND -ErrorAction SilentlyContinue
