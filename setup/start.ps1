$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
try {
    $root = (Get-Location).Path
    $tools = Get-Content -LiteralPath 'setup/tools.json' -Raw | ConvertFrom-Json
    foreach ($k in @('node','ffmpeg','ffprobe')) {
        if (-not (Test-Path -LiteralPath $tools.$k)) { throw "Missing $k. Rerun INSTALL.cmd." }
    }
    & $tools.node --input-type=module -e "import {loadConfig} from './setup/config.mjs'; loadConfig(process.cwd());"
    if ($LASTEXITCODE -ne 0) { throw 'Check .env before starting.' }
    if (-not (Test-Path -LiteralPath "$env:SystemRoot\System32\vulkan-1.dll")) { throw 'Vulkan runtime unavailable. Install the NVIDIA graphics driver.' }
    $env:Path = "$(Split-Path -Parent $tools.node);$(Split-Path -Parent $tools.ffmpeg);$(Split-Path -Parent $tools.ffprobe);$env:Path"
    $vendor = Join-Path $root 'vendor\speech.cpp-0.12.0'
    $archive = Join-Path $root 'vendor\speech-0.12.0-windows-x64-vulkan.zip'
    $hash = '5270153c3ba690953a29469188c537fe3e801330ba52cae02dd525e298b2b5a9'
    $marker = Join-Path $vendor '.archive-verified'
    $exe = $null
    if ((Test-Path -LiteralPath $marker) -and ((Get-Content -LiteralPath $marker -Raw).Trim() -eq $hash)) {
        $exe = Get-ChildItem -LiteralPath $vendor -Filter 'speech.exe' -File -Recurse | Select-Object -First 1
    }
    if (-not $exe) {
        New-Item -ItemType Directory -Force -Path (Join-Path $root 'vendor') | Out-Null
        if (-not (Test-Path -LiteralPath $archive)) {
            Write-Host '[Model] Downloading speech.cpp 0.12.0 (Windows Vulkan)...'
            $tmp = "$archive.partial"
            Invoke-WebRequest -UseBasicParsing -Uri 'https://github.com/nyosegawa/speech.cpp/releases/download/v0.12.0/speech-0.12.0-windows-x64-vulkan.zip' -OutFile $tmp
            Move-Item -LiteralPath $tmp -Destination $archive -Force
        }
        if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant() -ne $hash) { throw 'speech.cpp checksum mismatch. Delete vendor/speech-0.12.0-windows-x64-vulkan.zip and retry.' }
        $stage = "$vendor.extract-$PID"
        try {
            Expand-Archive -LiteralPath $archive -DestinationPath $stage -Force
            $found = @(Get-ChildItem -LiteralPath $stage -Filter 'speech.exe' -File -Recurse)
            if ($found.Count -ne 1) { throw 'Unexpected speech.cpp release archive layout.' }
            Set-Content -LiteralPath (Join-Path $stage '.archive-verified') -Value $hash -Encoding ASCII
            if (Test-Path -LiteralPath $vendor) { throw "Existing incomplete vendor folder: $vendor. Rename it and retry." }
            Move-Item -LiteralPath $stage -Destination $vendor
        } finally { if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force } }
        $exe = Get-ChildItem -LiteralPath $vendor -Filter 'speech.exe' -File -Recurse | Select-Object -First 1
    }
    $env:SPEECH_NO_UPDATE_CHECK = '1'
    $devicesJson = & $exe.FullName devices --json
    if ($LASTEXITCODE -ne 0) { throw 'speech.cpp could not enumerate GPUs.' }
    $devices = ($devicesJson -join "`n" | ConvertFrom-Json).devices
    $gpu = $devices | Where-Object { $_.kind -eq 'gpu' -and $_.name -match '^Vulkan' -and $_.description -match 'RTX 5070' } | Select-Object -First 1
    if (-not $gpu) { $gpu = $devices | Where-Object { $_.kind -eq 'gpu' -and $_.name -match '^Vulkan' } | Sort-Object memory_free -Descending | Select-Object -First 1 }
    if (-not $gpu) { throw 'No discrete Vulkan GPU found. Update the NVIDIA driver.' }
    Write-Host "[Model] GPU: $($gpu.description) | $($gpu.name)"
    $env:HARU_SPEECH_EXE = $exe.FullName
    $env:HARU_MODEL_DEVICE = $gpu.name
    & $tools.node 'setup/launch.mjs'
    exit $LASTEXITCODE
} catch { Write-Host $_.Exception.Message -ForegroundColor Red; exit 1 }