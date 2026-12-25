# Pester 3.4 (Windows' built-in). Run: scripts/checks/pester.ps1 (app-check runs this folder).
# The uninstaller hook app/core/nsis/hooks.nsh: vb-hunt-H7 / vb-hunt-u-M1 (the "Delete the application
# data" box deletes the data folder's contents, the notes and models stay and the box's page says where
# and how big), vc-hunt-M20 (an uninstaller started by an installer never shows or acts on the box),
# rulings d174, d177 and d180. Reads files only: no build, no installer. One exception, the
# extension copy's removal: that one macro is compiled into a throwaway program that works in a
# temp folder (skipped, and so not proven, where there is no makensis).
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$app = (Resolve-Path (Join-Path $here '..\..\..')).Path
$core = Join-Path $app 'core'
$hookPath = Join-Path $core 'nsis\hooks.nsh'
$confPath = Join-Path $core 'tauri.conf.json'

# The hook's code lines: comments and blank lines dropped, each line trimmed. NSIS comments start
# with ; or #, and the hook keeps no ; inside a string.
$code = @()
if (Test-Path -LiteralPath $hookPath) {
    $code = @(Get-Content -LiteralPath $hookPath | ForEach-Object { ($_ -replace '^\s*[;#].*$', '' -replace '\s+;.*$', '').Trim() } | Where-Object { $_ })
}

# The lines between a block's first line (exact) and its end line (exact), not included.
function Get-Block([string[]]$Lines, [string]$Start, [string]$End) {
    $out = @(); $in = $false
    foreach ($l in $Lines) {
        if (-not $in -and $l -eq $Start) { $in = $true; continue }
        if ($in -and $l -eq $End) { break }
        if ($in) { $out += $l }
    }
    $out
}

# Index of the first line equal to $Line, or -1.
function Find-Line([string[]]$Lines, [string]$Line) {
    for ($i = 0; $i -lt $Lines.Count; $i++) { if ($Lines[$i] -eq $Line) { return $i } }
    return -1
}

# The quoted target of a Delete or RMDir line.
function Get-Target([string]$Line) {
    if ($Line -match '"([^"]*)"\s*$') { $Matches[1] } else { '' }
}

$items = @(Get-Block $code '!macro HK_DATA_ITEMS ACTION' '!macroend')
$deleteFile = @(Get-Block $code '!macro HK_DELETE_FILE ITEM' '!macroend')
$deleteDir = @(Get-Block $code '!macro HK_DELETE_DIR ITEM' '!macroend')
$sizeFile = @(Get-Block $code '!macro HK_SIZE_FILE ITEM' '!macroend')
$sizeDir = @(Get-Block $code '!macro HK_SIZE_DIR ITEM' '!macroend')
$functions = @(Get-Block $code '!macro NSIS_HOOK_PREFINISHPAGE' '!macroend')
$deleteData = @(Get-Block $functions 'Function un.HkDeleteData' 'FunctionEnd')
$dataSize = @(Get-Block $functions 'Function un.HkDataSize' 'FunctionEnd')
$guiInit = @(Get-Block $functions 'Function un.HkGuiInit' 'FunctionEnd')
$kept = @(Get-Block $functions 'Function un.HkKeptFolders' 'FunctionEnd')
$sizeText = @(Get-Block $functions 'Function un.HkSizeText' 'FunctionEnd')
$pageText = @(Get-Block $functions 'Function un.HkPageText' 'FunctionEnd')
# d191: the two items an earlier Whisper kept in $APPDATA\${BUNDLEID}, and their own list and actions.
$oldItems = @(Get-Block $code '!macro HK_OLD_ITEMS ACTION' '!macroend')
$oldDeleteFile = @(Get-Block $code '!macro HK_OLD_DELETE_FILE ITEM' '!macroend')
$oldDeleteDir = @(Get-Block $code '!macro HK_OLD_DELETE_DIR ITEM' '!macroend')
$oldSizeFile = @(Get-Block $code '!macro HK_OLD_SIZE_FILE ITEM' '!macroend')
$oldSizeDir = @(Get-Block $code '!macro HK_OLD_SIZE_DIR ITEM' '!macroend')
$oldData = @(Get-Block $functions 'Function un.HkOldData' 'FunctionEnd')

# Runs un.HkPageText's own lines for one case, as NSIS would: only the few statements it uses are
# known (Push, Pop, StrCpy and StrLen with one operand, Call un.HkSizeText, ${If}/${ElseIf}/${Else}/
# ${EndIf} with ==, > and =). Every line is checked against that set BEFORE anything runs, so a line
# in a branch no case takes can't slip through (VB L1); the StrCpy offset form throws (VB L2). NSIS's
# == ignores case, and so does this one. un.HkSizeText is stood in for by "SIZE[<folder>]".
# Returns the page's notes and models parts.
function Invoke-PageText([string]$NotesDir, [string]$ModelsDir, [string[]]$Lines = $pageText) {
    $operand = '("[^"]*"|\$\w+|-?\d+)'
    $known = @(
        "^\`$\{(If|ElseIf)\} $operand (==|>|=) $operand`$",
        '^\$\{(Else|EndIf)\}$',
        '^(Push|Pop) \$\w+$',
        "^(StrCpy|StrLen) \`$\w+ $operand`$",
        '^Call un\.HkSizeText$'
    )
    if ($Lines.Count -eq 0) { throw 'no Function un.HkPageText in the hook' }
    foreach ($line in $Lines) {
        if (-not @($known | Where-Object { $line -match $_ }).Count) { throw "un.HkPageText line the test can't run: $line" }
    }
    $v = @{ HkNotesDir = $NotesDir; HkModelsDir = $ModelsDir; HkNotesSize = ''; HkModelsSize = ''
        HkNotesText = ''; HkModelsText = ''; R0 = ''; R1 = ''; R2 = '' }
    $names = @($v.Keys | Sort-Object { $_.Length } -Descending)
    function Expand([string]$s) { foreach ($n in $names) { $s = $s.Replace('$' + $n, [string]$v[$n]) }; $s }
    function Val([string]$x) {
        if ($x -match '^"(.*)"$') { return (Expand $Matches[1]) }
        if ($x -match '^\$(\w+)$') { return [string]$v[$Matches[1]] }
        $x
    }
    function Test-Cond([string]$c) {
        if ($c -notmatch "^$operand (==|>|=) $operand`$") { throw "un.HkPageText condition the test can't run: $c" }
        $left = $Matches[1]; $op = $Matches[2]; $right = $Matches[3]
        $a = Val $left; $b = Val $right
        switch ($op) {
            '==' { return ($a -eq $b) }
            '>' { return ([int]$a -gt [int]$b) }
            '=' { return ([int]$a -eq [int]$b) }
        }
    }
    $stack = New-Object System.Collections.Stack
    $ifs = New-Object System.Collections.Stack
    $on = $true
    foreach ($line in $Lines) {
        if ($line -match '^\$\{If\} (.+)$') {
            $c = $Matches[1]; $t = $on -and (Test-Cond $c)
            $ifs.Push(@{ parent = $on; taken = $t }); $on = $t; continue
        }
        if ($line -match '^\$\{ElseIf\} (.+)$') {
            $c = $Matches[1]; $f = $ifs.Peek(); $t = $f.parent -and -not $f.taken -and (Test-Cond $c)
            if ($t) { $f.taken = $true }
            $on = $t; continue
        }
        if ($line -eq '${Else}') { $f = $ifs.Peek(); $on = $f.parent -and -not $f.taken; $f.taken = $true; continue }
        if ($line -eq '${EndIf}') { $f = $ifs.Pop(); $on = $f.parent; continue }
        if (-not $on) { continue }
        if ($line -match '^Push \$(\w+)$') { $stack.Push([string]$v[$Matches[1]]); continue }
        if ($line -match '^Pop \$(\w+)$') { $n = $Matches[1]; $v[$n] = $stack.Pop(); continue }
        if ($line -match "^StrCpy \`$(\w+) $operand`$") { $n = $Matches[1]; $x = $Matches[2]; $v[$n] = Val $x; continue }
        if ($line -match "^StrLen \`$(\w+) $operand`$") { $n = $Matches[1]; $x = $Matches[2]; $v[$n] = [string](Val $x).Length; continue }
        if ($line -eq 'Call un.HkSizeText') { $v['R0'] = 'SIZE[' + $v['R0'] + ']'; continue }
        throw "un.HkPageText line the test can't run: $line"
    }
    if ($ifs.Count -ne 0) { throw 'un.HkPageText: an ${If} is not closed' }
    @{ notes = $v['HkNotesText']; models = $v['HkModelsText'] }
}
# A folder path of exactly $Length characters; with spaces unless -NoSpaces.
function New-TestPath([int]$Length, [switch]$NoSpaces) {
    $fill = if ($NoSpaces) { 'x' } else { 'My notes ' }
    $p = 'C:\'
    while ($p.Length -lt $Length) { $p += $fill }
    $p.Substring(0, $Length)
}
$pre = @(Get-Block $code '!macro NSIS_HOOK_PREUNINSTALL' '!macroend')
$post = @(Get-Block $code '!macro NSIS_HOOK_POSTUNINSTALL' '!macroend')
$preInstall = @(Get-Block $code '!macro NSIS_HOOK_PREINSTALL' '!macroend')
$removeCopy = @(Get-Block $code '!macro HK_REMOVE_MATCHING SHIPPED COPY' '!macroend')
$postInstall = @(Get-Block $code '!macro NSIS_HOOK_POSTINSTALL' '!macroend')
# The uninstaller's lines: all but the upgrade's two install-side macros and the extension copy's
# removal, which have their own tests below. Cut by place, not by content, as they share lines
# such as ${EndIf} with the rest.
$unCode = @(); $apart = $false
foreach ($l in $code) {
    if ($l -eq '!macro NSIS_HOOK_PREINSTALL' -or $l -eq '!macro NSIS_HOOK_POSTINSTALL' -or $l -eq '!macro HK_REMOVE_MATCHING SHIPPED COPY') { $apart = $true }
    if (-not $apart) { $unCode += $l }
    if ($l -eq '!macroend') { $apart = $false }
}
$deletes = @($unCode | Where-Object { $_ -match '^(Delete|RMDir)\b' })

