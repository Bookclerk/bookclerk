# Checks the `bookclerk` command of a freshly built Windows installer on this
# computer, which must be one to throw away:
#
#   packaging/desktop/smoke.ps1 <Bookclerk setup .exe>
#
# Installing puts the command on the user's PATH without touching the other
# entries, the command opens a new library through the packaged, jailed
# database plugin, and uninstalling takes it off the PATH again and keeps
# the library. The license files and the bill of materials are installed too,
# and the app's id is registered for notifications until it is uninstalled.
#
# With -Thumbprint, the installer and every program it installs must be signed
# by that certificate.
param(
    [Parameter(Mandatory = $true)] [string] $Installer,
    [string] $Thumbprint = ''
)
$ErrorActionPreference = 'Stop'

function Get-UserPath {
    # The value as stored, with entries such as %USERPROFILE%\bin unexpanded.
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment')
    [string] $key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
}

function Assert-Equal($Name, $Actual, $Expected) {
    if ($Actual -cne $Expected) { throw "$Name is '$Actual', not '$Expected'" }
}

# An entry that only survives when the value is not expanded on the way.
$key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
$before = (@((Get-UserPath) -split ';' | Where-Object { $_ }) + '%USERPROFILE%\bookclerk-smoke') -join ';'
$key.SetValue('Path', $before, 'ExpandString')

$install = Join-Path $env:LOCALAPPDATA 'Bookclerk'
$runtime = Join-Path $install 'runtime'
$run = Start-Process -FilePath $Installer -ArgumentList '/S' -Wait -PassThru
Assert-Equal 'the installer exit code' $run.ExitCode 0
Assert-Equal 'PATH after installing' (Get-UserPath) "$before;$runtime"
if ($Thumbprint) {
    $verify = Join-Path $PSScriptRoot '..\sign\verify.ps1'
    & $verify -Path $Installer -Thumbprint $Thumbprint
    & $verify -Path $install -Thumbprint $Thumbprint
}

foreach ($file in 'LICENSE', 'TRADEMARK.md', 'THIRD-PARTY-NOTICES.txt', 'SBOM.cdx.json') {
    $item = Get-Item (Join-Path $runtime $file) -ErrorAction SilentlyContinue
    if (-not $item -or $item.Length -eq 0) { throw "the package has no $file in $runtime" }
}

# The id alerts are sent under (crates/bookclerk-desktop/src/alert.rs): on the
# Start menu shortcut, and registered with the app's name and icon.
$conf = Join-Path $PSScriptRoot '..\..\crates\bookclerk-desktop\tauri.conf.json'
$appId = (Get-Content $conf -Raw | ConvertFrom-Json).identifier
$programs = (New-Object -ComObject Shell.Application).NameSpace([Environment]::GetFolderPath('Programs'))
$shortcut = $programs.ParseName('Bookclerk.lnk')
if (-not $shortcut) { throw 'the installer made no Start menu shortcut' }
Assert-Equal 'the shortcut app id' $shortcut.ExtendedProperty('System.AppUserModel.ID') $appId
$appKey = "HKCU:\Software\Classes\AppUserModelId\$appId"
$registered = Get-ItemProperty $appKey
Assert-Equal 'the registered app name' $registered.DisplayName 'Bookclerk'
Assert-Equal 'the registered app icon' $registered.IconUri (Join-Path $runtime 'bookclerk.png')
if (-not (Test-Path $registered.IconUri)) { throw "the package has no $($registered.IconUri)" }

# A new terminal: this user's PATH as it is now, after the computer's.
$env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' +
    [Environment]::GetEnvironmentVariable('Path', 'User')
Assert-Equal 'the command found' (Get-Command bookclerk).Source (Join-Path $runtime 'bookclerk.exe')
$env:BOOKCLERK_FILES_DIR = Join-Path $env:RUNNER_TEMP 'bookclerk-smoke'
bookclerk version
if ($LASTEXITCODE -ne 0) { throw 'bookclerk version failed' }
bookclerk library accounts
if ($LASTEXITCODE -ne 0) { throw 'bookclerk library accounts failed' }
if (-not (Test-Path (Join-Path $env:BOOKCLERK_FILES_DIR 'library.db'))) { throw 'no library was created' }

# `_?=` keeps the uninstaller in place, so waiting for it waits for the work.
$run = Start-Process -FilePath (Join-Path $install 'uninstall.exe') -ArgumentList '/S', "_?=$install" -Wait -PassThru
Assert-Equal 'the uninstaller exit code' $run.ExitCode 0
Assert-Equal 'PATH after uninstalling' (Get-UserPath) $before
if (-not (Test-Path (Join-Path $env:BOOKCLERK_FILES_DIR 'library.db'))) { throw 'uninstalling removed the library' }
if (Test-Path $appKey) { throw 'uninstalling left the app id registered' }
Write-Output 'the packaged bookclerk command works'
