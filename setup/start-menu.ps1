# Register only for the current Windows user. The launcher and the updater
# always use this same executable, including after a manual Cargo build.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$programs = [Environment]::GetFolderPath('Programs')
if (-not $programs) { throw 'Windows could not locate your Start menu.' }
[void][IO.Directory]::CreateDirectory($programs)
$target = Join-Path $root 'control\target\debug\kiku-studio.exe'
$link = Join-Path $programs 'Kiku Studio.lnk'
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($link)
$shortcut.TargetPath = $target
$shortcut.WorkingDirectory = $root
$shortcut.Arguments = ''
$shortcut.Description = 'Kiku Studio'
$shortcut.IconLocation = "$(Join-Path $root 'assets\kiku-studio.ico'),0"
$shortcut.WindowStyle = 1
$shortcut.Save()
if ($shell.CreateShortcut($link).TargetPath -ne $target) {
    throw 'Windows did not save the Kiku Studio shortcut.'
}
Write-Host 'Added Kiku Studio to the Start menu.'
