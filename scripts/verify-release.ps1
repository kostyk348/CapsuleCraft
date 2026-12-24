<#
.SYNOPSIS
    Verify a CapsuleCraft release artifact (PowerShell twin of verify-release.sh).

.DESCRIPTION
    Downloads SHA256SUMS.txt and SHA256SUMS.txt.bundle from the GitHub release,
    verifies the keyless cosign signature over SHA256SUMS.txt, and optionally
    checks the SHA-256 of a local artifact against SHA256SUMS.txt.
    Compatible with Windows PowerShell 5.1 and PowerShell 7 (pwsh).

.PARAMETER Tag
    Release tag, e.g. v2.12.5.

.PARAMETER Artifact
    Optional path to a downloaded release artifact to checksum.

.EXAMPLE
    .\verify-release.ps1 v2.12.5 CapsuleCraft_2.12.5_x64-setup.exe
    .\verify-release.ps1 -Tag v2.12.5 -Artifact C:\Downloads\CapsuleCraft_2.12.5_x64-setup.exe
#>
[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [string]$Tag,

    [Parameter(Position = 1)]
    [string]$Artifact
)

$ErrorActionPreference = "Stop"
$repo = "kostyk348/CapsuleCraft"
$repoUrl = "https://github.com/$repo"

if ([string]::IsNullOrWhiteSpace($Tag)) {
    Write-Host "usage: verify-release.ps1 <tag> [artifact]"
    Write-Host "   eg: verify-release.ps1 v2.12.5 CapsuleCraft_2.12.5_x64-setup.exe"
    exit 1
}

$base = "$repoUrl/releases/download/$Tag"
$progressWas = $ProgressPreference
$ProgressPreference = "SilentlyContinue"
try {
    # Windows PowerShell 5.1 defaults to older TLS on some machines.
    [Net.ServicePointManager]::SecurityProtocol =
        [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
} catch { }

$work = Join-Path ([System.IO.Path]::GetTempPath()) ("verify-release-" + [guid]::NewGuid().ToString("N"))
$exitCode = 0

try {
    New-Item -ItemType Directory -Path $work -Force | Out-Null

    $sumsPath = Join-Path $work "SHA256SUMS.txt"
    $bundlePath = Join-Path $work "SHA256SUMS.txt.bundle"
    $ascPath = Join-Path $work "SHA256SUMS.txt.asc"

    Write-Host "== downloading SHA256SUMS + signatures for $Tag"
    try {
        Invoke-WebRequest -Uri "$base/SHA256SUMS.txt" -OutFile $sumsPath -UseBasicParsing
    } catch {
        throw "failed to download $base/SHA256SUMS.txt : $($_.Exception.Message)"
    }
    try {
        Invoke-WebRequest -Uri "$base/SHA256SUMS.txt.bundle" -OutFile $bundlePath -UseBasicParsing
    } catch {
        throw "failed to download $base/SHA256SUMS.txt.bundle : $($_.Exception.Message)"
    }

    Write-Host "== cosign keyless signature over the checksum file"
    $cosign = Get-Command cosign -ErrorAction SilentlyContinue
    if (-not $cosign) {
        throw "cosign not found in PATH. Install it from https://docs.sigstore.dev/cosign/installation/ and retry."
    }
    $cosignArgs = @(
        "verify-blob",
        "--bundle", $bundlePath,
        "--certificate-identity-regexp", "https://github.com/$repo/.github/workflows/release.yml@.*",
        "--certificate-oidc-issuer", "https://token.actions.githubusercontent.com",
        $sumsPath
    )
    & cosign @cosignArgs
    if ($LASTEXITCODE -ne 0) {
        throw "cosign verify-blob failed (exit code $LASTEXITCODE)"
    }
    Write-Host "   signature OK"

    # Optional GPG signature: mirrors verify-release.sh only when the release
    # publishes SHA256SUMS.txt.asc and gpg is available locally.
    $ascDownloaded = $false
    try {
        Invoke-WebRequest -Uri "$base/SHA256SUMS.txt.asc" -OutFile $ascPath -UseBasicParsing
        $ascDownloaded = $true
    } catch {
        $ascDownloaded = $false
    }
    if ($ascDownloaded) {
        $gpg = Get-Command gpg -ErrorAction SilentlyContinue
        if ($gpg) {
            Write-Host "== GPG signature over the checksum file"
            & gpg --verify $ascPath $sumsPath
            if ($LASTEXITCODE -ne 0) {
                throw "gpg --verify failed (exit code $LASTEXITCODE)"
            }
            Write-Host "   gpg signature OK"
        } else {
            Write-Host "== GPG signature published, but gpg not found in PATH; skipping optional GPG check"
        }
    }

    if (-not [string]::IsNullOrWhiteSpace($Artifact)) {
        Write-Host "== checksum of $Artifact"
        if (-not (Test-Path -LiteralPath $Artifact -PathType Leaf)) {
            throw "artifact file not found: $Artifact"
        }
        $artifactName = Split-Path -Leaf $Artifact
        $expected = $null
        foreach ($line in Get-Content -LiteralPath $sumsPath) {
            if ($line -match '^([0-9a-fA-F]{64})\s+\*?(.+?)\s*$') {
                if ($matches[2] -ceq $artifactName) {
                    $expected = $matches[1]
                    break
                }
            }
        }
        if (-not $expected) {
            throw "artifact $artifactName is not listed in SHA256SUMS.txt"
        }
        $actual = (Get-FileHash -LiteralPath $Artifact -Algorithm SHA256).Hash
        if ($expected -ine $actual) {
            throw "MISMATCH: expected $expected, got $actual"
        }
        Write-Host "   checksum OK"
    }

    Write-Host "All verifications passed."
} catch {
    Write-Host "ERROR: $($_.Exception.Message)" -ForegroundColor Red
    $exitCode = 1
} finally {
    $ProgressPreference = $progressWas
    if (Test-Path -LiteralPath $work) {
        Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    }
}

exit $exitCode
