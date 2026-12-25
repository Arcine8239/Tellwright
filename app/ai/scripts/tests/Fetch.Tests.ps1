# Pester 3.4 (Windows' built-in). Run: Invoke-Pester app/ai/scripts/tests
# Offline only: every source is a file:// URL.
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$fetch = Join-Path $here '..\fetch-models.ps1'
$fixtures = Join-Path $here 'fixtures'
$tinyHash = '785b0751fc2c53dc14a4ce3d800e69ef9ce1009eb327ccf458afe09c242c26c9'

function New-TestManifest {
    $text = (Get-Content -Raw (Join-Path $fixtures 'manifest.fixture.toml')).Replace('__FIXTURES__', ([uri]$fixtures).AbsoluteUri)
    $path = Join-Path $TestDrive ("manifest-{0}.toml" -f [guid]::NewGuid())
    Set-Content -Path $path -Value $text
    $path
}

function New-Dest {
    $d = Join-Path $TestDrive ("dest-{0}" -f [guid]::NewGuid())
    New-Item -ItemType Directory -Path $d | Out-Null
    $d
}

Describe 'Get-BitsStep (the BITS poll decision, offline)' {
    . $fetch
    It 'waits while BITS is queued, connecting or transferring' {
        foreach ($s in 'Queued', 'Connecting', 'Transferring') { Get-BitsStep $s 0 10 | Should Be 'wait' }
    }
    It 'waits on a short TransientError and gives up on a long one' {
        Get-BitsStep 'TransientError' 60 120 | Should Be 'wait'
        Get-BitsStep 'TransientError' ($TransientLimitSec + 1) ($TransientLimitSec + 1) | Should Be 'transient-timeout'
    }
    It 'gives up on any state once the overall time limit has passed' {
        Get-BitsStep 'Transferring' 0 ($DownloadTimeoutSec + 1) | Should Be 'timeout'
    }
    It 'completes a transferred job and treats an acknowledged one as done by another run' {
        Get-BitsStep 'Transferred' 0 10 | Should Be 'complete'
        Get-BitsStep 'Acknowledged' 0 10 | Should Be 'done-elsewhere'
    }
    It 'fails closed on an unknown or empty state' {
        Get-BitsStep '' 0 10 | Should Be 'unknown'
        Get-BitsStep 'Weird' 0 10 | Should Be 'unknown'
    }
}

