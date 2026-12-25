<#
.SYNOPSIS
Downloads the models in app/ai/models/manifest.toml and checks their SHA-256.
Default destination: $env:WHISPER_MODELS if set, else %USERPROFILE%\Whisper-models.

.DESCRIPTION
With no -Only, fetches the "chosen" group only. A "fallback" entry is fetched only when named in -Only.
-Set Speech takes less of the chosen group: what turns a voice into text and tells speakers apart, without the
writing models and llama.cpp. Full, the default, is the whole group. The manifest's `set` key says which
entries are in Speech.
Each file downloads to <file>.part (BITS for http(s), which resumes on its own and outlives this
process; a re-run picks up the same BITS job), is hashed, and is renamed on a match. A mismatch deletes
the file and throws "hash mismatch". A file already in place whose hash matches is skipped.
Archives (.zip, .tar.bz2, .tar.gz) are unpacked into <Dest>/<name>/.
An entry with [[model.part]] tables is fetched file by file into <Dest>/<name>/<file>/. Wrong files are
removed first, and each download gets its name only after its check, so the folder is complete and
right or has a file missing, which the app reports instead of loading it.
Downloads start only from $DownloadHosts over https, and only redirects to those publishers' own file
hosts are accepted (checked before a download starts).
Entries with sha256 = "pin-after-first-download" get their hash recorded in <Dest>/pinned.sha256 on the
first download; any later download must match it.

Dot-sourcing this file loads Read-Manifest without fetching anything (the tests use that).

.EXAMPLE
powershell -NoProfile -File app/ai/scripts/fetch-models.ps1
powershell -NoProfile -File app/ai/scripts/fetch-models.ps1 -Set Speech
powershell -NoProfile -File app/ai/scripts/fetch-models.ps1 -Only gemma-4-e4b-q4
powershell -NoProfile -File app/ai/scripts/fetch-models.ps1 -VerifyOnly
#>
param(
    [string[]]$Only,
    # How much to fetch (README, step 3). Not together with -Only.
    [ValidateSet('Speech', 'Full')]
    [string]$Set = 'Full',
    # Never %LOCALAPPDATA%: Claude sessions on this PC write AppData into a private copy that BITS and the app cannot see.
    [string]$Dest = $(if ($env:WHISPER_MODELS) { $env:WHISPER_MODELS } else { Join-Path $env:USERPROFILE 'Whisper-models' }),
    [string]$Manifest = (Join-Path $PSScriptRoot '..\models\manifest.toml'),
    # Hash-check what is already in Dest and change nothing; throws (exit 1) on a missing or wrong file.
    [switch]$VerifyOnly
)

$SetGiven = $PSBoundParameters.ContainsKey('Set')
$PinMarker = 'pin-after-first-download'
# The hosts a model may come from, and where those two send a download on to.
$DownloadHosts = 'huggingface.co', 'github.com'
$RedirectHostPattern = '^(huggingface\.co|([a-z0-9-]+\.)*hf\.co|github\.com|release-assets\.githubusercontent\.com|objects\.githubusercontent\.com)$'
# A BITS job stuck in TransientError this long (host unreachable) is given up; the job is kept for a re-run.
$TransientLimitSec = 30 * 60
# Overall limit per file: 15 GB at 0.4 MB/s is about 11 h.
$DownloadTimeoutSec = 24 * 3600

function Read-Manifest([string]$Path) {
    $models = @()
    $current = $null
    $into = $null
    $n = 0
    foreach ($line in (Get-Content -LiteralPath $Path)) {
        $n++
        $t = $line.Trim()
        if ($t -eq '' -or $t.StartsWith('#')) { continue }
        if ($t -eq '[[model]]') {
            if ($current) { $models += $current }
            $current = @{}
            $into = $current
            continue
        }
        if ($current -and $t -eq '[[model.part]]') {
            if (-not $current.ContainsKey('parts')) { $current.parts = @() }
            $into = @{}
            $current.parts += $into
            continue
        }
        $key = $null
        if ($current -and $t -match '^([a-z_0-9]+)\s*=\s*"([^"]*)"$') { $key = $Matches[1]; $value = $Matches[2] }
        elseif ($current -and $t -match '^([a-z_0-9]+)\s*=\s*(\d+)$') { $key = $Matches[1]; $value = [int64]$Matches[2] }
        else { throw "manifest ${Path}: cannot parse line ${n}: $t" }
        if ($into.ContainsKey($key)) { throw "manifest ${Path}: duplicate key '$key' on line ${n}" }
        $into[$key] = $value
    }
    if ($current) { $models += $current }
    # An entry pinned file by file is as big as its files together.
    foreach ($m in $models) {
        if ($m.parts) { $m.bytes = [int64]0; foreach ($p in $m.parts) { $m.bytes += $p.bytes } }
    }
    $models
}

