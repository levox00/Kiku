param(
    [string]$Python,
    [string]$CacheDirectory
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$vendor = Join-Path $root 'vendor'
$target = Join-Path $vendor 'cohere-nano-0.6.0'
$runtimeName = 'transcribe-native-windows-x86_64-cpu-vulkan'
$archiveName = 'transcribe-native-0.6.0-windows-x86_64-cpu-vulkan.tar.gz'
$modelName = 'cohere-transcribe-2.0-nano-Q4_K_M.gguf'
$runtimeHash = 'd30604227513b5b6545544940806379b5d4e2349efd47265d4db6611cdab453f'
$modelHash = '96685bb54510d43e6cd7c729d02931a232466721cc4de3cec5d5d4f3438bcf81'

function Get-VerifiedFile($Name, $Uri, $Hash, $Directory) {
    $file = Join-Path $Directory $Name
    $cached = if ($CacheDirectory) { Join-Path $CacheDirectory $Name }
    if ($cached -and (Test-Path -LiteralPath $cached -PathType Leaf)) {
        Copy-Item -LiteralPath $cached -Destination $file
    } else {
        Invoke-WebRequest -UseBasicParsing -Uri $Uri -OutFile $file
    }
    if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ine $Hash) {
        throw "$Name failed SHA-256 verification."
    }
    return $file
}

if (!(Test-Path -LiteralPath $target)) {
    New-Item -ItemType Directory -Force -Path $vendor | Out-Null
    $stage = Join-Path $vendor ('cohere-nano-stage-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $stage | Out-Null
    try {
        $runtimeUri = "https://github.com/handy-computer/transcribe.cpp/releases/download/v0.6.0/$archiveName"
        $archive = Get-VerifiedFile $archiveName $runtimeUri $runtimeHash $stage
        & tar.exe -xf $archive -C $stage
        if ($LASTEXITCODE -ne 0) { throw 'Could not extract the Cohere native runtime.' }
        if (!(Test-Path -LiteralPath (Join-Path $stage "$runtimeName\transcribe.dll") -PathType Leaf)) {
            throw 'Unexpected Cohere native runtime archive layout.'
        }
        Remove-Item -LiteralPath $archive
        $modelUri = "https://huggingface.co/handy-computer/cohere-transcribe-2.0-nano-gguf/resolve/e964315c3683c5c767418452ccce0819f455ac11/$modelName"
        Get-VerifiedFile $modelName $modelUri $modelHash $stage | Out-Null
        [System.IO.Directory]::Move($stage, $target)
    } finally {
        if (Test-Path -LiteralPath $stage) {
            $resolvedStage = (Resolve-Path -LiteralPath $stage).Path
            $resolvedVendor = (Resolve-Path -LiteralPath $vendor).Path.TrimEnd('\') + '\'
            if (!$resolvedStage.StartsWith($resolvedVendor, [StringComparison]::OrdinalIgnoreCase)) {
                throw 'Unexpected Cohere staging path.'
            }
            Remove-Item -LiteralPath $resolvedStage -Recurse -Force
        }
    }
}
if (!(Test-Path -LiteralPath (Join-Path $target "$runtimeName\transcribe.dll") -PathType Leaf) -or
    !(Test-Path -LiteralPath (Join-Path $target $modelName) -PathType Leaf)) {
    throw "Existing incomplete Cohere runtime: $target"
}

$venv = Join-Path $root '.venv-cohere'
$venvPython = Join-Path $venv 'Scripts\python.exe'
if (!(Test-Path -LiteralPath $venvPython -PathType Leaf)) {
    if (!$Python) {
        $tools = Join-Path $root 'setup\tools.json'
        if (Test-Path -LiteralPath $tools) {
            $Python = (Get-Content -LiteralPath $tools -Raw | ConvertFrom-Json).python
        }
    }
    if (!$Python -or !(Test-Path -LiteralPath $Python -PathType Leaf)) {
        throw 'Pass the path to Python 3.12 with -Python, or rerun INSTALL.cmd after installing Python.'
    }
    & $Python -m venv $venv
    if ($LASTEXITCODE -ne 0) { throw 'Could not create the Cohere Python environment.' }
}
& $venvPython -m pip install --only-binary=:all: numpy==2.5.5 scipy==1.18.1
if ($LASTEXITCODE -ne 0) { throw 'Could not install Cohere Python dependencies.' }
Write-Host 'Installed the optional CPU Cohere Nano runtime.'
