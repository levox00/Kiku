# Windows runtime for Kiku's local, non-GGUF Nemotron ASR. Weights are a separate download.
param(
    [string]$Python,
    [switch]$CpuOnly
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$venv = Join-Path $root '.venv-nemotron'
$runtime = Join-Path $venv 'Scripts\python.exe'
$marker = Join-Path $venv 'kiku-runtime.txt'
$worker = Join-Path $PSScriptRoot 'nemotron_asr.py'
if (!(Test-Path -LiteralPath $runtime -PathType Leaf)) {
    if ($Python) {
        & $Python -I -m venv $venv
    } else {
        & py -3.12 -I -m venv $venv
    }
    if ($LASTEXITCODE -ne 0) { throw 'Create the Nemotron environment with Python 3.12 using -Python.' }
}
& $runtime -I -c 'import sys, pathlib; sys.exit(0 if sys.version_info[:2] == (3,12) and sys.maxsize > 2**32 and sys.prefix != sys.base_prefix and pathlib.Path(sys.prefix).resolve() == pathlib.Path(sys.argv[1]).resolve() else 1)' $venv
if ($LASTEXITCODE -ne 0) { throw 'Nemotron requires an isolated Python 3.12 x64 environment in .venv-nemotron.' }
$flavor = if ($CpuOnly) { 'cpu' } else { 'cu128' }
$torchPackage = "torch==2.11.0+$flavor"
$dependencies = @(
    'transformers==5.13.0', 'huggingface-hub==1.33.0', 'tokenizers==0.22.2', 'safetensors==0.8.0',
    'librosa==1.0.1', 'numba==0.68.1', 'soundfile==0.14.0', 'numpy==2.5.5', 'scipy==1.18.1'
)
$probe = @'
from importlib.metadata import version
import sys
try:
    for spec in sys.argv[1:]:
        name, expected = spec.split("==")
        if version(name) != expected:
            sys.exit(1)
except Exception:
    sys.exit(1)
'@
if (Test-Path -LiteralPath $marker -PathType Leaf) { Remove-Item -LiteralPath $marker }
& $runtime -I -c $probe $torchPackage @dependencies
if ($LASTEXITCODE -ne 0) {
    & $runtime -I -m pip --isolated install --only-binary=:all: --index-url "https://download.pytorch.org/whl/$flavor" $torchPackage
    if ($LASTEXITCODE -ne 0) { throw 'Could not install PyTorch for Nemotron ASR.' }
    & $runtime -I -m pip --isolated install --only-binary=:all: @dependencies
    if ($LASTEXITCODE -ne 0) { throw 'Could not install Nemotron ASR dependencies.' }
}
& $runtime -I -m pip --isolated check
if ($LASTEXITCODE -ne 0) { throw 'Nemotron ASR dependency verification failed.' }
& $runtime -I -B -X utf8 $worker --check
if ($LASTEXITCODE -ne 0) { throw 'Nemotron ASR runtime check failed.' }
Set-Content -LiteralPath $marker -Value 'nemotron-1' -Encoding Ascii
Write-Host "Nemotron ASR runtime ready ($flavor). Download the native model from Models in Kiku Studio."
