; Installer hooks: tauri.conf.json bundle.windows.nsis.installerHooks. tauri's installer.nsi includes
; this file near its top (after MUI2, FileFunc and LogicLib, before its variables and pages).
;
; vb-hunt-H7 / vb-hunt-u-M1 (d177): with "Delete the application data" ticked, a person's uninstall
; deletes the data folder's contents, after a Cancel-first box that says what goes, where and how
; big (d184). The notes and the models stay, and the page with the box says where they are and how
; big they are.
; vc-hunt-M20 (d177): an uninstaller started by an installer (an upgrade or a reinstall) never shows
; or acts on the box.
; 1.1: the app is listed as ${PRODUCTNAME}, but the data, notes and models folders keep the name
; Whisper, so they are written out here (the app's code hard-codes the same names).
; d191: the box also names, and deletes, two items an earlier Whisper kept in $APPDATA\${BUNDLEID}
; (its folder was the bundle id): history.db and recordings. Only those two, and only when there.
;
; The data folder is $LOCALAPPDATA\Whisper: store::data_dir() (app/core/src/store/mod.rs) when
; WHISPER_DATA_DIR is unset. 1.0 installed its program there too, and someone can still pick it as
; the install folder, so it is never removed with RMDir /r: the data items go by name
; (HK_DATA_ITEMS), then the emptied folders go with a plain RMDir, which leaves a folder that still
; holds anything.
; app/ai/scripts/tests/UninstallHook.Tests.ps1 checks this file against the code.

Var HkDataDir
Var HkDataSize
Var HkNotesDir
Var HkNotesSize
; The page's notes part: "notes (<folder>, <size>)", or "notes folder" when the folder is unknown
Var HkNotesText
Var HkModelsDir
Var HkModelsSize
; The page's models part: "models (<folder>, <size>)", "models (<folder>)" or "models folder"
Var HkModelsText
; 1 when an installer started this uninstaller (an upgrade or a reinstall)
Var HkFromInstaller
; $PassiveMode as the command line set it
Var HkPassiveMode
; 1 only after a person's OK in the box (NSIS_HOOK_PREUNINSTALL): the hook's data deletes go on it
Var HkDeleteConfirmed
; WHISPER_DATA_DIR as the uninstaller sees it: set, there is no box and no delete
Var HkDataOverride
; d191: $APPDATA\${BUNDLEID}; 1 when history.db or recordings is there; the box's part for them
Var HkOldDir
Var HkOldFound
Var HkOldText
; The upgrade from 1.0: its install folder, and 1 when its start at login is to be carried over
Var HkUpDir
Var HkUpAutostart

!define MUI_CUSTOMFUNCTION_UNGUIINIT un.HkGuiInit
; 3 lines in the page's 300x30 DLU label: with $HkNotesText "notes ($HkNotesDir, $HkNotesSize)" and
; $HkModelsText "models ($HkModelsDir, $HkModelsSize)" this is the text the Integrator measured;
; un.HkPageText shortens the parts so long folders still fit.
!define MUI_UNCONFIRMPAGE_TEXT_TOP "${PRODUCTNAME} will be removed. Your $HkNotesText and $HkModelsText stay, even with Delete the application data ticked."

; Everything the app writes in its data folder, by name: the one list that both the deletes
; (ACTION HK_DELETE) and the size on the box (ACTION HK_SIZE) expand. Files: the database and
; SQLite's side files (store/db.rs, agent/mod.rs), the settings, a cut-off save's temp file, the
; damaged copies and the pre-#17 copy kept beside them (settings.rs; a later damaged copy is
; numbered, hence the *), the person's own start and stop sounds (audio_feedback.rs), an earlier
; version's dictation history (legacy_data.rs), the record of where the notes are
; (store::NOTES_FOLDER_FILE, not the notes). Folders: meeting audio (meeting/files.rs), logs and
; WebView2's data (lib.rs, windows/mod.rs), draft captures (dictation/live_miss.rs), the hotword
; vocabularies (ai/src/speech), an earlier version's recordings (legacy_data.rs), and the agent's
; sessions, work folder, forget list, costs, pending jobs, kept marks and read versions (ai/agent/src/main.ts). The agent
; folder itself also holds the installed sidecar, so only its data folders are named.
!macro HK_DATA_ITEMS ACTION
  !insertmacro ${ACTION}_FILE "whisper.db"
  !insertmacro ${ACTION}_FILE "whisper.db-wal"
  !insertmacro ${ACTION}_FILE "whisper.db-shm"
  !insertmacro ${ACTION}_FILE "whisper.db-journal"
  !insertmacro ${ACTION}_FILE "settings_store.json"
  !insertmacro ${ACTION}_FILE "settings_store.json.tmp"
  !insertmacro ${ACTION}_FILE "settings_store.damaged.json"
  !insertmacro ${ACTION}_FILE "settings_store.damaged-*.json"
  !insertmacro ${ACTION}_FILE "settings_store.pre17.json"
  !insertmacro ${ACTION}_FILE "custom_start.wav"
  !insertmacro ${ACTION}_FILE "custom_stop.wav"
  !insertmacro ${ACTION}_FILE "history.db"
  !insertmacro ${ACTION}_FILE "history.db-wal"
  !insertmacro ${ACTION}_FILE "history.db-shm"
  !insertmacro ${ACTION}_FILE "history.db-journal"
  !insertmacro ${ACTION}_FILE "notes-folder.txt"
  !insertmacro ${ACTION}_DIR "meetings"
  !insertmacro ${ACTION}_DIR "logs"
  !insertmacro ${ACTION}_DIR "webview"
  !insertmacro ${ACTION}_DIR "debug"
  !insertmacro ${ACTION}_DIR "asr"
  !insertmacro ${ACTION}_DIR "recordings"
  !insertmacro ${ACTION}_DIR "agent\config"
  !insertmacro ${ACTION}_DIR "agent\work"
  !insertmacro ${ACTION}_DIR "agent\forget"
  !insertmacro ${ACTION}_DIR "agent\cost"
  !insertmacro ${ACTION}_DIR "agent\pending"
  !insertmacro ${ACTION}_DIR "agent\kept"
  !insertmacro ${ACTION}_DIR "agent\versions"
