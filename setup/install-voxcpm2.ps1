# Isolated VoxCPM2 inference dependencies. Model downloads belong to Studio.
# Compatible with Windows PowerShell 5.1 and Python 3.12 x64.
[CmdletBinding()]
param([string]$Python = '')

$ErrorActionPreference = 'Stop'
$runtime = Join-Path (Split-Path -Parent $PSScriptRoot) '.venv-voxcpm2'
$interpreter = Join-Path $runtime 'Scripts\python.exe'
$torchPackages = @('torch==2.11.0+cu128', 'torchaudio==2.11.0+cu128')
$inferencePackages = @(
    'transformers==4.57.3', 'huggingface-hub==0.36.2', 'safetensors==0.8.0',
    'einops==0.8.2', 'numpy==2.5.5', 'librosa==1.0.1', 'numba==0.68.1',
    'scipy==1.18.1', 'soundfile==0.14.0', 'pydantic==2.14.4', 'tqdm==4.70.1'
)
$voicePackage = 'voxcpm==2.0.3'
$probe = @'
import importlib.metadata as metadata
import sys
try:
    for spec in sys.argv[1:]:
        name, version = spec.split('==')
        if metadata.version(name) != version:
            sys.exit(1)
    import torch, torchaudio, soundfile, librosa
    from voxcpm.model.voxcpm2 import VoxCPM2Model
    sys.exit(0 if torch.version.cuda == '12.8' and callable(librosa.load) else 1)
except Exception:
    sys.exit(1)
'@

if (-not (Test-Path -LiteralPath $interpreter -PathType Leaf)) {
    if ($Python) {
        & $Python -I -m venv $runtime
    } else {
        & py -3.12 -I -m venv $runtime
    }
    if ($LASTEXITCODE -ne 0) { throw 'Create the VoxCPM2 environment with Python 3.12 x64.' }
}
& $interpreter -I -c 'import sys, pathlib; sys.exit(0 if sys.version_info[:2] == (3,12) and sys.maxsize > 2**32 and sys.prefix != sys.base_prefix and pathlib.Path(sys.prefix).resolve() == pathlib.Path(sys.argv[1]).resolve() else 1)' $runtime
if ($LASTEXITCODE -ne 0) { throw 'VoxCPM2 needs an isolated Python 3.12 x64 environment in .venv-voxcpm2.' }

& $interpreter -I -c $probe @torchPackages @inferencePackages $voicePackage
if ($LASTEXITCODE -ne 0) {
    & $interpreter -I -m pip --isolated install --only-binary=:all: --index-url 'https://download.pytorch.org/whl/cu128' @torchPackages
    if ($LASTEXITCODE -ne 0) { throw 'Could not install CUDA PyTorch for VoxCPM2.' }
    & $interpreter -I -m pip --isolated install --only-binary=:all: @inferencePackages
    if ($LASTEXITCODE -ne 0) { throw 'Could not install the VoxCPM2 inference dependencies.' }
    # The upstream package also declares training, dataset, denoising and
    # web UI stacks. The offline worker uses only the inference subset above.
    & $interpreter -I -m pip --isolated install --only-binary=:all: --no-deps $voicePackage
    if ($LASTEXITCODE -ne 0) { throw 'Could not install VoxCPM2.' }
    & $interpreter -I -c $probe @torchPackages @inferencePackages $voicePackage
    if ($LASTEXITCODE -ne 0) { throw 'VoxCPM2 import check failed. Check the CUDA runtime and Python installation.' }
}
Write-Host 'VoxCPM2 inference runtime ready. Studio manages the checkpoint separately.'
