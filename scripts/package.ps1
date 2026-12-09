<#
.SYNOPSIS
    Builds the portable zip dist\penssh-<version>-windows-x64.zip and its SHA-256 file.

.DESCRIPTION
    Run it from anywhere. It expects `cargo build --release -p penssh` to be done already and
    `cargo-about` to be installed. The zip holds penssh.exe, LICENSE, LICENSES\,
    THIRD-PARTY-NOTICES.html and README.md.

.PARAMETER Version
    Version for the file name. Default: the version in the root Cargo.toml.

.PARAMETER Exe
    Path to penssh.exe. Default: target\x86_64-pc-windows-msvc\release\penssh.exe, then
    target\release\penssh.exe.
#>
param(
    [string]$Version = "",
    [string]$Exe = ""
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

if ($Version -eq "") {
    $match = Select-String -Path "Cargo.toml" -Pattern '^version = "(.+)"' | Select-Object -First 1
    $Version = $match.Matches[0].Groups[1].Value
}

if ($Exe -eq "") {
    $candidates = @(
        "target\x86_64-pc-windows-msvc\release\penssh.exe",
        "target\release\penssh.exe"
    )
    foreach ($candidate in $candidates) {
        if (Test-Path $candidate) {
            $Exe = $candidate
            break
        }
    }
}
if ($Exe -eq "" -or -not (Test-Path $Exe)) {
    throw "penssh.exe not found. Run: cargo build --release -p penssh"
}

$name = "penssh-$Version-windows-x64"
$dist = Join-Path $root "dist"
$stage = Join-Path $dist $name
$zip = Join-Path $dist "$name.zip"

if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
if (Test-Path $zip) { Remove-Item -Force $zip }
New-Item -ItemType Directory -Force $stage | Out-Null

# Third-party notices for every crate that goes into the exe.
cargo about generate --fail --locked about.hbs --output-file (Join-Path $stage "THIRD-PARTY-NOTICES.html")
if ($LASTEXITCODE -ne 0) { throw "cargo about failed" }

Copy-Item $Exe (Join-Path $stage "penssh.exe")
Copy-Item "LICENSE" $stage
Copy-Item "README.md" $stage
Copy-Item "LICENSES" (Join-Path $stage "LICENSES") -Recurse

Compress-Archive -Path $stage -DestinationPath $zip

$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
"$hash  $name.zip" | Set-Content -Path "$zip.sha256" -Encoding ascii

Write-Host "Zip:    $zip"
Write-Host "SHA256: $hash"
