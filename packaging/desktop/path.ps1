# Puts the desktop app's runtime folder, which holds the `bookclerk` command,
# on this user's PATH, or takes it off. The Windows installer runs it
# (windows-hooks.nsh) from that folder, so the folder is where the script is.
#
# The value is read without expanding it and written back as the type it had,
# so entries such as %USERPROFILE%\bin stay as the user wrote them.
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('add', 'remove')]
    [string] $Action
)
$ErrorActionPreference = 'Stop'

$dir = $PSScriptRoot
$key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
$kind = [Microsoft.Win32.RegistryValueKind]::ExpandString
$old = ''
if ($key.GetValueNames() -contains 'Path') {
    $kind = $key.GetValueKind('Path')
    $raw = [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames
    $old = [string] $key.GetValue('Path', '', $raw)
}

$entries = @()
if ($old -ne '') {
    $entries = @($old -split ';' | Where-Object { $_.TrimEnd('\') -ine $dir })
}
if ($Action -eq 'add') {
    # Last, so nothing in the folder hides a command the user already has.
    $entries = @($entries | Where-Object { $_ -ne '' }) + $dir
}
$new = $entries -join ';'

if ($new -cne $old) {
    if ($new -eq '') {
        $key.DeleteValue('Path', $false)
    } else {
        $key.SetValue('Path', $new, $kind)
    }
    # Clearing a user variable, even one that isn't set, tells running
    # programs to read the environment again, so a new terminal sees PATH.
    [Environment]::SetEnvironmentVariable('BOOKCLERK_PATH_CHANGED', $null, 'User')
}
$key.Close()
