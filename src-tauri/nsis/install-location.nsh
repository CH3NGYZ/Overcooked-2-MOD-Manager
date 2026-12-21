!macro OC2_INSTALL_LOCATION_FUNCTIONS
; Resolve an installed copy before falling back to the fixed new-install target.
Function OC2ResolveInstallDirectory
  StrCpy $OC2FreshInstall 0
  ${If} $UpdateMode = 1
  ${AndIf} $INSTDIR != "${PLACEHOLDER_INSTALL_DIR}"
    StrCpy $0 "$INSTDIR\${MAINBINARYNAME}.exe"
    Call OC2ReadProductName
    ${If} $1 == "${PRODUCTNAME}"
      Return
    ${EndIf}
  ${EndIf}
  ${If} $OC2DeferredUpdate = 1
    DetailPrint "The existing installation could not be verified: $INSTDIR"
    !insertmacro OC2_UPDATE_RESULT "directory_check_failed"
    SetErrorLevel 1
    Quit
  ${EndIf}

  ReadRegStr $R0 SHCTX "${MANUPRODUCTKEY}" ""
  ${If} $R0 != ""
    StrCpy $0 "$R0\${MAINBINARYNAME}.exe"
    Call OC2ReadProductName
    ${If} $1 == "${PRODUCTNAME}"
      StrCpy $INSTDIR $R0
      Return
    ${EndIf}
  ${EndIf}

  ; In a clean install even a command-line /D cannot change the destination.
  SetShellVarContext current
  StrCpy $INSTDIR "$LOCALAPPDATA\${PRODUCTNAME}"
  !insertmacro SetContext
  StrCpy $OC2FreshInstall 1
FunctionEnd

; Read the PE resource without loading or launching the existing executable.
Function OC2ReadProductName
  StrCpy $1 ""
  System::Call 'version::GetFileVersionInfoSizeW(w r0, *i 0) i.r2'
  ${If} $2 = 0
    Return
  ${EndIf}
  System::Alloc $2
  Pop $3
  ${If} $3 P= 0
    Return
  ${EndIf}
  System::Call 'version::GetFileVersionInfoW(w r0, i 0, i r2, p r3) i.r4'
  ${If} $4 != 0
    System::Call 'version::VerQueryValueW(p r3, w "\VarFileInfo\Translation", *p .r5, *i .r6) i.r4'
    ${If} $4 != 0
    ${AndIf} $6 >= 4
      System::Call '*$5(&i2 .r5, &i2 .r6)'
      IntFmt $5 "%04X" $5
      IntFmt $6 "%04X" $6
      System::Call 'version::VerQueryValueW(p r3, w "\StringFileInfo\$5$6\ProductName", *p .r5, *i .r6) i.r4'
      ${If} $4 != 0
      ${AndIf} $6 > 1
      ${AndIf} $6 <= ${NSIS_MAX_STRLEN}
        System::Call 'kernel32::lstrcpynW(w .r1, p r5, i r6)'
      ${EndIf}
    ${EndIf}
  ${EndIf}
  System::Free $3
FunctionEnd

Function OC2ValidateFreshDirectory
  ; Inspect only the fixed local target. Do not extract or start the graphically
  ; bundled app to look for game markers during an ordinary new installation.
  StrCpy $0 $INSTDIR
  oc2_fresh_ancestor:
    System::Call 'kernel32::GetFileAttributesW(w r0) i.r1 ?e'
    Pop $2
    ${If} $1 = -1
      ${If} $0 != $INSTDIR
      ${OrIf} $2 != 2
        Goto oc2_fresh_blocked
      ${EndIf}
    ${Else}
      ; FILE_ATTRIBUTE_DIRECTORY and not FILE_ATTRIBUTE_REPARSE_POINT.
      IntOp $1 $1 & 0x410
      ${If} $1 <> 0x10
        Goto oc2_fresh_blocked
      ${EndIf}
      ${If} $0 == $INSTDIR
        ClearErrors
        FindFirst $3 $4 "$INSTDIR\*"
        ${If} ${Errors}
          Goto oc2_fresh_blocked
        ${EndIf}
        oc2_fresh_contents:
          ${If} $4 != "."
          ${AndIf} $4 != ".."
            FindClose $3
            Goto oc2_fresh_blocked
          ${EndIf}
          ClearErrors
          FindNext $3 $4
          ${IfNot} ${Errors}
            Goto oc2_fresh_contents
          ${EndIf}
          FindClose $3
      ${EndIf}
    ${EndIf}
    ${GetParent} "$0" $1
    ${If} $1 != ""
    ${AndIf} $1 != $0
      StrCpy $0 $1
      Goto oc2_fresh_ancestor
    ${EndIf}
    Return

  oc2_fresh_blocked:
    DetailPrint "$(OC2DefaultInstallDirectoryUnavailable)"
    ${IfNot} ${Silent}
      MessageBox MB_OK|MB_ICONSTOP "$(OC2DefaultInstallDirectoryUnavailable)" /SD IDOK
    ${EndIf}
    !insertmacro OC2_UPDATE_RESULT "directory_check_failed"
    SetErrorLevel 1
    Abort
FunctionEnd

Function OC2CheckInstallTarget
  ${If} $OC2FreshInstall = 1
    Call OC2ValidateFreshDirectory
  ${Else}
    Call OC2ValidateInstallDirectory
  ${EndIf}
FunctionEnd
!macroend