!macroend

!macro HK_DELETE_FILE ITEM
  Delete /REBOOTOK "$HkDataDir\${ITEM}"
!macroend

!macro HK_DELETE_DIR ITEM
  RMDir /r /REBOOTOK "$HkDataDir\${ITEM}"
!macroend

; Adds a listed item's size in KB to $R0 (nothing if it isn't there).
!macro HK_SIZE_FILE ITEM
  ClearErrors
  ${GetSize} "$HkDataDir" "/M=${ITEM} /S=0K /G=0" $R1 $R2 $R3
  ${IfNot} ${Errors}
    IntOp $R0 $R0 + $R1
  ${EndIf}
!macroend

!macro HK_SIZE_DIR ITEM
  ClearErrors
  ${GetSize} "$HkDataDir\${ITEM}" "/S=0K" $R1 $R2 $R3
  ${IfNot} ${Errors}
    IntOp $R0 $R0 + $R1
  ${EndIf}
!macroend

; d191: an earlier Whisper used the bundle id as its folder name, $APPDATA\${BUNDLEID}, and kept its
; dictation history there. Exactly these two items go from it (the d188 list plus d191), history.db
; with its -wal, -shm and -journal files, which can hold history text (vc-t17-legacy-L1); nothing
; else in that folder, and never the folder itself. The template's RmDir /r of it still never runs
; (NSIS_HOOK_PREUNINSTALL clears its box state on every path).
!macro HK_OLD_ITEMS ACTION
  !insertmacro ${ACTION}_FILE "history.db"
  !insertmacro ${ACTION}_FILE "history.db-wal"
  !insertmacro ${ACTION}_FILE "history.db-shm"
  !insertmacro ${ACTION}_FILE "history.db-journal"
  !insertmacro ${ACTION}_DIR "recordings"
