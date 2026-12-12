<#
.SYNOPSIS
  RAM of a running app and all its WebView2 child processes, grouped by WebView2 profile.
.DESCRIPTION
  Reads local process info only (Win32_Process + Get-Process); nothing is written or sent.
  Private bytes = what Task Manager calls "Memory (private working set)" roughly; it is the
  number that grows when the app leaks or a second WebView2 instance is started.
.EXAMPLE
  powershell -ExecutionPolicy Bypass -File scripts\measure-ram.ps1 -Name kopuz
  powershell -ExecutionPolicy Bypass -File scripts\measure-ram.ps1 -Name blitz-probe -Json
#>
param(
    [Parameter(Mandatory = $true)][string]$Name,
    [switch]$Json
)

$all = Get-CimInstance Win32_Process
$byParent = @{}
foreach ($p in $all) {
    if (-not $byParent.ContainsKey($p.ParentProcessId)) { $byParent[$p.ParentProcessId] = @() }
    $byParent[$p.ParentProcessId] += $p
}

$roots = $all | Where-Object { $_.Name -ieq "$Name.exe" }
if (-not $roots) { Write-Error "no running process named $Name.exe"; exit 1 }

$rows = @()
$queue = New-Object System.Collections.Queue
foreach ($r in $roots) { $queue.Enqueue($r) }
while ($queue.Count -gt 0) {
    $p = $queue.Dequeue()
    $proc = Get-Process -Id $p.ProcessId -ErrorAction SilentlyContinue
    if ($proc) {
        $cmd = [string]$p.CommandLine
        $type = if ($cmd -match '--type=([\w-]+)') { $matches[1] } elseif ($p.Name -ieq 'msedgewebview2.exe') { 'browser' } else { 'app' }
        $udf = if ($cmd -match '--user-data-dir="?([^"]+?)"?(\s--|$)') { Split-Path (Split-Path $matches[1] -Parent) -Leaf } else { '-' }
        $rows += [pscustomobject]@{
            Pid = $p.ProcessId; Name = $p.Name; Type = $type; Profile = $udf
            PrivateMB = [math]::Round($proc.PrivateMemorySize64 / 1MB, 1)
            WorkingSetMB = [math]::Round($proc.WorkingSet64 / 1MB, 1)
        }
    }
    if ($byParent.ContainsKey($p.ProcessId)) { foreach ($c in $byParent[$p.ProcessId]) { $queue.Enqueue($c) } }
}

$groups = $rows | Group-Object Profile | ForEach-Object {
    [pscustomobject]@{
        Profile = $_.Name; Processes = $_.Count
        PrivateMB = [math]::Round(($_.Group | Measure-Object PrivateMB -Sum).Sum, 1)
    }
}
$total = [math]::Round(($rows | Measure-Object PrivateMB -Sum).Sum, 1)

if ($Json) {
    [pscustomobject]@{ name = $Name; total_private_mb = $total; processes = $rows.Count; profiles = $groups; detail = $rows } |
        ConvertTo-Json -Depth 4
} else {
    $rows | Sort-Object Profile, Type | Format-Table -AutoSize | Out-String -Width 200
    $groups | Format-Table -AutoSize | Out-String -Width 200
    "TOTAL private: $total MB in $($rows.Count) processes"
}
