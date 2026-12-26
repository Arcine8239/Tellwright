# Installs, upgrades and uninstalls for real, and checks what is left each time. Only on a
# GitHub-hosted runner (the release workflow): it refuses to run anywhere else.
#   installed-test.ps1 -OldInstaller <setup exe of an earlier version> -Installer <the setup exe to publish>
# 1.0 was called Whisper and put its program in the data folder; from 1.1 it is Tellwright, in its own folder.
# Exit 0: every check passed. 1: a check failed or a part did not run. 2: not a runner, nothing was touched.
param(
    [Parameter(Mandatory = $true)][string]$OldInstaller,
    [Parameter(Mandatory = $true)][string]$Installer
)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    Write-Output 'installed-test: runs only on a GitHub-hosted runner, as it installs and uninstalls for real.'
    exit 2
}

# Nothing on PATH but Windows: the installed app has to bring what it runs.
$env:PATH = "$env:SystemRoot\System32;$env:SystemRoot;$env:SystemRoot\System32\WindowsPowerShell\v1.0"

# The data folder (1.0 installed its program there too), the notes and the models: all keep the
# name Whisper. The new program has its own folder.
$data = Join-Path $env:LOCALAPPDATA 'Whisper'
$new = Join-Path $env:LOCALAPPDATA 'Tellwright'
$notes = Join-Path $env:USERPROFILE 'Whisper'
$models = Join-Path $env:USERPROFILE 'Whisper-models'
# A fresh account has none of these keys and may not have these folders: nothing here may need one
# to be there.
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$approved = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run'
$uninstall = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall'
$vendor = 'HKCU:\Software\whisper'
$programs = [Environment]::GetFolderPath('Programs', 'DoNotVerify')
$desktop = [Environment]::GetFolderPath('Desktop', 'DoNotVerify')
# The browser extension's copy, what the installer put it from, and the file its link points at.
$ext = Join-Path $env:USERPROFILE 'Tellwright-meet-extension'
$installedExt = Join-Path $new 'resources\meet-extension'
$outside = Join-Path $env:USERPROFILE 'installed-test-outside.js'

# The version to upgrade from: what it is called, where its program is and how this output names it.
$whisperOld = (Split-Path $OldInstaller -Leaf) -like 'Whisper_*'
$oldName = if ($whisperOld) { 'Whisper' } else { 'Tellwright' }
$oldDir = if ($whisperOld) { $data } else { $new }
$old = ((Split-Path $OldInstaller -Leaf) -split '_')[1] -replace '\.0$', ''

# Files of the person's, under names the app never writes itself.
$seeded = @(
    "$data\meetings\installed-test\seed.txt",
    "$data\custom_start.wav",
    "$data\agent\kept\installed-test.json",
    "$notes\installed-test.md",
    "$models\installed-test.bin"
)
# What holds the person's dictations and settings. Only the app writes these, so they are checked
# for being there, and for their bytes only where nothing runs the app in between.
$appData = "$data\whisper.db", "$data\settings_store.json"

