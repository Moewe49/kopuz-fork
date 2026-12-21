param([int]$RootPid,[int]$Seconds=60,[string]$Label='')
function Tree($root){ $all=Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId,Name; $ids=@($root); $i=0
  while($i -lt $ids.Count){ foreach($p in $all){ if($p.ParentProcessId -eq $ids[$i] -and $ids -notcontains $p.ProcessId){$ids+=$p.ProcessId} }; $i++ }; $ids }
function Snap($ids){ $r=@{cpu=@{};}
  foreach($id in $ids){ $p=Get-Process -Id $id -ErrorAction SilentlyContinue; if($p){ $r.cpu[$id]=$p.TotalProcessorTime.TotalMilliseconds } }
  $r.cs=0; Get-CimInstance Win32_PerfRawData_PerfProc_Thread -Filter "IDProcess=$($ids[0])" | ForEach-Object { $r.cs+=[double]$_.ContextSwitchesPersec }
  $r.io=(Get-CimInstance Win32_Process -Filter "ProcessId=$($ids[0])").WriteTransferCount
  $a=Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter "Name='audiodg'"; $r.audiodg=[double]$a.PercentProcessorTime/1e4
  $r.t=[DateTime]::UtcNow; $r }
$ids=@(Tree $RootPid); $a=Snap $ids; Start-Sleep $Seconds; $b=Snap $ids
$dt=($b.t-$a.t).TotalSeconds; $app=($b.cpu[$RootPid]-$a.cpu[$RootPid]); $wv=0
foreach($k in $b.cpu.Keys){ if($k -ne $RootPid -and $a.cpu.ContainsKey($k)){ $wv+=$b.cpu[$k]-$a.cpu[$k] } }
$priv=0;$ws=0; foreach($id in $ids){ $p=Get-Process -Id $id -ErrorAction SilentlyContinue; if($p){$priv+=$p.PrivateMemorySize64;$ws+=$p.WorkingSet64} }
$root=Get-Process -Id $RootPid
$c=[Globalization.CultureInfo]::InvariantCulture
[string]::Format($c,"{0}: {1:f0}s | app {2:f2} ms/s | webview {3:f2} ms/s | audiodg {4:f2} ms/s | app ctxsw {5:f0}/s | app writes {6:f1} KB/min | app priv {7:f1} MB ws {8:f1} thr {9} | tree priv {10:f0} MB ws {11:f0} MB procs {12}",$Label,$dt,($app/$dt),($wv/$dt),(($b.audiodg-$a.audiodg)/$dt),(($b.cs-$a.cs)/$dt),(($b.io-$a.io)/1KB/$dt*60),($root.PrivateMemorySize64/1MB),($root.WorkingSet64/1MB),$root.Threads.Count,($priv/1MB),($ws/1MB),$ids.Count)