!macroend

!macro HK_OLD_DELETE_FILE ITEM
  Delete /REBOOTOK "$HkOldDir\${ITEM}"
!macroend

!macro HK_OLD_DELETE_DIR ITEM
  RMDir /r /REBOOTOK "$HkOldDir\${ITEM}"
!macroend

; As HK_SIZE_*, and sets $HkOldFound when the item is there (a file found, or the folder exists).
!macro HK_OLD_SIZE_FILE ITEM
  ClearErrors
  ${GetSize} "$HkOldDir" "/M=${ITEM} /S=0K /G=0" $R1 $R2 $R3
  ${IfNot} ${Errors}
  ${AndIf} $R2 > 0
    IntOp $R0 $R0 + $R1
    StrCpy $HkOldFound 1
  ${EndIf}
!macroend

!macro HK_OLD_SIZE_DIR ITEM
  ClearErrors
  ${GetSize} "$HkOldDir\${ITEM}" "/S=0K" $R1 $R2 $R3
  ${IfNot} ${Errors}
    IntOp $R0 $R0 + $R1
    StrCpy $HkOldFound 1
  ${EndIf}
!macroend

; The functions. They use the template's $PassiveMode, which installer.nsi declares after this file is
; included, so they are defined where the template inserts NSIS_HOOK_PREFINISHPAGE: at the top level,
; after its variables. Nothing here changes the finish page.
!macro NSIS_HOOK_PREFINISHPAGE
  ; $R0: a size in KB in, as text out: "3.2 GB", "15 MB" or "12 KB".
  Function un.HkKbText
    Push $R1
    Push $R2
    StrCpy $R1 $R0
    ${If} $R1 >= 1048576
      IntOp $R0 $R1 / 1048576
      IntOp $R2 $R1 % 1048576
      IntOp $R2 $R2 * 10
      IntOp $R2 $R2 / 1048576
      StrCpy $R0 "$R0.$R2 GB"
    ${ElseIf} $R1 >= 1024
      IntOp $R0 $R1 / 1024
      StrCpy $R0 "$R0 MB"
    ${Else}
      StrCpy $R0 "$R1 KB"
    ${EndIf}
    Pop $R2
    Pop $R1
  FunctionEnd

  ; $R0: a folder in, its size as text out, or "not found".
  Function un.HkSizeText
    Push $R1
    Push $R2
    Push $R3
    ClearErrors
    ${GetSize} "$R0" "/S=0K" $R1 $R2 $R3
    ${If} ${Errors}
      StrCpy $R0 "not found"
    ${Else}
      StrCpy $R0 $R1
      Call un.HkKbText
    ${EndIf}
    Pop $R3
    Pop $R2
    Pop $R1
  FunctionEnd

  ; $HkDataSize: the sizes of the listed data items in $HkDataDir, added up. Not the whole folder,
  ; which in the per-user install also held the program files.
  Function un.HkDataSize
    Push $R0
    Push $R1
    Push $R2
    Push $R3
    StrCpy $R0 0
    !insertmacro HK_DATA_ITEMS HK_SIZE
    Call un.HkKbText
    StrCpy $HkDataSize $R0
    Pop $R3
    Pop $R2
    Pop $R1
    Pop $R0
  FunctionEnd

  ; The notes and models folders as the app finds them, for the box's page (un.HkPageText words it).
  ; Notes: WHISPER_DOCS_DIR (it overrides everything in the app), else the folder the app last
  ; recorded in its data folder (store::NOTES_FOLDER_FILE: a UTF-16LE BOM, then the full path),
  ; which follows a folder the person chose in settings. Neither: the page says "notes folder",
  ; with no folder and no size, so a wrong one is never stated. Models:
  ; whisper_ai::models::models_dir(), WHISPER_MODELS else <profile>\<product>-models.
  Function un.HkKeptFolders
    Push $R0
    Push $R1
    ReadEnvStr $HkNotesDir WHISPER_DOCS_DIR
    ${If} $HkNotesDir == ""
      SetShellVarContext current
      ClearErrors
      FileOpen $R0 "$LOCALAPPDATA\Whisper\notes-folder.txt" r
      ${IfNot} ${Errors}
        FileReadUTF16LE $R0 $HkNotesDir
        FileClose $R0
      ${EndIf}
      StrCpy $R1 $HkNotesDir 1
      ${If} $R1 == "${U+FEFF}"
        StrCpy $HkNotesDir $HkNotesDir "" 1
      ${EndIf}
    ${EndIf}
    ReadEnvStr $HkModelsDir WHISPER_MODELS
    ${If} $HkModelsDir == ""
      StrCpy $HkModelsDir "$PROFILE\Whisper-models"
    ${EndIf}
    Call un.HkPageText
    Pop $R1
    Pop $R0
  FunctionEnd

  ; The page's notes and models parts, so the text keeps to the label's 3 lines. The Integrator
  ; measured the label at 476x49 px (Microsoft Sans Serif 8.25); a path with no spaces can't wrap
  ; and is cut off past about 75 characters. Notes: up to 60 characters, "notes (<folder>, <size>)";
  ; 61 to 70, the folders with no sizes at all (notes or models); over 70, or not known, "notes
  ; folder". Models: up to 60 characters, "models (<folder>, <size>)" (no size when the notes took
  ; the sizes away); over 60, "models folder". A folder is shown whole or not at all, never cut.
  ; UninstallHook.Tests.ps1 runs these lines for each case.
  Function un.HkPageText
    Push $R0
    Push $R1
    Push $R2
    StrCpy $R2 1
    ${If} $HkNotesDir == ""
      StrCpy $HkNotesText "notes folder"
    ${Else}
      StrLen $R1 $HkNotesDir
      ${If} $R1 > 70
        StrCpy $HkNotesText "notes folder"
      ${ElseIf} $R1 > 60
        StrCpy $R2 0
        StrCpy $HkNotesText "notes ($HkNotesDir)"
      ${Else}
        StrCpy $R0 $HkNotesDir
        Call un.HkSizeText
        StrCpy $HkNotesSize $R0
        StrCpy $HkNotesText "notes ($HkNotesDir, $HkNotesSize)"
      ${EndIf}
    ${EndIf}
    StrLen $R1 $HkModelsDir
    ${If} $R1 > 60
      StrCpy $HkModelsText "models folder"
    ${ElseIf} $R2 = 0
      StrCpy $HkModelsText "models ($HkModelsDir)"
    ${Else}
      StrCpy $R0 $HkModelsDir
      Call un.HkSizeText
      StrCpy $HkModelsSize $R0
      StrCpy $HkModelsText "models ($HkModelsDir, $HkModelsSize)"
    ${EndIf}
    Pop $R2
    Pop $R1
    Pop $R0
  FunctionEnd

  ; un.onGUIInit (MUI_CUSTOMFUNCTION_UNGUIINIT), before any page. An installer starts the old
  ; uninstaller in place, with _?=<install folder> (pages\reinstall.nsh). A person's uninstall
  ; (Settings, the Start menu, uninstall.exe) runs from a copy in the temp folder. So in place means
  ; an installer started it: skip the confirm page, where the box is, as a passive run does. The
  ; box then stays unticked. NSIS_HOOK_PREUNINSTALL puts $PassiveMode back.
  Function un.HkGuiInit
    StrCpy $HkPassiveMode $PassiveMode
    StrCpy $HkFromInstaller 0
    ${If} $EXEDIR == $INSTDIR
      StrCpy $HkFromInstaller 1
      StrCpy $PassiveMode 1
      Return
    ${EndIf}
    Call un.HkKeptFolders
  FunctionEnd

  ; d191: the earlier version's two items in $APPDATA\${BUNDLEID}, for the box. When neither is
  ; there, $HkOldText is empty and the box reads as it did without them.
  Function un.HkOldData
    Push $R0
    Push $R1
    Push $R2
    Push $R3
    SetShellVarContext current
    StrCpy $HkOldDir "$APPDATA\${BUNDLEID}"
    StrCpy $HkOldFound 0
    StrCpy $HkOldText ""
    StrCpy $R0 0
    !insertmacro HK_OLD_ITEMS HK_OLD_SIZE
    ${If} $HkOldFound = 1
      Call un.HkKbText
      StrCpy $HkOldText ", and an earlier version's dictation history and recordings in $HkOldDir ($R0)"
    ${EndIf}
    Pop $R3
    Pop $R2
    Pop $R1
    Pop $R0
  FunctionEnd

  ; The product's own data folder and the size of what the box would delete there, for the box;
  ; then the earlier version's items (d191).
  Function un.HkDataFolder
    SetShellVarContext current
    StrCpy $HkDataDir "$LOCALAPPDATA\Whisper"
    Call un.HkDataSize
    Call un.HkOldData
  FunctionEnd

  ; Deletes the data items in the product's own data folder and removes the folders left empty. A
  ; WHISPER_DATA_DIR override puts the data somewhere the uninstaller doesn't follow: nothing goes
  ; there. With the override set the box isn't shown at all (vc-t17-uninstall-L2), so this isn't
  ; reached; the check stays as a second guard.
  Function un.HkDeleteData
    Push $R0
    ReadEnvStr $R0 WHISPER_DATA_DIR
    ${If} $R0 == ""
      SetShellVarContext current
      StrCpy $HkDataDir "$LOCALAPPDATA\Whisper"
      !insertmacro HK_DATA_ITEMS HK_DELETE
      RMDir "$HkDataDir\agent"
      RMDir "$HkDataDir"
    ${EndIf}
    ${If} $HkOldFound = 1
      !insertmacro HK_OLD_ITEMS HK_OLD_DELETE
    ${EndIf}
    Pop $R0
  FunctionEnd