$script:failed = 0
$script:notRun = 0
$script:dirty = $false
function Check([string]$What, [bool]$Ok) {
    if ($Ok) { Write-Output "ok   $What" }
    else { Write-Output "FAIL $What"; $script:failed++ }
}
function Invoke-Setup([string]$Exe) {
    (Start-Process -FilePath $Exe -ArgumentList '/S' -PassThru -Wait).ExitCode
}
function Get-Entries {
    if (-not (Test-Path -LiteralPath $uninstall)) { return }
    foreach ($key in @(Get-ChildItem -LiteralPath $uninstall)) {
        # An uninstaller can take a key away between the list and the read.
        try { $entry = Get-ItemProperty -LiteralPath $key.PSPath }
        catch {
            if (Test-Path -LiteralPath $key.PSPath) { throw }
            continue
        }
        if ($entry.DisplayName -eq 'Whisper' -or $entry.DisplayName -eq 'Tellwright') { $entry }
    }
}
function Get-Value([string]$Key, [string]$Name) {
    $item = Get-ItemProperty -Path $Key -Name $Name -ErrorAction SilentlyContinue
    if ($item) { $item.$Name }
}
function Get-LinkTarget([string]$Path) {
    if (Test-Path -LiteralPath $Path) { (New-Object -ComObject WScript.Shell).CreateShortcut($Path).TargetPath }
}
function Get-Files([string]$Folder) {
    if (Test-Path -LiteralPath $Folder) {
        Get-ChildItem -LiteralPath $Folder -Recurse -File -Force | ForEach-Object { $_.FullName }
    }
}
function Get-Hashes([string[]]$Files) {
    $hashes = @{}
    foreach ($file in $Files) { $hashes[$file] = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash }
    $hashes
}
function Get-Changed([hashtable]$Held) {
    foreach ($file in $Held.Keys) {
        if (-not (Test-Path -LiteralPath $file) -or (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $Held[$file]) { $file }
    }
}
function Write-Seeds {
    foreach ($file in $seeded) {
        New-Item -ItemType Directory -Force (Split-Path $file) | Out-Null
        Set-Content -LiteralPath $file -Value "installed-test: $file" -Encoding UTF8
    }
}
function Test-Seeds([string]$When) {
    foreach ($file in $seeded) {
        $kept = (Test-Path -LiteralPath $file) -and "$(Get-Content -LiteralPath $file -Raw)".Trim() -eq "installed-test: $file"
        Check "${When}: kept $file" $kept
    }
}
function Test-Installed([string]$When) {
    $entries = @(Get-Entries)
    Check "${When}: one entry, Tellwright's" ($entries.Count -eq 1 -and $entries[0].DisplayName -eq 'Tellwright')
    Check "${When}: the program is in its own folder" (Test-Path -LiteralPath "$new\whisper-core.exe")
    Check "${When}: Start menu shortcut starts it" ((Get-LinkTarget "$programs\Tellwright.lnk") -eq "$new\whisper-core.exe")
    Check "${When}: no Whisper shortcut" (-not (Test-Path "$programs\Whisper.lnk") -and -not (Test-Path "$desktop\Whisper.lnk"))
    Check "${When}: no start-at-login value of 1.0's" ($null -eq (Get-Value $run 'Whisper'))
}
function Test-OldProgramGone([string]$When) {
    if (-not $whisperOld) {
        # The same folder: the program there must be the new one.
        Check "${When}: the program is no longer $old's" ($script:oldProgram.Count -gt 0 -and (Get-FileHash -LiteralPath "$new\whisper-core.exe" -Algorithm SHA256).Hash -ne $script:oldHash)
        return
    }
    $left = @($script:oldProgram | Where-Object { Test-Path -LiteralPath $_ })
    Check "${When}: none of ${old}'s program files is left ($($left -join ', '))" ($script:oldProgram.Count -gt 0 -and $left.Count -eq 0)
}
function Install-Old {
    $script:oldProgram = @()
    $script:oldHash = ''
    $before = @(Get-Files $oldDir)
    Check "${old}: the installer succeeds" ((Invoke-Setup $OldInstaller) -eq 0)
    $entries = @(Get-Entries)
    Check "${old}: installed, listed as $oldName" ((Test-Path -LiteralPath "$oldDir\whisper-core.exe") -and $entries.Count -eq 1 -and $entries[0].DisplayName -eq $oldName)
    # What the installer itself put there: the old program.
    $script:oldProgram = @(Get-Files $oldDir | Where-Object { $before -notcontains $_ })
    $script:oldHash = (Get-FileHash -LiteralPath "$oldDir\whisper-core.exe" -Algorithm SHA256).Hash
    # As the app's own start-at-login switch writes it: the path and a space.
    Set-ItemProperty -Path $run -Name $oldName -Value "$oldDir\whisper-core.exe "
}
function Uninstall-New([string]$When) {
    Check "${When}: the uninstaller succeeds" ((Invoke-Setup "$new\uninstall.exe") -eq 0)
    # uninstall.exe hands over to a copy of itself; wait for that one's work.
    $until = (Get-Date).AddMinutes(3)
    while (@(Get-Entries).Count -and (Get-Date) -lt $until) { Start-Sleep -Seconds 2 }
    Check "${When}: no entry left" (@(Get-Entries).Count -eq 0)
    Check "${When}: the program is gone" (-not (Test-Path -LiteralPath "$new\whisper-core.exe"))
    Check "${When}: no shortcut left" (-not (Test-Path "$programs\Tellwright.lnk") -and -not (Test-Path "$desktop\Tellwright.lnk"))
    Check "${When}: no start-at-login value left" ($null -eq (Get-Value $run 'Tellwright'))
    Test-Seeds $When
}

# What a part that failed can leave behind: an install, start-at-login values, the extension's copy.
function Test-Leftovers {
    [bool](@(Get-Entries).Count -or
        (Test-Path -LiteralPath "$new\whisper-core.exe") -or
        (Test-Path -LiteralPath "$data\whisper-core.exe") -or
        (Test-Path -LiteralPath "$data\uninstall.exe") -or
        (Test-Path -LiteralPath $ext) -or
        $null -ne (Get-Value $run 'Whisper') -or
        $null -ne (Get-Value $run 'Tellwright') -or
        $null -ne (Get-Value $approved 'Whisper') -or
        $null -ne (Get-Value $approved 'Tellwright'))
}
# Only for this runner's own leftovers: everything the parts make goes.
function Reset-State {
    Get-Process | Where-Object { $_.Path -like "$data\*" -or $_.Path -like "$new\*" } |
        Stop-Process -Force -ErrorAction SilentlyContinue
    $ran = $false
    foreach ($exe in "$new\uninstall.exe", "$data\uninstall.exe") {
        if (Test-Path -LiteralPath $exe) {
            try { [void](Invoke-Setup $exe); $ran = $true }
            catch { Write-Output "cleaning: $exe did not run: $($_.Exception.Message)" }
        }
    }
    $until = (Get-Date).AddMinutes(2)
    while ($ran -and @(Get-Entries).Count -and (Get-Date) -lt $until) { Start-Sleep -Seconds 2 }
    foreach ($entry in @(Get-Entries)) { Remove-Item -LiteralPath $entry.PSPath -Recurse -Force -ErrorAction SilentlyContinue }
    foreach ($name in 'Whisper', 'Tellwright') {
        foreach ($key in $run, $approved) { Remove-ItemProperty -Path $key -Name $name -ErrorAction SilentlyContinue }
        foreach ($path in "$vendor\$name", "$programs\$name.lnk", "$desktop\$name.lnk") {
            if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Recurse -Force -ErrorAction SilentlyContinue }
        }
    }
    foreach ($path in $data, $new, $notes, $models, $ext, $outside) {
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Recurse -Force -ErrorAction SilentlyContinue }
    }
    if ((Test-Path -LiteralPath $data) -or (Test-Path -LiteralPath $new)) { throw "could not remove $data or $new" }
}
# One numbered part. A part that throws is a FAIL and the next still runs. After a failure the
# runner is cleaned first, and a part it cannot be cleaned for is not run.
function Invoke-Part([string]$Name, [scriptblock]$Part) {
    try {
        if ($script:dirty -or (Test-Leftovers)) {
            Write-Output "cleaning up before $Name"
            Reset-State
            if (Test-Leftovers) { throw 'something is still installed' }
            # The later parts look for files an earlier one wrote.
            Write-Seeds
            $script:dirty = $false
        }
    }
    catch {
        Write-Output "not run: $Name (could not clean up first: $($_.Exception.Message))"
        $script:notRun++
        return
    }
    $before = $script:failed
    try { & $Part }
    catch {
        Write-Output "FAIL ${Name}: $($_.Exception.Message) (line $($_.InvocationInfo.ScriptLineNumber))"
        $script:failed++
    }
    if ($script:failed -ne $before) { $script:dirty = $true }
}
function Complete-Run {
    if ($script:failed -or $script:notRun) {
        Write-Output "installed-test: FAIL, $script:failed check(s) failed, $script:notRun part(s) not run"
        exit 1
    }
    Write-Output 'installed-test: ok'
    exit 0
}