# The "chosen" entries of one download choice: all of them, or those the manifest marks set = "speech".
function Select-Models($Models, [string]$Set = 'Full') {
    $Models | Where-Object { $_.group -eq 'chosen' -and ($Set -eq 'Full' -or $_.set -eq 'speech') }
}

# Where a URL sends a download next, or nothing. Asks for one byte, so no file is fetched here.
function Get-Redirect([uri]$Url) {
    $req = [Net.HttpWebRequest]::Create($Url)
    $req.AllowAutoRedirect = $false
    $req.AddRange(0, 0)
    $req.UserAgent = 'fetch-models'
    $req.Timeout = 60000
    try { $res = $req.GetResponse() }
    catch [Net.WebException] { throw "cannot reach $($Url.Host): $($_.Exception.Message)" }
    try { $res.Headers['Location'] } finally { $req.Abort(); $res.Close() }
}

# Follows $Url's redirects by hand and refuses one that leaves https or the publishers' hosts.
function Assert-DownloadRoute([string]$Url, [scriptblock]$Next = { param($u) Get-Redirect $u }) {
    $u = [uri]$Url
    if ($u.Scheme -ne 'https' -or $DownloadHosts -notcontains $u.Host) {
        throw "download address not allowed: $Url (only https on $($DownloadHosts -join ' or '))"
    }
    for ($hop = 0; $hop -lt 10; $hop++) {
        $to = & $Next $u
        if (-not $to) { return }
        $u = New-Object System.Uri($u, [string]$to)
        if ($u.Scheme -ne 'https' -or $u.Host -notmatch $RedirectHostPattern) {
            throw "download address not allowed: $Url redirects to $($u.Scheme)://$($u.Host), which is not the publisher's"
        }
    }
    throw "too many redirects from $Url"
}

function Get-PinnedHash([string]$PinsFile, [string]$Name) {
    if (-not (Test-Path -LiteralPath $PinsFile)) { return $null }
    foreach ($l in (Get-Content -LiteralPath $PinsFile)) {
        if ($l -match '^([0-9a-f]{64})  (.+)$' -and $Matches[2] -eq $Name) { return $Matches[1] }
    }
    $null
}

# The next step for a BITS job in $State. No BITS calls, so the tests can drive it offline.
function Get-BitsStep([string]$State, [double]$TransientSec, [double]$ElapsedSec) {
    if ($ElapsedSec -gt $DownloadTimeoutSec) { return 'timeout' }
    switch ($State) {
        'Transferred' { return 'complete' }
        'Acknowledged' { return 'done-elsewhere' }
        'Suspended' { return 'resume' }
        'Error' { return 'fail' }
        'Cancelled' { return 'cancelled' }
        'TransientError' { if ($TransientSec -gt $TransientLimitSec) { return 'transient-timeout' } else { return 'wait' } }
        'Queued' { return 'wait' }
        'Connecting' { return 'wait' }
        'Transferring' { return 'wait' }
    }
    'unknown'
}

