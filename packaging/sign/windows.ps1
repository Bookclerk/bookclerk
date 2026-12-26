# Signs programs for Windows (Authenticode) with a certificate from this
# user's store:
#
#   packaging/sign/windows.ps1 -Thumbprint <hex> [-Timestamp <url>] -List <file>
#
# `-List` names a text file with one path a line. `cargo package-platform` runs
# it (crates/bookclerk-dev/src/signing.rs). A timestamp keeps the signature
# valid after the certificate expires.
param(
    [Parameter(Mandatory = $true)] [string] $Thumbprint,
    [string] $Timestamp = '',
    [Parameter(Mandatory = $true)] [string] $List
)
$ErrorActionPreference = 'Stop'

$certificate = Get-Item "Cert:\CurrentUser\My\$Thumbprint"
$options = @{ Certificate = $certificate; HashAlgorithm = 'SHA256' }
if ($Timestamp) { $options.TimestampServer = $Timestamp }
foreach ($path in Get-Content -LiteralPath $List -Encoding UTF8) {
    $signed = Set-AuthenticodeSignature -LiteralPath $path @options
    if ($signed.Status -ne 'Valid') { throw "${path}: $($signed.Status): $($signed.StatusMessage)" }
}
