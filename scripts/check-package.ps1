<#
.SYNOPSIS
    Smoke test for the release zip made by scripts\package.ps1. Prints "OK" (exit 0) or one
    "FAIL: <what>" line per failed check (exit 1).

.DESCRIPTION
    Unpacks the zip into a new folder under target\tmp (deleted at the end) and checks: the file
    list is exactly the seven files of docs/spec.md "What the zip holds", the .sha256 file
    matches, the exe's FileVersion starts with the Cargo version, "penssh-cli.exe --version"
    prints "penssh <Cargo version>", penssh-askpass.exe refuses a prompt that is not a password
    prompt, the third-party notices name the crates that must be there and none that must not,
    and the two licence files hold their key text.
    It runs no cargo.

.PARAMETER Zip
    The zip to check. Default: dist\penssh-<Cargo version>-windows-x64.zip.

.PARAMETER Launch
    Also start the unpacked penssh.exe, check that it keeps running with the main window titled
    "PenSSH", then close it. Local use only, never in CI. Only the process this script started
    is closed, by its id. The process gets its own APPDATA and LOCALAPPDATA (new folders inside
    the work folder), so its start work never sees or changes the user's records, the copy of
    the penssh command in %LOCALAPPDATA%\penssh\cli or the user PATH.
#>
param(
    [string]$Zip = "",
    [switch]$Launch
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$failures = New-Object System.Collections.Generic.List[string]

<#
.SYNOPSIS
    Records one failed check and prints it.

.PARAMETER What
    What is wrong, in a few words.
#>
function Add-Failure {
    param([string]$What)
    $failures.Add($What)
    Write-Host "FAIL: $What"
}

<#
.SYNOPSIS
    Reads a text file as UTF-8, or returns an empty string when it is missing.

.PARAMETER Path
    The file to read.

.OUTPUTS
    The file's text.
#>
function Read-TextOrEmpty {
    param([string]$Path)
    if (-not (Test-Path $Path)) {
        return ""
    }
    return [System.IO.File]::ReadAllText($Path)
}

$match = Select-String -Path "Cargo.toml" -Pattern '^version = "(.+)"' | Select-Object -First 1
$version = $match.Matches[0].Groups[1].Value
if ($Zip -eq "") {
    $Zip = Join-Path $root "dist\penssh-$version-windows-x64.zip"
}
if (-not (Test-Path $Zip)) {
    throw "Zip not found: $Zip. Run scripts\package.ps1 first."
}
$Zip = (Resolve-Path $Zip).Path
$name = [System.IO.Path]::GetFileNameWithoutExtension($Zip)

Add-Type -AssemblyName System.IO.Compression.FileSystem

# The file list: exactly these files.
$expected = New-Object System.Collections.Generic.List[string]
foreach ($file in @(
        "penssh.exe", "penssh-cli.exe", "penssh-askpass.exe", "LICENSE",
        "LICENSES/e-sh-MIT.txt", "LICENSES/Noto-fonts-OFL.txt", "THIRD-PARTY-NOTICES.html")) {
    $expected.Add("$name/$file")
}

$archive = [System.IO.Compression.ZipFile]::OpenRead($Zip)
try {
    $actual = New-Object System.Collections.Generic.List[string]
    foreach ($entry in $archive.Entries) {
        if (-not $entry.FullName.EndsWith("/")) {
            $actual.Add($entry.FullName)
        }
    }
}
finally {
    $archive.Dispose()
}
foreach ($file in $expected) {
    if (-not $actual.Contains($file)) {
        Add-Failure "missing from the zip: $file"
    }
}
foreach ($file in $actual) {
    if (-not $expected.Contains($file)) {
        Add-Failure "not expected in the zip: $file"
    }
}

# The checksum file.
$sumFile = "$Zip.sha256"
if (-not (Test-Path $sumFile)) {
    Add-Failure "checksum file missing: $sumFile"
} else {
    $sumLine = (Get-Content -Path $sumFile -TotalCount 1)
    $actualHash = (Get-FileHash $Zip -Algorithm SHA256).Hash.ToLower()
    $expectedLine = "$actualHash  $name.zip"
    if ($sumLine -ne $expectedLine) {
        Add-Failure "the .sha256 file does not match the zip (expected: $expectedLine)"
    }
}

$work = Join-Path $root ("target\tmp\check-package-" + [guid]::NewGuid().ToString("N"))
$process = $null
try {
    New-Item -ItemType Directory -Force $work | Out-Null
    [System.IO.Compression.ZipFile]::ExtractToDirectory($Zip, $work)
    $folder = Join-Path $work $name

    $exe = Join-Path $folder "penssh.exe"
    if (Test-Path $exe) {
        $fileVersion = (Get-Item $exe).VersionInfo.FileVersion
        if ($null -eq $fileVersion -or -not $fileVersion.StartsWith($version)) {
            Add-Failure "penssh.exe FileVersion is '$fileVersion', expected it to start with $version"
        }
    }

    # The penssh command answers on its own, without a PenSSH or any file of the user.
    $cliExe = Join-Path $folder "penssh-cli.exe"
    if (Test-Path $cliExe) {
        $cliVersion = (& $cliExe --version | Out-String).Trim()
        if ($LASTEXITCODE -ne 0 -or $cliVersion -ne "penssh $version") {
            Add-Failure "penssh-cli.exe --version printed '$cliVersion' (exit $LASTEXITCODE), expected 'penssh $version'"
        }
    }

    # The askpass helper refuses a host key question at once, without asking any PenSSH.
    $askpassExe = Join-Path $folder "penssh-askpass.exe"
    if (Test-Path $askpassExe) {
        $start = New-Object System.Diagnostics.ProcessStartInfo
        $start.FileName = $askpassExe
        $start.Arguments = '"Are you sure you want to continue connecting (yes/no)? "'
        $start.UseShellExecute = $false
        $start.RedirectStandardOutput = $true
        $start.RedirectStandardError = $true
        $askpass = [System.Diagnostics.Process]::Start($start)
        $askpassOut = $askpass.StandardOutput.ReadToEnd()
        $askpassErr = $askpass.StandardError.ReadToEnd().Trim()
        $askpass.WaitForExit()
        $refusal = "penssh-askpass: PenSSH answers only password prompts."
        if ($askpass.ExitCode -ne 1 -or $askpassOut -ne "" -or $askpassErr -ne $refusal) {
            Add-Failure "penssh-askpass.exe printed '$askpassErr' (exit $($askpass.ExitCode)) for a host key question, expected '$refusal' and exit 1"
        }
    }

    # Match the markup (a crate is a ">name 1.2.3<" link, the heading is "<h1>PenSSH <version>:"),
    # so "ring" inside "during" or the version inside a crate's version cannot pass.
    $notices = Read-TextOrEmpty (Join-Path $folder "THIRD-PARTY-NOTICES.html")
    foreach ($crate in @("eframe", "egui", "russh", "tokio", "ring")) {
        if (-not ($notices -match ('>' + [regex]::Escape($crate) + ' [0-9][^<]*</a>'))) {
            Add-Failure "THIRD-PARTY-NOTICES.html does not list the crate $crate"
        }
    }
    foreach ($crate in @("penssh-core", "egui_kittest")) {
        if ($notices -match ('>' + [regex]::Escape($crate) + ' [0-9][^<]*</a>')) {
            Add-Failure "THIRD-PARTY-NOTICES.html lists the crate $crate"
        }
    }
    if ($notices.Contains("{{") -or $notices.Contains("@VERSION@")) {
        Add-Failure "THIRD-PARTY-NOTICES.html has a template marker left in it"
    }
    if (-not $notices.Contains("<h1>PenSSH ${version}:")) {
        Add-Failure "THIRD-PARTY-NOTICES.html heading does not say 'PenSSH $version'"
    }

    $eSh = Read-TextOrEmpty (Join-Path $folder "LICENSES\e-sh-MIT.txt")
    if (-not $eSh.Contains("Copyright (c) 2026 Nexetry")) {
        Add-Failure "LICENSES\e-sh-MIT.txt lacks 'Copyright (c) 2026 Nexetry'"
    }
    $ofl = Read-TextOrEmpty (Join-Path $folder "LICENSES\Noto-fonts-OFL.txt")
    if (-not $ofl.Contains("SIL Open Font License")) {
        Add-Failure "LICENSES\Noto-fonts-OFL.txt lacks 'SIL Open Font License'"
    }

    if ($Launch -and (Test-Path $exe)) {
        $others = @(Get-Process -Name "penssh" -ErrorAction SilentlyContinue)
        if ($others.Count -gt 0) {
            Write-Warning "Another penssh.exe is running. The agent pipe is per user, so the test copy shows 'agent not running'. This is not a failure."
        }
        # Its own data folders: the start work (the copy of the command, PATH records) must not
        # touch the user's. USERPROFILE stays, so nothing else of the user's moves either way.
        $fakeAppData = Join-Path $work "appdata"
        $fakeLocalAppData = Join-Path $work "localappdata"
        New-Item -ItemType Directory -Force $fakeAppData | Out-Null
        New-Item -ItemType Directory -Force $fakeLocalAppData | Out-Null
        $launchStart = New-Object System.Diagnostics.ProcessStartInfo
        $launchStart.FileName = $exe
        $launchStart.WorkingDirectory = $folder
        $launchStart.UseShellExecute = $false
        $launchStart.EnvironmentVariables["APPDATA"] = $fakeAppData
        $launchStart.EnvironmentVariables["LOCALAPPDATA"] = $fakeLocalAppData
        $process = [System.Diagnostics.Process]::Start($launchStart)
        Start-Sleep -Seconds 5
        $process.Refresh()
        if ($process.HasExited) {
            Add-Failure "penssh.exe exited within 5 seconds (exit code $($process.ExitCode))"
        } elseif ($process.MainWindowTitle -ne "PenSSH") {
            Add-Failure "main window title is '$($process.MainWindowTitle)', expected 'PenSSH'"
        }
    }
}
finally {
    if ($null -ne $process -and -not $process.HasExited) {
        [void]$process.CloseMainWindow()
        if (-not $process.WaitForExit(10000)) {
            Add-Failure "penssh.exe did not exit after CloseMainWindow; stopping it by id $($process.Id)"
            Stop-Process -Id $process.Id -Force
        }
    }
    if (Test-Path $work) {
        Remove-Item -Recurse -Force $work
    }
}

if ($failures.Count -gt 0) {
    exit 1
}
Write-Host "OK"
exit 0
