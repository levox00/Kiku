param([Parameter(Mandatory=$true)][string]$LlamaServer, [switch]$CpuDialog)
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$cfg = Get-Content (Join-Path $root 'config/default.json') -Raw | ConvertFrom-Json
$exe = (Get-Item $LlamaServer).FullName
$dialog = Join-Path (Join-Path $root 'models') $cfg.dialog.model
$brain = Join-Path (Join-Path $root 'models') $cfg.brain.model
if (!(Test-Path $dialog) -or !(Test-Path $brain)) { throw 'Run Setup-Models.cmd first.' }
$helpText = & $exe --help | Out-String
foreach ($flag in @('--reasoning','--host','--gpu-layers','--parallel')) { if (!$helpText.Contains($flag)) { throw "llama-server lacks $flag; update the runtime." } }
$procs = @()
$registry = Join-Path (Split-Path -Parent $root) 'data/companion-studio/cascade-llama-processes.json'
$registryId = [guid]::NewGuid().ToString()
$records = [System.Collections.Generic.List[object]]::new()
function Save-ModelRegistry {
    $dir = Split-Path -Parent $registry
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $body = @{ version = 1; owner = $registryId; processes = @($records.ToArray()) } | ConvertTo-Json -Depth 5
    $tmp = "$registry.$registryId.tmp"
    [System.IO.File]::WriteAllText($tmp, $body, [System.Text.UTF8Encoding]::new($false))
    Move-Item -LiteralPath $tmp -Destination $registry -Force
}
function Add-ModelProcess($process, $role, $model, $port) {
    $records.Add(@{ role = $role; pid = $process.Id; startTicks = $process.StartTime.ToUniversalTime().Ticks.ToString(); exe = $exe; model = $model; port = [int]$port })
    Save-ModelRegistry
}
try {
    $layers = if ($CpuDialog) { 0 } else { $cfg.dialog.gpu_layers }
    foreach ($port in @($cfg.dialog.port,$cfg.brain.port)) { if (Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue) { throw "Port $port already occupied." } }
    if (Test-Path -LiteralPath $registry) {
        $previous = Get-Content -LiteralPath $registry -Raw | ConvertFrom-Json
        foreach ($entry in $previous.processes) {
            $existing = Get-Process -Id ([int]$entry.pid) -ErrorAction SilentlyContinue
            if ($existing -and $existing.StartTime.ToUniversalTime().Ticks.ToString() -eq $entry.startTicks) { throw 'A previously registered model server is still running.' }
        }
    }
    $procs += Start-Process -FilePath $exe -ArgumentList "-m `"$dialog`" --host 127.0.0.1 --port $($cfg.dialog.port) -c $($cfg.dialog.context) --gpu-layers $layers --parallel 1 --reasoning off" -PassThru -NoNewWindow
    Add-ModelProcess $procs[-1] 'dialog' $dialog $cfg.dialog.port
    $procs += Start-Process -FilePath $exe -ArgumentList "-m `"$brain`" --host 127.0.0.1 --port $($cfg.brain.port) -c $($cfg.brain.context) --gpu-layers 0 --threads $($cfg.brain.threads) --parallel 1 --reasoning off" -PassThru -NoNewWindow
    Add-ModelProcess $procs[-1] 'brain' $brain $cfg.brain.port
    foreach ($port in @($cfg.dialog.port,$cfg.brain.port)) {
        $ready = $false
        for ($i=0;$i -lt 120;$i++) { try { $h=Invoke-WebRequest -UseBasicParsing -Uri "http://127.0.0.1:$port/health" -TimeoutSec 2; if ($h.StatusCode -eq 200) {$ready=$true;break} } catch {}; if ($procs | Where-Object HasExited) {throw 'Model process exited'}; Start-Sleep -Seconds 1 }
        if (!$ready) { throw "Model health timeout at $port" }
    }
    Write-Host 'Both local LLM endpoints are ready. Audio runtime is provided by the host app. Press Enter to stop.'
    [void](Read-Host)
} finally {
    foreach ($p in $procs) { if (!$p.HasExited) { Stop-Process -Id $p.Id } }
    if (Test-Path -LiteralPath $registry) {
        try { $saved = Get-Content -LiteralPath $registry -Raw | ConvertFrom-Json; if ($saved.owner -eq $registryId) { Remove-Item -LiteralPath $registry -Force } } catch {}
    }
}
