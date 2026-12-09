$ErrorActionPreference='Stop'
$fixture=Join-Path ([System.IO.Path]::GetTempPath()) ('haru-model-registry-'+[guid]::NewGuid().ToString())
$server=$null
try {
 New-Item -ItemType Directory -Force -Path $fixture,(Join-Path $fixture 'data/companion-studio'),(Join-Path $fixture 'Brain_Cascade_Starter/config'),(Join-Path $fixture 'Brain_Cascade_Starter/models/dialog') | Out-Null
 $exe=Join-Path $fixture 'llama-server.exe'
 Add-Type -TypeDefinition 'using System; using System.Threading; public static class TestServer { public static void Main(string[] args) { Thread.Sleep(120000); } }' -OutputAssembly $exe -OutputType ConsoleApplication
 $model=Join-Path $fixture 'Brain_Cascade_Starter/models/dialog/test.gguf'
 [IO.File]::WriteAllText($model,'fixture')
 @{dialog=@{model='dialog/test.gguf';port=8081};brain=@{model='brain/test.gguf';port=8082}} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $fixture 'Brain_Cascade_Starter/config/default.json')
 $server=Start-Process -FilePath $exe -ArgumentList "-m `"$model`" --port 8081" -PassThru -WindowStyle Hidden
 $entry=@{role='dialog';pid=$server.Id;startTicks='1';exe=$exe;model=$model;port=8081}
 $registry=Join-Path $fixture 'data/companion-studio/cascade-llama-processes.json'
 @{version=1;owner='test';processes=@($entry)} | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $registry
 $bad=& powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot '../setup/unload-cascade-models.ps1') -ProjectRoot $fixture | ConvertFrom-Json
 if (-not (Get-Process -Id $server.Id -ErrorAction SilentlyContinue) -or $bad.warnings.Count -lt 1) {throw 'Identity mismatch did not preserve the test process.'}
 $entry.startTicks=$server.StartTime.ToUniversalTime().Ticks.ToString()
 @{version=1;owner='test';processes=@($entry)} | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $registry
 $good=& powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot '../setup/unload-cascade-models.ps1') -ProjectRoot $fixture | ConvertFrom-Json
 if ((Get-Process -Id $server.Id -ErrorAction SilentlyContinue) -or $good.unloaded -notcontains 'dialog') {throw "Verified test process did not stop: $($good | ConvertTo-Json -Compress)"}
 Write-Output 'Registry identity test passed: mismatched start time preserved the process; matching identity stopped it.'
} finally {
 if ($server -and (Get-Process -Id $server.Id -ErrorAction SilentlyContinue)) {Stop-Process -Id $server.Id -Force}
 $resolved=[IO.Path]::GetFullPath($fixture);$safe=[IO.Path]::GetFullPath([IO.Path]::GetTempPath());if($resolved.StartsWith($safe,[StringComparison]::OrdinalIgnoreCase) -and (Test-Path -LiteralPath $resolved)){Remove-Item -LiteralPath $resolved -Recurse -Force}
}
