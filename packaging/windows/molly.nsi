; Molly's Windows installer, built by scripts/package-windows.sh. It installs for this user only, so
; Windows never asks for an administrator: the app in %LOCALAPPDATA%\Programs\Molly, a Start menu
; entry, and Molly in Settings > Apps. Chats and settings live elsewhere and are never touched.
;
;   Molly-<ver>-windows-x64-setup.exe           asks nothing, installs and offers to open Molly
;   Molly-<ver>-windows-x64-setup.exe /S        the same without a window
;   ... /S /UPDATE                              how Molly updates itself: waits for it to quit, then
;                                               opens Molly again, the old one if it couldn't be replaced
;
; The new copy is unpacked beside the old one and the two folders change places by renaming, once
; neither Molly nor its browser runs. So Molly is replaced whole or not at all.
;
; makensis -DVERSION=X.Y.Z -DSTAGE=<folder with molly.exe> -DOUT=<setup.exe> -DICON=<Molly.ico>
Unicode true
Target amd64-unicode
ManifestDPIAware true
RequestExecutionLevel user
SetCompressor /SOLID lzma

!include MUI2.nsh
!include LogicLib.nsh
!include FileFunc.nsh
!include WinVer.nsh

!define ID "com.chloevpin.molly"
!define APPS "Software\Microsoft\Windows\CurrentVersion\Uninstall\${ID}"

Name "Molly"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\Molly"
BrandingText " "
VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "Molly"
VIAddVersionKey FileDescription "Molly setup"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey LegalCopyright "ChloeVPin"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_FINISHPAGE_TITLE "Molly is installed"
!define MUI_FINISHPAGE_TEXT "Find it in the Start menu any time."
!define MUI_FINISHPAGE_RUN "$INSTDIR\molly.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Open Molly"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Var Update

Function .onInit
  ; Windows 10 1803 is the first with what the built-in browser needs.
  ${IfNot} ${AtLeastBuild} 17134
    MessageBox MB_ICONSTOP "Molly needs Windows 10 version 1803 or newer." /SD IDOK
    SetErrorLevel 3
    Quit
  ${EndIf}
  StrCpy $Update 0
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/UPDATE" $1
  ${IfNot} ${Errors}
    StrCpy $Update 1
  ${EndIf}
FunctionEnd

; Sets $R2 to 1 when the program at PATH runs: Windows lets nobody write to it then.
!macro StillRuns PATH
  ${If} ${FileExists} "${PATH}"
    ClearErrors
    FileOpen $R1 "${PATH}" a
    ${If} ${Errors}
      StrCpy $R2 1
    ${Else}
      FileClose $R1
    ${EndIf}
  ${EndIf}
!macroend

; Moves the installed copy to $INSTDIR.old. An update waits up to a minute for Molly to quit.
!macro SetAside un
Function ${un}SetAside
  StrCpy $R0 0
  again:
  ${IfNot} ${FileExists} "$INSTDIR\*.*"
    Return
  ${EndIf}
  StrCpy $R2 0
  !insertmacro StillRuns "$INSTDIR\molly.exe"
  !insertmacro StillRuns "$INSTDIR\Molly Browser Engine\molly-browser-engine.exe"
  ${If} $R2 == 0
    ClearErrors
    Rename "$INSTDIR" "$INSTDIR.old"
    ${IfNot} ${Errors}
      Return
    ${EndIf}
  ${EndIf}
  ; Once more by itself: a quitting Molly, or a virus scanner, lets go in a moment.
  ${If} $R0 < 6
  ${OrIf} $Update == 1
  ${AndIf} $R0 < 120
    IntOp $R0 $R0 + 1
    Sleep 500
    Goto again
  ${EndIf}
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Molly is open. Quit Molly, then try again." /SD IDCANCEL IDRETRY again
  SetErrors
FunctionEnd
!macroend
!insertmacro SetAside ""
!insertmacro SetAside "un."

Section "Molly"
  SetShellVarContext current
  ; $OUTDIR is this process's folder, which Windows won't rename: stay out of the one being replaced.
  SetOutPath "$TEMP"
  RMDir /r "$INSTDIR.new"
  ; Left by an install that was cut off between the two renames: that copy is the good one.
  ${IfNot} ${FileExists} "$INSTDIR\molly.exe"
  ${AndIf} ${FileExists} "$INSTDIR.old\molly.exe"
    RMDir "$INSTDIR"
    Rename "$INSTDIR.old" "$INSTDIR"
  ${EndIf}
  RMDir /r "$INSTDIR.old"

  ClearErrors
  SetOutPath "$INSTDIR.new"
  File /r "${STAGE}/*"
  WriteUninstaller "$INSTDIR.new\uninstall.exe"
  ${If} ${Errors}
    SetOutPath "$TEMP"
    RMDir /r "$INSTDIR.new"
    DetailPrint "Molly couldn't be unpacked. Check that the disk has room, then try again."
    Goto failed
  ${EndIf}
  SetOutPath "$TEMP"

  ClearErrors
  Call SetAside
  ${If} ${Errors}
    RMDir /r "$INSTDIR.new"
    DetailPrint "Nothing was changed, because Molly is still open."
    Goto failed
  ${EndIf}
  ClearErrors
  Rename "$INSTDIR.new" "$INSTDIR"
  ${If} ${Errors}
    Rename "$INSTDIR.old" "$INSTDIR"
    RMDir /r "$INSTDIR.new"
    DetailPrint "Molly couldn't be put in place, so nothing was changed. Try again."
    Goto failed
  ${EndIf}
  RMDir /r "$INSTDIR.old"

  CreateShortcut "$SMPROGRAMS\Molly.lnk" "$INSTDIR\molly.exe" "" "$INSTDIR\molly.exe" 0
  WriteRegStr HKCU "${APPS}" "DisplayName" "Molly"
  WriteRegStr HKCU "${APPS}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${APPS}" "Publisher" "ChloeVPin"
  WriteRegStr HKCU "${APPS}" "DisplayIcon" "$INSTDIR\molly.exe"
  WriteRegStr HKCU "${APPS}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${APPS}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${APPS}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${APPS}" "NoModify" 1
  WriteRegDWORD HKCU "${APPS}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${APPS}" "EstimatedSize" "$0"
  ${If} $Update == 1
    Exec '"$INSTDIR\molly.exe"'
  ${EndIf}
  Goto done

  failed:
  SetErrorLevel 2
  ${If} $Update == 1
    ${If} ${FileExists} "$INSTDIR\molly.exe"
      Exec '"$INSTDIR\molly.exe"'
    ${EndIf}
  ${EndIf}
  Abort
  done:
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  StrCpy $Update 0
  SetOutPath "$TEMP"
  ; Only a folder that holds Molly is ever removed.
  ${IfNot} ${FileExists} "$INSTDIR\molly.exe"
    Abort "Molly isn't in this folder, so nothing was removed."
  ${EndIf}
  RMDir /r "$INSTDIR.old"
  ClearErrors
  Call un.SetAside
  ${If} ${Errors}
    SetErrorLevel 2
    Abort "Nothing was removed, because Molly is still open."
  ${EndIf}
  RMDir /r "$INSTDIR.old"
  Delete "$SMPROGRAMS\Molly.lnk"
  DeleteRegKey HKCU "${APPS}"
  ; What Molly registers itself so its notifications carry its name.
  DeleteRegKey HKCU "Software\Classes\AppUserModelId\${ID}"
SectionEnd