# The one list of data items (HK_DATA_ITEMS): the deletes and the size on the box's page both come
# from it. Names under the data folder: "whisper.db", "agent\config", ...
$listed = @($items | ForEach-Object { if ($_ -match '^!insertmacro \$\{ACTION\}_(?:FILE|DIR) "([^"]+)"$') { $Matches[1] } })
$listedDirs = @($items | ForEach-Object { if ($_ -match '^!insertmacro \$\{ACTION\}_DIR "([^"]+)"$') { $Matches[1] } })

# What the app writes in its data folder, read from the code so a new item can't be missed.
$expected = New-Object System.Collections.Generic.List[string]
# 1. Every data.join("x") / data_dir.join("x") outside the tests in app/core/src: whisper.db (store/db.rs:62,
#    agent/mod.rs:159 and 185, meeting/mod.rs:1208), meetings (meeting/files.rs:30, the meeting audio),
#    debug (dictation/live_miss.rs:20, the draft captures), webview (lib.rs:137, windows/mod.rs:177,
#    WebView2's data), logs (lib.rs:1105).
# Not trial.rs: its data.join names are the trial copy's own folder, `trial-data` beside the exe. Only a
# build with the `trial` feature makes them (`trial::start`), and no installer carries that build.
Get-ChildItem -LiteralPath (Join-Path $core 'src') -Recurse -Filter *.rs | Where-Object { $_.Name -ne 'trial.rs' } | ForEach-Object {
    $t = Get-Content -LiteralPath $_.FullName -Raw
    if (-not $t) { return }
    $cut = $t.IndexOf('#[cfg(test)]')
    if ($cut -ge 0) { $t = $t.Substring(0, $cut) }
    foreach ($m in [regex]::Matches($t, '(?<!\w)(?:data_dir|data)\.join\("([^"]+)"\)')) {
        $expected.Add(($m.Groups[1].Value -split '/')[0])
    }
}
# portable.rs:81 joins "huggingface" to the portable Data folder: the portable copy's model downloads.
# Models stay (d177), and an installed copy never writes it.
while ($expected.Remove('huggingface')) { }
# 2. Named in constants.
$settingsRs = Get-Content -LiteralPath (Join-Path $core 'src\settings.rs') -Raw
foreach ($name in 'SETTINGS_STORE_PATH', 'DAMAGED_SETTINGS_COPY', 'PRE17_SETTINGS_COPY') {
    # settings_store.json, and the damaged copy and the pre-#17 copy (d174) kept beside it.
    $m = [regex]::Match($settingsRs, ('const ' + $name + ':\s*&str\s*=\s*"([^"]+)"'))
    if ($m.Success) { $expected.Add($m.Groups[1].Value) } else { $expected.Add("<no $name in settings.rs>") }
}
# A later damaged copy takes the first free settings_store.damaged-N.json (keep_damaged_bytes), so
# the list names them by pattern; a save cut off mid-write leaves its temp file (temp_file_for).
$m = [regex]::Match($settingsRs, 'DAMAGED_SETTINGS_COPY\.replace\("\.json", &format!\("-\{n\}(\.json)"\)\)')
$damaged = [regex]::Match($settingsRs, 'const DAMAGED_SETTINGS_COPY:\s*&str\s*=\s*"([^"]+)\.json"')
if ($m.Success -and $damaged.Success) { $expected.Add($damaged.Groups[1].Value + '-*.json') } else { $expected.Add('<no numbered damaged copy in settings.rs>') }
$m = [regex]::Match($settingsRs, 'fn temp_file_for[^{]*\{\s*path\.with_extension\("([^"]+)"\)')
$store = [regex]::Match($settingsRs, 'const SETTINGS_STORE_PATH:\s*&str\s*=\s*"([^"]+)\.json"')
if ($m.Success -and $store.Success) { $expected.Add($store.Groups[1].Value + '.' + $m.Groups[1].Value) } else { $expected.Add('<no temp_file_for in settings.rs>') }
$legacyRs = Get-Content -LiteralPath (Join-Path $core 'src\legacy_data.rs') -Raw
# legacy_data.rs:12-14: Handy's old dictation history (history.db and its side files, recordings\*.wav).
$m = [regex]::Match($legacyRs, 'HISTORY_FILES:[^=]*=\s*\[([^\]]*)\]')
if ($m.Success) { foreach ($f in [regex]::Matches($m.Groups[1].Value, '"([^"]+)"')) { $expected.Add($f.Groups[1].Value) } } else { $expected.Add('<no HISTORY_FILES in legacy_data.rs>') }
$m = [regex]::Match($legacyRs, 'RECORDINGS_DIR:\s*&str\s*=\s*"([^"]+)"')
if ($m.Success) { $expected.Add($m.Groups[1].Value) } else { $expected.Add('<no RECORDINGS_DIR in legacy_data.rs>') }
# audio_feedback.rs:34-35: the person's own start and stop sounds (resolve_app_data, the data folder).
$soundsRs = Get-Content -LiteralPath (Join-Path $core 'src\audio_feedback.rs') -Raw
foreach ($f in [regex]::Matches($soundsRs, '"(custom_[a-z]+\.wav)"')) { $expected.Add($f.Groups[1].Value) }
# ai/src/speech/hotwords.rs:20 and final_pass.rs:605: the generated BPE vocabularies, in asr\.
$hotRs = Get-Content -LiteralPath (Join-Path $app 'ai\src\speech\hotwords.rs') -Raw
$m = [regex]::Match($hotRs, 'VOCAB_FILE:\s*&str\s*=\s*"([^"/]+)/')
if ($m.Success) { $expected.Add($m.Groups[1].Value) } else { $expected.Add('<no VOCAB_FILE in hotwords.rs>') }
$passRs = Get-Content -LiteralPath (Join-Path $app 'ai\src\speech\final_pass.rs') -Raw
$m = [regex]::Match($passRs, 'fn parakeet_vocab_file[\s\S]*?format!\("([^"/]+)/')
if ($m.Success) { $expected.Add($m.Groups[1].Value) } else { $expected.Add('<no parakeet_vocab_file in final_pass.rs>') }
# store/mod.rs NOTES_FOLDER_FILE: the current notes folder, recorded for the uninstaller's page.
$storeRs = Get-Content -LiteralPath (Join-Path $core 'src\store\mod.rs') -Raw
$m = [regex]::Match($storeRs, 'NOTES_FOLDER_FILE:\s*&str\s*=\s*"([^"]+)"')
$notesFolderFile = if ($m.Success) { $m.Groups[1].Value } else { '<no NOTES_FOLDER_FILE in store/mod.rs>' }
$expected.Add($notesFolderFile)
# 3. The agent sidecar (ai/agent/src/main.ts:72, 115, 664, 742, 769): data\agent\<x>. The agent folder
#    itself also holds the installed sidecar (main.mjs, prompts, node_modules), so only these go.
$mainTs = Get-Content -LiteralPath (Join-Path $app 'ai\agent\src\main.ts') -Raw
foreach ($f in [regex]::Matches($mainTs, 'join\((?:o\.)?dataDir, "agent", "([a-z]+)"')) { $expected.Add('agent\' + $f.Groups[1].Value) }
# The core's own clean-up of that data (agent/session_files.rs: agent.join("x"), data.join("agent").join("x")).
$sessionRs = Get-Content -LiteralPath (Join-Path $core 'src\agent\session_files.rs') -Raw
$sessionRs = $sessionRs.Substring(0, $sessionRs.IndexOf('#[cfg(test)]'))
foreach ($f in [regex]::Matches($sessionRs, '(?:\bagent|join\("agent"\))\s*\.join\("([^"]+)"\)')) { $expected.Add('agent\' + $f.Groups[1].Value) }
# A bare data.join("agent") (step 1) names no item: the folder's data goes item by item.
while ($expected.Remove('agent')) { }
# 4. SQLite's side files for every database: -wal and -shm (WAL mode, store/db.rs:63), -journal.
foreach ($db in @($expected | Where-Object { $_ -like '*.db' })) { foreach ($s in '-wal', '-shm', '-journal') { $expected.Add($db + $s) } }
$expected = @($expected | Sort-Object -Unique)

Describe 'uninstall hook tests: Get-Block self-check (vc-t17-uninstall-L4)' {
    # From b45c533e to 6e27396f Get-Block ended with `, $out`, so @(Get-Block ...) was ONE nested
    # array: every Count was 1 and every -join or -notcontains guard ran on that one element. Pin the
    # shape here so a nested return can't come back unseen.
    It 'returns a block''s lines as separate strings' {
        $got = @(Get-Block @('a', 'START', 'x', 'y', 'z', 'END', 'b') 'START' 'END')
        $got.Count | Should Be 3
        @($got | Where-Object { $_ -isnot [string] }).Count | Should Be 0
        ($got -join ' | ') | Should Be 'x | y | z'
        $got -contains 'y' | Should Be $true
    }

    It 'returns one line as one string, and no block as nothing' {
        $one = @(Get-Block @('START', 'x', 'END') 'START' 'END')
        $one.Count | Should Be 1
        ($one[0] -is [string]) | Should Be $true
        @(Get-Block @('START', 'END') 'START' 'END').Count | Should Be 0
        @(Get-Block @('a', 'b') 'START' 'END').Count | Should Be 0
    }

    It 'reads the hook''s real blocks line by line' {
        ($items.Count -gt 1) | Should Be $true
        ($oldItems.Count -gt 1) | Should Be $true
        @($items | Where-Object { $_ -isnot [string] }).Count | Should Be 0
    }
}

Describe 'uninstall hook: wiring' {
    It 'exists' {
        Test-Path -LiteralPath $hookPath | Should Be $true
    }

    It 'is tauri.conf.json''s bundle.windows.nsis.installerHooks' {
        $conf = Get-Content -LiteralPath $confPath -Raw | ConvertFrom-Json
        $conf.bundle.windows.nsis.installerHooks | Should Be 'nsis/hooks.nsh'
    }
}

Describe 'uninstall hook: what the box deletes (H7, d177)' {
    It 'derives a data list from the code' {
        ($expected -join ',') | Should Match 'whisper\.db'
        ($expected -join ',') | Should Match 'agent\\config'
        ($expected -join ',') | Should Match 'agent\\kept'
        ($expected -join ',') | Should Match 'agent\\versions'
        ($expected -join ',') | Should Not Match '<no '
    }

    It 'deletes every item the app writes in its data folder' {
        $missing = @($expected | Where-Object { $listed -notcontains $_ })
        ($missing -join ', ') | Should Be ''
    }

    It 'deletes nothing else' {
        $extra = @($listed | Where-Object { $expected -notcontains $_ })
        ($extra -join ', ') | Should Be ''
    }

    It 'lists each item once, by name in the data folder: a file (with a dot) or a folder' {
        $items.Count | Should Not Be 0
        $odd = @($items | Where-Object {
                -not (($_ -match '^!insertmacro \$\{ACTION\}_FILE "[^"\\]+\.[^"\\]+"$') -or
                    ($_ -match '^!insertmacro \$\{ACTION\}_DIR "(?:agent\\)?[a-z]+"$'))
            })
        ($odd -join ' | ') | Should Be ''
        @($listed | Sort-Object -Unique).Count | Should Be $listed.Count
    }

    It 'deletes a listed file with Delete and a listed folder with RMDir /r, inside the data folder' {
        ($deleteFile -join ' | ') | Should Be 'Delete /REBOOTOK "$HkDataDir\${ITEM}"'
        ($deleteDir -join ' | ') | Should Be 'RMDir /r /REBOOTOK "$HkDataDir\${ITEM}"'
    }

    It 'never deletes the notes or the models' {
        # Folders only: notes-folder.txt is the app's own record of where the notes are, not notes.
        $bad = @($listedDirs | Where-Object { $_ -match 'models|huggingface|notes' })
        ($bad -join ' | ') | Should Be ''
        $bad = @($deletes | Where-Object { $_ -match '\$PROFILE|\$HkNotesDir|\$HkModelsDir|\$INSTDIR' })
        ($bad -join ' | ') | Should Be ''
        $outside = @($deletes | Where-Object { (Get-Target $_) -notmatch '^\$HkDataDir(\\|$)' -and $oldDeleteFile -notcontains $_ -and $oldDeleteDir -notcontains $_ })
        ($outside -join ' | ') | Should Be ''
    }

    It 'never removes the install folder or the data folder with RMDir /r' {
        $recursive = @($code | Where-Object { $_ -match '^RMDir\b.*\s/r\b' })
        ($recursive -join ' | ') | Should Be 'RMDir /r /REBOOTOK "$HkDataDir\${ITEM}" | RMDir /r /REBOOTOK "$HkOldDir\${ITEM}"'
        $listedDirs.Count | Should Not Be 0
        $bad = @($listedDirs | Where-Object { $_ -notmatch '^(?:agent\\)?[a-z]+$' -or $_ -eq 'agent' })
        ($bad -join ' | ') | Should Be ''
        @($code | Where-Object { $_ -match '\$INSTDIR' -and $_ -match '^(Delete|RMDir)\b' }).Count | Should Be 0
    }

    It 'removes the emptied folders only with a plain RMDir' {
        $plain = @($unCode | Where-Object { $_ -match '^RMDir\b' -and $_ -notmatch '\s/r\b' })
        ($plain -join ' | ') | Should Be 'RMDir "$HkDataDir\agent" | RMDir "$HkDataDir"'
    }
}

Describe 'uninstall hook: when it deletes (d174, M20)' {
    It 'deletes only on a person''s uninstall with the box ticked, never for an update or an installer' {
        $want = @(
            '${If} $HkDeleteConfirmed = 1',
            '${AndIf} $UpdateMode <> 1',
            '${AndIf} $PassiveMode <> 1',
            '${AndIfNot} ${Silent}',
            '${AndIf} $HkFromInstaller <> 1',
            '${AndIf} $EXEDIR != $INSTDIR',
            'Call un.HkDeleteData',
            '${EndIf}'
        )
        ($post -join ' | ') | Should Be ($want -join ' | ')
    }

    It 'reaches the deletes only through that guard' {
        @($code | Where-Object { $_ -eq 'Call un.HkDeleteData' }).Count | Should Be 1
        @($code | Where-Object { $_ -eq '!insertmacro HK_DATA_ITEMS HK_DELETE' }).Count | Should Be 1
        (Find-Line $deleteData '!insertmacro HK_DATA_ITEMS HK_DELETE') | Should Not Be -1
        @($code | Where-Object { $_ -like '!insertmacro HK_DELETE_*' }).Count | Should Be 0
        @($code | Where-Object { $_ -eq '!insertmacro HK_OLD_ITEMS HK_OLD_DELETE' }).Count | Should Be 1
        (Find-Line $deleteData '!insertmacro HK_OLD_ITEMS HK_OLD_DELETE') | Should Not Be -1
        @($code | Where-Object { $_ -like '!insertmacro HK_OLD_DELETE_*' }).Count | Should Be 0
        $loose = @($unCode | Where-Object { $_ -match '^(Delete|RMDir)\b' -and $deleteFile -notcontains $_ -and $deleteDir -notcontains $_ -and $oldDeleteFile -notcontains $_ -and $oldDeleteDir -notcontains $_ -and $deleteData -notcontains $_ })
        ($loose -join ' | ') | Should Be ''
    }

    # vb-t17u-H1: un.onInit sets $DeleteAppDataCheckboxState to 1 from /DELETEAPPDATA (generated
    # installer.nsi:596-598), with no page; the template then RmDir /r's $APPDATA\${BUNDLEID} and
    # $LOCALAPPDATA\${BUNDLEID} on that state alone (:767-781). So the hook's own guard isn't enough: the
    # state must be 0 when PREUNINSTALL ends, on every path, and the hook's deletes go on its own flag.
    It 'd182 Q1: a silent or passive uninstall with /DELETEAPPDATA deletes nothing (it takes a person and the ticked box)' {
        # The template's deletes: the state is 0 on every path out of PREUNINSTALL (see the vb-t17u-H1 tests).
        $pre[-1] | Should Be 'StrCpy $DeleteAppDataCheckboxState 0'
        # The hook's deletes: only on $HkDeleteConfirmed, which only a person's OK inside the guard sets.
        $guard = Find-Line $pre '${If} $DeleteAppDataCheckboxState = 1'
        $passive = Find-Line $pre '${AndIf} $PassiveMode <> 1'
        $silent = Find-Line $pre '${AndIfNot} ${Silent}'
        $ok = Find-Line $pre 'StrCpy $HkDeleteConfirmed 1'
        ($guard -ge 0 -and $passive -gt $guard -and $silent -gt $guard -and $ok -gt $passive -and $ok -gt $silent) | Should Be $true
        $post[0] | Should Be '${If} $HkDeleteConfirmed = 1'
        (Find-Line $post '${AndIf} $PassiveMode <> 1') | Should BeGreaterThan 0
        (Find-Line $post '${AndIfNot} ${Silent}') | Should BeGreaterThan 0
        @($code | Where-Object { $_ -eq 'Call un.HkDeleteData' }).Count | Should Be 1
    }

    It 'd182 Q2: an uninstall started from the installer''s reinstall page runs in place ($EXEDIR == $INSTDIR) and deletes nothing' {
        $pre[-1] | Should Be 'StrCpy $DeleteAppDataCheckboxState 0'
        $guard = Find-Line $pre '${If} $DeleteAppDataCheckboxState = 1'
        $inPlace = Find-Line $pre '${AndIf} $EXEDIR != $INSTDIR'
        $flag = Find-Line $pre '${AndIf} $HkFromInstaller <> 1'
        $ok = Find-Line $pre 'StrCpy $HkDeleteConfirmed 1'
        ($guard -ge 0 -and $inPlace -gt $guard -and $flag -gt $guard -and $ok -gt $inPlace -and $ok -gt $flag) | Should Be $true
        $post[0] | Should Be '${If} $HkDeleteConfirmed = 1'
        (Find-Line $post '${AndIf} $EXEDIR != $INSTDIR') | Should BeGreaterThan 0
        (Find-Line $post '${AndIf} $HkFromInstaller <> 1') | Should BeGreaterThan 0
        (Find-Line $guiInit 'StrCpy $HkFromInstaller 1') | Should Not Be -1
        @($code | Where-Object { $_ -eq 'Call un.HkDeleteData' }).Count | Should Be 1
    }

    It 'vb-t17u-H1: PREUNINSTALL leaves $DeleteAppDataCheckboxState at 0 on every path, so the template never deletes' {
        # The last line of the macro, outside every ${If}: silent, passive, /UPDATE, from an installer, in
        # place, Cancel and OK all reach it.
        $pre[-1] | Should Be 'StrCpy $DeleteAppDataCheckboxState 0'
        $depth = 0
        foreach ($l in $pre[0..($pre.Count - 2)]) {
            if ($l -match '^\$\{If(Not)?\}') { $depth++ }
            if ($l -eq '${EndIf}') { $depth-- }
        }
        $depth | Should Be 0
        @($code | Where-Object { $_ -match '^StrCpy \$DeleteAppDataCheckboxState ' }).Count | Should Be 1
        @($code | Where-Object { $_ -match '^(StrCpy|IntOp) \$DeleteAppDataCheckboxState 1' }).Count | Should Be 0
    }

    It 'vb-t17u-H1: the person''s OK is kept in $HkDeleteConfirmed, which only the box sets' {
        @($code | Where-Object { $_ -eq 'Var HkDeleteConfirmed' }).Count | Should Be 1
        $zero = Find-Line $pre 'StrCpy $HkDeleteConfirmed 0'
        $guard = Find-Line $pre '${If} $DeleteAppDataCheckboxState = 1'
        $box = -1
        for ($i = 0; $i -lt $pre.Count; $i++) { if ($pre[$i] -match '^MessageBox\b') { $box = $i } }
        $one = Find-Line $pre 'StrCpy $HkDeleteConfirmed 1'
        $done = Find-Line $pre 'hk_ask_done:'
        ($zero -ge 0 -and $zero -lt $guard -and $guard -lt $box -and $box -lt $one -and $one -lt $done) | Should Be $true
        # Only an explicit OK jumps to the OK line (vc-t17-uninstall-L3); see the fail-closed case below.
        $pre[$box] | Should Match ' /SD IDCANCEL IDOK hk_ask_ok$'
        @($code | Where-Object { $_ -match '^StrCpy \$HkDeleteConfirmed ' }).Count | Should Be 2
    }

    It 'vc-t17-uninstall-L3: only an explicit IDOK reaches the OK line; Cancel, a silent answer and a box that fails to show (0) keep the data' {
        # MessageBox returns 0 when it can't be shown. With `IDCANCEL label` every other answer, 0 included,
        # fell through to the OK line. Now the box jumps on IDOK only, and the line after it skips the OK.
        $box = -1
        for ($i = 0; $i -lt $pre.Count; $i++) { if ($pre[$i] -match '^MessageBox\b') { $box = $i } }
        $box | Should BeGreaterThan 0
        $pre[$box] | Should Match ' /SD IDCANCEL IDOK hk_ask_ok$'
        $pre[$box] | Should Not Match '\bIDCANCEL hk_'
        $pre[$box + 1] | Should Be 'Goto hk_ask_done'
        $pre[$box + 2] | Should Be 'hk_ask_ok:'
        $pre[$box + 3] | Should Be 'StrCpy $HkDeleteConfirmed 1'
        $pre[$box + 4] | Should Be 'hk_ask_done:'
        # The OK line is reached only through the label: nothing else jumps to hk_ask_ok.
        @($code | Where-Object { $_ -match '\bhk_ask_ok\b' }).Count | Should Be 2
    }

    It 'acts on the product''s own data folder, and not when WHISPER_DATA_DIR moved it' {
        $readEnv = Find-Line $deleteData 'ReadEnvStr $R0 WHISPER_DATA_DIR'
        $if = Find-Line $deleteData '${If} $R0 == ""'
        $dir = Find-Line $deleteData 'StrCpy $HkDataDir "$LOCALAPPDATA\Whisper"'
        $ins = Find-Line $deleteData '!insertmacro HK_DATA_ITEMS HK_DELETE'
        $end = Find-Line $deleteData '${EndIf}'
        $readEnv | Should Not Be -1
        ($readEnv -lt $if -and $if -lt $dir -and $dir -lt $ins -and $ins -lt $end) | Should Be $true
    }

    # vc-t17-uninstall-L2: the box names $LOCALAPPDATA\${PRODUCTNAME}, which the deletes skip when the
    # data was moved, so it said something it wouldn't do.
    It 'asks nothing and deletes nothing when WHISPER_DATA_DIR moved the data' {
        $read = Find-Line $pre 'ReadEnvStr $HkDataOverride WHISPER_DATA_DIR'
        $guard = Find-Line $pre '${If} $DeleteAppDataCheckboxState = 1'
        $unset = Find-Line $pre '${AndIf} $HkDataOverride == ""'
        $ask = Find-Line $pre 'Call un.HkDataFolder'
        "read $($read -ge 0), in the box's guard $($read -lt $guard -and $guard -lt $unset -and $unset -lt $ask)" | Should Be 'read True, in the box''s guard True'
        @($code | Where-Object { $_ -eq 'Var HkDataOverride' }).Count | Should Be 1
    }

    It 'skips the box''s page when an installer started the uninstaller (run in place with _?=)' {
        @($code | Where-Object { $_ -eq '!define MUI_CUSTOMFUNCTION_UNGUIINIT un.HkGuiInit' }).Count | Should Be 1
        $save = Find-Line $guiInit 'StrCpy $HkPassiveMode $PassiveMode'
        $if = Find-Line $guiInit '${If} $EXEDIR == $INSTDIR'
        $flag = Find-Line $guiInit 'StrCpy $HkFromInstaller 1'
        $skip = Find-Line $guiInit 'StrCpy $PassiveMode 1'
        $save | Should Not Be -1
        ($save -lt $if -and $if -lt $flag -and $flag -lt $skip) | Should Be $true
    }

    It 'puts $PassiveMode back before the uninstall runs, so a running app is still asked about' {
        ($pre[0..2] -join ' | ') | Should Be '${If} $HkFromInstaller = 1 | StrCpy $PassiveMode $HkPassiveMode | ${EndIf}'
    }

    It 'uses the template''s variables only where the template has declared them' {
        # The hook is included near the top of installer.nsi: $PassiveMode and $UpdateMode are declared
        # before NSIS_HOOK_PREFINISHPAGE is inserted, $DeleteAppDataCheckboxState only after it
        # (pages\uninstall-confirm.nsh). A Function is compiled where it stands, a macro where it is inserted.
        $outsideFunctions = @($code | Where-Object { $_ -match '^Function\b' -and $functions -notcontains $_ })
        ($outsideFunctions -join ' | ') | Should Be ''
        @($functions | Where-Object { $_ -match '\$DeleteAppDataCheckboxState' }).Count | Should Be 0
        $topLevel = New-Object System.Collections.Generic.List[string]
        $depth = 0
        foreach ($l in $code) {
            if ($l -match '^!macro\b') { $depth++; continue }
            if ($l -eq '!macroend') { $depth--; continue }
            if ($depth -eq 0) { $topLevel.Add($l) }
        }
        @($topLevel | Where-Object { $_ -match '\$(PassiveMode|UpdateMode|DeleteAppDataCheckboxState)\b' }).Count | Should Be 0
    }
}

Describe 'uninstall hook: the box''s page names what stays (d177)' {
    # The Integrator measured this text at 3 lines in every case (the label is 300x30 DLU; a longer
    # text is cut off), with the notes part "notes (<folder>, <size>)".
    $integrator = '${PRODUCTNAME} will be removed. Your notes ($HkNotesDir, $HkNotesSize) and models ($HkModelsDir, $HkModelsSize) stay, even with Delete the application data ticked.'
    $top = '${PRODUCTNAME} will be removed. Your $HkNotesText and $HkModelsText stay, even with Delete the application data ticked.'
    $known = 'notes ($HkNotesDir, $HkNotesSize)'
    $knownModels = 'models ($HkModelsDir, $HkModelsSize)'
    $unknown = 'notes folder'
    $models = 'C:\Users\a\WhisperInstallTest-models'

    It 'says where the notes and the models are and how big they are, in the Integrator''s 3 lines' {
        $text = @($code | Where-Object { $_ -like '!define MUI_UNCONFIRMPAGE_TEXT_TOP *' })
        ($text -join ' | ') | Should Be ('!define MUI_UNCONFIRMPAGE_TEXT_TOP "' + $top + '"')
        $top.Replace('$HkNotesText', $known).Replace('$HkModelsText', $knownModels) | Should Be $integrator
        (Find-Line $pageText ('StrCpy $HkNotesText "' + $known + '"')) | Should Not Be -1
        (Find-Line $pageText ('StrCpy $HkModelsText "' + $knownModels + '"')) | Should Not Be -1
        (Find-Line $kept 'Call un.HkPageText') | Should Be ($kept.Count - 3)
    }

    It 'notes-folder.txt: a notes folder it does not know is "your notes folder", with no folder and no size' {
        # Never states a folder or a size that may be wrong (VC Low); no longer than the measured text.
        $r = Invoke-PageText '' $models
        $r.notes | Should Be $unknown
        $r.models | Should Be "models ($models, SIZE[$models])"
        ($top.Replace('$HkNotesText', $unknown).Replace('$HkModelsText', $knownModels).Length -lt $integrator.Length) | Should Be $true
    }

    It 'notes-folder.txt: reads the folder the app recorded, with FileReadUTF16LE, from the product''s data folder' {
        # store/mod.rs NOTES_FOLDER_FILE, written by store::record_notes_folder as UTF-16LE with a BOM.
        $docsEnv = Find-Line $kept 'ReadEnvStr $HkNotesDir WHISPER_DOCS_DIR'
        $open = Find-Line $kept ('FileOpen $R0 "$LOCALAPPDATA\Whisper\' + $notesFolderFile + '" r')
        $read = Find-Line $kept 'FileReadUTF16LE $R0 $HkNotesDir'
        $close = Find-Line $kept 'FileClose $R0'
        ($docsEnv -ne -1 -and $docsEnv -lt $open -and $open -lt $read -and $read -lt $close) | Should Be $true
        # A BOM FileReadUTF16LE didn't skip is dropped.
        (Find-Line $kept '${If} $R1 == "${U+FEFF}"') | Should Not Be -1
    }

    It 'notes-folder.txt is on the delete list (store::NOTES_FOLDER_FILE)' {
        $notesFolderFile | Should Be 'notes-folder.txt'
        $listed -contains $notesFolderFile | Should Be $true
    }

    It 'finds the models as the app does, and measures the notes and the models' {
        (Find-Line $guiInit 'Call un.HkKeptFolders') | Should Not Be -1
        foreach ($l in 'ReadEnvStr $HkModelsDir WHISPER_MODELS', 'StrCpy $HkModelsDir "$PROFILE\Whisper-models"') {
            "$l found: $((Find-Line $kept $l) -ne -1)" | Should Be "$l found: True"
        }
        foreach ($l in 'StrCpy $HkNotesSize $R0', 'StrCpy $HkModelsSize $R0') {
            "$l found: $((Find-Line $pageText $l) -ne -1)" | Should Be "$l found: True"
        }
        @($sizeText | Where-Object { $_ -like '${GetSize} "$R0" "/S=0K" *' }).Count | Should Be 1
    }
}

Describe 'uninstall hook: the page''s folders fit its 3 lines (Integrator, label 476x49 px)' {
    # The label holds 3 lines of Microsoft Sans Serif 8.25; a path with no spaces can't wrap and is cut
    # off on the right past about 75 characters. Rule (the same for Whisper and WhisperInstallTest):
    # notes up to 60 characters, folder and size; 61 to 70, folders with no sizes at all; over 70,
    # "notes folder". Models: the same 60 cap, else "models folder".
    $models = 'C:\Users\a\WhisperInstallTest-models'

    It 'a 60-character notes folder is shown with its size, and the models with theirs' {
        $n = New-TestPath 60
        $r = Invoke-PageText $n $models
        $r.notes | Should Be "notes ($n, SIZE[$n])"
        $r.models | Should Be "models ($models, SIZE[$models])"
    }

    It 'a 61-character notes folder drops both sizes' {
        $n = New-TestPath 61
        $r = Invoke-PageText $n $models
        $r.notes | Should Be "notes ($n)"
        $r.models | Should Be "models ($models)"
    }

    It 'a 70-character notes folder still shows, with no sizes' {
        $n = New-TestPath 70
        $r = Invoke-PageText $n $models
        $r.notes | Should Be "notes ($n)"
        $r.models | Should Be "models ($models)"
    }

    It 'a 71-character notes folder is "notes folder"; the models keep their size' {
        $r = Invoke-PageText (New-TestPath 71) $models
        $r.notes | Should Be 'notes folder'
        $r.models | Should Be "models ($models, SIZE[$models])"
    }

    It 'a long notes path with no spaces, which could not wrap, is "notes folder"' {
        $r = Invoke-PageText (New-TestPath 120 -NoSpaces) $models
        $r.notes | Should Be 'notes folder'
    }

    It 'a 60-character models folder is shown with its size; 61 is "models folder"' {
        $n = 'C:\Users\a\Documents\WhisperInstallTest'
        $m60 = New-TestPath 60 -NoSpaces
        (Invoke-PageText $n $m60).models | Should Be "models ($m60, SIZE[$m60])"
        (Invoke-PageText $n (New-TestPath 61 -NoSpaces)).models | Should Be 'models folder'
        (Invoke-PageText $n (New-TestPath 61 -NoSpaces)).notes | Should Be "notes ($n, SIZE[$n])"
    }

    It 'the interpreter refuses a line it can''t run, even in a branch no case takes (VB L1, L2)' {
        # An unknown statement in the branch an empty notes folder skips.
        $skipped = @('${If} $HkNotesDir == ""', 'StrCpy $HkNotesText "notes folder"', '${Else}', 'MessageBox MB_OK "x"', '${EndIf}')
        { Invoke-PageText '' $models $skipped } | Should Throw
        # StrCpy's offset form isn't modelled.
        { Invoke-PageText '' $models @('StrCpy $HkNotesText $HkNotesDir "" 1') } | Should Throw
        # NSIS's == ignores case.
        (Invoke-PageText 'C:\N' $models @('${If} $HkNotesDir == "c:\n"', 'StrCpy $HkNotesText "same"', '${EndIf}')).notes | Should Be 'same'
    }

    It 'a long models folder with a 61-70 notes folder: notes with no size, "models folder"' {
        $n = New-TestPath 65
        $r = Invoke-PageText $n (New-TestPath 90 -NoSpaces)
        $r.notes | Should Be "notes ($n)"
        $r.models | Should Be 'models folder'
    }
}

Describe 'uninstall hook: the ticked box asks before it deletes (H7, VC d174 Run 5)' {
    # Order in the generated installer.nsi (tauri 2),
    # Section Uninstall: NSIS_HOOK_PREUNINSTALL at :605-607, CheckIfAppIsRunning :609, the program files
    # :613-717, the template's own app-data deletes (RmDir /r $APPDATA\${BUNDLEID} and
    # $LOCALAPPDATA\${BUNDLEID}, registry) under `${If} $DeleteAppDataCheckboxState = 1` at :767-781,
    # NSIS_HOOK_POSTUNINSTALL :783-785. $DeleteAppDataCheckboxState is a plain Var
    # (pages\uninstall-confirm.nsh:12). So the box asks in PREUNINSTALL; an OK is kept in $HkDeleteConfirmed,
    # and the state is then set to 0 on every path (vb-t17u-H1): the template's deletes never run, and the
    # hook's (POSTUNINSTALL) run only on $HkDeleteConfirmed.
    It 'asks once, Cancel the default button (d184), a silent run answering Cancel' {
        $boxes = @($unCode | Where-Object { $_ -match '^MessageBox\b' })
        $boxes.Count | Should Be 1
        $boxes[0] | Should Match '^MessageBox MB_OKCANCEL\|MB_ICONEXCLAMATION\|MB_DEFBUTTON2 "[^"]+" /SD IDCANCEL IDOK hk_ask_ok$'
        $pre -contains $boxes[0] | Should Be $true
    }

    It 'says what goes, where and how big, and what OK and Cancel do (d184)' {
        $box = @($pre | Where-Object { $_ -match '^MessageBox\b' })
        $box.Count | Should Be 1
        foreach ($v in '$HkDataDir', '$HkDataSize', 'Delete the application data?', 'Your notes and models stay.',
            'OK deletes it.', 'Cancel keeps your data and still uninstalls ${PRODUCTNAME}.') {
            "$v in the message: $($box[0].Contains($v))" | Should Be "$v in the message: True"
        }
    }

    It 'asks in NSIS_HOOK_PREUNINSTALL, inside the same guard as the deletes; then clears $DeleteAppDataCheckboxState on every path' {
        $want = @(
            '${If} $HkFromInstaller = 1',
            'StrCpy $PassiveMode $HkPassiveMode',
            '${EndIf}',
            'StrCpy $HkDeleteConfirmed 0',
            'ReadEnvStr $HkDataOverride WHISPER_DATA_DIR',
            '${If} $DeleteAppDataCheckboxState = 1',
            '${AndIf} $UpdateMode <> 1',
            '${AndIf} $PassiveMode <> 1',
            '${AndIfNot} ${Silent}',
            '${AndIf} $HkFromInstaller <> 1',
            '${AndIf} $EXEDIR != $INSTDIR',
            '${AndIf} $HkDataOverride == ""',
            'Call un.HkDataFolder',
            '<MessageBox>',
            'Goto hk_ask_done',
            'hk_ask_ok:',
            'StrCpy $HkDeleteConfirmed 1',
            'hk_ask_done:',
            '${EndIf}',
            # 1.1: the browser extension's copy, on a real uninstall only (its own tests below).
            '${If} $UpdateMode <> 1',
            '${AndIf} $HkFromInstaller <> 1',
            '${AndIf} $EXEDIR != $INSTDIR',
            '${AndIf} ${FileExists} "$PROFILE\Tellwright-meet-extension\*.*"',
            '!insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"',
            '!insertmacro HK_REMOVE_MATCHING "$INSTDIR\resources\meet-extension" "$PROFILE\Tellwright-meet-extension"',
            '${EndIf}',
            'StrCpy $DeleteAppDataCheckboxState 0'
        )
        $got = @($pre | ForEach-Object { if ($_ -match '^MessageBox\b') { '<MessageBox>' } else { $_ } })
        ($got -join ' | ') | Should Be ($want -join ' | ')
    }

    It 'deletes only after the box, on the OK it kept' {
        # POSTUNINSTALL tests $HkDeleteConfirmed, after the template's own deletes (the order above),
        # which the cleared state skips.
        $post[0] | Should Be '${If} $HkDeleteConfirmed = 1'
        @($post | Where-Object { $_ -match '\$DeleteAppDataCheckboxState' }).Count | Should Be 0
        @($code | Where-Object { $_ -eq 'Call un.HkDeleteData' }).Count | Should Be 1
        (Find-Line $post 'Call un.HkDeleteData') | Should Not Be -1
        @($deleteData | Where-Object { $_ -match '^MessageBox\b' }).Count | Should Be 0
    }

    It 'measures the data from the same list it deletes, before it asks' {
        @($code | Where-Object { $_ -eq '!insertmacro HK_DATA_ITEMS HK_SIZE' }).Count | Should Be 1
        (Find-Line $dataSize '!insertmacro HK_DATA_ITEMS HK_SIZE') | Should Not Be -1
        @($code | Where-Object { $_ -like '!insertmacro HK_SIZE_*' }).Count | Should Be 0
        $folder = @(Get-Block $functions 'Function un.HkDataFolder' 'FunctionEnd')
        $dir = Find-Line $folder 'StrCpy $HkDataDir "$LOCALAPPDATA\Whisper"'
        $size = Find-Line $folder 'Call un.HkDataSize'
        ($dir -ne -1 -and $dir -lt $size) | Should Be $true
    }

    It 'sizes a listed file and a listed folder at the paths it deletes' {
        ($sizeFile -join ' | ') | Should Be 'ClearErrors | ${GetSize} "$HkDataDir" "/M=${ITEM} /S=0K /G=0" $R1 $R2 $R3 | ${IfNot} ${Errors} | IntOp $R0 $R0 + $R1 | ${EndIf}'
        ($sizeDir -join ' | ') | Should Be 'ClearErrors | ${GetSize} "$HkDataDir\${ITEM}" "/S=0K" $R1 $R2 $R3 | ${IfNot} ${Errors} | IntOp $R0 $R0 + $R1 | ${EndIf}'
        $start = Find-Line $dataSize 'StrCpy $R0 0'
        $sum = Find-Line $dataSize '!insertmacro HK_DATA_ITEMS HK_SIZE'
        $text = Find-Line $dataSize 'Call un.HkKbText'
        $out = Find-Line $dataSize 'StrCpy $HkDataSize $R0'
        ($start -ne -1 -and $start -lt $sum -and $sum -lt $text -and $text -lt $out) | Should Be $true
    }
}

Describe 'uninstall hook: an earlier version''s history in $APPDATA\${BUNDLEID} (d191)' {
    # d191: an earlier Whisper used the bundle id local.whisper.app as its folder name and wrote its
    # dictation history there (proven from git by Dict FE, verified by VB). The box adds exactly two
    # items from that folder: history.db and the recordings folder. Nothing else there is touched, and
    # the template's RmDir /r of the folder still never runs (vb-t17u-H1 tests).
    # vc-t17-legacy-L1 (CoS, logged detail): history.db's -wal, -shm and -journal files can hold history
    # text, so they go with it, as in HK_DATA_ITEMS and Dict FE's Settings delete. They come under the
    # box's same history line (no new text), are measured and deleted only when there (Delete of a
    # missing file does nothing), and only after the OK.
    It 'lists exactly history.db, its -wal, -shm and -journal files, and the recordings folder' {
        $want = @(
            '!insertmacro ${ACTION}_FILE "history.db"',
            '!insertmacro ${ACTION}_FILE "history.db-wal"',
            '!insertmacro ${ACTION}_FILE "history.db-shm"',
            '!insertmacro ${ACTION}_FILE "history.db-journal"',
            '!insertmacro ${ACTION}_DIR "recordings"'
        )
        ($oldItems -join ' | ') | Should Be ($want -join ' | ')
    }

    It 'names the side files in the box under the same history line, with no new text' {
        @($code | Where-Object { $_ -match 'history\.db-(wal|shm|journal)' -and $oldItems -notcontains $_ -and $items -notcontains $_ }).Count | Should Be 0
        @($code | Where-Object { $_ -match '^StrCpy \$HkOldText ", and' }).Count | Should Be 1
    }

    It 'deletes and sizes them in $APPDATA\${BUNDLEID}, and nowhere else' {
        ($oldDeleteFile -join ' | ') | Should Be 'Delete /REBOOTOK "$HkOldDir\${ITEM}"'
        ($oldDeleteDir -join ' | ') | Should Be 'RMDir /r /REBOOTOK "$HkOldDir\${ITEM}"'
        ($oldSizeFile -join ' | ') | Should Be 'ClearErrors | ${GetSize} "$HkOldDir" "/M=${ITEM} /S=0K /G=0" $R1 $R2 $R3 | ${IfNot} ${Errors} | ${AndIf} $R2 > 0 | IntOp $R0 $R0 + $R1 | StrCpy $HkOldFound 1 | ${EndIf}'
        ($oldSizeDir -join ' | ') | Should Be 'ClearErrors | ${GetSize} "$HkOldDir\${ITEM}" "/S=0K" $R1 $R2 $R3 | ${IfNot} ${Errors} | IntOp $R0 $R0 + $R1 | StrCpy $HkOldFound 1 | ${EndIf}'
        @($code | Where-Object { $_ -match '^StrCpy \$HkOldDir ' }) -join ' | ' | Should Be 'StrCpy $HkOldDir "$APPDATA\${BUNDLEID}"'
        # Every line that names the folder is one of the above or the box's text.
        $named = @($code | Where-Object { $_ -match '\$HkOldDir' -and $oldDeleteFile -notcontains $_ -and $oldDeleteDir -notcontains $_ -and $oldSizeFile -notcontains $_ -and $oldSizeDir -notcontains $_ -and $_ -ne 'StrCpy $HkOldDir "$APPDATA\${BUNDLEID}"' -and $_ -notmatch '^StrCpy \$HkOldText "' })
        ($named -join ' | ') | Should Be ''
        # Never the folder itself, not even an empty-folder RMDir.
        @($code | Where-Object { $_ -match '^(Delete|RMDir)\b' -and (Get-Target $_) -match '^\$HkOldDir\\?$' }).Count | Should Be 0
    }

    It 'takes the folder from the template''s bundle id define, never a literal (d180)' {
        $id = (Get-Content -LiteralPath $confPath -Raw | ConvertFrom-Json).identifier
        $id | Should Not BeNullOrEmpty
        @($code | Where-Object { $_.Contains($id) }).Count | Should Be 0
        @($code | Where-Object { $_.Contains('${BUNDLEID}') }) -join ' | ' | Should Be 'StrCpy $HkOldDir "$APPDATA\${BUNDLEID}"'
    }

    It 'measures them before the box asks, and names them in the box only when either is there' {
        $want = @(
            'Push $R0', 'Push $R1', 'Push $R2', 'Push $R3',
            'SetShellVarContext current',
            'StrCpy $HkOldDir "$APPDATA\${BUNDLEID}"',
            'StrCpy $HkOldFound 0',
            'StrCpy $HkOldText ""',
            'StrCpy $R0 0',
            '!insertmacro HK_OLD_ITEMS HK_OLD_SIZE',
            '${If} $HkOldFound = 1',
            'Call un.HkKbText',
            'StrCpy $HkOldText ", and an earlier version''s dictation history and recordings in $HkOldDir ($R0)"',
            '${EndIf}',
            'Pop $R3', 'Pop $R2', 'Pop $R1', 'Pop $R0'
        )
        ($oldData -join ' | ') | Should Be ($want -join ' | ')
        @($code | Where-Object { $_ -match '^StrCpy \$HkOldFound 1$' }).Count | Should Be 2
        $folder = @(Get-Block $functions 'Function un.HkDataFolder' 'FunctionEnd')
        ($folder -join ' | ') | Should Be 'SetShellVarContext current | StrCpy $HkDataDir "$LOCALAPPDATA\Whisper" | Call un.HkDataSize | Call un.HkOldData'
    }

    It 'reads right with and without them: the box''s sentence takes $HkOldText whole' {
        $box = @($pre | Where-Object { $_ -match '^MessageBox\b' })
        $box.Count | Should Be 1
        $box[0].Contains('agent data in $HkDataDir ($HkDataSize)$HkOldText. Your notes and models stay.') | Should Be $true
        # Neither there: "... agent data in <folder> (<size>). Your notes and models stay."
        # Either there: "... (<size>), and an earlier version's dictation history and recordings in
        # <folder> (<size>). Your notes and models stay."
        $box[0].Replace('$HkOldText', '') | Should Match 'in \$HkDataDir \(\$HkDataSize\)\. Your notes'
    }

    It 'deletes them only when the box named them, after the OK, wherever WHISPER_DATA_DIR points' {
        # Inside un.HkDeleteData (only after the OK, through the guard), outside the WHISPER_DATA_DIR
        # test: that moves the new data folder, not this one, and the box named these either way.
        $close = Find-Line $deleteData 'RMDir "$HkDataDir"'
        $if = Find-Line $deleteData '${If} $HkOldFound = 1'
        $close | Should Not Be -1
        ($if -gt $close) | Should Be $true
        ($deleteData[$if..($if + 2)] -join ' | ') | Should Be '${If} $HkOldFound = 1 | !insertmacro HK_OLD_ITEMS HK_OLD_DELETE | ${EndIf}'
        $deleteData[$if - 1] | Should Be '${EndIf}'
        @($code | Where-Object { $_ -eq 'Var HkOldFound' }).Count | Should Be 1
    }
}

Describe 'uninstall hook: the folders keep the name Whisper (1.1)' {
    It 'names no data, notes or models folder after the product' {
        $bad = @($code | Where-Object { $_ -match '\$(LOCALAPPDATA|APPDATA|PROFILE)\\\$\{PRODUCTNAME\}' })
        ($bad -join ' | ') | Should Be ''
    }

    It 'writes the folders the app uses' {
        # store/mod.rs data_dir() and docs_dir() and ai/src/models.rs models_dir() hard-code their
        # folder names, whatever productName says.
        $store = Get-Content -LiteralPath (Join-Path $core 'src\store\mod.rs') -Raw
        $models = Get-Content -LiteralPath (Join-Path $app 'ai\src\models.rs') -Raw
        $store.Contains('local_app_data.join("Whisper")') | Should Be $true
        $store.Contains('profile.join("Whisper")') | Should Be $true
        $models.Contains('home.join("Whisper-models")') | Should Be $true
    }
}

Describe 'upgrade hook: an installed 1.0, listed as Whisper (1.1)' {
    $run = 'HKCU "Software\Microsoft\Windows\CurrentVersion\Run"'
    $approved = 'Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run'
    $uninstall = 'ExecWait ''"$HkUpDir\uninstall.exe" /S _?=$HkUpDir'' $R0'

    # Until productName changes, the "Whisper" entry is this same app, and the template's own
    # reinstall page handles it: the hook would uninstall it first on every update (VB).
    It 'does nothing while the product is still named Whisper' {
        ($preInstall[0] + ' ... ' + $preInstall[-1]) | Should Be '!if "${PRODUCTNAME}" != "Whisper" ... !endif'
    }

    It 'acts only on an entry that is this app''s, in a folder that still has its uninstaller' {
        $ours = Find-Line $preInstall 'ReadRegStr $R0 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Whisper" "MainBinaryName"'
        $if = Find-Line $preInstall '${If} $R0 == "whisper-core.exe"'
        $dir = Find-Line $preInstall 'ReadRegStr $HkUpDir HKCU "Software\whisper\Whisper" ""'
        $named = Find-Line $preInstall '${AndIf} ${FileExists} "$HkUpDir\uninstall.exe"'
        $old = Find-Line $preInstall $uninstall
        $ours | Should Not Be -1
        ($ours -lt $dir -and $dir -lt $if -and $if -lt $named -and $named -lt $old) | Should Be $true
        (Find-Line $preInstall '${AndIf} $HkUpDir != ""') | Should Not Be -1
    }

    It 'closes the old app, then runs its uninstaller in place and silently, which keeps the data' {
        $close = Find-Line $preInstall '!insertmacro CheckIfAppIsRunning "$HkUpDir\whisper-core.exe" "Whisper"'
        $old = Find-Line $preInstall $uninstall
        ($close -ne -1 -and $close -lt $old) | Should Be $true
        @($code | Where-Object { $_ -match '/DELETEAPPDATA|/UPDATE' -and $_ -match 'Exec' }).Count | Should Be 0
    }

    It 'stops the install when the old uninstaller did not finish, before anything else changes' {
        $old = Find-Line $preInstall $uninstall
        $failed = Find-Line $preInstall '${OrIf} $R0 <> 0'
        $stop = Find-Line $preInstall 'Abort'
        $firstChange = -1
        for ($i = 0; $i -lt $preInstall.Count; $i++) {
            if ($preInstall[$i] -match '^(Delete|RMDir|DeleteRegValue|DeleteRegKey|WriteReg)') { $firstChange = $i; break }
        }
        ($old -ne -1 -and $old -lt $failed -and $failed -lt $stop -and $stop -lt $firstChange) | Should Be $true
    }

    It 'deletes only the old uninstaller and then the folder if that left it empty' {
        $files = @($preInstall | Where-Object { $_ -match '^(Delete|RMDir)\b' })
        ($files -join ' | ') | Should Be 'Delete "$HkUpDir\uninstall.exe" | RMDir "$HkUpDir"'
    }

    It 'removes the old entries the uninstaller leaves' {
        foreach ($l in "DeleteRegValue HKCU `"$approved`" `"Whisper`"", 'DeleteRegKey HKCU "Software\whisper\Whisper"') {
            "$l found: $((Find-Line $preInstall $l) -ne -1)" | Should Be "$l found: True"
        }
    }

    It 'reads autostart before the old uninstaller removes it, and drops it when Task Manager has it off' {
        $start = Find-Line $preInstall 'StrCpy $HkUpAutostart 0'
        $value = Find-Line $preInstall "ReadRegStr `$R0 $run `"Whisper`""
        $on = Find-Line $preInstall 'StrCpy $HkUpAutostart 1'
        $task = Find-Line $preInstall ('System::Call ''advapi32::RegGetValueW(p 0x80000001, w "' + $approved + '", w "Whisper", i 0x0000FFFF, p 0, p r2, *i 12) i .r0''')
        $odd = Find-Line $preInstall 'IntOp $1 $1 & 1'
        $old = Find-Line $preInstall $uninstall
        ($start -ne -1 -and $start -lt $value -and $value -lt $on -and $on -lt $task -and $task -lt $odd -and $odd -lt $old) | Should Be $true
        ($preInstall[$odd + 1] + ' | ' + $preInstall[$odd + 2]) | Should Be '${If} $1 = 1 | StrCpy $HkUpAutostart 0'
        # Only a value that starts this app: the form the app writes, or with no space after it.
        (Find-Line $preInstall '${If} $R1 == "\whisper-core.exe "') | Should Not Be -1
        (Find-Line $preInstall '${OrIf} $R2 == "\whisper-core.exe"') | Should Not Be -1
    }

    It 'writes the new autostart value after the files are in place, only when it was on' {
        ($postInstall -join ' | ') | Should Be ('${If} $HkUpAutostart = 1 | WriteRegStr ' + $run + ' "${PRODUCTNAME}" "$INSTDIR\${MAINBINARYNAME}.exe " | ${EndIf}')
        @($code | Where-Object { $_ -match '^WriteReg' }).Count | Should Be 1
    }
}

Describe 'installed-test.ps1: it installs for real, so only on a GitHub runner (1.1)' {
    $script = Join-Path $app '..\scripts\release\installed-test.ps1'

    It 'stops before it does anything when this is not a GitHub-hosted runner' {
        Test-Path -LiteralPath $script | Should Be $true
        $was = $env:GITHUB_ACTIONS, $env:RUNNER_ENVIRONMENT
        try {
            $env:GITHUB_ACTIONS = ''
            $env:RUNNER_ENVIRONMENT = ''
            $out = & powershell -NoProfile -ExecutionPolicy Bypass -File $script -OldInstaller 'X:\no-such-old.exe' -Installer 'X:\no-such-new.exe' 2>&1 | Out-String
            $code1 = $LASTEXITCODE
        }
        finally { $env:GITHUB_ACTIONS, $env:RUNNER_ENVIRONMENT = $was }
        $code1 | Should Be 2
        $out | Should Match 'only on a GitHub-hosted runner'
    }

    It 'checks the runner before any other statement' {
        $lines = @(Get-Content -LiteralPath $script | Where-Object { $_.Trim() -and $_ -notmatch '^\s*#' })
        $guard = 0
        for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match "GITHUB_ACTIONS -ne 'true'") { $guard = $i; break } }
        $before = @($lines[0..$guard] | Where-Object { $_ -match 'Start-Process|Remove-Item|Set-ItemProperty|New-Item|Set-Content|&\s' })
        ($guard -gt 0) | Should Be $true
        ($before -join ' | ') | Should Be ''
    }

    # The script's own helpers, taken out of it: running the script itself would install.
    $ast = [System.Management.Automation.Language.Parser]::ParseFile((Resolve-Path -LiteralPath $script).Path, [ref]$null, [ref]$null)
    $helpers = @($ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.FunctionDefinitionAst] -and 'Get-Files', 'Get-Hashes', 'Get-Changed' -contains $n.Name }, $true))
    foreach ($h in $helpers) { . ([scriptblock]::Create($h.Extent.Text)) }

    It 'lists every file under a folder, hidden ones too, and nothing for a folder that is not there' {
        $root = Join-Path $TestDrive 'files'
        New-Item -ItemType Directory -Force (Join-Path $root 'a\b') | Out-Null
        [IO.File]::WriteAllText((Join-Path $root 'top.txt'), '1')
        [IO.File]::WriteAllText((Join-Path $root 'a\b\deep.txt'), '2')
        [IO.File]::WriteAllText((Join-Path $root 'a\hidden.txt'), '3')
        (Get-Item -LiteralPath (Join-Path $root 'a\hidden.txt')).Attributes = 'Hidden'
        (@(Get-Files $root | ForEach-Object { Split-Path $_ -Leaf } | Sort-Object) -join ', ') | Should Be 'deep.txt, hidden.txt, top.txt'
        @(Get-Files (Join-Path $root 'none')).Count | Should Be 0
    }

    It 'names each held file that is gone or has other bytes, and no other' {
        $root = Join-Path $TestDrive 'held'
        New-Item -ItemType Directory -Force $root | Out-Null
        $files = foreach ($f in 'same', 'changed', 'gone') {
            $p = Join-Path $root $f
            [IO.File]::WriteAllText($p, "content $f")
            $p
        }
        $held = Get-Hashes $files
        @(Get-Changed $held).Count | Should Be 0
        # Same length, one byte different.
        [IO.File]::WriteAllText($files[1], 'Content changed')
        Remove-Item -LiteralPath $files[2]
        (@(Get-Changed $held | ForEach-Object { Split-Path $_ -Leaf } | Sort-Object) -join ', ') | Should Be 'changed, gone'
    }

    It 'holds the database and the settings file among what an upgrade must keep' {
        $text = Get-Content -LiteralPath $script -Raw
        $text.Contains('$appData = "$data\whisper.db", "$data\settings_store.json"') | Should Be $true
    }
}

Describe 'uninstall hook: the browser extension''s copy (1.1)' {
    $call = '!insertmacro HK_REMOVE_MATCHING "$INSTDIR\resources\meet-extension" "$PROFILE\Tellwright-meet-extension"'

    It 'runs only on a real uninstall, never on an upgrade or a reinstall, with the app closed first' {
        $at = Find-Line $pre $call
        $at | Should Not Be -1
        ($pre[($at - 5)..($at + 1)] -join ' | ') | Should Be ('${If} $UpdateMode <> 1 | ${AndIf} $HkFromInstaller <> 1 | ${AndIf} $EXEDIR != $INSTDIR | ${AndIf} ${FileExists} "$PROFILE\Tellwright-meet-extension\*.*" | !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}" | ' + $call + ' | ${EndIf}')
        @($code | Where-Object { $_ -like '!insertmacro HK_REMOVE_MATCHING*' }).Count | Should Be 1
    }

    It 'deletes a file only by its own name and then the folder only if that left it empty' {
        $deleted = @($removeCopy | Where-Object { $_ -match '^(Delete|RMDir)\b' })
        ($deleted -join ' | ') | Should Be 'Delete "${COPY}\$2" | RMDir "${COPY}"'
    }

    It 'is the folder the app copies the extension to' {
        $rs = Join-Path $core 'src\models_download\extension.rs'
        (Get-Content -LiteralPath $rs -Raw).Contains('pub const FOLDER: &str = "Tellwright-meet-extension";') | Should Be $true
        $runner = Get-Content -LiteralPath (Join-Path $app '..\scripts\release\installed-test.ps1') -Raw
        $runner.Contains("Join-Path `$env:USERPROFILE 'Tellwright-meet-extension'") | Should Be $true
    }

    # The macro itself, compiled into a program that takes the two folders from the environment.
    $makensis = @(Get-Item "$env:LOCALAPPDATA\tauri\NSIS*\Bin\makensis.exe", "${env:ProgramFiles(x86)}\NSIS\makensis.exe" -ErrorAction SilentlyContinue)[0]
    $harness = Join-Path $TestDrive 'remove-copy.exe'
    if ($makensis) {
        $nsi = Join-Path $TestDrive 'remove-copy.nsi'
        Set-Content -LiteralPath $nsi -Encoding UTF8 -Value @(
            'Unicode true', '!include LogicLib.nsh', '!define PRODUCTNAME "test"',
            ('!include "' + $hookPath + '"'), 'Name "remove-copy"', ('OutFile "' + $harness + '"'),
            'RequestExecutionLevel user', 'SilentInstall silent', 'Section',
            'ReadEnvStr $R8 HK_TEST_SHIPPED', 'ReadEnvStr $R9 HK_TEST_COPY',
            '!insertmacro HK_REMOVE_MATCHING "$R8" "$R9"', 'SectionEnd')
        $built = & $makensis.FullName /V2 $nsi 2>&1 | Out-String
        if (-not (Test-Path -LiteralPath $harness)) { Write-Host $built }
    }
    $skip = -not $makensis

    # A fresh case: an installed extension of two files (one name with a space) and a copy of it.
    function New-Case([string]$Name) {
        $root = Join-Path $TestDrive $Name
        $shipped = Join-Path $root 'installed ext'
        $copy = Join-Path $root 'copy'
        New-Item -ItemType Directory -Force $shipped, $copy | Out-Null
        foreach ($f in 'manifest.json', 'a file.js') {
            [IO.File]::WriteAllText((Join-Path $shipped $f), "shipped $f")
            [IO.File]::WriteAllText((Join-Path $copy $f), "shipped $f")
        }
        @{ root = $root; shipped = $shipped; copy = $copy }
    }
    function Invoke-Remove($Case) {
        $env:HK_TEST_SHIPPED = $Case.shipped
        $env:HK_TEST_COPY = $Case.copy
        try { Start-Process -FilePath $harness -Wait }
        finally { $env:HK_TEST_SHIPPED = $null; $env:HK_TEST_COPY = $null }
    }
    function Get-Names([string]$Folder) { @(Get-ChildItem -LiteralPath $Folder -Force | ForEach-Object { $_.Name } | Sort-Object) -join ', ' }

    It 'removes the files the installed extension also has, and then the empty folder' -Skip:$skip {
        $c = New-Case 'same'
        Invoke-Remove $c
        Test-Path -LiteralPath $c.copy | Should Be $false
        Get-Names $c.shipped | Should Be 'a file.js, manifest.json'
    }

    It 'leaves a changed file, and so the folder' -Skip:$skip {
        $c = New-Case 'changed'
        # Same length, one byte different.
        [IO.File]::WriteAllText((Join-Path $c.copy 'manifest.json'), 'Shipped manifest.json')
        Invoke-Remove $c
        Get-Names $c.copy | Should Be 'manifest.json'
    }

    It 'leaves an added file and an added folder, and so the folder' -Skip:$skip {
        $c = New-Case 'added'
        [IO.File]::WriteAllText((Join-Path $c.copy 'mine.txt'), 'mine')
        New-Item -ItemType Directory (Join-Path $c.copy 'kept') | Out-Null
        [IO.File]::WriteAllText((Join-Path $c.copy 'kept\manifest.json'), 'shipped manifest.json')
        Invoke-Remove $c
        Get-Names $c.copy | Should Be 'kept, mine.txt'
        Get-Names (Join-Path $c.copy 'kept') | Should Be 'manifest.json'
    }

    It 'does not follow the folder when it is itself a link' -Skip:$skip {
        $c = New-Case 'folder-link'
        $elsewhere = $c.copy
        $c.copy = Join-Path $c.root 'link'
        New-Item -ItemType Junction -Path $c.copy -Target $elsewhere | Out-Null
        try {
            Invoke-Remove $c
            Get-Names $elsewhere | Should Be 'a file.js, manifest.json'
            Test-Path -LiteralPath $c.copy | Should Be $true
        }
        finally { [IO.Directory]::Delete($c.copy) }
    }

    It 'does not follow a link inside the folder, even one named like a shipped file' -Skip:$skip {
        $c = New-Case 'inner-link'
        $outside = Join-Path $c.root 'outside'
        New-Item -ItemType Directory $outside | Out-Null
        [IO.File]::WriteAllText((Join-Path $outside 'a file.js'), 'shipped a file.js')
        Remove-Item -LiteralPath (Join-Path $c.copy 'a file.js')
        New-Item -ItemType Junction -Path (Join-Path $c.copy 'a file.js') -Target $outside | Out-Null
        try {
            Invoke-Remove $c
            Get-Names $outside | Should Be 'a file.js'
            Get-Names $c.copy | Should Be 'a file.js'
        }
        finally { [IO.Directory]::Delete((Join-Path $c.copy 'a file.js')) }
    }

    It 'does nothing when there is no copy' -Skip:$skip {
        $c = New-Case 'none'
        Remove-Item -LiteralPath $c.copy -Recurse
        Invoke-Remove $c
        Test-Path -LiteralPath $c.copy | Should Be $false
        Get-Names $c.shipped | Should Be 'a file.js, manifest.json'
    }
}
