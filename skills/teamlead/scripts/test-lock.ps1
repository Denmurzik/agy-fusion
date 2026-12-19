<#
.SYNOPSIS
  Native Windows PowerShell repo-wide test/build lock with free-RAM check and tail-only log output.
.DESCRIPTION
  Direct PowerShell counterpart to `scripts/test-lock` (avoids pwsh -> bash.exe quoting bugs).
  Usage:
    pwsh -NoProfile -File "<skill dir>/scripts/test-lock.ps1" [--min-gb N] [--tail N] -- <command> [args...]
  Exit codes: command's own exit code; 75 = insufficient free RAM after 20 min; 64 = usage error.
#>

$ErrorActionPreference = 'Continue'
$rawArgs = @($args)

$minGbArg = $null
$tailN = 40
$cmdParts = @()

$i = 0
while ($i -lt $rawArgs.Count) {
    $tok = [string]$rawArgs[$i]
    if ($tok -eq '--min-gb' -or $tok -eq '-MinGb') {
        if ($i + 1 -ge $rawArgs.Count) {
            [Console]::Error.WriteLine('test-lock: --min-gb requires a value')
            exit 64
        }
        $minGbArg = [string]$rawArgs[$i + 1]
        $i += 2
        continue
    }
    if ($tok -eq '--tail' -or $tok -eq '-Tail') {
        if ($i + 1 -ge $rawArgs.Count) {
            [Console]::Error.WriteLine('test-lock: --tail requires a value')
            exit 64
        }
        $tailN = [int]$rawArgs[$i + 1]
        $i += 2
        continue
    }
    if ($tok -eq '--') {
        $i += 1
        if ($i -lt $rawArgs.Count) {
            $cmdParts = $rawArgs[$i..($rawArgs.Count - 1)]
        }
        break
    }
    $cmdParts = $rawArgs[$i..($rawArgs.Count - 1)]
    break
}

if ($cmdParts.Count -eq 0) {
    [Console]::Error.WriteLine('usage: test-lock.ps1 [--min-gb N] [--tail N] -- <command...>')
    exit 64
}

# Resolve repo-wide lock directory (shared across git worktrees)
$common = $null
try {
    $gitOut = & git rev-parse --git-common-dir 2>$null
    if ($LASTEXITCODE -eq 0 -and $gitOut) {
        $common = (Resolve-Path ($gitOut | Select-Object -First 1)).Path
    }
} catch {}
if (-not $common) {
    $common = [System.IO.Path]::GetTempPath()
}
$dir = Join-Path $common 'teamlead'
New-Item -ItemType Directory -Force -Path $dir | Out-Null

# Slots
$slots = 1
$slotsFile = Join-Path $dir 'slots'
$slotsRaw = if ($env:TEST_LOCK_SLOTS) { $env:TEST_LOCK_SLOTS } elseif (Test-Path $slotsFile) { (Get-Content $slotsFile -Raw).Trim() } else { '1' }
if ($slotsRaw -match '^\d+$' -and [int]$slotsRaw -ge 1) { $slots = [int]$slotsRaw }

# Min free RAM (GB)
$minGb = 2.0
$minGbFile = Join-Path $dir 'min_gb'
$minGbRaw = if ($null -ne $minGbArg) { $minGbArg } elseif (Test-Path $minGbFile) { (Get-Content $minGbFile -Raw).Trim() } else { '2' }
$parsedGb = 0.0
if ([double]::TryParse($minGbRaw, [System.Globalization.NumberStyles]::Float, [System.Globalization.CultureInfo]::InvariantCulture, [ref]$parsedGb)) {
    $minGb = $parsedGb
}

$staleAfterSec = 3600

