# scripts/release/installed-test.ps1 installs for real, so it is never run here: its functions are
# taken out of it and tried against folders and registry paths that are this test's own.
# As the script runs: an error stops.
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$script = (Resolve-Path -LiteralPath (Join-Path $here '..\..\..\..\scripts\release\installed-test.ps1')).Path
$ast = [System.Management.Automation.Language.Parser]::ParseFile($script, [ref]$null, [ref]$null)
$functions = @($ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.FunctionDefinitionAst] }, $true))
foreach ($f in $functions) { . ([scriptblock]::Create($f.Extent.Text)) }

# A registry path that is not there, as on an account nothing was ever installed for.
$nowhere = 'HKCU:\Software\installed-test-nowhere-' + [guid]::NewGuid().ToString('N')

Describe 'installed-test.ps1 on a fresh account: what is not there yet' {
    It 'finds no entries when there is no Uninstall key at all' {
        $uninstall = "$nowhere\Uninstall"
        @(Get-Entries).Count | Should Be 0
    }

    It 'takes the two entries it knows, and passes over a key that went away while it was read' {
        $uninstall = $script:nowhere
        Mock Test-Path { $true } -ParameterFilter { $LiteralPath -eq $nowhere }
        Mock Get-ChildItem {
            'one', 'gone', 'other', 'two' | ForEach-Object { [pscustomobject]@{ PSPath = "$nowhere\$_" } }
        }
        Mock Get-ItemProperty { [pscustomobject]@{ DisplayName = 'Whisper' } } -ParameterFilter { "$LiteralPath$Path" -like '*\one' }
        Mock Get-ItemProperty { [pscustomobject]@{ DisplayName = 'Something else' } } -ParameterFilter { "$LiteralPath$Path" -like '*\other' }
        Mock Get-ItemProperty { [pscustomobject]@{ DisplayName = 'Tellwright' } } -ParameterFilter { "$LiteralPath$Path" -like '*\two' }
        Mock Get-ItemProperty { throw 'Cannot find path' } -ParameterFilter { "$LiteralPath$Path" -like '*\gone' }
        (@(Get-Entries) | ForEach-Object { $_.DisplayName }) -join ',' | Should Be 'Whisper,Tellwright'
    }

    It 'reports a seeded file that was emptied as not kept, without stopping' {
        $script:failed = 0
        $seeded = @(Join-Path $TestDrive 'emptied.txt')
        Set-Content -LiteralPath $seeded[0] -Value $null
        New-Item -ItemType File -Force $seeded[0] | Out-Null
        (Test-Seeds 'x') -join "`n" | Should Match '^FAIL x: kept'
    }

    It 'asks for the Start menu and desktop folders even before they exist' {
        $text = Get-Content -LiteralPath $script -Raw
        $text | Should Match "GetFolderPath\('Programs', 'DoNotVerify'\)"
        $text | Should Match "GetFolderPath\('Desktop', 'DoNotVerify'\)"
    }
}