foreach ($exe in $Installer, $OldInstaller) {
    Write-Output "testing $(Split-Path $exe -Leaf), SHA-256 $((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash)"
}
if (@(Get-Entries).Count -or (Test-Path -LiteralPath $data) -or (Test-Path -LiteralPath $new)) {
    Write-Output 'installed-test: this runner already has the app or its data; nothing was done.'
    exit 1
}
if (-not (Test-Path $run)) { New-Item -Path $run -Force | Out-Null }

# 1. A first install, then uninstall.
Invoke-Part '1, install and uninstall' {
    Check 'install: the installer succeeds' ((Invoke-Setup $Installer) -eq 0)
    Test-Installed 'install'
    Check 'install: start at login is off' ($null -eq (Get-Value $run 'Tellwright'))
    Write-Seeds
    Uninstall-New 'uninstall'
}

# 2. Upgrade from the old version while it runs, with start at login on.
Invoke-Part "2, upgrade while $old runs" {
    Install-Old
    $app = Start-Process -FilePath "$oldDir\whisper-core.exe" -PassThru
    Start-Sleep -Seconds 15
    $wasRunning = -not $app.HasExited
    if (-not $wasRunning) { Write-Output "not run: closing a running $old (it did not stay running on this runner)" }
    # The old version's own database and settings, as far as it made them here.
    $made = @($appData | Where-Object { Test-Path -LiteralPath $_ })
    foreach ($file in $appData) {
        if ($made -notcontains $file) { Write-Output "not run: $old made no $(Split-Path $file -Leaf) on this runner" }
    }
    Write-Seeds
    Check 'upgrade: the installer succeeds' ((Invoke-Setup $Installer) -eq 0)
    if ($wasRunning) { Check "upgrade: the running $old was closed" ($app.WaitForExit(10000)) }
    Test-Installed 'upgrade'
    Check 'upgrade: no program or uninstaller in the data folder' (-not (Test-Path -LiteralPath "$data\whisper-core.exe") -and -not (Test-Path -LiteralPath "$data\uninstall.exe"))
    Check 'upgrade: start at login carried over' ((Get-Value $run 'Tellwright') -eq "$new\whisper-core.exe ")
    Test-OldProgramGone 'upgrade'
    Test-Seeds 'upgrade'
    foreach ($file in $made) { Check "upgrade: kept ${old}'s $file" (Test-Path -LiteralPath $file) }
    # A first start of the new one leaves start at login and the data as they are.
    $first = Start-Process -FilePath "$new\whisper-core.exe" -PassThru
    Start-Sleep -Seconds 15
    if ($first.HasExited) { Write-Output 'not run: a first start of the new one (it did not stay running on this runner)' }
    else {
        Check 'first start: start at login is as the upgrade left it' ((Get-Value $run 'Tellwright') -eq "$new\whisper-core.exe ")
        Test-Seeds 'first start'
        foreach ($file in $made) { Check "first start: kept ${old}'s $file" (Test-Path -LiteralPath $file) }
        Stop-Process -Id $first.Id -Force -ErrorAction SilentlyContinue
        [void]$first.WaitForExit(10000)
    }
    Uninstall-New 'uninstall after upgrade'
}

