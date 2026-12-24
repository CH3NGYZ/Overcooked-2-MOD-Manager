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

Function OC2CheckFreshBoundary
  ; The new-install target is always the canonical per-user path. Every existing
  ; component must be a real directory before the path is inspected or removed.
  StrCpy $1 0
  StrCpy $5 "$LOCALAPPDATA\${PRODUCTNAME}"
  StrCpy $0 $5
  oc2_fresh_boundary:
    System::Call 'kernel32::GetFileAttributesW(w r0) i.r2 ?e'
    Pop $3
    ${If} $2 = -1
      ${If} $0 != $5
      ${OrIf} $3 != 2
        StrCpy $1 1
        Return
      ${EndIf}
    ${Else}
      IntOp $2 $2 & 0x410
      ${If} $2 <> 0x10
        StrCpy $1 1
        Return
      ${EndIf}
    ${EndIf}
    ${GetParent} "$0" $4
    ${If} $4 == ""
    ${OrIf} $4 == $0
      Return
    ${EndIf}
    StrCpy $0 $4
    Goto oc2_fresh_boundary
FunctionEnd

; Check every descendant before deleting anything so a reparse point cannot
; cause the recursive removal to cross the fixed target boundary.
Function OC2ValidateFreshTree
  StrCpy $1 0
  oc2_fresh_tree_scan:
    System::Call 'kernel32::GetFileAttributesW(w r0) i.r6 ?e'
    Pop $7
    ${If} $6 = -1
      StrCpy $1 1
      Return
    ${EndIf}
    IntOp $8 $6 & 0x410
    ${If} $8 <> 0x10
      StrCpy $1 1
      Return
    ${EndIf}
    ClearErrors
    FindFirst $3 $4 "$0\*"
    ${If} ${Errors}
      StrCpy $1 1
      Return
    ${EndIf}
    oc2_fresh_tree_next:
      ${If} $4 != "."
      ${AndIf} $4 != ".."
        StrCpy $5 "$0\$4"
        System::Call 'kernel32::GetFileAttributesW(w r5) i.r6 ?e'
        Pop $7
        ${If} $6 = -1
          FindClose $3
          StrCpy $1 1
          Return
        ${EndIf}
        IntOp $8 $6 & 0x400
        ${If} $8 != 0
          FindClose $3
          StrCpy $1 1
          Return
        ${EndIf}
        IntOp $8 $6 & 0x10
        ${If} $8 != 0
          Push $0
          Push $5
          Push $3
          Push $4
          StrCpy $0 $5
          Call OC2ValidateFreshTree
          Pop $4
          Pop $3
          Pop $5
          Pop $0
          ${If} $1 != 0
            FindClose $3
            Return
          ${EndIf}
        ${EndIf}
      ${EndIf}
      ClearErrors
      FindNext $3 $4
      ${IfNot} ${Errors}
        Goto oc2_fresh_tree_next
      ${EndIf}
      FindClose $3
FunctionEnd

; Remove one item at a time and never ask NSIS to recurse through an unchecked
; path. This keeps a reparse point from being treated as an external directory.
Function OC2DeleteFreshTree
  StrCpy $1 0
  oc2_fresh_delete_scan:
    System::Call 'kernel32::GetFileAttributesW(w r0) i.r6 ?e'
    Pop $7
    ${If} $6 = -1
      StrCpy $1 1
      Return
    ${EndIf}
    IntOp $8 $6 & 0x410
    ${If} $8 <> 0x10
      StrCpy $1 1
      Return
    ${EndIf}
    ClearErrors
    FindFirst $3 $4 "$0\*"
    ${If} ${Errors}
      StrCpy $1 1
      Return
    ${EndIf}
    oc2_fresh_delete_next:
      ${If} $4 != "."
      ${AndIf} $4 != ".."
        StrCpy $5 "$0\$4"
        FindClose $3
        System::Call 'kernel32::GetFileAttributesW(w r5) i.r6 ?e'
        Pop $7
        ${If} $6 = -1
          StrCpy $1 1
          Return
        ${EndIf}
        IntOp $8 $6 & 0x400
        ${If} $8 != 0
          StrCpy $1 1
          Return
        ${EndIf}
        IntOp $8 $6 & 0x10
        ${If} $8 != 0
          Push $0
          Push $5
          StrCpy $0 $5
          Call OC2DeleteFreshTree
          Pop $5
          Pop $0
          ${If} $1 != 0
            Return
          ${EndIf}
          ClearErrors
          RMDir "$5"
          ${If} ${Errors}
            StrCpy $1 1
            Return
          ${EndIf}
        ${Else}
          ClearErrors
          Delete "$5"
          ${If} ${Errors}
            StrCpy $1 1
            Return
          ${EndIf}
        ${EndIf}
        Goto oc2_fresh_delete_scan
      ${EndIf}
      ClearErrors
      FindNext $3 $4
      ${IfNot} ${Errors}
        Goto oc2_fresh_delete_next
      ${EndIf}
      FindClose $3
