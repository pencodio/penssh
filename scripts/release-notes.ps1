<#
.SYNOPSIS
    Prints, or writes to a file, the release notes of one version from CHANGELOG.md.

.DESCRIPTION
    The notes are the lines between the heading "## <Version> - ..." and the next "## " heading,
    without the heading itself. It stops with exit code 1 and one line on stderr when the
    changelog has no section for the version, the section is still marked "unreleased", or the
    section is empty. It runs no cargo.

.PARAMETER Version
    The version to look for, for example 0.1.0 (no leading v).

.PARAMETER Output
    File to write the notes to (UTF-8, no BOM). Without it the notes go to the output.

.PARAMETER Changelog
    Path to the changelog. Default: CHANGELOG.md in the repo root. Used by the tests.
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$Version,
    [string]$Output = "",
    [string]$Changelog = ""
)

$root = Split-Path -Parent $PSScriptRoot
if ($Changelog -eq "") {
    $Changelog = Join-Path $root "CHANGELOG.md"
}

<#
.SYNOPSIS
    Prints one line on stderr and ends the script with exit code 1.

.PARAMETER Message
    The error text.
#>
function Stop-WithError {
    param([string]$Message)
    [Console]::Error.WriteLine($Message)
    exit 1
}

if (-not (Test-Path $Changelog)) {
    Stop-WithError "CHANGELOG.md not found"
}

$headingStart = "## $Version - "
$lines = Get-Content -Path $Changelog -Encoding UTF8
$sectionLines = @()
$heading = $null
foreach ($line in $lines) {
    if ($null -eq $heading) {
        if ($line.StartsWith($headingStart)) {
            $heading = $line
        }
        continue
    }
    if ($line.StartsWith("## ")) {
        break
    }
    $sectionLines += $line
}

if ($null -eq $heading) {
    Stop-WithError "CHANGELOG.md has no section for $Version"
}
if ($heading -match "unreleased") {
    Stop-WithError "The section for $Version is still marked unreleased"
}

$notes = (($sectionLines -join "`n")).Trim()
if ($notes -eq "") {
    Stop-WithError "The section for $Version is empty"
}

if ($Output -eq "") {
    Write-Output $notes
} else {
    $outputPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)
    $folder = Split-Path -Parent $outputPath
    if ($folder -ne "" -and -not (Test-Path $folder)) {
        New-Item -ItemType Directory -Force $folder | Out-Null
    }
    [System.IO.File]::WriteAllText($outputPath, $notes + "`n", (New-Object System.Text.UTF8Encoding($false)))
}
