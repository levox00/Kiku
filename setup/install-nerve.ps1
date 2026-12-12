#requires -Version 5.1
[CmdletBinding()]
param([string]$Python = '', [string]$Node = 'node.exe', [switch]$RuntimeOnly)
$ErrorActionPreference = 'Stop'
if (-not $Python) {
    $Python = & py.exe -3.12 -c "import sys; print(sys.executable)"
    if ($LASTEXITCODE -ne 0 -or -not $Python) { throw 'Install Python 3.12 x64 first.' }
}
Write-Host 'Kiku Nerve uses Nemotron 3.5, Qwen3 0.6B FP32 and VoxCPM2.'
Write-Host 'The runtimes are installed separately. Existing voices and model selections are preserved.'
& (Join-Path $PSScriptRoot 'install-nerve-dialog.ps1')
& (Join-Path $PSScriptRoot 'install-nemotron.ps1') -Python $Python
& (Join-Path $PSScriptRoot 'install-voxcpm2.ps1') -Python $Python
if (-not $RuntimeOnly) {
    & $Node (Join-Path $PSScriptRoot 'nerve-models.mjs') --install
    if ($LASTEXITCODE -ne 0) { throw 'Model download failed. Re-run setup/install-nerve.ps1 to resume.' }
    Write-Host 'Model files verified. Open Models in Studio to change any of the three selections.'
}