Describe 'fetch-models.ps1' {
    It 'keeps a file whose hash matches' {
        $dest = New-Dest
        & $fetch -Only tiny-good -Dest $dest -Manifest (New-TestManifest)
        $f = Join-Path $dest 'tiny-good.bin'
        Test-Path $f | Should Be $true
        (Get-FileHash $f -Algorithm SHA256).Hash.ToLower() | Should Be $tinyHash
        Test-Path "$f.part" | Should Be $false
    }

    It 'throws hash mismatch and deletes the partial file on a wrong hash' {
        $dest = New-Dest
        { & $fetch -Only tiny-bad -Dest $dest -Manifest (New-TestManifest) } | Should Throw 'hash mismatch'
        Test-Path (Join-Path $dest 'tiny-bad.bin') | Should Be $false
        Test-Path (Join-Path $dest 'tiny-bad.bin.part') | Should Be $false
    }

    It 'says what to do when a download is not the pinned file' {
        foreach ($only in 'tiny-bad', 'tiny-wrong-size') {
            $said = ''
            try { & $fetch -Only $only -Dest (New-Dest) -Manifest (New-TestManifest) } catch { $said = "$_" }
            $said -match 'from file:\S+ is not the file this version expects' | Should Be $true
            $said -match 'deleted and not used' | Should Be $true
            $said -match 'do not change the manifest' | Should Be $true
        }
    }

    It 'replaces an existing file whose hash no longer matches' {
        $dest = New-Dest
        Set-Content -Path (Join-Path $dest 'tiny-good.bin') -Value 'tampered'
        & $fetch -Only tiny-good -Dest $dest -Manifest (New-TestManifest)
        (Get-FileHash (Join-Path $dest 'tiny-good.bin') -Algorithm SHA256).Hash.ToLower() | Should Be $tinyHash
    }

    It 'fetches only the chosen group when -Only is not given' {
        $dest = New-Dest
        & $fetch -Dest $dest -Manifest (New-TestManifest)
        Test-Path (Join-Path $dest 'tiny-good.bin') | Should Be $true
        Test-Path (Join-Path $dest 'tiny-pin.bin') | Should Be $true
        Test-Path (Join-Path $dest 'tiny-fallback.bin') | Should Be $false
        Test-Path (Join-Path $dest 'tiny-bad.bin') | Should Be $false
    }

    It 'fetches a fallback when it is named with -Only' {
        $dest = New-Dest
        & $fetch -Only tiny-fallback -Dest $dest -Manifest (New-TestManifest)
        Test-Path (Join-Path $dest 'tiny-fallback.bin') | Should Be $true
    }

    It 'refuses an entry with an empty sha256 instead of pinning it' {
        $dest = New-Dest
        { & $fetch -Only tiny-empty-hash -Dest $dest -Manifest (New-TestManifest) } | Should Throw '64 hex characters'
        Test-Path (Join-Path $dest 'tiny-empty-hash.bin') | Should Be $false
        Test-Path (Join-Path $dest 'pinned.sha256') | Should Be $false
    }

    It 'refuses an entry with no sha256 instead of pinning it' {
        $dest = New-Dest
        { & $fetch -Only tiny-missing-hash -Dest $dest -Manifest (New-TestManifest) } | Should Throw '64 hex characters'
        Test-Path (Join-Path $dest 'tiny-missing-hash.bin') | Should Be $false
        Test-Path (Join-Path $dest 'pinned.sha256') | Should Be $false
    }

    It '-VerifyOnly passes when every file is present with the right hash, and changes nothing' {
        $dest = New-Dest
        Copy-Item (Join-Path $fixtures 'tiny.bin') (Join-Path $dest 'tiny-good.bin')
        $before = @(Get-ChildItem $dest | ForEach-Object { "$($_.Name) $($_.Length) $($_.LastWriteTimeUtc.Ticks)" })
        & $fetch -VerifyOnly -Only tiny-good -Dest $dest -Manifest (New-TestManifest)
        $after = @(Get-ChildItem $dest | ForEach-Object { "$($_.Name) $($_.Length) $($_.LastWriteTimeUtc.Ticks)" })
        ($after -join '|') | Should Be ($before -join '|')
    }

    It '-VerifyOnly fails on a wrong hash and keeps the file as it is' {
        $dest = New-Dest
        $f = Join-Path $dest 'tiny-good.bin'
        Set-Content -Path $f -Value 'tampered'
        { & $fetch -VerifyOnly -Only tiny-good -Dest $dest -Manifest (New-TestManifest) } | Should Throw 'verify failed'
        Get-Content $f | Should Be 'tampered'
        @(Get-ChildItem $dest).Count | Should Be 1
    }

    It '-VerifyOnly fails on a missing file and downloads nothing' {
        $dest = New-Dest
        { & $fetch -VerifyOnly -Only tiny-good -Dest $dest -Manifest (New-TestManifest) } | Should Throw 'verify failed'
        @(Get-ChildItem $dest).Count | Should Be 0
    }

    It '-VerifyOnly exits non-zero from the command line on a mismatch' {
        $dest = New-Dest
        Set-Content -Path (Join-Path $dest 'tiny-good.bin') -Value 'tampered'
        & powershell -NoProfile -File $fetch -VerifyOnly -Only tiny-good -Dest $dest -Manifest (New-TestManifest) *> $null
        $LASTEXITCODE | Should Not Be 0
    }

    It 'refuses to run while another run holds the destination' {
        $dest = New-Dest
        $held = [IO.File]::Open((Join-Path $dest '.fetch-models.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
        try {
            { & $fetch -Only tiny-good -Dest $dest -Manifest (New-TestManifest) } | Should Throw 'another fetch-models run'
            Test-Path (Join-Path $dest 'tiny-good.bin') | Should Be $false
        } finally { $held.Close() }
        & $fetch -Only tiny-good -Dest $dest -Manifest (New-TestManifest)
        Test-Path (Join-Path $dest 'tiny-good.bin') | Should Be $true
    }

    It 'keeps Dest/<name> for an entry that is not an archive' {
        $dest = New-Dest
        $keep = Join-Path $dest 'tiny-good'
        New-Item -ItemType Directory -Path $keep | Out-Null
        Set-Content -Path (Join-Path $keep 'other.txt') -Value 'keep me'
        & $fetch -Only tiny-good -Dest $dest -Manifest (New-TestManifest)
        Test-Path (Join-Path $keep 'other.txt') | Should Be $true
    }

    It 'pins a present pin-after-first-download file with no pin record instead of downloading it again' {
        $dest = New-Dest
        $f = Join-Path $dest 'tiny-pin.bin'
        Copy-Item (Join-Path $fixtures 'tiny.bin') $f
        (Get-Item $f).LastWriteTimeUtc = [datetime]'2000-01-01'
        $log = & $fetch -Only tiny-pin -Dest $dest -Manifest (New-TestManifest) 6>&1 | ForEach-Object { "$_" } | Out-String -Width 4096
        (Get-Item $f).LastWriteTimeUtc | Should Be ([datetime]'2000-01-01')
        (Get-Content (Join-Path $dest 'pinned.sha256')) -contains "$tinyHash  tiny-pin" | Should Be $true
        $log -match 'hash differs' | Should Be $false
    }

    It 'resolves a relative -Dest to a full path' {
        $base = New-Dest
        Push-Location $base
        try {
            $log = & $fetch -Only tiny-good -Dest 'rel' -Manifest (New-TestManifest) 6>&1 | ForEach-Object { "$_" } | Out-String -Width 4096
        } finally { Pop-Location }
        Test-Path (Join-Path $base 'rel\tiny-good.bin') | Should Be $true
        $log -match [regex]::Escape("dest $base\rel") | Should Be $true
    }

    It 'refuses a download whose size is not the manifest bytes' {
        $dest = New-Dest
        { & $fetch -Only tiny-wrong-size -Dest $dest -Manifest (New-TestManifest) } | Should Throw 'size mismatch'
        Test-Path (Join-Path $dest 'tiny-wrong-size.bin') | Should Be $false
        Test-Path (Join-Path $dest 'tiny-wrong-size.bin.part') | Should Be $false
    }

    It 'never pins a download whose size is not the manifest bytes' {
        $dest = New-Dest
        { & $fetch -Only tiny-pin-wrong-size -Dest $dest -Manifest (New-TestManifest) } | Should Throw 'size mismatch'
        Test-Path (Join-Path $dest 'tiny-pin-wrong-size.bin') | Should Be $false
        Test-Path (Join-Path $dest 'pinned.sha256') | Should Be $false
    }

    It 'throws on an unknown name' {
        $dest = New-Dest
        { & $fetch -Only no-such-model -Dest $dest -Manifest (New-TestManifest) } | Should Throw 'not in the manifest'
    }

    It 'records the hash of a pin-after-first-download entry, then refuses a later mismatch' {
        $dest = New-Dest
        $manifest = New-TestManifest
        & $fetch -Only tiny-pin -Dest $dest -Manifest $manifest
        $pins = Join-Path $dest 'pinned.sha256'
        (Get-Content $pins) -contains "$tinyHash  tiny-pin" | Should Be $true

        # The host's file changes after the pin: simulated by changing the recorded pin.
        Set-Content -Path $pins -Value ('1' * 64 + '  tiny-pin')
        Remove-Item (Join-Path $dest 'tiny-pin.bin')
        { & $fetch -Only tiny-pin -Dest $dest -Manifest $manifest } | Should Throw 'hash mismatch'
        Test-Path (Join-Path $dest 'tiny-pin.bin') | Should Be $false
    }

    It 'defaults -Dest to $env:WHISPER_MODELS when it is set' {
        $dest = New-Dest
        $saved = $env:WHISPER_MODELS
        try {
            $env:WHISPER_MODELS = $dest
            & $fetch -Only tiny-good -Manifest (New-TestManifest)
        } finally { $env:WHISPER_MODELS = $saved }
        Test-Path (Join-Path $dest 'tiny-good.bin') | Should Be $true
    }

    It 'defaults -Dest to %USERPROFILE%\Whisper-models when WHISPER_MODELS is not set' {
        $home2 = New-Dest
        $saved = $env:WHISPER_MODELS, $env:USERPROFILE
        try {
            $env:WHISPER_MODELS = $null
            $env:USERPROFILE = $home2
            & $fetch -Only tiny-good -Manifest (New-TestManifest)
        } finally { $env:WHISPER_MODELS, $env:USERPROFILE = $saved }
        Test-Path (Join-Path $home2 'Whisper-models\tiny-good.bin') | Should Be $true
    }

    It 'unpacks .tar.bz2 and .zip archives into <Dest>/<name>/' {
        $src = Join-Path $TestDrive 'archive-src'
        New-Item -ItemType Directory -Path $src | Out-Null
        Copy-Item (Join-Path $fixtures 'tiny.bin') $src
        $tbz = Join-Path $TestDrive 'pkg.tar.bz2'
        & "$env:SystemRoot\System32\tar.exe" -cjf $tbz -C $src tiny.bin
        $zip = Join-Path $TestDrive 'pkg.zip'
        Compress-Archive -Path (Join-Path $src 'tiny.bin') -DestinationPath $zip

        $entries = foreach ($a in @(@{ n = 'pkg-tbz'; p = $tbz; f = 'pkg.tar.bz2' }, @{ n = 'pkg-zip'; p = $zip; f = 'pkg.zip' })) {
            $item = Get-Item $a.p
            @(
                '[[model]]'
                "name = `"$($a.n)`""
                'group = "chosen"'
                "url = `"$(([uri]$a.p).AbsoluteUri)`""
                "file = `"$($a.f)`""
                "bytes = $($item.Length)"
                "sha256 = `"$((Get-FileHash $a.p -Algorithm SHA256).Hash.ToLower())`""
                'licence = "test"'
                'source_page = "test"'
                ''
            )
        }
        $manifest = Join-Path $TestDrive 'archives.toml'
        Set-Content -Path $manifest -Value $entries

        $dest = New-Dest
        & $fetch -Dest $dest -Manifest $manifest
        (Get-FileHash (Join-Path $dest 'pkg-tbz\tiny.bin') -Algorithm SHA256).Hash.ToLower() | Should Be $tinyHash
        (Get-FileHash (Join-Path $dest 'pkg-zip\tiny.bin') -Algorithm SHA256).Hash.ToLower() | Should Be $tinyHash
    }
}

Describe 'fetch-models.ps1, a model pinned file by file' {
    $src = Join-Path $TestDrive 'parts-src'
    New-Item -ItemType Directory -Path $src | Out-Null
    Set-Content -Path (Join-Path $src 'a.bin') -Value 'first file of the model'
    Set-Content -Path (Join-Path $src 'b.txt') -Value 'second file'
    $lines = @('[[model]]', 'name = "multi"', 'group = "chosen"', "url = `"$(([uri]$src).AbsoluteUri)`"",
        'file = "pack"', 'licence = "test"', 'source_page = "test"')
    foreach ($f in 'a.bin', 'b.txt') {
        $p = Join-Path $src $f
        $lines += '', '[[model.part]]', "file = `"$f`"", "bytes = $((Get-Item $p).Length)",
            "sha256 = `"$((Get-FileHash $p -Algorithm SHA256).Hash.ToLower())`""
    }
    $manifest = Join-Path $TestDrive 'parts.toml'
    Set-Content -Path $manifest -Value $lines

    function Get-Pack([string]$Dest) { Join-Path $Dest 'multi\pack' }
    function Test-Same([string]$Dest, [string]$File) {
        (Get-FileHash (Join-Path (Get-Pack $Dest) $File)).Hash -eq (Get-FileHash (Join-Path $src $File)).Hash
    }
    # Takes one file away from the source for the block, so a download of it would fail.
    function Use-Without([string]$File, [scriptblock]$Body) {
        $at = Join-Path $src $File
        Rename-Item $at "$File.away"
        try { & $Body } finally { Rename-Item "$at.away" $File }
    }

    It 'fetches every file into <name>/<file>/' {
        $dest = New-Dest
        & $fetch -Dest $dest -Manifest $manifest
        Test-Same $dest 'a.bin' | Should Be $true
        Test-Same $dest 'b.txt' | Should Be $true
        @(Get-ChildItem (Get-Pack $dest)).Count | Should Be 2
    }

    It 'fetches nothing when everything is already there' {
        $dest = New-Dest
        & $fetch -Dest $dest -Manifest $manifest
        Use-Without 'a.bin' { Use-Without 'b.txt' { & $fetch -Dest $dest -Manifest $manifest } }
        Test-Path (Join-Path (Get-Pack $dest) 'b.txt') | Should Be $true
    }

    It 'fetches only the file that is missing' {
        $dest = New-Dest
        & $fetch -Dest $dest -Manifest $manifest
        Remove-Item (Join-Path (Get-Pack $dest) 'b.txt')
        Use-Without 'a.bin' { & $fetch -Dest $dest -Manifest $manifest }
        Test-Same $dest 'b.txt' | Should Be $true
    }

    It 'replaces only the file that is wrong' {
        $dest = New-Dest
        & $fetch -Dest $dest -Manifest $manifest
        Set-Content -Path (Join-Path (Get-Pack $dest) 'b.txt') -Value 'tampered'
        Use-Without 'a.bin' { & $fetch -Dest $dest -Manifest $manifest }
        Test-Same $dest 'b.txt' | Should Be $true
    }

    It 'never gives a changed download its final name' {
        $dest = New-Dest
        $at = Join-Path $src 'b.txt'
        $was = [IO.File]::ReadAllBytes($at)
        $changed = $was.Clone(); $changed[0] = [byte]($changed[0] -bxor 1)
        [IO.File]::WriteAllBytes($at, $changed)
        try {
            { & $fetch -Dest $dest -Manifest $manifest } | Should Throw 'hash mismatch'
        } finally { [IO.File]::WriteAllBytes($at, $was) }
        Test-Path (Join-Path (Get-Pack $dest) 'b.txt') | Should Be $false
        Test-Path (Join-Path (Get-Pack $dest) 'b.txt.part') | Should Be $false
    }

    It 'finishes on the next run after a run that stopped half way' {
        $dest = New-Dest
        Use-Without 'b.txt' { { & $fetch -Dest $dest -Manifest $manifest } | Should Throw }
        Test-Path (Join-Path (Get-Pack $dest) 'b.txt') | Should Be $false
        Set-Content -Path (Join-Path (Get-Pack $dest) 'b.txt.part') -Value 'sec'
        Use-Without 'a.bin' { & $fetch -Dest $dest -Manifest $manifest }
        Test-Same $dest 'b.txt' | Should Be $true
        Test-Path (Join-Path (Get-Pack $dest) 'b.txt.part') | Should Be $false
    }

    It 'removes a model''s wrong files before it downloads any, so a failed run leaves none' {
        $dest = New-Dest
        & $fetch -Dest $dest -Manifest $manifest
        foreach ($f in 'a.bin', 'b.txt') { Set-Content -Path (Join-Path (Get-Pack $dest) $f) -Value 'tampered' }
        Use-Without 'a.bin' { { & $fetch -Dest $dest -Manifest $manifest } | Should Throw }
        Test-Path (Join-Path (Get-Pack $dest) 'a.bin') | Should Be $false
        Test-Path (Join-Path (Get-Pack $dest) 'b.txt') | Should Be $false
    }

    It '-VerifyOnly fails on one wrong or missing file and changes nothing' {
        $dest = New-Dest
        & $fetch -Dest $dest -Manifest $manifest
        & $fetch -VerifyOnly -Dest $dest -Manifest $manifest
        $f = Join-Path (Get-Pack $dest) 'b.txt'
        Set-Content -Path $f -Value 'tampered'
        { & $fetch -VerifyOnly -Dest $dest -Manifest $manifest } | Should Throw 'verify failed'
        Get-Content $f | Should Be 'tampered'
        Remove-Item $f
        { & $fetch -VerifyOnly -Dest $dest -Manifest $manifest } | Should Throw 'verify failed'
        Test-Path $f | Should Be $false
    }
}

Describe 'Assert-DownloadRoute (where a download may come from, offline)' {
    . $fetch
    function New-Route([hashtable]$Redirects) { { param($u) $Redirects["$u"] }.GetNewClosure() }
    $start = 'https://huggingface.co/x/resolve/1/f.bin'

    It 'allows the publishers'' own file hosts, and a redirect without a host' {
        Assert-DownloadRoute $start (New-Route @{ $start = '/api/resolve-cache/f.bin'
                'https://huggingface.co/api/resolve-cache/f.bin' = 'https://us.aws.cdn.hf.co/f?sig=1' })
        Assert-DownloadRoute 'https://github.com/o/r/releases/download/t/f' (New-Route @{
                'https://github.com/o/r/releases/download/t/f' = 'https://release-assets.githubusercontent.com/a' })
    }

    It 'refuses a first address that is not https on a listed host' {
        foreach ($url in 'http://huggingface.co/f', 'https://example.com/f', 'https://huggingface.co.example.com/f') {
            { Assert-DownloadRoute $url (New-Route @{}) } | Should Throw 'not allowed'
        }
    }

    It 'refuses a redirect to another host, to a look-alike or to http' {
        foreach ($to in 'https://example.com/f', 'https://evilhf.co/f', 'https://hf.co.example.com/f', 'http://us.aws.cdn.hf.co/f',
            'https://raw.githubusercontent.com/o/r/f', '//example.com/f') {
            { Assert-DownloadRoute $start (New-Route @{ $start = $to }) } | Should Throw 'not allowed'
        }
    }

    It 'refuses a redirect that never ends' {
        { Assert-DownloadRoute $start (New-Route @{ $start = $start }) } | Should Throw 'too many redirects'
    }
}

Describe 'fetch-models.ps1 -Set' {
    # One entry in Speech and one in Full only, both the same tiny file: what matters is which names arrive.
    function New-SetManifest {
        $url = ([uri](Join-Path $fixtures 'tiny.bin')).AbsoluteUri
        $text = foreach ($e in @('voice', 'speech'), @('writer', '')) {
            '[[model]]'; "name = `"$($e[0])`""; 'group = "chosen"'
            if ($e[1]) { "set = `"$($e[1])`"" }
            "url = `"$url`""; "file = `"$($e[0]).bin`""; 'bytes = 1024'; "sha256 = `"$tinyHash`""
        }
        $path = Join-Path $TestDrive ("sets-{0}.toml" -f [guid]::NewGuid())
        Set-Content -Path $path -Value $text
        $path
    }
    function Get-Fetched($dest) { (@(Get-ChildItem $dest -Filter '*.bin' | ForEach-Object { $_.BaseName }) | Sort-Object) -join ' ' }

    It 'fetches the chosen amount and no more' {
        foreach ($c in @('Speech', 'voice'), @('Full', 'voice writer')) {
            $dest = New-Dest
            & $fetch -Set $c[0] -Dest $dest -Manifest (New-SetManifest)
            "$($c[0]): $(Get-Fetched $dest)" | Should Be "$($c[0]): $($c[1])"
        }
    }

    It 'fetches everything chosen when -Set is not given' {
        $dest = New-Dest
        & $fetch -Dest $dest -Manifest (New-SetManifest)
        Get-Fetched $dest | Should Be 'voice writer'
    }

    It '-VerifyOnly checks only the chosen amount' {
        $dest = New-Dest
        & $fetch -Set Speech -Dest $dest -Manifest (New-SetManifest)
        { & $fetch -VerifyOnly -Set Speech -Dest $dest -Manifest (New-SetManifest) } | Should Not Throw
        { & $fetch -VerifyOnly -Set Full -Dest $dest -Manifest (New-SetManifest) } | Should Throw 'verify failed'
    }

    It 'refuses a choice that does not exist' {
        { & $fetch -Set Online -Dest (New-Dest) -Manifest (New-SetManifest) } | Should Throw 'Online'
    }

    It 'refuses -Set together with -Only, rather than ignore one of them' {
        $dest = New-Dest
        { & $fetch -Set Speech -Only writer -Dest $dest -Manifest (New-SetManifest) } | Should Throw '-Only'
        Get-Fetched $dest | Should Be ''
    }
}
