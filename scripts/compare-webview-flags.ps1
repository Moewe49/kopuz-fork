<#
.SYNOPSIS
  A/B of WebView2 browser flags on the real app: starts it once per flag set (via
  WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS), lets it settle, then reports RAM and CPU of the whole
  process tree, visible and minimized. Local only; nothing is written except to stdout.
.EXAMPLE
  powershell -ExecutionPolicy Bypass -File scripts\compare-webview-flags.ps1 -Exe target\release\kopuz.exe
#>
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [int]$SettleSeconds = 75,
    [int]$SampleSeconds = 20
)
$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path $Exe).Path
$name = [IO.Path]::GetFileNameWithoutExtension($Exe)
Add-Type @"
using System; using System.Runtime.InteropServices;
public class FlagWin { [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c); }
"@

$variants = [ordered]@{
    'baseline'            = ''
    'renderer-limit-1'    = '--renderer-process-limit=1'
    'disable-gpu'         = '--disable-gpu'
    'disable-gpu-compos'  = '--disable-gpu-compositing'
    'limit+no-spare'      = '--renderer-process-limit=1 --disable-features=SpareRendererForSitePerProcess'
}

function Get-Tree([int]$root) {
    $all = Get-CimInstance Win32_Process
    $ids = New-Object System.Collections.Generic.List[int]; $ids.Add($root)
    for ($i = 0; $i -lt $ids.Count; $i++) {
        foreach ($c in ($all | Where-Object { $_.ParentProcessId -eq $ids[$i] })) { $ids.Add([int]$c.ProcessId) }
    }
    $ids | ForEach-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue }
}
function Measure-Tree([int]$root, [int]$seconds) {
    $t0 = ((Get-Tree $root) | ForEach-Object { $_.TotalProcessorTime.TotalSeconds } | Measure-Object -Sum).Sum
    Start-Sleep $seconds
    $procs = Get-Tree $root
    $t1 = ($procs | ForEach-Object { $_.TotalProcessorTime.TotalSeconds } | Measure-Object -Sum).Sum
    [pscustomobject]@{
        Procs     = $procs.Count
        PrivateMB = [math]::Round(($procs | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB)
        WsMB      = [math]::Round(($procs | Measure-Object WorkingSet64 -Sum).Sum / 1MB)
        CpuPct    = [math]::Round(($t1 - $t0) / $seconds * 100, 1)
    }
}

$rows = @()
foreach ($v in $variants.GetEnumerator()) {
    Get-Process $name -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep 3
    if ($v.Value) { $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = $v.Value } else { Remove-Item Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS -ErrorAction SilentlyContinue }
    $p = Start-Process $Exe -PassThru
    Start-Sleep $SettleSeconds
    $browser = Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id) and Name='msedgewebview2.exe'" | Select-Object -First 1
    $applied = if (-not $v.Value) { 'n/a' } elseif (($v.Value -split ' ') | Where-Object { $browser.CommandLine -notlike "*$_*" }) { 'NO' } else { 'yes' }
    $vis = Measure-Tree $p.Id $SampleSeconds
    $p.Refresh(); [FlagWin]::ShowWindow($p.MainWindowHandle, 6) | Out-Null
    Start-Sleep 15
    $min = Measure-Tree $p.Id $SampleSeconds
    [FlagWin]::ShowWindow($p.MainWindowHandle, 9) | Out-Null
    $rows += [pscustomobject]@{
        Variant = $v.Key; Applied = $applied; Procs = $vis.Procs
        VisPrivMB = $vis.PrivateMB; VisWsMB = $vis.WsMB; VisCpu = $vis.CpuPct
        MinPrivMB = $min.PrivateMB; MinWsMB = $min.WsMB; MinCpu = $min.CpuPct
    }
    $rows[-1] | Format-Table -AutoSize | Out-String -Width 200
}
Remove-Item Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS -ErrorAction SilentlyContinue
"===== SUMMARY"
$rows | Format-Table -AutoSize | Out-String -Width 200