Describe 'installed-test.ps1: each part runs, whatever the one before it did' {
    # A child of its own, for a real exit code: the script's part runner and ending, with the
    # cleaning replaced by lines that say it was asked for.
    function Invoke-Harness([string[]]$Parts, [string]$Leftovers = '$false') {
        $harness = Join-Path $TestDrive 'parts.ps1'
        $head = @(
            "`$ErrorActionPreference = 'Stop'",
            "`$ast = [System.Management.Automation.Language.Parser]::ParseFile('$($script.Replace("'", "''"))', [ref]`$null, [ref]`$null)",
            "foreach (`$f in `$ast.FindAll({ param(`$n) `$n -is [System.Management.Automation.Language.FunctionDefinitionAst] }, `$true)) {",
            "    if ('Check', 'Invoke-Part', 'Complete-Run' -contains `$f.Name) { . ([scriptblock]::Create(`$f.Extent.Text)) }",
            '}',
            '$script:failed = 0; $script:notRun = 0; $script:dirty = $false',
            "function Test-Leftovers { $Leftovers }",
            "function Reset-State { Write-Output 'reset' }",
            "function Write-Seeds { Write-Output 'seeded' }"
        )
        Set-Content -LiteralPath $harness -Encoding UTF8 -Value ($head + $Parts + 'Complete-Run')
        $out = & powershell -NoProfile -ExecutionPolicy Bypass -File $harness
        [pscustomobject]@{ Code = $LASTEXITCODE; Text = ($out -join "`n") }
    }

    It 'counts a part that throws as a FAIL with its message and line, runs the next, and exits 1' {
        $r = Invoke-Harness "Invoke-Part 'first' { throw 'boom' }", "Invoke-Part 'second' { Check 'second ran' `$true }"
        $r.Text | Should Match 'FAIL first: boom \(line \d+\)'
        $r.Text | Should Match "reset`nseeded`nok   second ran"
        $r.Text | Should Match 'installed-test: FAIL, 1 check\(s\) failed, 0 part\(s\) not run'
        $r.Code | Should Be 1
    }

    It 'cleans up after a part with a failed check too' {
        $r = Invoke-Harness "Invoke-Part 'first' { Check 'no' `$false }", "Invoke-Part 'second' { Check 'second ran' `$true }"
        $r.Text | Should Match "FAIL no`ncleaning up before second`nreset`nseeded`nok   second ran"
        $r.Code | Should Be 1
    }

    It 'leaves what one passing part hands to the next alone, and exits 0' {
        $r = Invoke-Harness "Invoke-Part 'first' { Check 'one' `$true }", "Invoke-Part 'second' { Check 'two' `$true }"
        $r.Text | Should Be "ok   one`nok   two`ninstalled-test: ok"
        $r.Code | Should Be 0
    }

    It 'says a part did not run when it cannot be cleaned for, and exits 1' {
        $r = Invoke-Harness "Invoke-Part 'second' { Check 'second ran' `$true }" '$true'
        $r.Text | Should Match 'not run: second \(could not clean up first: '
        $r.Text | Should Not Match 'second ran'
        $r.Text | Should Match '0 check\(s\) failed, 1 part\(s\) not run'
        $r.Code | Should Be 1
    }

    It 'does every install, uninstall and check inside a part, and ends on the verdict' {
        $outside = @($ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.CommandAst] -and
                    'Check', 'Invoke-Setup', 'Install-Old', 'Uninstall-New', 'Test-Installed', 'Test-Seeds', 'Test-OldProgramGone' -contains $n.GetCommandName() }, $true) |
            Where-Object {
                $p = $_.Parent
                while ($p -and -not ($p -is [System.Management.Automation.Language.FunctionDefinitionAst]) -and
                    -not ($p -is [System.Management.Automation.Language.CommandAst] -and $p.GetCommandName() -eq 'Invoke-Part')) { $p = $p.Parent }
                -not $p
            })
        ($outside | ForEach-Object { $_.Extent.Text }) -join ' | ' | Should Be ''
        $ast.EndBlock.Statements[-1].Extent.Text | Should Be 'Complete-Run'
    }

    It 'prints the SHA-256 of the installers it was given' {
        (Get-Content -LiteralPath $script -Raw) | Should Match 'SHA-256 \$\(\(Get-FileHash -LiteralPath \$exe -Algorithm SHA256\)\.Hash\)'
    }
}

Describe 'installed-test.ps1: cleaning up after a part that failed' {
    It 'removes what the part left, and only then calls it clean' {
        $data = Join-Path $TestDrive 'data'
        $new = Join-Path $TestDrive 'new'
        $notes = Join-Path $TestDrive 'notes'
        $models = Join-Path $TestDrive 'models'
        $programs = Join-Path $TestDrive 'programs'
        $desktop = Join-Path $TestDrive 'desktop'
        $ext = Join-Path $TestDrive 'ext'
        $outside = Join-Path $TestDrive 'outside.js'
        $uninstall = "$nowhere\Uninstall"
        $run = "$nowhere\Run"
        $approved = "$nowhere\Approved"
        $vendor = "$nowhere\whisper"
        foreach ($d in $data, $new, $notes, $models, $programs, $desktop, $ext) { New-Item -ItemType Directory -Force $d | Out-Null }
        foreach ($f in "$data\whisper-core.exe", "$data\uninstall.exe", "$new\whisper-core.exe", "$programs\Tellwright.lnk", "$desktop\Whisper.lnk", $outside) {
            Set-Content -LiteralPath $f -Value 'x'
        }
        $script:ran = @()
        Mock Invoke-Setup { $script:ran += $Exe; 0 }

        Test-Leftovers | Should Be $true
        Reset-State | Out-Null
        Test-Leftovers | Should Be $false
        $script:ran -join ',' | Should Be "$data\uninstall.exe"
        @(Get-Item $data, $new, $notes, $models, $ext, $outside, "$programs\Tellwright.lnk", "$desktop\Whisper.lnk" -ErrorAction SilentlyContinue).Count | Should Be 0
    }
}
