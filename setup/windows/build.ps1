# Run in a clean checkout after committing. Never archive the working directory.
param([switch]$SkipCompile, [switch]$Preview)
$ErrorActionPreference='Stop'
$root=Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Set-Location -LiteralPath $root
if (-not $Preview -and (git status --porcelain)) { throw 'Commit the tested files first.' }
$version=(Get-Content package.json -Raw | ConvertFrom-Json).version
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Invalid version.' }
if (-not $SkipCompile) {
    foreach ($crate in 'control','bot','Brain_Cascade_Starter') {
        rustup run stable cargo build --release --locked --manifest-path "$crate/Cargo.toml"
        if ($LASTEXITCODE) {throw "Build failed for $crate"}
    }
}
$out=Join-Path $root 'target\windows'
$stage=Join-Path $out ([guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($stage)
function Add-PayloadFile([string]$Source,[string]$Target) {
    $file=Join-Path $stage $Target
    [void][IO.Directory]::CreateDirectory((Split-Path -Parent $file))
    Copy-Item -LiteralPath $Source -Destination $file
}
$studioVersion=(Get-Item 'control/target/release/kiku-studio.exe').VersionInfo.FileVersion
if ($studioVersion -ne $version) { throw 'Studio EXE does not match package version.' }
$paths=git ls-files -- assets bridge licenses src setup Brain_Cascade_Starter/config Brain_Cascade_Starter/prompts Brain_Cascade_Starter/sql
if ($LASTEXITCODE) {throw 'Cannot enumerate runtime files.'}
foreach ($name in $paths) {
    if ($name -match '^setup/windows/|^setup/(evaluate-|check-asr-streaming|check-task-routing|conversation-scenarios)') {continue}
    if ($name -match '(^|/)\.env|tools\.json|\.sqlite|credentials|\.safetensors|\.gguf|\.wav$') {throw "Unexpected file $name"}
    Add-PayloadFile $name $name
}
foreach ($name in 'package.json','package-lock.json','.env.example','KIKU-CONTROL.cmd','START.cmd','LICENSE','NOTICE','LICENSING.md') {
    Add-PayloadFile $name $name
}
Add-PayloadFile 'control/target/release/kiku-studio.exe' 'control/target/debug/kiku-studio.exe'
foreach ($name in 'bot/target/release/kiku-bot.exe','Brain_Cascade_Starter/target/release/brain-cascade.exe') { Add-PayloadFile $name $name }
[IO.File]::WriteAllText((Join-Path $stage 'setup\installed-package.txt'),$version)
$zip=$stage+'.zip'
Add-Type -AssemblyName System.IO.Compression.FileSystem
[IO.Compression.ZipFile]::CreateFromDirectory($stage,$zip)
$exe=Join-Path $out "Kiku-Studio-Setup-v$version.exe"
$csc=Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$info=$stage+'.cs'
[IO.File]::WriteAllText($info,"[assembly:System.Reflection.AssemblyVersion(""$version.0"")] [assembly:System.Reflection.AssemblyProduct(""Kiku Studio Setup"")]")
& $csc /nologo /target:exe /platform:x64 /optimize+ /win32icon:assets\kiku-studio.ico /reference:System.IO.Compression.dll /reference:System.IO.Compression.FileSystem.dll /reference:System.Windows.Forms.dll "/resource:$zip,studio.zip" "/out:$exe" setup\windows\Installer.cs $info
if($LASTEXITCODE) {throw 'Installer compilation failed.'}
Get-FileHash -LiteralPath $exe -Algorithm SHA256