# 3. Upgrade with start at login turned off in Task Manager: it stays off.
Invoke-Part '3, upgrade with start at login off in Task Manager' {
    Install-Old
    if (-not (Test-Path $approved)) { New-Item -Path $approved -Force | Out-Null }
    $off = [byte[]](3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8)
    New-ItemProperty -Path $approved -Name $oldName -PropertyType Binary -Value $off -Force | Out-Null
    Check 'upgrade, off: the installer succeeds' ((Invoke-Setup $Installer) -eq 0)
    Test-Installed 'upgrade, off'
    Test-OldProgramGone 'upgrade, off'
    # Off is no value at all or, from 1.1 on, one that Task Manager's mark (an odd first byte) still holds back.
    $mark = Get-Value $approved 'Tellwright'
    Check 'upgrade, off: start at login stays off' ($null -eq (Get-Value $run 'Tellwright') -or (-not $whisperOld -and $mark -and $mark[0] % 2 -eq 1))
    Check "upgrade, off: no Task Manager mark of 1.0's" ($null -eq (Get-Value $approved 'Whisper'))
    Test-Seeds 'upgrade, off'
    Uninstall-New 'uninstall after that'
    # The uninstaller may leave this mark; a later part must not start with it.
    Remove-ItemProperty -Path $approved -Name 'Tellwright' -ErrorAction SilentlyContinue
}

