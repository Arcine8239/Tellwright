# Pester 3.4 (Windows' built-in). Run: Invoke-Pester app/ai/scripts/tests
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
. (Join-Path $here '..\fetch-models.ps1')
$manifestPath = Join-Path $here '..\..\models\manifest.toml'

Describe 'manifest.toml' {
    $models = @(Read-Manifest $manifestPath)
    $fields = 'name', 'group', 'url', 'file', 'bytes', 'sha256', 'licence', 'source_page'

    It 'has entries' {
        $models.Count -gt 0 | Should Be $true
    }

    It 'gives every entry all fields' {
        foreach ($m in $models) {
            foreach ($f in $fields) {
                # A model pinned file by file has its checksums on its files.
                if ($m.parts -and $f -eq 'sha256') { continue }
                "$($m.name).$f present: $([bool]$m[$f])" | Should Be "$($m.name).$f present: True"
            }
        }
    }

    It 'passes fetch-models.ps1''s entry check (safe name and file, valid sha256) for every entry' {
        foreach ($m in $models) {
            $problem = try { Assert-ManifestEntry $m; 'ok' } catch { "$_" }
            "$($m.name): $problem" | Should Be "$($m.name): ok"
        }
    }

    It 'has unique names' {
        $dupes = @($models | Group-Object { $_.name } | Where-Object { $_.Count -gt 1 } | ForEach-Object { $_.Name })
        ($dupes -join ',') | Should Be ''
    }

    It 'has unique file names' {
        $dupes = @($models | Group-Object { $_.file } | Where-Object { $_.Count -gt 1 } | ForEach-Object { $_.Name })
        ($dupes -join ',') | Should Be ''
    }

    # t5-vf-02: an archive is unpacked to Dest/<name>, which a new download of it deletes first, so
    # the name must be no entry's file and not fetch-models' own pin record.
    It 'gives no archive entry a name that is a file in Dest' {
        $files = @($models | ForEach-Object { $_.file }) + 'pinned.sha256'
        $hit = @($models | Where-Object { $_.file -match '\.(zip|tar\.bz2|tar\.gz)$' -and $files -contains $_.name } | ForEach-Object { $_.name })
        ($hit -join ',') | Should Be ''
    }

    It 'puts every entry in group chosen or fallback' {
        foreach ($m in $models) { "$($m.name)=$($m.group)" -match '=(chosen|fallback)$' | Should Be $true }
    }

    It 'gives every entry an https url and a sha256 or pin-after-first-download' {
        foreach ($m in $models) {
            $m.url -like 'https://*' | Should Be $true
            foreach ($f in $(if ($m.parts) { $m.parts } else { $m })) {
                ($f.sha256 -match '^[0-9a-f]{64}$' -or $f.sha256 -eq 'pin-after-first-download') | Should Be $true
                $f.bytes -gt 0 | Should Be $true
            }
        }
    }

    # The publisher replaced both Parakeet archives under the same release name, so
    # they come file by file from a fixed revision: the four files the app loads.
    It 'pins both Parakeet models file by file at a full revision' {
        foreach ($v in 'v2', 'v3') {
            $n = "parakeet-tdt-0.6b-$v-int8"
            $m = $models | Where-Object { $_.name -eq $n }
            $m.url -cmatch "^https://huggingface\.co/csukuangfj/sherpa-onnx-nemo-$n/resolve/[0-9a-f]{40}$" | Should Be $true
            $m.file | Should Be "sherpa-onnx-nemo-$n"
            (@($m.parts | ForEach-Object { $_.file }) -join ' ') |
                Should Be 'encoder.int8.onnx decoder.int8.onnx joiner.int8.onnx tokens.txt'
        }
    }

    It 'gets every entry from a host fetch-models.ps1 allows' {
        foreach ($m in $models) { $DownloadHosts -contains ([uri]$m.url).Host | Should Be $true }
    }

    It 'keeps the chosen group under 20 GB' {
        $total = [int64]0
        foreach ($m in $models) { if ($m.group -eq 'chosen') { $total += $m.bytes } }
        $total -gt 0 | Should Be $true
        $total -lt 20GB | Should Be $true
    }

    # P0-SPIKE (the planner's P0 decision 8): E4B is the text model; the 26B is a fallback,
    # so a default fetch never pulls 14 GB again.
    It 'puts E4B and its MTP draft in chosen, and the 26B Q4 and its draft in fallback' {
        $g = @{}; foreach ($m in $models) { $g[$m.name] = $m.group }
        "e4b=$($g['gemma-4-e4b-q4']) e4b-draft=$($g['gemma-4-e4b-mtp-draft']) q4=$($g['gemma-4-26b-a4b-qat-q4']) q4-draft=$($g['gemma-4-26b-a4b-qat-mtp-draft'])" |
            Should Be 'e4b=chosen e4b-draft=chosen q4=fallback q4-draft=fallback'
    }

    # Planner decision 52: the default fetch holds both text models, E2B for dictation and E4B for
    # meeting notes (about 9.6 GB), still with no 26B.
    It 'keeps the chosen group under 10 GB (no 26B in the default fetch)' {
        $total = [int64]0
        foreach ($m in $models) { if ($m.group -eq 'chosen') { $total += $m.bytes } }
        $total -lt 10GB | Should Be $true
    }
}

