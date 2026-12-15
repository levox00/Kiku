# Windows 10/11 x64, local NVIDIA CUDA installation. No credentials required.
param([switch]$Packaged, [switch]$NoShortcut, [switch]$ModelsOnly)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location -LiteralPath $root
function Run([string]$exe, [string[]]$arguments) {
    # Native stderr is not a terminating error on Windows PowerShell 5.1.
    # The process exit code is authoritative, while stderr remains visible.
    $previousPreference = $ErrorActionPreference
    try {
        $ErrorActionPreference = 'Continue'
        & $exe @arguments
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previousPreference
    }
    if ($code -ne 0) { throw "Command failed ($code): $exe $($arguments -join ' ')" }
}
function Refresh-Path {
    $machine = [Environment]::GetEnvironmentVariable('Path','Machine')
    $user = [Environment]::GetEnvironmentVariable('Path','User')
    $env:Path = "$machine;$user;$env:Path"
}
function Find-App([string]$name) {
    $c = Get-Command $name -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($c) { return $c.Source }
    return $null
}
function Install-App([string]$id) {
    $winget = Find-App 'winget.exe'
    if (-not $winget) { throw 'WinGet missing. Install/update Microsoft App Installer, then rerun INSTALL.cmd.' }
    Write-Host "Installing $id via WinGet (Windows may ask for permission)..."
    Run $winget @('install','--id',$id,'--exact','--source','winget','--accept-package-agreements','--accept-source-agreements')
    Refresh-Path
}
function Node-OK([string]$exe) {
    if (-not $exe) { return $false }
    & $exe 'setup/check-node.mjs'
    return ($LASTEXITCODE -eq 0)
}
function Find-Python {
    $py = Find-App 'py.exe'
    if ($py) {
        $previousPreference = $ErrorActionPreference
        try {
            $ErrorActionPreference = 'SilentlyContinue'
            $p = & $py -3.12 -c 'import sys; print(sys.executable)' 2>$null
            $code = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $previousPreference
        }
        if ($code -eq 0 -and $p) { return [string]($p | Select-Object -Last 1) }
    }
    $candidates = @("$env:LOCALAPPDATA\Programs\Python\Python312\python.exe", "$env:ProgramFiles\Python312\python.exe")
    foreach ($p in $candidates) { if (Test-Path -LiteralPath $p) { return $p } }
    return $null
}
try {
    if (-not [Environment]::Is64BitOperatingSystem) { throw '64-bit Windows required.' }
    if (-not (Test-Path -LiteralPath '.env')) { Copy-Item -LiteralPath '.env.example' -Destination '.env' }
    Refresh-Path
    $node = Find-App 'node.exe'
    if (-not (Node-OK $node)) {
        if ($node) { Write-Host 'Node is too old; installing/upgrading current LTS.' }
        Install-App 'OpenJS.NodeJS.LTS'
        $node = Find-App 'node.exe'
        if (-not (Node-OK $node)) {
            $candidate = "$env:ProgramFiles\nodejs\node.exe"
            if ((Test-Path -LiteralPath $candidate) -and (Node-OK $candidate)) { $node = $candidate }
        }
    }
    if (-not (Node-OK $node)) { throw 'Node.js >=22.13 required. Install a supported version from nodejs.org and rerun.' }
    $npm = Join-Path (Split-Path -Parent $node) 'npm.cmd'
    if (-not (Test-Path -LiteralPath $npm)) { throw 'npm.cmd missing from Node.js install.' }
    # The separate Haru backend has optional Python tools. Reuse .venv or opt in
    # with HARU_INSTALL_TORCH=1; never reinstall or clone over an existing setup.
    $venv = Join-Path $root '.venv\Scripts\python.exe'
    $withTorch = (-not $Packaged) -and (($env:HARU_INSTALL_TORCH -eq '1') -or (Test-Path -LiteralPath $venv))
    $python = $null
    $git = $null
    if ($withTorch) {
        $python = Find-Python
        if (-not $python) { Install-App 'Python.Python.3.12'; $python = Find-Python }
        if (-not $python) { throw 'Python 3.12 x64 not found. Open a new terminal or install from python.org.' }
        Run $python @('setup/check-python.py','base')
        $git = Find-App 'git.exe'
        if (-not $git) { Install-App 'Git.Git'; $git = Find-App 'git.exe' }
        if (-not $git) { $git = "$env:ProgramFiles\Git\cmd\git.exe" }
        if (-not (Test-Path -LiteralPath $git)) { throw 'Git not found; reopen terminal and rerun.' }
    } else {
        Write-Host 'Optional upstream PyTorch tools skipped. Haru Q6 uses speech.cpp.'
        Write-Host 'Set HARU_INSTALL_TORCH=1 to install the upstream PyTorch tools separately.'
    }
    $ffmpeg = Find-App 'ffmpeg.exe'; $ffprobe = Find-App 'ffprobe.exe'
    if (-not $ffmpeg -or -not $ffprobe) { Install-App 'Gyan.FFmpeg'; $ffmpeg = Find-App 'ffmpeg.exe'; $ffprobe = Find-App 'ffprobe.exe' }
    if (-not $ffmpeg -or -not $ffprobe) { throw 'FFmpeg/FFprobe not found. Open a new terminal and rerun INSTALL.cmd.' }
    $env:Path = "$(Split-Path -Parent $node);$(Split-Path -Parent $ffmpeg);$(Split-Path -Parent $ffprobe);$env:Path"
    Run $ffmpeg @('-version'); Run $ffprobe @('-version')
    $nvidia = Find-App 'nvidia-smi.exe'
    if (-not $nvidia) { throw 'NVIDIA GPU/driver not detected. Install a current NVIDIA driver. AMD/CPU/WSL need a different backend.' }
    Run $nvidia @('--query-gpu=name,memory.total,driver_version','--format=csv')
    if ($withTorch) {
        if (-not (Test-Path -LiteralPath $venv)) { Run $python @('-m','venv',(Join-Path $root '.venv')) }
        Run $venv @('-m','pip','install','--upgrade','pip')
        # Install CUDA wheels before Haru so pip does not silently choose CPU torch.
        Write-Host 'Checking for an existing CUDA-enabled PyTorch installation...'
        $previousPreference = $ErrorActionPreference
        try {
            $ErrorActionPreference = 'SilentlyContinue'
            & $venv 'setup/check-python.py' 'probe' 2>$null
            $probeCode = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $previousPreference
        }
        if ($probeCode -ne 0) {
            Write-Host 'PyTorch missing or CUDA test failed. Installing CUDA 12.8 wheel...'
            Run $venv @('-m','pip','install','--upgrade','--force-reinstall','torch','--index-url','https://download.pytorch.org/whl/cu128')
        } else {
            Write-Host 'Existing CUDA-enabled PyTorch passed the GPU test.'
        }
        Run $venv @('setup/check-python.py','gpu')
        $haru = Join-Path $root 'vendor\Haru'
        if (-not (Test-Path -LiteralPath (Join-Path $haru '.git'))) {
            if (Test-Path -LiteralPath $haru) { throw 'vendor/Haru already exists but is not a Git checkout. Inspect it before retrying.' }
            New-Item -ItemType Directory -Force -Path (Join-Path $root 'vendor') | Out-Null
            Run $git @('clone','--depth','1','https://github.com/higurashi-ai/Haru.git',$haru)
        }
        $origin = & $git -C $haru remote get-url origin
        if ($LASTEXITCODE -ne 0 -or $origin -notin @('https://github.com/higurashi-ai/Haru.git','https://github.com/higurashi-ai/Haru')) { throw 'Unexpected Haru Git origin. Refusing installation.' }
        $revision = & $git -C $haru rev-parse HEAD
        if ($LASTEXITCODE -ne 0) { throw 'Could not identify Haru source revision.' }
        $revision | Set-Content -Encoding Ascii setup/installed-revision.txt
        # No optional Triton, WebRTC or Gradio: use the documented torch codec + WebSocket.
        Run $venv @('-m','pip','install','-e',(Join-Path $haru 'haru'))
        Run $venv @('-m','pip','check')
        Run $venv @('setup/check-python.py','haru')
        & $venv -m pip freeze | Set-Content -Encoding Ascii setup/python-freeze.txt
        if ($LASTEXITCODE -ne 0) { throw 'pip freeze failed.' }
    }
    if (-not $ModelsOnly) {
        if (Test-Path -LiteralPath 'package-lock.json') { Run $npm @('ci','--no-audit','--no-fund') } else { Run $npm @('install','--no-audit','--no-fund') }
        Run $node @('setup/check-node.mjs','deps')
        if (-not $Packaged) {
            Run $npm @('test')
            Run 'rustup.exe' @('run','stable','cargo','build','--release','--locked','--manifest-path','bot/Cargo.toml')
        } elseif (-not (Test-Path -LiteralPath 'bot/target/release/kiku-bot.exe')) { throw 'Rust gateway missing from installer.' }
    }
    # Only a fresh setup opts into the default voice stack. Never replace
    # selections during an upgrade. A failed transfer can be resumed on retry.
    $profile = & $node 'setup/nerve-models.mjs' '--fresh'
    if ($LASTEXITCODE -ne 0) { throw 'Could not check the current voice profile.' }
    if ($profile -eq 'fresh' -and $env:KIKU_INSTALL_NERVE -ne '0') {
        Write-Host 'Installing Kiku Nerve (about 9.9 GB for three models, plus CUDA runtimes).'
        $nervePython = Find-Python
        if (-not $nervePython) { Install-App 'Python.Python.3.12'; $nervePython = Find-Python }
        if (-not $nervePython) { throw 'Python 3.12 x64 is required for the Nerve runtimes.' }
        & (Join-Path $root 'setup\install-nerve.ps1') -Python $nervePython -Node $node
    } else {
        Write-Host 'Skipping default model downloads. Existing selections are unchanged.'
    }
    $toolsPython = ''
    if (Test-Path -LiteralPath $venv) { $toolsPython = $venv }
    $tools = @{node=$node;python=$toolsPython;ffmpeg=$ffmpeg;ffprobe=$ffprobe}
    $tools | ConvertTo-Json -Compress | Set-Content -Encoding UTF8 setup/tools.json
    try { if (-not $NoShortcut) { & (Join-Path $PSScriptRoot 'start-menu.ps1') } }
    catch { Write-Warning 'Start menu registration failed. You can still use KIKU-CONTROL.cmd.' }
    Write-Host 'Installation successful. Open the installed Kiku Studio from Start or run KIKU-CONTROL.cmd.' -ForegroundColor Green
    Write-Host 'For a manual start, fill in .env and run START.cmd. Choose voice models in Models.'
} catch {
    Write-Host 'Installation failed. Full PowerShell diagnostic:' -ForegroundColor Red
    Write-Host ($_ | Format-List * -Force | Out-String) -ForegroundColor Red
    exit 1
}
