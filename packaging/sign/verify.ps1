# Checks that every program under a folder, or one file, carries a valid
# Authenticode signature by one certificate:
#
#   packaging/sign/verify.ps1 -Path <folder | file> -Thumbprint <hex>
param(
    [Parameter(Mandatory = $true)] [string] $Path,
    [Parameter(Mandatory = $true)] [string] $Thumbprint
)
$ErrorActionPreference = 'Stop'

$programs = @(Get-ChildItem -LiteralPath $Path -Recurse -File | Where-Object { $_.Extension -in '.exe', '.dll' })
if ($programs.Count -eq 0) { throw "no program in $Path" }
$bad = @()
foreach ($program in $programs) {
    $signature = Get-AuthenticodeSignature -LiteralPath $program.FullName
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $Thumbprint) {
        $bad += "$($program.FullName): $($signature.Status)"
    }
}
if ($bad.Count -gt 0) { throw "not signed as expected:`n$($bad -join "`n")" }
Write-Output "$($programs.Count) signed in $Path"
