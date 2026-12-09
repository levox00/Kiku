# Rebuild the isolated Windows CUDA runtime used by Qwen3-TTS Base.
# Run from the project directory; no existing Piper/ONNX environment is changed.
$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
if (-not (Test-Path -LiteralPath '.venv-qwen-tts\Scripts\python.exe')) {
    & py -3.12 -m venv '.venv-qwen-tts'
    if ($LASTEXITCODE -ne 0) { throw 'Python 3.12 is required to create the Qwen-TTS environment.' }
}
$py = Join-Path (Get-Location).Path '.venv-qwen-tts\Scripts\python.exe'
& $py -m pip install 'torch==2.11.0+cu128' 'torchaudio==2.11.0+cu128' --index-url 'https://download.pytorch.org/whl/cu128'
if ($LASTEXITCODE -ne 0) { throw 'PyTorch CUDA installation failed.' }
& $py -m pip install 'qwen-tts==0.1.1'
if ($LASTEXITCODE -ne 0) { throw 'Qwen-TTS runtime installation failed.' }
& $py -c 'from qwen_tts import Qwen3TTSModel; print("Qwen-TTS import OK")'
if ($LASTEXITCODE -ne 0) { throw 'Qwen-TTS import failed.' }