!macroend

; 1.1: 1.0 is installed as "Whisper", which the template's own reinstall page, keyed on
; ${PRODUCTNAME}, never sees: left alone there would be two installs. Before the new files go in:
; 1. only an entry that is this app's (its program's name), in a folder that still has its
;    uninstaller;
; 2. start at login is read first, as the old uninstaller removes its Run value: carried over when
;    that value starts this app and Task Manager hasn't turned it off (StartupApproved, odd first
;    byte);
; 3. the running app is closed (asking, in a shown install), then its uninstaller runs in place
;    (_?=), so it can be waited for, and silently, which never deletes data. It can't delete itself
;    there, so it goes here, with its folder only if that left it empty (it is also the data folder).
;    A run that did not finish stops the install before anything else changes.
; Skipped while the product is itself still named Whisper: that entry is then this same app, which
; the template's reinstall page handles.
!macro NSIS_HOOK_PREINSTALL
!if "${PRODUCTNAME}" != "Whisper"
  StrCpy $HkUpAutostart 0
  ReadRegStr $R0 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Whisper" "MainBinaryName"
  ReadRegStr $HkUpDir HKCU "Software\whisper\Whisper" ""
  ${If} $R0 == "whisper-core.exe"
  ${AndIf} $HkUpDir != ""
  ${AndIf} ${FileExists} "$HkUpDir\uninstall.exe"
    ReadRegStr $R0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Whisper"
    StrCpy $R1 $R0 "" -18
    StrCpy $R2 $R0 "" -17
    ${If} $R1 == "\whisper-core.exe "
    ${OrIf} $R2 == "\whisper-core.exe"
      StrCpy $HkUpAutostart 1
    ${EndIf}
    ; 12 bytes of REG_BINARY, which NSIS's own registry reads can't take. No value: on.
    System::Call '*(i 0, i 0, i 0) p .r2'
    System::Call 'advapi32::RegGetValueW(p 0x80000001, w "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run", w "Whisper", i 0x0000FFFF, p 0, p r2, *i 12) i .r0'
    ${If} $0 = 0
      System::Call '*$2(i .r1)'
      IntOp $1 $1 & 1
      ${If} $1 = 1
        StrCpy $HkUpAutostart 0
      ${EndIf}
    ${EndIf}
    System::Free $2

    !insertmacro CheckIfAppIsRunning "$HkUpDir\whisper-core.exe" "Whisper"
    ClearErrors
    ExecWait '"$HkUpDir\uninstall.exe" /S _?=$HkUpDir' $R0
    ${If} ${Errors}
    ${OrIf} $R0 <> 0
      MessageBox MB_OK|MB_ICONSTOP "The earlier Whisper could not be removed, so ${PRODUCTNAME} was not installed. Close Whisper and run this installer again." /SD IDOK
      Abort
    ${EndIf}
    Delete "$HkUpDir\uninstall.exe"
    RMDir "$HkUpDir"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" "Whisper"
    DeleteRegKey HKCU "Software\whisper\Whisper"
    ; Put the new install folder back, should it have been the old one.
    SetOutPath $INSTDIR
  ${EndIf}
