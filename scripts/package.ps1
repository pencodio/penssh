<#
.SYNOPSIS
    Builds the portable zip dist\penssh-<version>-windows-x64.zip and its SHA-256 file.

.DESCRIPTION
    Run it from anywhere. It expects the exes to be built already with the dist profile
    (scripts\build.ps1 build --profile dist -p penssh -p penssh-cli, or the same cargo build in
    CI): penssh.exe and, in the same folder, the
    penssh command penssh-cli.exe and its askpass helper penssh-askpass.exe, which the zip holds
    as cli\penssh.exe and cli\penssh-askpass.exe (docs/spec.md,
    Milestone 11). It also expects `cargo-about` to be installed (cargo install cargo-about
    --locked --features cli). What goes into the zip is listed in docs/spec.md, "What the zip
    holds", plus the cli folder; scripts\check-package.ps1 checks it.
    It runs cargo (cargo about), so it calls scripts\clean-target.ps1 at its end.

.PARAMETER Version
    Version for the file name. Default: the version in the root Cargo.toml.

.PARAMETER Exe
    Path to penssh.exe. Default: the newer of target\x86_64-pc-windows-msvc\dist\penssh.exe and
    target\dist\penssh.exe. penssh-cli.exe and penssh-askpass.exe are taken from the same
    folder.
#>
param(
    [string]$Version = "",
    [string]$Exe = ""
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

try {
    if ($Version -eq "") {
        $match = Select-String -Path "Cargo.toml" -Pattern '^version = "(.+)"' | Select-Object -First 1
        $Version = $match.Matches[0].Groups[1].Value
    }
    if ($Exe -eq "") {
        # The newest of the two: a stale --target build must not win over a fresh plain build.
        $candidates = @(
            "target\x86_64-pc-windows-msvc\dist\penssh.exe",
            "target\dist\penssh.exe"
        )
        $newestTime = [datetime]::MinValue
        foreach ($candidate in $candidates) {
            if (Test-Path $candidate) {
                $candidateTime = (Get-Item $candidate).LastWriteTimeUtc
                if ($candidateTime -gt $newestTime) {
                    $newestTime = $candidateTime
                    $Exe = $candidate
                }
            }
        }
    }
    if ($Exe -eq "" -or -not (Test-Path $Exe)) {
        throw "penssh.exe not found. Build it first: scripts\build.ps1 build --profile dist -p penssh -p penssh-cli"
    }

    # A stale exe is the likely mistake of a dry run: refuse an exe older than the sources.
    $exeTime = (Get-Item $Exe).LastWriteTimeUtc
    $newestSource = Get-Item "Cargo.lock"
    $newestCrateFile = Get-ChildItem -Path "crates" -Recurse -File |
        Sort-Object LastWriteTimeUtc -Descending |
        Select-Object -First 1
    if ($null -ne $newestCrateFile -and $newestCrateFile.LastWriteTimeUtc -gt $newestSource.LastWriteTimeUtc) {
        $newestSource = $newestCrateFile
    }
    if ($exeTime -lt $newestSource.LastWriteTimeUtc) {
        throw "penssh.exe is older than the sources. Build it again: scripts\build.ps1 build --profile dist -p penssh -p penssh-cli"
    }
    $cliExe = Join-Path (Split-Path -Parent $Exe) "penssh-cli.exe"
    if (-not (Test-Path $cliExe)) {
        throw "penssh-cli.exe not found next to penssh.exe. Build it first: scripts\build.ps1 build --profile dist -p penssh -p penssh-cli"
    }
    if ((Get-Item $cliExe).LastWriteTimeUtc -lt $newestSource.LastWriteTimeUtc) {
        throw "penssh-cli.exe is older than the sources. Build it again: scripts\build.ps1 build --profile dist -p penssh -p penssh-cli"
    }
    # The askpass helper of password profiles, built from the same crate.
    $askpassExe = Join-Path (Split-Path -Parent $Exe) "penssh-askpass.exe"
    if (-not (Test-Path $askpassExe)) {
        throw "penssh-askpass.exe not found next to penssh.exe. Build it first: scripts\build.ps1 build --profile dist -p penssh -p penssh-cli"
    }
    if ((Get-Item $askpassExe).LastWriteTimeUtc -lt $newestSource.LastWriteTimeUtc) {
        throw "penssh-askpass.exe is older than the sources. Build it again: scripts\build.ps1 build --profile dist -p penssh -p penssh-cli"
    }

    $name = "penssh-$Version-windows-x64"
    $dist = Join-Path $root "dist"
    $stage = Join-Path $dist $name
    $zip = Join-Path $dist "$name.zip"

    if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
    if (Test-Path $zip) { Remove-Item -Force $zip }
    New-Item -ItemType Directory -Force $stage | Out-Null

    # Third-party notices for every crate that goes into the exe (the manifest path makes it
    # the app crate; the root Cargo.toml is a virtual workspace). The penssh command's crates
    # and its helper's crates (penssh-core, serde, serde_json, zeroize, windows-sys) are all in the
    # app too.
    $notices = Join-Path $stage "THIRD-PARTY-NOTICES.html"
    & cargo about generate --fail --locked -c about.toml -m crates/app/Cargo.toml about.hbs -o $notices
    if ($LASTEXITCODE -ne 0) { throw "cargo about failed" }
    $noticesText = [System.IO.File]::ReadAllText($notices)
    $noticesText = $noticesText.Replace("@VERSION@", $Version)
    [System.IO.File]::WriteAllText($notices, $noticesText, (New-Object System.Text.UTF8Encoding($false)))

    Copy-Item $Exe (Join-Path $stage "penssh.exe")
    # Cargo builds the command as penssh-cli.exe; typing "penssh" runs it once cli\ is on PATH.
    New-Item -ItemType Directory -Force (Join-Path $stage "cli") | Out-Null
    Copy-Item $cliExe (Join-Path $stage "cli\penssh.exe")
    # ssh runs it for password profiles; penssh ssh finds it next to itself.
    Copy-Item $askpassExe (Join-Path $stage "cli\penssh-askpass.exe")
    Copy-Item "LICENSE" $stage
    Copy-Item "README.md" $stage
    Copy-Item "CHANGELOG.md" $stage
    Copy-Item "LICENSES" (Join-Path $stage "LICENSES") -Recurse
    Copy-Item "crates\app\assets\fonts\OFL.txt" (Join-Path $stage "LICENSES\Noto-fonts-OFL.txt")
    New-Item -ItemType Directory -Force (Join-Path $stage "docs") | Out-Null
    Copy-Item "docs\guide" (Join-Path $stage "docs\guide") -Recurse

    # Zip written entry by entry so the names use "/" in Windows PowerShell 5.1 too (its
    # Compress-Archive and ZipFile.CreateFromDirectory write "\", which other tools mishandle).
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [System.IO.Compression.ZipFile]::Open($zip, [System.IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($file in Get-ChildItem -Path $stage -Recurse -File) {
            $entryName = $name + "/" + $file.FullName.Substring($stage.Length + 1).Replace("\", "/")
            [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $archive, $file.FullName, $entryName, [System.IO.Compression.CompressionLevel]::Optimal)
        }
    }
    finally {
        $archive.Dispose()
    }

    $hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
    "$hash  $name.zip" | Set-Content -Path "$zip.sha256" -Encoding ascii

    Remove-Item -Recurse -Force $stage

    Write-Host "Zip:    $zip"
    Write-Host "SHA256: $hash"
}
finally {
    & pwsh -NoProfile -File (Join-Path $root "scripts\clean-target.ps1")
}