FunctionEnd

Function OC2CheckFreshDirectoryEmpty
  StrCpy $1 0
  System::Call 'kernel32::GetFileAttributesW(w r0) i.r2 ?e'
  Pop $3
  ${If} $2 = -1
    StrCpy $1 1
    Return
  ${EndIf}
  IntOp $2 $2 & 0x410
  ${If} $2 <> 0x10
    StrCpy $1 1
    Return
  ${EndIf}
  ClearErrors
  FindFirst $4 $5 "$0\*"
  ${If} ${Errors}
    StrCpy $1 1
    Return
  ${EndIf}
  oc2_fresh_empty_next:
    ${If} $5 != "."
    ${AndIf} $5 != ".."
      FindClose $4
      StrCpy $1 1
      Return
    ${EndIf}
    ClearErrors
    FindNext $4 $5
    ${IfNot} ${Errors}
      Goto oc2_fresh_empty_next
    ${EndIf}
    FindClose $4
FunctionEnd

Function OC2ConfirmAndClearFreshDirectory
  StrCpy $0 1
  ${If} ${Silent}
    DetailPrint "The fixed installation directory is not empty; silent installation will not delete its contents."
    Return
  ${EndIf}
  MessageBox MB_YESNO|MB_ICONEXCLAMATION|MB_DEFBUTTON2 "$(OC2DefaultInstallDirectoryOccupied)" IDYES oc2_clear_confirmed
  Return
  oc2_clear_confirmed:
    ; Only the fixed target is cleared, and only after the explicit confirmation above.
    StrCpy $INSTDIR "$LOCALAPPDATA\${PRODUCTNAME}"
    Call OC2CheckFreshBoundary
    ${If} $1 != 0
      Return
    ${EndIf}
    StrCpy $0 "$INSTDIR"
    System::Call 'kernel32::GetFileAttributesW(w r0) i.r2 ?e'
    Pop $3
    ${If} $2 = -1
      Return
    ${EndIf}
    IntOp $2 $2 & 0x410
    ${If} $2 <> 0x10
      Return
    ${EndIf}
    StrCpy $0 $INSTDIR
    Call OC2ValidateFreshTree
    ${If} $1 != 0
      Return
    ${EndIf}
    StrCpy $0 $INSTDIR
    Call OC2DeleteFreshTree
    ${If} $1 != 0
      Return
    ${EndIf}
    ClearErrors
    RMDir "$INSTDIR"
    ${If} ${Errors}
      Return
    ${EndIf}
    ClearErrors
    CreateDirectory "$INSTDIR"
    ${If} ${Errors}
      Return
    ${EndIf}
    Call OC2CheckFreshBoundary
    ${If} $1 != 0
      Return
    ${EndIf}
    StrCpy $0 $INSTDIR
    Call OC2CheckFreshDirectoryEmpty
    ${If} $1 != 0
      Return
    ${EndIf}
    StrCpy $0 0
FunctionEnd

Function OC2ValidateFreshDirectory
  ; Inspect only the fixed local target. Do not extract or start the graphically
  ; bundled app to look for game markers during an ordinary new installation.
  StrCpy $INSTDIR "$LOCALAPPDATA\${PRODUCTNAME}"
  Call OC2CheckFreshBoundary
  ${If} $1 != 0
    Goto oc2_fresh_blocked
  ${EndIf}
  StrCpy $0 "$INSTDIR"
  System::Call 'kernel32::GetFileAttributesW(w r0) i.r2 ?e'
  Pop $3
  ${If} $2 = -1
    ${If} $3 == 2
      Return
    ${EndIf}
    Goto oc2_fresh_blocked
  ${EndIf}
  IntOp $2 $2 & 0x410
  ${If} $2 <> 0x10
    Goto oc2_fresh_blocked
  ${EndIf}
  ClearErrors
  FindFirst $3 $4 "$INSTDIR\*"
  ${If} ${Errors}
    Goto oc2_fresh_blocked
  ${EndIf}
  oc2_fresh_contents:
    ${If} $4 != "."
    ${AndIf} $4 != ".."
      FindClose $3
      StrCpy $0 $INSTDIR
      Call OC2ValidateFreshTree
      ${If} $1 != 0
        Goto oc2_fresh_blocked
      ${EndIf}
      StrCpy $0 $INSTDIR
      Call OC2ConfirmAndClearFreshDirectory
      ${If} $0 != 0
        Goto oc2_fresh_blocked
      ${EndIf}
      Goto oc2_fresh_contents_done
    ${EndIf}
    ClearErrors
    FindNext $3 $4
    ${IfNot} ${Errors}
      Goto oc2_fresh_contents
    ${EndIf}
    FindClose $3
  oc2_fresh_contents_done:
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