function Get-UnixNow {
    return [int64][DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
}

function Get-FreeRamGb {
    try {
        $os = Get-CimInstance Win32_OperatingSystem -ErrorAction Stop
        return [math]::Round(($os.FreePhysicalMemory / 1MB), 1)
    } catch {
        return $null
    }
}

function Try-TakeSlot {
    for ($slotIdx = 0; $slotIdx -lt $slots; $slotIdx++) {
        $lockPath = if ($slotIdx -eq 0) { Join-Path $dir 'test.lock' } else { Join-Path $dir "test.lock.$slotIdx" }
        try {
            New-Item -ItemType Directory -Path $lockPath -ErrorAction Stop | Out-Null
            return $lockPath
        } catch {
            # Lock exists — check dead PID or stale timestamp
            $pidFile = Join-Path $lockPath 'pid'
            $startedFile = Join-Path $lockPath 'started'
            $ownerFile = Join-Path $lockPath 'owner'
            $owner = if (Test-Path $ownerFile) { (Get-Content $ownerFile -Raw -ErrorAction SilentlyContinue).Trim() } else { 'unknown' }

            $removed = $false
            if (Test-Path $pidFile) {
                $pidTxt = (Get-Content $pidFile -Raw -ErrorAction SilentlyContinue).Trim()
                if ($pidTxt -match '^\d+$') {
                    $proc = Get-Process -Id ([int]$pidTxt) -ErrorAction SilentlyContinue
                    if (-not $proc) {
                        [Console]::Error.WriteLine("test-lock: removing dead-PID ($pidTxt) lock held by $owner")
                        Remove-Item -Recurse -Force $lockPath -ErrorAction SilentlyContinue
                        $removed = $true
                    }
                }
            }
            if (-not $removed -and (Test-Path $startedFile)) {
                $stTxt = (Get-Content $startedFile -Raw -ErrorAction SilentlyContinue).Trim()
                if ($stTxt -match '^\d+$' -and ((Get-UnixNow) - [int64]$stTxt) -gt $staleAfterSec) {
                    [Console]::Error.WriteLine("test-lock: removing stale lock held by $owner")
                    Remove-Item -Recurse -Force $lockPath -ErrorAction SilentlyContinue
                    $removed = $true
                }
            }
            if ($removed) {
                $slotIdx -= 1
                continue
            }
        }
    }
    return $null
}

$waited = 0
$lockPath = $null
while (-not $lockPath) {
    $lockPath = Try-TakeSlot
    if (-not $lockPath) {
        if ($waited -eq 0) {
            $ownerFile = Join-Path (Join-Path $dir 'test.lock') 'owner'
            $owner = if (Test-Path $ownerFile) { (Get-Content $ownerFile -Raw -ErrorAction SilentlyContinue).Trim() } else { 'another worker' }
            [Console]::Error.WriteLine("test-lock: waiting for $owner")
        }
        Start-Sleep -Seconds 10
        $waited += 10
    }
}

try {
    Set-Content -Path (Join-Path $lockPath 'pid') -Value $PID -Encoding Ascii
    Set-Content -Path (Join-Path $lockPath 'started') -Value (Get-UnixNow) -Encoding Ascii
    Set-Content -Path (Join-Path $lockPath 'owner') -Value ("$(Get-Location) :: $($cmdParts -join ' ')") -Encoding UTF8

    $gb = Get-FreeRamGb
    $ramWaited = 0
    while ($null -ne $gb -and $gb -lt $minGb) {
        if ($ramWaited -ge 1200) {
            [Console]::Error.WriteLine("test-lock: only $gb GB RAM free (< $minGb) after 20 min. Not running; run the suite in smaller parts.")
            exit 75
        }
        if ($ramWaited -eq 0) {
            [Console]::Error.WriteLine("test-lock: $gb GB RAM free (< $minGb); waiting for memory")
        }
        Start-Sleep -Seconds 15
        $ramWaited += 15
        $gb = Get-FreeRamGb
    }

    if ($waited -gt 0) {
        Write-Output "test-lock: waited ${waited}s for the lock"
    }

    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
    $log = Join-Path $dir "run-$stamp-$PID.log"

    $exe = [string]$cmdParts[0]
    $exeArgs = if ($cmdParts.Count -gt 1) { @($cmdParts[1..($cmdParts.Count - 1)]) } else { @() }

    & $exe @exeArgs *> $log
    $rc = if ($null -ne $LASTEXITCODE) { [int]$LASTEXITCODE } else { 0 }

    if (Test-Path $log) {
        Get-Content -Path $log -Tail $tailN -ErrorAction SilentlyContinue | ForEach-Object { Write-Output $_ }
    }
    $gbDisplay = if ($null -ne $gb) { $gb.ToString([System.Globalization.CultureInfo]::InvariantCulture) } else { '?' }
    Write-Output "test-lock: exit $rc, RAM free before run $gbDisplay GB, full log: $log"
    exit $rc
} finally {
    Remove-Item -Recurse -Force $lockPath -ErrorAction SilentlyContinue
}
