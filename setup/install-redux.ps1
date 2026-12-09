# Build Kiku's CPU-only Parakeet Redux worker from a fixed upstream commit.
# Requires Git, CMake and Visual Studio C++ build tools. Does not download model weights.
$ErrorActionPreference = 'Stop'
$rootDir = Split-Path -Parent $PSScriptRoot
$commit = '18184bff7cd17ce2f0e35570c08d9139738c6c5b'
$baseTemp = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$buildSource = Join-Path $baseTemp ('kiku-redux-build-' + [guid]::NewGuid().ToString('N'))
function Check-Exit([string]$step) { if ($LASTEXITCODE -ne 0) { throw "$step failed (exit $LASTEXITCODE)." } }
try {
    New-Item -ItemType Directory -Force -Path $buildSource | Out-Null
    & git -C $buildSource init --quiet; Check-Exit 'git init'
    & git -C $buildSource remote add origin https://github.com/NairoDorian/transcribe.cpp.git; Check-Exit 'git remote'
    & git -C $buildSource fetch --quiet --depth 1 origin $commit; Check-Exit 'source fetch'
    & git -C $buildSource checkout --quiet --detach FETCH_HEAD; Check-Exit 'source checkout'
    $actual = (& git -C $buildSource rev-parse HEAD).Trim(); Check-Exit 'source verification'
    if ($actual -ne $commit) { throw 'Unexpected source revision.' }
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'redux_asr_worker.cpp') -Destination (Join-Path $buildSource 'kiku-redux-asr.cpp')
    $cmakeExtra = @(
        'add_executable(kiku-redux-asr kiku-redux-asr.cpp)',
        'target_include_directories(kiku-redux-asr PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/examples/common)',
        'target_link_libraries(kiku-redux-asr PRIVATE transcribe)',
        'transcribe_use_utf8_codepage(kiku-redux-asr)'
    )
    Add-Content -LiteralPath (Join-Path $buildSource 'CMakeLists.txt') -Value $cmakeExtra -Encoding UTF8
    & cmake -S $buildSource -B (Join-Path $buildSource 'build-kiku') '-DTRANSCRIBE_MODEL_SET=custom' '-DTRANSCRIBE_MODELS=parakeet' '-DGGML_NATIVE=OFF' '-DGGML_AVX2=ON' '-DGGML_AVX512=OFF'; Check-Exit 'CMake configure'
    & cmake --build (Join-Path $buildSource 'build-kiku') --config Release --target kiku-redux-asr --parallel 4; Check-Exit 'Redux worker build'
    $exe = Join-Path $buildSource 'build-kiku\bin\Release\kiku-redux-asr.exe'
    if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'The worker executable was not produced.' }
    $dest = Join-Path $rootDir 'vendor\transcribe-redux'
    New-Item -ItemType Directory -Force -Path $dest | Out-Null
    Copy-Item -LiteralPath $exe -Destination (Join-Path $dest 'kiku-redux-asr.exe') -Force
    Copy-Item -LiteralPath (Join-Path $buildSource 'LICENSE') -Destination (Join-Path $dest 'transcribe-LICENSE.txt') -Force
    Copy-Item -LiteralPath (Join-Path $buildSource 'THIRD-PARTY-LICENSES.md') -Destination (Join-Path $dest 'THIRD-PARTY-LICENSES.md') -Force
    Copy-Item -LiteralPath (Join-Path $buildSource 'ggml\LICENSE') -Destination (Join-Path $dest 'ggml-LICENSE.txt') -Force
    Copy-Item -LiteralPath (Join-Path $buildSource 'licenses') -Destination (Join-Path $dest 'licenses') -Recurse -Force
    Get-Content -LiteralPath (Join-Path $buildSource 'examples\common\dr_wav.h') -Tail 48 | Set-Content -LiteralPath (Join-Path $dest 'dr-wav-license.txt') -Encoding UTF8
    Write-Output 'Redux CPU worker installed. Download or select the Redux model in Models.'
} finally {
    $fullSource = [IO.Path]::GetFullPath($buildSource)
    if ($fullSource.StartsWith($baseTemp, [StringComparison]::OrdinalIgnoreCase) -and (Split-Path -Leaf $fullSource).StartsWith('kiku-redux-build-') -and (Test-Path -LiteralPath $fullSource)) {
        Remove-Item -LiteralPath $fullSource -Recurse -Force
    }
}
