#Requires -Version 7.0
# Keeps four build folders under a size limit. Run it from anywhere:
#   pwsh -File scripts\clean-target.ps1            clean when a folder is over its limit
#   pwsh -File scripts\clean-target.ps1 -DryRun    only print what would be deleted
#
# It runs after every build: scripts\build.ps1 calls it at its end, and a Claude Code hook
# (.claude\settings.json) runs it after every cargo build, test or run command (-FromHook).
#
# The limits:
#   target\debug    15 GB   build files of the debug and test builds
#   target\release  10 GB   build files of the release builds
#   target\dist     10 GB   build files of the dist builds (the exes that ship)
#   target\tmp       5 GB   folders the tests leave behind
# Only the parts below count toward a limit: the exes next to them do not.
#
# When a folder is over its limit, the parts that were used longest ago are deleted first,
# until the folder is under the limit again. A part is:
#   target\debug, release, dist    one compiled crate (build\<crate>\<hash>) or one incremental
#                                  cache (incremental\<name>)
#   target\tmp                     one top-level entry
# Cargo rebuilds a deleted crate the next time it is needed. Parts used in the last hour are never
# deleted, so the build that just ran stays whole. Only build\ and incremental\ are touched in
# target\debug, target\release and target\dist: the exes next to them (penssh.exe) are never
# deleted.
# target\preview is never touched.
# Nothing is cleaned while a cargo command of this project is running (its lock files are held),
# so a running build or test is safe. Builds of other projects do not matter.
#
# Adapted from scripts\clean-target.ps1 of PenDevo (same owner).
#
# -DebugLimitGB, -ReleaseLimitGB (also target\dist) and -TmpLimitGB change the limits for one run,
# -KeepRecentHours the "last hour".
param(
    [switch] $DryRun,
    [switch] $FromHook,
    [double] $DebugLimitGB = 15,
    [double] $ReleaseLimitGB = 10,
    [double] $TmpLimitGB = 5,
    [double] $KeepRecentHours = 1,
    # Another target folder, only for trying the script on a copy.
    [string] $TargetFolder = ""
)

$ErrorActionPreference = "Stop"

$DebugLimitBytes = [long]($DebugLimitGB * 1GB)
$ReleaseLimitBytes = [long]($ReleaseLimitGB * 1GB)
$TmpLimitBytes = [long]($TmpLimitGB * 1GB)

$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$target = Join-Path $root "target"
if ($TargetFolder -ne "") {
    $target = $TargetFolder
}

# In hook mode, Claude Code sends the tool call as JSON on stdin. Only a cargo command that
# builds (build, test, run, check, clippy, nextest) is a reason to clean.
if ($FromHook) {
    $hookInput = [Console]::In.ReadToEnd()
    $command = ""
    try {
        $command = [string]((ConvertFrom-Json $hookInput).tool_input.command)
    } catch {
        exit 0
    }
    if ($command -notmatch '\bcargo(\.exe)?\s+(\+\S+\s+)?(build|b|test|t|run|r|check|c|clippy|nextest)\b') {
        exit 0
    }
}

$messages = New-Object System.Collections.Generic.List[string]

<#
.SYNOPSIS
Prints a line, or keeps it for the hook's summary when running as a hook.
.PARAMETER Text
The line to print.
#>
function Write-Line([string] $Text) {
    $messages.Add($Text)
    if (-not $FromHook) {
        Write-Host $Text
    }
}

<#
.SYNOPSIS
Formats a byte count as GB with one decimal.
.PARAMETER Bytes
The size in bytes.
.OUTPUTS
A string such as "12.3 GB".
#>
function Format-Size([long] $Bytes) {
    return ("{0:N1} GB" -f ($Bytes / 1GB))
}