# The README's two download choices, and the sizes it states for them.
Describe 'fetch-models.ps1 download choices' {
    $models = @(Read-Manifest $manifestPath)
    function Get-Names($set) { (@(Select-Models $models $set | ForEach-Object { $_.name }) | Sort-Object) -join ' ' }
    function Get-Size($set) { $t = [int64]0; foreach ($m in Select-Models $models $set) { $t += $m.bytes }; $t }

    It 'Speech is what turns a voice into text and tells speakers apart, with no writing model' {
        $want = 'nemotron-speech-streaming-en-560ms-int8', 'parakeet-tdt-0.6b-v2-int8', 'parakeet-tdt-0.6b-v3-int8',
            'pyannote-segmentation-3-0', 'sherpa-onnx-lib-v2.0.3', 'silero-vad', 'speaker-embedding-campplus-en'
        Get-Names 'Speech' | Should Be (($want | Sort-Object) -join ' ')
    }

    It 'Full is every chosen entry' {
        Get-Names 'Full' | Should Be ((@($models | Where-Object { $_.group -eq 'chosen' } | ForEach-Object { $_.name }) | Sort-Object) -join ' ')
    }

    It 'weighs what the README says: 1.8 GB and 10.5 GB' {
        "speech $([math]::Round((Get-Size 'Speech') / 1e9, 1))" | Should Be 'speech 1.8'
        "full $([math]::Round((Get-Size 'Full') / 1e9, 1))" | Should Be 'full 10.5'
    }

    It 'puts a set only on a chosen entry, and only speech' {
        foreach ($m in $models) {
            if (-not $m.ContainsKey('set')) { continue }
            "$($m.name)=$($m.group),$($m.set)" | Should Be "$($m.name)=chosen,speech"
        }
    }
}

Describe 'recorded.toml' {
    $recPath = Join-Path $here '..\..\models\recorded.toml'
    $rec = @{}
    foreach ($line in Get-Content -LiteralPath $recPath) {
        if ($line -match '^\s*([a-z_]+)\s*=\s*(.+?)\s*(#.*)?$') { $rec[$Matches[1]] = $Matches[2].Trim('"') }
    }
    $models = @(Read-Manifest $manifestPath)

    It 'names a model and draft that are chosen entries in manifest.toml (manifest names, not files)' {
        foreach ($k in 'model', 'draft') {
            $hit = @($models | Where-Object { $_.name -eq $rec[$k] })
            "$k=$($rec[$k]) in manifest: $($hit.Count) group: $($hit[0].group)" | Should Be "$k=$($rec[$k]) in manifest: 1 group: chosen"
        }
    }

    It 'records every launch setting P0-SPIKE measured with' {
        foreach ($k in 'ctx_size', 'kv_type', 'swa_full', 'prefix_reuse', 'need_bytes', 'gate', 'n_gpu_layers', 'flash_attn', 'fit', 'parallel', 'spec_type', 'spec_draft_n_max') {
            "$k present: $($rec.ContainsKey($k))" | Should Be "$k present: True"
        }
        "$($rec.flash_attn) $($rec.spec_type) $($rec.spec_draft_n_max) $($rec.n_gpu_layers) $($rec.fit) $($rec.parallel)" | Should Be 'true draft-mtp 4 99 false 1'
    }
}

