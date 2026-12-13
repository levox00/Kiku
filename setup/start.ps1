$ErrorActionPreference = 'Stop'
$session = $env:KIKU_STUDIO_SESSION
$studioPid = $env:KIKU_STUDIO_PARENT
$env:KIKU_STUDIO_SESSION = $null
$env:KIKU_STUDIO_PARENT = $null
function Write-StudioStage([string]$Stage) {
    if ($session) {
        if (-not (Get-Process -Id ([int]$studioPid) -ErrorAction SilentlyContinue)) { exit 0 }
        Write-Output "KIKU_STUDIO_STATUS=$Stage"
    }
}
Set-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
try {
    $stage = 'tools'
    Write-StudioStage $stage
    $root = (Get-Location).Path
    # Manual and background startup share the same archive and extraction path.
    # An OS lock is released even when Windows terminates PowerShell early.
    [void][IO.Directory]::CreateDirectory((Join-Path $root 'data'))
    $stage = 'locked'
    try {
        $startupLock = [IO.File]::Open((Join-Path $root 'data\studio-start.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
    } catch { throw 'Another startup is in progress or the data folder is not writable.' }
    $stage = 'tools'
    $tools = Get-Content -LiteralPath 'setup/tools.json' -Raw | ConvertFrom-Json
    foreach ($k in @('node','ffmpeg','ffprobe')) {
        if (-not (Test-Path -LiteralPath $tools.$k)) { throw "Missing $k. Rerun INSTALL.cmd." }
    }
    $stage = 'config'
    Write-StudioStage $stage
    & $tools.node --input-type=module -e "import {loadConfig} from './setup/config.mjs'; loadConfig(process.cwd(),{local:process.env.KIKU_LOCAL_HOST==='1'});"
    if ($LASTEXITCODE -ne 0) { throw 'Check .env before starting.' }
    $stage = 'gpu'
    if (-not (Test-Path -LiteralPath "$env:SystemRoot\System32\vulkan-1.dll")) { throw 'Vulkan runtime unavailable. Install the NVIDIA graphics driver.' }
    $env:Path = "$(Split-Path -Parent $tools.node);$(Split-Path -Parent $tools.ffmpeg);$(Split-Path -Parent $tools.ffprobe);$env:Path"
    $stage = 'runtime'
    Write-StudioStage $stage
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
            if (-not $session) { Write-Host '[Model] Downloading speech.cpp 0.12.0 (Windows Vulkan)...' }
            $tmp = "$archive.partial"
            Invoke-WebRequest -UseBasicParsing -Uri 'https://github.com/nyosegawa/speech.cpp/releases/download/v0.12.0/speech-0.12.0-windows-x64-vulkan.zip' -OutFile $tmp
            Move-Item -LiteralPath $tmp -Destination $archive -Force
        }
        if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant() -ne $hash) { throw 'speech.cpp checksum mismatch. Delete vendor/speech-0.12.0-windows-x64-vulkan.zip and retry.' }
        $extract = "$vendor.extract-$PID"
        try {
            Expand-Archive -LiteralPath $archive -DestinationPath $extract -Force
            $found = @(Get-ChildItem -LiteralPath $extract -Filter 'speech.exe' -File -Recurse)
            if ($found.Count -ne 1) { throw 'Unexpected speech.cpp release archive layout.' }
            Set-Content -LiteralPath (Join-Path $extract '.archive-verified') -Value $hash -Encoding ASCII
            if (Test-Path -LiteralPath $vendor) { throw "Existing incomplete vendor folder: $vendor. Rename it and retry." }
            Move-Item -LiteralPath $extract -Destination $vendor
        } finally { if (Test-Path -LiteralPath $extract) { Remove-Item -LiteralPath $extract -Recurse -Force } }
        $exe = Get-ChildItem -LiteralPath $vendor -Filter 'speech.exe' -File -Recurse | Select-Object -First 1
    }
    $stage = 'gpu'
    Write-StudioStage $stage
    $env:SPEECH_NO_UPDATE_CHECK = '1'
    $devicesJson = & $exe.FullName devices --json
    if ($LASTEXITCODE -ne 0) { throw 'speech.cpp could not enumerate GPUs.' }
    $devices = ($devicesJson -join "`n" | ConvertFrom-Json).devices
    $gpu = $devices | Where-Object { $_.kind -eq 'gpu' -and $_.name -match '^Vulkan' -and $_.description -match 'RTX 5070' } | Select-Object -First 1
    if (-not $gpu) { $gpu = $devices | Where-Object { $_.kind -eq 'gpu' -and $_.name -match '^Vulkan' } | Sort-Object memory_free -Descending | Select-Object -First 1 }
    if (-not $gpu) { throw 'No discrete Vulkan GPU found. Update the NVIDIA driver.' }
    if (-not $session) { Write-Host "[Model] GPU: $($gpu.description) | $($gpu.name)" }
    $env:HARU_SPEECH_EXE = $exe.FullName
    $env:HARU_MODEL_DEVICE = $gpu.name
    if ($session) {
        $stage = 'startup'
        Write-StudioStage 'starting'
        $env:KIKU_STUDIO_SESSION = $session
        $env:KIKU_STUDIO_PARENT = $studioPid
        # Drain the child locally so a busy bot can outlive the Studio window.
        & $tools.node 'setup/launch.mjs' | ForEach-Object {
            if ($_ -cmatch '^KIKU_STUDIO_STATUS=[a-z]+$' -and (Get-Process -Id ([int]$studioPid) -ErrorAction SilentlyContinue)) {
                Write-Output $_
            }
        }
    } else {
        & $tools.node 'setup/launch.mjs'
    }
    exit $LASTEXITCODE
} catch {
    if ($session) { Write-Output "KIKU_STUDIO_STATUS=failed$stage" }
    else { Write-Host $_.Exception.Message -ForegroundColor Red }
    exit 1
} finally {
    if ($startupLock) { $startupLock.Dispose() }
}