# Upgrade with start at login never turned on: it stays off. The app does not run between the old
# version's install and the upgrade, so every file in the data and notes folders must come through unchanged.
Invoke-Part 'upgrade with start at login never on' {
    Install-Old
    Remove-ItemProperty -Path $run -Name $oldName
    foreach ($file in $appData) {
        if (-not (Test-Path -LiteralPath $file)) { Set-Content -LiteralPath $file -Value 'installed-test: stand-in' -Encoding UTF8 }
    }
    $held = Get-Hashes @(@(Get-Files $data | Where-Object { $script:oldProgram -notcontains $_ }) + @(Get-Files $notes))
    Check 'upgrade, never on: the installer succeeds' ((Invoke-Setup $Installer) -eq 0)
    Test-Installed 'upgrade, never on'
    Test-OldProgramGone 'upgrade, never on'
    Check 'upgrade, never on: start at login stays off' ($null -eq (Get-Value $run 'Tellwright'))
    $changed = @(Get-Changed $held)
    Check "upgrade, never on: all $($held.Count) files of the data and notes folders unchanged ($($changed -join ', '))" ($changed.Count -eq 0)
    Test-Seeds 'upgrade, never on'
    Uninstall-New 'uninstall after the never-on upgrade'
}

# 4. The browser extension's copy (the app makes it by copying the installed one). A real uninstall
# takes only what the installed extension also has, byte for byte; an upgrade or a reinstall, which
# runs the uninstaller in place, takes nothing.
Invoke-Part '4, an unchanged extension copy' {
    Check 'extension: the installer succeeds' ((Invoke-Setup $Installer) -eq 0)
    Check 'extension: the installed one has files and no folders' (@(Get-ChildItem -LiteralPath $installedExt -File).Count -gt 0 -and @(Get-ChildItem -LiteralPath $installedExt -Directory).Count -eq 0)
    Copy-Item -LiteralPath $installedExt -Destination $ext -Recurse
    Uninstall-New 'uninstall with an unchanged copy'
    Check 'uninstall with an unchanged copy: the folder is gone' (-not (Test-Path -LiteralPath $ext))
}

Invoke-Part '4, a changed extension copy' {
    Check 'extension again: the installer succeeds' ((Invoke-Setup $Installer) -eq 0)
    Copy-Item -LiteralPath $installedExt -Destination $ext -Recurse
    Add-Content -LiteralPath "$ext\manifest.json" -Value ' '
    Set-Content -LiteralPath "$ext\mine.txt" -Value 'mine'
    # A link out of the folder, named like a shipped file, to a file with that file's content.
    Copy-Item -LiteralPath "$installedExt\options.js" -Destination $outside
    Remove-Item -LiteralPath "$ext\options.js"
    New-Item -ItemType SymbolicLink -Path "$ext\options.js" -Target $outside | Out-Null
    $count = @(Get-ChildItem -LiteralPath $ext -Force).Count
    $inPlace = Start-Process -FilePath "$new\uninstall.exe" -ArgumentList '/S', "_?=$new" -PassThru -Wait
    Check 'run in place, as an installer does: the uninstaller succeeds' ($inPlace.ExitCode -eq 0)
    Check 'run in place: the copy is whole' (@(Get-ChildItem -LiteralPath $ext -Force).Count -eq ($count))
    Check 'extension, a third time: the installer succeeds' ((Invoke-Setup $Installer) -eq 0)
    Uninstall-New 'uninstall with a changed copy'
    $left = @(Get-ChildItem -LiteralPath $ext -Force -ErrorAction SilentlyContinue | ForEach-Object { $_.Name } | Sort-Object) -join ', '
    Check "uninstall with a changed copy: only the changed file, the added one and the link stay ($left)" ($left -eq 'manifest.json, mine.txt, options.js')
    Check 'uninstall with a changed copy: the file the link points at is untouched' (Test-Path -LiteralPath $outside)
}

Complete-Run