!endif
!macroend

; After the new files. The value in the form tauri-plugin-autostart writes: the path and a space.
!macro NSIS_HOOK_POSTINSTALL
  ${If} $HkUpAutostart = 1
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}" "$INSTDIR\${MAINBINARYNAME}.exe "
  ${EndIf}
!macroend

; 1.1: the app copies the installed browser extension to %USERPROFILE%\Tellwright-meet-extension, the
; folder the browser loads it from (core/src/models_download/extension.rs). A real uninstall takes
; back what is still the app's: a file of COPY goes only when SHIPPED has one of that name with the
; same bytes (fc /b, exit 0), so a changed or added file stays, and then the folder stays (a plain
; RMDir). Nothing is followed out of COPY: not COPY itself when it is a link, and no link or folder
; inside it (the shipped extension has no folders). GetFileAttributes: 0x400 a link, 0x10 a folder,
; and -1, nothing there, has both bits.
!macro HK_REMOVE_MATCHING SHIPPED COPY
  Push $0
  Push $1
  Push $2
  Push $3
  Push $4
  StrCpy $4 "${COPY}"
  System::Call 'kernel32::GetFileAttributesW(w r4) i .r0'
  IntOp $0 $0 & 0x400
  ${If} $0 = 0
    FindFirst $1 $2 "${SHIPPED}\*.*"
    ${DoWhile} $2 != ""
      ${IfNot} ${FileExists} "${SHIPPED}\$2\*.*"
        StrCpy $4 "${COPY}\$2"
        System::Call 'kernel32::GetFileAttributesW(w r4) i .r0'
        IntOp $0 $0 & 0x410
        ${If} $0 = 0
          nsExec::Exec '"$SYSDIR\fc.exe" /b "${SHIPPED}\$2" "${COPY}\$2"'
          Pop $3
          ${If} $3 == 0
            Delete "${COPY}\$2"
          ${EndIf}
        ${EndIf}
      ${EndIf}
      FindNext $1 $2
    ${Loop}
    FindClose $1
    RMDir "${COPY}"
  ${EndIf}
  Pop $4
  Pop $3
  Pop $2
  Pop $1
  Pop $0