function Invoke-Download([string]$Url, [string]$Part, [string]$Name) {
    $uri = [uri]$Url
    if ($uri.IsFile) {
        Copy-Item -LiteralPath $uri.LocalPath -Destination $Part -Force
        return
    }
    if ($uri.Scheme -ne 'https') { throw "${Name}: only https and file URLs are allowed, got $Url" }

    Import-Module BitsTransfer
    $display = "whisper-model-$Name"
    $job = Get-BitsTransfer -Name $display -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($job -and $job.FileList[0].LocalName -ne $Part) {
        Remove-BitsTransfer -BitsJob $job
        $job = $null
    }
    if ($job) {
        Write-Host "[$Name] resuming BITS job $($job.JobId) ($($job.JobState))"
    } else {
        Assert-DownloadRoute $Url
        $job = Start-BitsTransfer -Source $Url -Destination $Part -Asynchronous -DisplayName $display -Priority Foreground
        Write-Host "[$Name] started BITS job $($job.JobId)"
    }

    $lastReport = [datetime]::MinValue
    $started = Get-Date
    $transientSince = $null
    while ($true) {
        $state = "$($job.JobState)"
        if ($state -eq 'TransientError') { if (-not $transientSince) { $transientSince = Get-Date } } else { $transientSince = $null }
        $transientSec = if ($transientSince) { ((Get-Date) - $transientSince).TotalSeconds } else { 0 }
        $why = "$($job.ErrorContextDescription) $($job.ErrorDescription)".Trim()
        switch (Get-BitsStep $state $transientSec ((Get-Date) - $started).TotalSeconds) {
            'complete' { Complete-BitsTransfer -BitsJob $job; return }
            'done-elsewhere' {
                if (Test-Path -LiteralPath $Part) { return }
                throw "${Name}: BITS job $($job.JobId) was completed by another process and $Part is not there; re-run"
            }
            'resume' { Resume-BitsTransfer -BitsJob $job -Asynchronous | Out-Null }
            'fail' {
                Remove-BitsTransfer -BitsJob $job
                throw "${Name}: download failed: $why"
            }
            'cancelled' { throw "${Name}: BITS job was cancelled" }
            'transient-timeout' { throw "${Name}: BITS job $($job.JobId) in TransientError for over $($TransientLimitSec / 60) min ($why); the job is kept, re-run to resume" }
            'timeout' { throw "${Name}: download not finished after $($DownloadTimeoutSec / 3600) h ($state); BITS job $($job.JobId) is kept, re-run to resume" }
            'unknown' { throw "${Name}: BITS job $($job.JobId) in unexpected state '$state'" }
        }
        if (((Get-Date) - $lastReport).TotalSeconds -ge 60) {
            $lastReport = Get-Date
            $pct = if ($job.BytesTotal -gt 0 -and $job.BytesTotal -ne [uint64]::MaxValue) { [math]::Round(100 * $job.BytesTransferred / $job.BytesTotal, 1) } else { '?' }
            Write-Host ("[{0}] {1} {2:N0} of {3:N0} bytes ({4}%)" -f $Name, $state, $job.BytesTransferred, $job.BytesTotal, $pct)
        }
        Start-Sleep -Seconds 5
    }
}

function Expand-Model([string]$Archive, [string]$Dir) {
    $tmp = "$Dir.tmp"
    if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force }
    New-Item -ItemType Directory -Path $tmp | Out-Null
    if ($Archive -like '*.zip') {
        Expand-Archive -LiteralPath $Archive -DestinationPath $tmp
    } else {
        # Windows' own bsdtar, called by full path; it reads bz2 and gz.
        & "$env:SystemRoot\System32\tar.exe" -xf $Archive -C $tmp
        if ($LASTEXITCODE -ne 0) { throw "tar failed ($LASTEXITCODE) on $Archive" }
    }
    Rename-Item -LiteralPath $tmp -NewName (Split-Path -Leaf $Dir)
}

function Assert-ManifestEntry($m) {
    # Names and files become paths under Dest: no separators, no '..'.
    $safe = '^[A-Za-z0-9][A-Za-z0-9._+-]*$'
    $files = @($m.file) + @($m.parts | Where-Object { $_ } | ForEach-Object { $_.file })
    if ($m.name -cnotmatch '^[a-z0-9][a-z0-9._-]*$' -or @($files | Where-Object { $_ -cnotmatch $safe -or $_ -like '*..*' }).Count) {
        throw "manifest entry '$($m.name)' has an unsafe name or file"
    }
    if ($m.parts) {
        # No pinning on first download here: every file's size and hash are in the manifest.
        foreach ($p in $m.parts) {
            if ($p.sha256 -cnotmatch '^[0-9a-f]{64}$' -or -not ($p.bytes -gt 0)) {
                throw "manifest entry '$($m.name)': file '$($p.file)' needs sha256 (64 hex characters, lower case) and bytes"
            }
        }
        return
    }
    # Only the explicit marker may pin; an empty or missing hash must never accept any file.
    if ($m.sha256 -cnotmatch '^[0-9a-f]{64}$' -and $m.sha256 -ne $PinMarker) {
        throw "manifest entry '$($m.name)': sha256 must be 64 hex characters (lower case) or '$PinMarker', got '$($m.sha256)'"
    }
    # Every download is checked against it (t5-vf-15): without one, each would end as a size mismatch.
    if (-not ($m.bytes -gt 0)) {
        throw "manifest entry '$($m.name)': bytes must be the file's size, more than 0, got '$($m.bytes)'"
    }
}

