$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$target = Join-Path $root 'vendor\llama.cpp-vulkan-b13075'
$exe = Join-Path $target 'llama-server.exe'
if (Test-Path -LiteralPath $target) {
    if (-not (Test-Path -LiteralPath $exe)) { throw "Existing incomplete runtime: $target. Inspect it before retrying." }
    Write-Host "Runtime already exists: $target"
    exit 0
}
$archive = Join-Path ([System.IO.Path]::GetTempPath()) ([System.IO.Path]::GetRandomFileName() + '.zip')
$stage = Join-Path $root ('vendor\llama-vulkan-stage-' + [guid]::NewGuid().ToString('N'))
$expected = '0718320b14f690a9c4efc7aae168eb72c3032860ac6b59b550a7a059c520b7be'
try {
    Invoke-WebRequest -Uri 'https://github.com/ggml-org/llama.cpp/releases/download/b13075/llama-b13075-bin-win-vulkan-x64.zip' -OutFile $archive
    if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expected) { throw 'Vulkan runtime checksum mismatch.' }
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $target) | Out-Null
    Expand-Archive -LiteralPath $archive -DestinationPath $stage
    if (-not (Test-Path -LiteralPath (Join-Path $stage 'llama-server.exe'))) { throw 'Unexpected Vulkan runtime archive layout.' }
    Move-Item -LiteralPath $stage -Destination $target
    Write-Host "Installed verified Vulkan runtime: $target"
} finally {
    if (Test-Path -LiteralPath $archive) { Remove-Item -LiteralPath $archive -Force }
    if (Test-Path -LiteralPath $stage) {
        $resolvedStage = (Resolve-Path -LiteralPath $stage).Path
        $resolvedVendor = (Resolve-Path -LiteralPath (Join-Path $root 'vendor')).Path.TrimEnd('\') + '\'
        if (-not $resolvedStage.StartsWith($resolvedVendor, [StringComparison]::OrdinalIgnoreCase)) { throw 'Unexpected staging path; cleanup skipped.' }
        Remove-Item -LiteralPath $resolvedStage -Recurse -Force
    }
}