!macroend

; At the start of Section Uninstall, before the program files and before the template's own app-data
; deletes (RmDir /r $APPDATA\${BUNDLEID} and $LOCALAPPDATA\${BUNDLEID} and its registry keys, which test
; only $DeleteAppDataCheckboxState = 1). un.onInit sets that state from /DELETEAPPDATA with no page, so
; it can be 1 on a silent, passive, /UPDATE, installer-started or in-place run (vb-t17u-H1).
; 1. Started by an installer: $PassiveMode was set only to skip the box's page. The uninstall itself
;    (asking before it closes a running app) goes as the command line asked.
; 2. A person's uninstall with the box ticked (the same guard as NSIS_HOOK_POSTUNINSTALL): a
;    Cancel-first box says what goes, where and how big (d184). Only an explicit OK (IDOK) sets
;    $HkDeleteConfirmed; Cancel, the default and a silent run's answer, and the 0 of a box that
;    can't be shown all leave it 0 (fail-closed, vc-t17-uninstall-L3). With WHISPER_DATA_DIR set
;    (developers and tests only) the box would name a folder the deletes skip, so there is no box and
;    nothing is deleted (vc-t17-uninstall-L2).
; 3. Every path then sets the box state to 0, so the template's own deletes never run; the only
;    data deletes are NSIS_HOOK_POSTUNINSTALL's, on $HkDeleteConfirmed. The program is uninstalled
;    either way.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $HkFromInstaller = 1
    StrCpy $PassiveMode $HkPassiveMode
  ${EndIf}
  StrCpy $HkDeleteConfirmed 0
  ReadEnvStr $HkDataOverride WHISPER_DATA_DIR
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
  ${AndIf} $PassiveMode <> 1
  ${AndIfNot} ${Silent}
  ${AndIf} $HkFromInstaller <> 1
  ${AndIf} $EXEDIR != $INSTDIR
  ${AndIf} $HkDataOverride == ""
    Call un.HkDataFolder
    MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION|MB_DEFBUTTON2 "Delete the application data?$\r$\n$\r$\nThis removes your dictation history, settings, meeting audio, logs and agent data in $HkDataDir ($HkDataSize)$HkOldText. Your notes and models stay.$\r$\n$\r$\nOK deletes it. Cancel keeps your data and still uninstalls ${PRODUCTNAME}." /SD IDCANCEL IDOK hk_ask_ok
    Goto hk_ask_done
    hk_ask_ok:
    StrCpy $HkDeleteConfirmed 1
    hk_ask_done:
  ${EndIf}
  ; The browser extension's copy, while the installed files are still there to compare with. Only on
  ; a real uninstall: an upgrade or a reinstall (/UPDATE, or run in place by an installer) leaves it,
  ; as the browser loads the extension from there. The app is closed first, so a cancelled close
  ; stops the uninstall with nothing removed.
  ${If} $UpdateMode <> 1
  ${AndIf} $HkFromInstaller <> 1
  ${AndIf} $EXEDIR != $INSTDIR
  ${AndIf} ${FileExists} "$PROFILE\Tellwright-meet-extension\*.*"
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
    !insertmacro HK_REMOVE_MATCHING "$INSTDIR\resources\meet-extension" "$PROFILE\Tellwright-meet-extension"
  ${EndIf}
  StrCpy $DeleteAppDataCheckboxState 0
!macroend

; After the template removed the program files. Deletes only on $HkDeleteConfirmed, which only a
; person's OK in NSIS_HOOK_PREUNINSTALL's box sets, inside the same guard repeated here: never an
; update (/UPDATE), a passive (/P) or silent (/S) run, or an installer-started one (in place,
; $EXEDIR == $INSTDIR). A scripted /S /DELETEAPPDATA or /P /DELETEAPPDATA keeps the data on purpose
; (d182 (a)): deleting needs a person, a ticked box and an OK.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $HkDeleteConfirmed = 1
  ${AndIf} $UpdateMode <> 1
  ${AndIf} $PassiveMode <> 1
  ${AndIfNot} ${Silent}
  ${AndIf} $HkFromInstaller <> 1
  ${AndIf} $EXEDIR != $INSTDIR
    Call un.HkDeleteData
  ${EndIf}
!macroend
