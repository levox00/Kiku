#requires -Version 5.1
# Install only the CPU runtime. Model downloads use Studio's verified model jobs.
$ErrorActionPreference = 'Stop'
# Windows PowerShell otherwise emits one progress update for every small read.
$ProgressPreference = 'SilentlyContinue'
$architecture = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
# Isolated installers may omit the processor environment variables.
if (-not $architecture -and [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq 'X64') {
    $architecture = 'AMD64'
}
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT -or $architecture -ne 'AMD64') {
    throw 'The packaged dialogue server requires Windows x64.'
}
$root = Split-Path -Parent $PSScriptRoot
$vendor = Join-Path $root 'vendor'
$target = Join-Path $vendor 'llama.cpp'
$release = 'https://github.com/ggml-org/llama.cpp/releases/download/b13075/llama-b13075-bin-win-cpu-x64.zip'
$expected = 'f4f91398056d28d5259419f683599221972bb3ca5dc062109cccb3e6b003d93b'

function Assert-KikuDialogRuntime([string]$folder) {
    foreach ($name in @('llama-server.exe','llama.dll','ggml.dll','ggml-base.dll')) {
        $path = Join-Path $folder $name
        if (-not (Test-Path -LiteralPath $path -PathType Leaf) -or (Get-Item -LiteralPath $path).Length -eq 0) {
            throw "Incomplete llama.cpp runtime. Check $path before retrying."
        }
    }
    $cpu = Get-ChildItem -LiteralPath $folder -File -Filter 'ggml-cpu*.dll' | Where-Object { $_.Length -gt 0 }
    if (-not $cpu) { throw "Missing CPU backend in $folder. Restore the complete runtime before retrying." }
    # On Windows PowerShell, native stderr includes version and device information.
    $previous = $ErrorActionPreference
    try {
        $ErrorActionPreference = 'Continue'
        $help = & (Join-Path $folder 'llama-server.exe') --help 2>&1 | Out-String
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previous
    }
    if ($code -ne 0 -or $help -notmatch '--sleep-idle-seconds' -or $help -notmatch '--device') {
        throw "The llama.cpp server in $folder could not start or lacks the required options. Check its libraries and build."
    }
}

if (Test-Path -LiteralPath $target) {
    Assert-KikuDialogRuntime $target
    Write-Host "Keeping the existing llama.cpp runtime at $target"
    return
}
[System.IO.Directory]::CreateDirectory($vendor) | Out-Null
$stage = Join-Path $vendor ('llama-cpu-stage-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $stage | Out-Null
try {
    $archive = Join-Path $stage 'runtime.zip'
    $runtime = Join-Path $stage 'runtime'
    Invoke-WebRequest -UseBasicParsing -Uri $release -OutFile $archive
    if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $expected) {
        throw 'Dialogue runtime checksum mismatch.'
    }
    Expand-Archive -LiteralPath $archive -DestinationPath $runtime
    Assert-KikuDialogRuntime $runtime
    # Other model families also need a CPU preset on this CPU-only distribution.
    Set-Content -LiteralPath (Join-Path $runtime 'kiku-cpu-runtime') -Encoding Ascii -Value 'b13075'
    # Fail if another installer has already created the destination.
    [System.IO.Directory]::Move($runtime, $target)
    Write-Host "Installed the verified llama.cpp CPU runtime at $target"
} finally {
    $actual = (Resolve-Path -LiteralPath $stage).Path
    $parent = (Resolve-Path -LiteralPath $vendor).Path
    if ((Split-Path -Parent $actual) -ne $parent -or $actual -ne $stage) {
        throw 'Unexpected staging path. Cleanup skipped.'
    }
    Remove-Item -LiteralPath $actual -Recurse -Force
}
