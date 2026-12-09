# Renders design screens and the matching app screens to PNG, to compare them side by side.
#
#   .\design\render.ps1                # every screen
#   .\design\render.ps1 2.1 2.5b       # only these screens
#
# Mockups:  target\preview\<screen>-mockup.png  (Microsoft Edge, headless)
# App:      target\preview\<screen>-app.png     (penssh.exe --preview, needs a build with
#           `cargo build -p penssh --features design-preview`)
# Both are drawn at scale 1, so one CSS pixel is one Slint logical pixel.

param([Parameter(ValueFromRemainingArguments = $true)] [string[]] $Screens)

$repo = Split-Path -Parent $PSScriptRoot
$out = Join-Path $repo 'target\preview'
New-Item -ItemType Directory -Force $out | Out-Null

$edge = @(
    "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe",
    "$env:ProgramFiles\Microsoft\Edge\Application\msedge.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
$app = Join-Path $repo 'target\debug\penssh.exe'

$files = Get-ChildItem (Join-Path $repo 'design\screens') -Filter '*.html' | Where-Object { $_.Name -ne 'index.html' }
foreach ($file in $files) {
    $screen = ($file.BaseName -split '-')[0]
    if ($Screens -and ($Screens -notcontains $screen)) { continue }

    $html = Get-Content $file.FullName -Raw
    $size = [regex]::Match($html, 'name="penssh-size" content="(\d+)x(\d+)"')
    $width = $size.Groups[1].Value
    $height = $size.Groups[2].Value

    $mockup = Join-Path $out "$screen-mockup.png"
    $url = 'file:///' + ($file.FullName -replace '\\', '/')
    & $edge --headless=new --disable-gpu --hide-scrollbars --force-device-scale-factor=1 `
        "--window-size=$width,$height" "--screenshot=$mockup" $url 2>$null | Out-Null

    if (Test-Path $app) {
        $env:SLINT_SCALE_FACTOR = '1'
        & $app --preview $screen --screenshot (Join-Path $out "$screen-app.png")
    }
}
