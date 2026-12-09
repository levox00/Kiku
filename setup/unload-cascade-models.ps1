param([Parameter(Mandatory=$true)][string]$ProjectRoot)
$ErrorActionPreference = 'Stop'
$registry = Join-Path $ProjectRoot 'data/companion-studio/cascade-llama-processes.json'
$result = @{ unloaded = @(); warnings = @() }
if (Test-Path -LiteralPath $registry) {
    try { $saved = Get-Content -LiteralPath $registry -Raw | ConvertFrom-Json } catch { $saved = $null; $result.warnings += 'Could not read the model process registry.' }
    if ($saved -and $saved.version -eq 1) {
        $starter = Join-Path $ProjectRoot 'Brain_Cascade_Starter'
        $cfg = Get-Content -LiteralPath (Join-Path $starter 'config/default.json') -Raw | ConvertFrom-Json
        foreach ($entry in $saved.processes) {
            $role = [string]$entry.role
            if ($role -notin @('dialog','brain')) { $result.warnings += 'Unknown registered model; left untouched.'; continue }
            $spec = $cfg.$role
            $expectedModel = [IO.Path]::GetFullPath((Join-Path (Join-Path $starter 'models') $spec.model))
            $expectedPort = [int]$spec.port
            $pidValue = [int]$entry.pid
            if ($pidValue -le 0 -or [string]$entry.model -ine $expectedModel -or [int]$entry.port -ne $expectedPort -or [IO.Path]::GetFileName([string]$entry.exe) -ine 'llama-server.exe') { $result.warnings += "$role model registration is invalid; left untouched."; continue }
            $proc = Get-Process -Id $pidValue -ErrorAction SilentlyContinue
            if (!$proc) { continue }
            try {
                $info = Get-CimInstance Win32_Process -Filter "ProcessId=$pidValue"
                $modelMatch = [regex]::Match([string]$info.CommandLine, '(?:^|\s)(?:-m|--model)(?:\s+|=)(?:"([^"]+)"|(\S+))')
                $portMatch = [regex]::Match([string]$info.CommandLine, '(?:^|\s)--port(?:\s+|=)(\d+)(?:\s|$)')
                $actualModel = if ($modelMatch.Groups[1].Success) { $modelMatch.Groups[1].Value } else { $modelMatch.Groups[2].Value }
                $valid = $proc.StartTime.ToUniversalTime().Ticks.ToString() -eq [string]$entry.startTicks -and [string]$info.ExecutablePath -ieq [string]$entry.exe -and $modelMatch.Success -and [IO.Path]::GetFullPath($actualModel) -ieq $expectedModel -and $portMatch.Success -and [int]$portMatch.Groups[1].Value -eq $expectedPort
                if (!$valid) { $result.warnings += "$role process identity changed; left untouched."; continue }
                Stop-Process -Id $pidValue -ErrorAction Stop
                try { Wait-Process -Id $pidValue -Timeout 5 -ErrorAction Stop } catch { if (Get-Process -Id $pidValue -ErrorAction SilentlyContinue) { throw } }
                $result.unloaded += $role
            } catch { $result.warnings += "Could not unload the registered $role model: $($_.Exception.Message)" }
        }
    } elseif ($saved) { $result.warnings += 'Unknown model registry version; left untouched.' }
}
$result | ConvertTo-Json -Compress -Depth 5