<#
.SYNOPSIS
Measures a file or folder: total size and the last time anything in it was used
(a file read or written, or a folder's content changed).
Links (junctions, symlinks) are not followed: they count as zero bytes.
.PARAMETER Item
The FileSystemInfo of the file or folder.
.OUTPUTS
An object with Size (bytes) and LastUse (UTC time).
#>
function Measure-Part([System.IO.FileSystemInfo] $Item) {
    $size = [long]0
    $lastUse = [datetime]::MinValue
    $pending = New-Object System.Collections.Generic.Stack[System.IO.FileSystemInfo]
    $pending.Push($Item)
    while ($pending.Count -gt 0) {
        $current = $pending.Pop()
        # A folder's access time changes whenever it is listed (this script lists it too),
        # so only a file's access time says that Cargo or a test really used it.
        $used = $current.LastWriteTimeUtc
        if ($current -is [System.IO.FileInfo] -and $current.LastAccessTimeUtc -gt $used) {
            $used = $current.LastAccessTimeUtc
        }
        if ($used -gt $lastUse) {
            $lastUse = $used
        }
        if (($current.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
            continue
        }
        if ($current -is [System.IO.DirectoryInfo]) {
            foreach ($child in $current.EnumerateFileSystemInfos()) {
                $pending.Push($child)
            }
        } else {
            $size += $current.Length
        }
    }
    return [pscustomobject]@{ Size = $size; LastUse = $lastUse }
}

<#
.SYNOPSIS
Deletes a file or folder. A link inside it is removed as a link: what it points at is kept.
.PARAMETER Item
The FileSystemInfo of the file or folder.
#>
function Remove-Part([System.IO.FileSystemInfo] $Item) {
    $isLink = ($Item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0
    if ($Item -is [System.IO.DirectoryInfo]) {
        if (-not $isLink) {
            foreach ($child in $Item.EnumerateFileSystemInfos()) {
                Remove-Part $child
            }
        }
        $Item.Attributes = [System.IO.FileAttributes]::Directory
        [System.IO.Directory]::Delete($Item.FullName, $false)
    } else {
        $Item.Attributes = [System.IO.FileAttributes]::Normal
        [System.IO.File]::Delete($Item.FullName)
    }
}

<#
.SYNOPSIS
Brings one folder under its limit by deleting its least recently used parts.
.PARAMETER Name
The folder's name for the messages, such as "target\debug".
.PARAMETER Folder
The full path of the folder.
.PARAMETER Parts
The FileSystemInfo of each part that may be deleted.
.PARAMETER LimitBytes
The size the folder must get under.
#>
function Invoke-Cleanup([string] $Name, [string] $Folder, [System.IO.FileSystemInfo[]] $Parts, [long] $LimitBytes) {
    if (-not (Test-Path -LiteralPath $Folder)) {
        return
    }
    $measured = foreach ($part in $Parts) {
        $info = Measure-Part $part
        [pscustomobject]@{ Item = $part; Size = $info.Size; LastUse = $info.LastUse }
    }
    $total = [long]0
    foreach ($entry in $measured) {
        $total += $entry.Size
    }
    if ($total -le $LimitBytes) {
        if (-not $FromHook) {
            Write-Line ("{0}: {1} of build files, under the {2} limit." -f $Name, (Format-Size $total), (Format-Size $LimitBytes))
        }
        return
    }

    $keepAfter = [datetime]::UtcNow.AddHours(-$KeepRecentHours)

    $freed = [long]0
    $count = 0
    foreach ($entry in ($measured | Sort-Object LastUse)) {
        if ($total - $freed -le $LimitBytes) {
            break
        }
        if ($entry.LastUse -gt $keepAfter) {
            break
        }
        if (-not $DryRun) {
            try {
                Remove-Part $entry.Item
            } catch {
                Write-Line ("{0}: could not delete {1}: {2}" -f $Name, $entry.Item.FullName, $_.Exception.Message)
                continue
            }
        }
        $freed += $entry.Size
        $count += 1
    }

    $verb = "Deleted"
    if ($DryRun) {
        $verb = "Would delete"
    }
    $line = "{0}: {1} of build files, over the {2} limit. {3} {4} parts, {5}; now {6}." -f $Name, (Format-Size $total), (Format-Size $LimitBytes), $verb, $count, (Format-Size $freed), (Format-Size ($total - $freed))
    if ($total - $freed -gt $LimitBytes) {
        $line += " Still over: the rest was used in the last hour."
    }
    Write-Line $line
}

<#
.SYNOPSIS
Tells whether a cargo command of this project is running: Cargo holds a lock on its lock files
in target\debug, target\release or target\dist for as long as it works there.
.OUTPUTS
$true when one of the lock files is held.
#>
function Test-CargoRunning {
    foreach ($profileName in @("debug", "release", "dist")) {
        foreach ($lockName in @(".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock")) {
            $path = Join-Path (Join-Path $target $profileName) $lockName
            if (-not (Test-Path -LiteralPath $path)) {
                continue
            }
            $stream = $null
            try {
                $stream = [System.IO.File]::Open($path, "Open", "ReadWrite", "ReadWrite")
                $stream.Lock(0, 1)
                $stream.Unlock(0, 1)
            } catch {
                return $true
            } finally {
                if ($stream) {
                    $stream.Dispose()
                }
            }
        }
    }
    return $false
}

<#
.SYNOPSIS
Lists the parts of a profile folder (target\debug, target\release or target\dist) that may be
deleted:
each compiled crate (build\<crate>\<hash>) and each incremental cache (incremental\<name>).
.PARAMETER ProfileFolder
The full path of the profile folder.
.OUTPUTS
The FileSystemInfo of each part.
#>
function Get-BuildParts([string] $ProfileFolder) {
    $parts = @()
    foreach ($crate in (Get-ChildItem -LiteralPath (Join-Path $ProfileFolder "build") -Directory -Force -ErrorAction SilentlyContinue)) {
        $parts += @(Get-ChildItem -LiteralPath $crate.FullName -Force -ErrorAction SilentlyContinue)
    }
    $parts += @(Get-ChildItem -LiteralPath (Join-Path $ProfileFolder "incremental") -Force -ErrorAction SilentlyContinue)
    return $parts
}

if (Test-CargoRunning) {
    Write-Line "clean-target: skipped, a cargo command of this project is still running."
} else {
    $debug = Join-Path $target "debug"
    Invoke-Cleanup "target\debug" $debug (Get-BuildParts $debug) $DebugLimitBytes

    $release = Join-Path $target "release"
    Invoke-Cleanup "target\release" $release (Get-BuildParts $release) $ReleaseLimitBytes

    $dist = Join-Path $target "dist"
    Invoke-Cleanup "target\dist" $dist (Get-BuildParts $dist) $ReleaseLimitBytes

    $tmp = Join-Path $target "tmp"
    $tmpParts = @(Get-ChildItem -LiteralPath $tmp -Force -ErrorAction SilentlyContinue)
    Invoke-Cleanup "target\tmp" $tmp $tmpParts $TmpLimitBytes
}

# A hook shows its summary to the user only when something happened.
if ($FromHook -and $messages.Count -gt 0) {
    @{ systemMessage = ($messages -join "`n") } | ConvertTo-Json -Compress
}
exit 0
