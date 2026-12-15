# Reuse Studio's pinned local ASR environment. No model code or weights are installed here.
param([string]$Python, [switch]$CpuOnly)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$runtime = Join-Path $root '.venv-nemotron\Scripts\python.exe'
& (Join-Path $PSScriptRoot 'install-nemotron.ps1') -Python $Python -CpuOnly:$CpuOnly
if ($LASTEXITCODE) { throw 'Shared ASR runtime installation failed.' }
& $runtime -I -B -X utf8 (Join-Path $PSScriptRoot 'parakeet_asr.py') --check
if ($LASTEXITCODE) { throw 'Parakeet ASR runtime check failed.' }
Write-Host 'Parakeet is ready. Download a model in Models > Speech recognition.'