Describe 'Assert-ManifestEntry' {
    $hash = '785b0751fc2c53dc14a4ce3d800e69ef9ce1009eb327ccf458afe09c242c26c9'
    It 'accepts a plain entry' {
        { Assert-ManifestEntry @{ name = 'ok-name.1'; file = 'Ok_File-1.tar.bz2'; sha256 = $hash; bytes = 1 } } | Should Not Throw
    }
    It 'refuses an entry without a size, which would fail every download as a size mismatch' {
        foreach ($bytes in $null, 0) {
            $entry = @{ name = 'ok'; file = 'a.bin'; sha256 = $hash }
            if ($null -ne $bytes) { $entry.bytes = $bytes }
            $got = try { Assert-ManifestEntry $entry; 'accepted' } catch { "$_" }
            "bytes=$bytes refused: $($got -match 'bytes')" | Should Be "bytes=$bytes refused: True"
        }
    }
    It 'checks each file of a model pinned file by file' {
        $good = @{ file = 'a.onnx'; sha256 = $hash; bytes = 1 }
        { Assert-ManifestEntry @{ name = 'ok'; file = 'dir'; parts = @($good) } } | Should Not Throw
        foreach ($bad in @{ file = '..\a'; sha256 = $hash; bytes = 1 }, @{ file = 'a'; sha256 = 'pin-after-first-download'; bytes = 1 },
            @{ file = 'a'; sha256 = $hash }, @{ file = 'a'; bytes = 1 }) {
            { Assert-ManifestEntry @{ name = 'ok'; file = 'dir'; parts = @($good, $bad) } } | Should Throw
        }
    }

    It 'refuses names and files that could leave Dest' {
        $bad = @(
            @{ name = '../up'; file = 'a.bin' },
            @{ name = 'a\b'; file = 'a.bin' },
            @{ name = 'a/b'; file = 'a.bin' },
            @{ name = '.hidden'; file = 'a.bin' },
            @{ name = 'Upper'; file = 'a.bin' },
            @{ name = 'ok'; file = '..\evil.bin' },
            @{ name = 'ok'; file = '../evil.bin' },
            @{ name = 'ok'; file = 'dir\evil.bin' },
            @{ name = 'ok'; file = 'dir/evil.bin' },
            @{ name = 'ok'; file = 'a..b.bin' },
            @{ name = 'ok'; file = 'C:evil.bin' },
            @{ name = 'ok'; file = '' }
        )
        foreach ($b in $bad) {
            $b.sha256 = $hash
            $got = try { Assert-ManifestEntry $b; 'accepted' } catch { "$_" }
            "$($b.name)|$($b.file): $($got -match 'unsafe')" | Should Be "$($b.name)|$($b.file): True"
        }
    }
}

Describe 'Read-Manifest' {
    It 'throws on a duplicate key in one entry' {
        $dup = Join-Path $TestDrive 'dup.toml'
        Set-Content -Path $dup -Value "[[model]]`nname = `"a`"`nname = `"b`""
        { Read-Manifest $dup } | Should Throw 'duplicate key'
    }

    It 'throws on a line it cannot parse' {
        $bad = Join-Path $TestDrive 'bad.toml'
        Set-Content -Path $bad -Value "[[model]]`nname = unquoted"
        { Read-Manifest $bad } | Should Throw 'cannot parse'
    }
}
