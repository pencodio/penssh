# Runs cargo, then keeps target\debug, target\release and target\tmp under their size limits
# (scripts\clean-target.ps1). Run it from anywhere:
#   powershell -ExecutionPolicy Bypass -File scripts\build.ps1
#       builds the release exes: cargo build --release -p penssh -p penssh-cli (penssh-cli
#       builds penssh-cli.exe and penssh-askpass.exe)
#   powershell -ExecutionPolicy Bypass -File scripts\build.ps1 <cargo arguments>
#       any cargo command, for example: test --workspace --all-features
#                                       build -p penssh --features design-preview
# The toolchain comes from rust-toolchain.toml. The exit code is cargo's. The cleanup runs even
# when cargo fails.
#
# Adapted from scripts\build.ps1 of PenDevo (same owner).

$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
Set-Location $root

$cargoArgs = @($args)
if ($cargoArgs.Count -eq 0) {
    $cargoArgs = @("build", "--release", "-p", "penssh", "-p", "penssh-cli")
}

Write-Host ("cargo " + ($cargoArgs -join " ")) -ForegroundColor Cyan
& cargo @cargoArgs
$cargoExit = $LASTEXITCODE

& pwsh -NoProfile -File (Join-Path $root "scripts\clean-target.ps1")

exit $cargoExit