function Test-Part([string]$Path, $Part) {
    (Test-Path -LiteralPath $Path) -and (Get-Item -LiteralPath $Path).Length -eq $Part.bytes -and
        (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLower() -eq $Part.sha256
}

# Downloads to <final>.part and gives the file its name only after its size and SHA-256 match.
# With a $PinsFile and no expected hash yet, the hash is recorded there instead of compared.
function Save-Download([string]$Url, [string]$Final, [int64]$Bytes, [string]$Expected, [string]$Name, [string]$PinsFile) {
    $part = "$Final.part"
    $t0 = Get-Date
    Invoke-Download $Url $part $Name
    $size = (Get-Item -LiteralPath $part).Length
    if ($size -ne $Bytes) {
        Remove-Item -LiteralPath $part -Force
        throw "[$Name] size mismatch: the download from $Url is not the file this version expects (expected $Bytes bytes, got $size). The publisher may have replaced it, or it was damaged on the way. It was deleted and not used. Run this again; if it happens again, report it, and do not change the manifest."
    }
    $hash = (Get-FileHash -LiteralPath $part -Algorithm SHA256).Hash.ToLower()
    if ($PinsFile -and -not $Expected) {
        Add-Content -LiteralPath $PinsFile -Value "$hash  $Name"
        Write-Host "[$Name] pinned sha256 $hash"
    } elseif ($hash -ne $Expected) {
        Remove-Item -LiteralPath $part -Force
        throw "[$Name] hash mismatch: the download from $Url is not the file this version expects (expected sha256 $Expected, got $hash). The publisher may have replaced it, or it was damaged on the way. It was deleted and not used. Run this again; if it happens again, report it, and do not change the manifest."
    }
    Move-Item -LiteralPath $part -Destination $Final -Force
    Write-Host ("[{0}] done, {1:N0} bytes in {2:N0} s" -f $Name, $size, ((Get-Date) - $t0).TotalSeconds)
}

# Read-only: hashes what is in Dest and reports. Never downloads, deletes, creates or unpacks anything.
function Test-Models($Selected) {
    $pins = Join-Path $Dest 'pinned.sha256'
    $problems = 0
    foreach ($m in $Selected) {
        if ($m.parts) {
            $dir = Join-Path (Join-Path $Dest $m.name) $m.file
            $bad = 0
            foreach ($p in $m.parts) {
                $at = Join-Path $dir $p.file
                if (Test-Part $at $p) { continue }
                $bad++
                if (Test-Path -LiteralPath $at) { Write-Host "[$($m.name)] MISMATCH $at" }
                else { Write-Host "[$($m.name)] MISSING $at" }
            }
            if ($bad) { $problems++ } else { Write-Host "[$($m.name)] ok" }
            continue
        }
        $final = Join-Path $Dest $m.file
        $expected = $m.sha256
        if ($expected -eq $PinMarker) { $expected = Get-PinnedHash $pins $m.name }
        if (-not (Test-Path -LiteralPath $final)) {
            Write-Host "[$($m.name)] MISSING $final"
            $problems++
            continue
        }
        $have = (Get-FileHash -LiteralPath $final -Algorithm SHA256).Hash.ToLower()
        if ($expected -and $have -eq $expected) {
            Write-Host "[$($m.name)] ok"
        } else {
            Write-Host "[$($m.name)] MISMATCH expected $expected, got $have"
            $problems++
        }
    }
    if ($problems) { throw "verify failed: $problems of $(@($Selected).Count) entries missing or wrong in $Dest (nothing was changed)" }
    Write-Host "verify: $(@($Selected).Count) entries ok in $Dest"
}

function Invoke-FetchModels {
    $ErrorActionPreference = 'Stop'
    $models = @(Read-Manifest $Manifest)

    if ($Only -and $SetGiven) { throw 'give -Set or -Only, not both' }
    if ($Only) {
        $selected = foreach ($o in $Only) {
            $m = $models | Where-Object { $_.name -eq $o }
            if (-not $m) { throw "'$o' is not in the manifest" }
            $m
        }
    } else {
        $selected = @(Select-Models $models $Set)
    }

    foreach ($m in $selected) { Assert-ManifestEntry $m }

    # BITS stores absolute paths; a relative Dest would never match the job on a re-run.
    $Dest = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Dest)

    if ($VerifyOnly) { Test-Models $selected; return }

    New-Item -ItemType Directory -Path $Dest -Force | Out-Null
    # One run per Dest: a second run would attach to the same named BITS jobs. The OS drops the lock if we die.
    $lockPath = Join-Path $Dest '.fetch-models.lock'
    try { $lock = [IO.File]::Open($lockPath, 'OpenOrCreate', 'ReadWrite', 'None') }
    catch { throw "another fetch-models run is using $Dest ($lockPath is locked)" }
    try {
        $pins = Join-Path $Dest 'pinned.sha256'
        $started = Get-Date
        $fetched = [int64]0

        foreach ($m in $selected) {
            if ($m.parts) {
                $dir = Join-Path (Join-Path $Dest $m.name) $m.file
                New-Item -ItemType Directory -Path $dir -Force | Out-Null
                # Wrong files go first, so a run that stops later never leaves one under its real name.
                $todo = @()
                foreach ($p in $m.parts) {
                    $at = Join-Path $dir $p.file
                    if (Test-Part $at $p) { continue }
                    if (Test-Path -LiteralPath $at) {
                        Write-Host "[$($m.name)] $($p.file) present but size or hash differs, fetching again"
                        Remove-Item -LiteralPath $at -Force
                    }
                    $todo += $p
                }
                if (-not $todo) { Write-Host "[$($m.name)] present, hash ok" }
                foreach ($p in $todo) {
                    Save-Download "$($m.url)/$($p.file)" (Join-Path $dir $p.file) $p.bytes $p.sha256 "$($m.name)/$($p.file)"
                    $fetched += $p.bytes
                }
                continue
            }

            $final = Join-Path $Dest $m.file
            $pinning = $m.sha256 -eq $PinMarker
            $expected = if ($pinning) { Get-PinnedHash $pins $m.name } else { $m.sha256 }

            if (Test-Path -LiteralPath $final) {
                $size = (Get-Item -LiteralPath $final).Length
                $have = if ($size -eq $m.bytes) { (Get-FileHash -LiteralPath $final -Algorithm SHA256).Hash.ToLower() } else { $null }
                if ($pinning -and -not $expected -and $have) {
                    # The pin record was lost but the file is the right size: pin it rather than download it again.
                    Add-Content -LiteralPath $pins -Value "$have  $($m.name)"
                    Write-Host "[$($m.name)] present, no pin record; pinned sha256 $have"
                } elseif ($have -and $have -eq $expected) {
                    Write-Host "[$($m.name)] present, hash ok"
                } else {
                    Write-Host "[$($m.name)] present but size or hash differs, fetching again"
                    Remove-Item -LiteralPath $final -Force
                }
            }

            if (-not (Test-Path -LiteralPath $final)) {
                Save-Download $m.url $final $m.bytes $expected $m.name $(if ($pinning) { $pins })
                $fetched += $m.bytes
                if ($m.file -match '\.(zip|tar\.bz2|tar\.gz)$') {
                    # A new archive replaces what was unpacked from the old one.
                    $dir = Join-Path $Dest $m.name
                    if (Test-Path -LiteralPath $dir) { Remove-Item -LiteralPath $dir -Recurse -Force }
                }
            }

            if ($m.file -match '\.(zip|tar\.bz2|tar\.gz)$') {
                $dir = Join-Path $Dest $m.name
                if (-not (Test-Path -LiteralPath $dir)) {
                    Expand-Model $final $dir
                    Write-Host "[$($m.name)] unpacked to $dir"
                }
            }
        }
        Write-Host ("fetch-models: {0} entries ok, {1:N0} bytes fetched in {2:N0} s, dest {3}" -f @($selected).Count, $fetched, ((Get-Date) - $started).TotalSeconds, $Dest)
    } finally { $lock.Close() }
}

if ($MyInvocation.InvocationName -ne '.') { Invoke-FetchModels }

