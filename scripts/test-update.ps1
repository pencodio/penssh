<#
.SYNOPSIS
    Lets a real PenSSH update itself on this PC: crates\core\tests\update_real.rs
    (docs/spec.md, Milestone 19, "Tests").

.DESCRIPTION
    Run it from anywhere: powershell -ExecutionPolicy Bypass -File scripts\test-update.ps1
    Builds penssh.exe twice with the feature update-test (debug builds only): once as version
    99.0.0, then with the version of Cargo.toml. The test installs the second one in folders of
    its own under target\tmp and lets it update to the first one from a server on 127.0.0.1.
    PenSSH windows open and close for about a minute; a PenSSH that already runs is not touched.
    Afterwards target\debug\penssh.exe is a build with the feature, which changes nothing
    without the variables of the test.
#>

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$exes = Join-Path $root ("target\tmp\update-test-exes-" + [guid]::NewGuid().ToString("N"))

function Build-Version {
    param([string]$Folder)
    & cargo build -p penssh -p penssh-cli --features penssh/update-test
    if ($LASTEXITCODE -ne 0) { throw "the build failed" }
    $target = Join-Path $exes $Folder
    New-Item -ItemType Directory -Force $target | Out-Null
    Copy-Item "target\debug\penssh.exe", "target\debug\penssh-cli.exe", "target\debug\penssh-askpass.exe" $target
}

$testExit = 1
try {
    $env:PENSSH_TEST_VERSION = "99.0.0"
    Build-Version "new"
    Remove-Item Env:\PENSSH_TEST_VERSION
    Build-Version "old"
    $env:PENSSH_UPDATE_TEST_EXES = $exes
    & cargo test -p penssh-core --features update-test --test update_real -- --ignored --nocapture
    $testExit = $LASTEXITCODE
}
finally {
    Remove-Item Env:\PENSSH_TEST_VERSION, Env:\PENSSH_UPDATE_TEST_EXES -ErrorAction SilentlyContinue
    if (Test-Path $exes) { Remove-Item -Recurse -Force $exes }
    & pwsh -NoProfile -File (Join-Path $root "scripts\clean-target.ps1")
}
exit $testExit
