!ifndef VELORA_VERSION
  !define VELORA_VERSION "0.1.0"
!endif
!ifndef VELORA_PRODUCT_VERSION
  !define VELORA_PRODUCT_VERSION "${VELORA_VERSION}.0"
!endif
!ifndef REPO_ROOT
  !define REPO_ROOT ".."
!endif
!ifndef VELORA_BINARY
  !define VELORA_BINARY "${REPO_ROOT}\target\release\velora.exe"
!endif

!include "LogicLib.nsh"
!include "Sections.nsh"

!define VELORA_PROGID "Velora.Markdown"
!define VELORA_CAPABILITIES "Software\velora\Capabilities"
!define VELORA_DESKTOP_LINK "$DESKTOP\Velora.lnk"

!macro RegisterMarkdownExtension EXTENSION
  WriteRegStr HKCU "${VELORA_CAPABILITIES}\FileAssociations" "${EXTENSION}" "${VELORA_PROGID}"
  WriteRegStr HKCU "Software\Classes\${EXTENSION}\OpenWithProgids" "${VELORA_PROGID}" ""
!macroend

!macro UnregisterMarkdownExtension EXTENSION
  DeleteRegValue HKCU "Software\Classes\${EXTENSION}\OpenWithProgids" "${VELORA_PROGID}"
!macroend

Unicode true
Name "Velora"
OutFile "${REPO_ROOT}\dist\velora-${VELORA_VERSION}-windows-x64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\Velora"
InstallDirRegKey HKCU "Software\velora" "InstallDir"
RequestExecutionLevel user
Icon "${REPO_ROOT}\assets\icon\velora.ico"
UninstallIcon "${REPO_ROOT}\assets\icon\velora.ico"
VIProductVersion "${VELORA_PRODUCT_VERSION}"
VIAddVersionKey "FileVersion" "${VELORA_VERSION}"
VIAddVersionKey "ProductName" "Velora"
VIAddVersionKey "ProductVersion" "${VELORA_VERSION}"
VIAddVersionKey "FileDescription" "Velora Markdown Editor"
VIAddVersionKey "LegalCopyright" "Copyright (c) velora contributors"

Page directory
Page components
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section "安装 Velora" SEC_MAIN
  SectionIn RO
  SetOutPath "$INSTDIR"
  File "${VELORA_BINARY}"
  File "${REPO_ROOT}\LICENSE-APACHE"
  File "${REPO_ROOT}\target\package-notices\BUILD-INPUTS.json"
  File "${REPO_ROOT}\target\package-notices\THIRD-PARTY.txt"

  WriteRegStr HKCU "Software\velora" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\velora" "DisplayName" "Velora"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\velora" "DisplayVersion" "${VELORA_VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\velora" "Publisher" "Velora contributors"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\velora" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\velora" "UninstallString" '"$INSTDIR\Uninstall.exe"'

  WriteRegStr HKCU "Software\Classes\${VELORA_PROGID}" "" "Markdown Document"
  WriteRegStr HKCU "Software\Classes\${VELORA_PROGID}\DefaultIcon" "" '"$INSTDIR\velora.exe",0'
  WriteRegStr HKCU "Software\Classes\${VELORA_PROGID}\shell\open\command" "" '"$INSTDIR\velora.exe" "%1"'
  WriteRegStr HKCU "${VELORA_CAPABILITIES}" "ApplicationName" "Velora"
  WriteRegStr HKCU "${VELORA_CAPABILITIES}" "ApplicationDescription" "Velora Markdown Editor"
  WriteRegStr HKCU "Software\RegisteredApplications" "Velora" "${VELORA_CAPABILITIES}"
  !insertmacro RegisterMarkdownExtension ".md"
  !insertmacro RegisterMarkdownExtension ".markdown"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'

  CreateDirectory "$SMPROGRAMS\Velora"
  CreateShortcut "$SMPROGRAMS\Velora\Velora.lnk" "$INSTDIR\velora.exe"
  CreateShortcut "$SMPROGRAMS\Velora\卸载 Velora.lnk" "$INSTDIR\Uninstall.exe"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
SectionEnd

Section /o "创建桌面快捷方式" SEC_DESKTOP
SectionEnd

Function .onInit
  ReadRegStr $0 HKCU "Software\velora" "DesktopShortcut"
  ; 用户手动删掉快捷方式后，静默更新也应保持桌面干净。
  ${If} $0 == "${VELORA_DESKTOP_LINK}"
  ${AndIf} ${FileExists} "${VELORA_DESKTOP_LINK}"
    !insertmacro SelectSection ${SEC_DESKTOP}
  ${EndIf}
FunctionEnd

Function .onInstSuccess
  ${IfNot} ${SectionIsSelected} ${SEC_DESKTOP}
    Call RemoveDesktopShortcut
    Return
  ${EndIf}

  ${If} ${FileExists} "${VELORA_DESKTOP_LINK}"
    ReadRegStr $0 HKCU "Software\velora" "DesktopShortcut"
    ${If} $0 != "${VELORA_DESKTOP_LINK}"
      DetailPrint "桌面已有同名文件，已跳过创建 Velora 快捷方式。"
      Return
    ${EndIf}
    IfSilent keep_desktop_shortcut
  ${EndIf}

  ClearErrors
  CreateShortcut "${VELORA_DESKTOP_LINK}" "$INSTDIR\velora.exe"
  ${If} ${Errors}
    DetailPrint "无法创建 Velora 桌面快捷方式。"
  ${Else}
    WriteRegStr HKCU "Software\velora" "DesktopShortcut" "${VELORA_DESKTOP_LINK}"
  ${EndIf}
  keep_desktop_shortcut:
FunctionEnd

!macro DefineRemoveDesktopShortcut PREFIX
Function ${PREFIX}RemoveDesktopShortcut
  ReadRegStr $0 HKCU "Software\velora" "DesktopShortcut"
  ${If} $0 == "${VELORA_DESKTOP_LINK}"
    Delete "${VELORA_DESKTOP_LINK}"
    ${IfNot} ${FileExists} "${VELORA_DESKTOP_LINK}"
      DeleteRegValue HKCU "Software\velora" "DesktopShortcut"
    ${Else}
      DetailPrint "无法移除 Velora 桌面快捷方式。"
    ${EndIf}
  ${EndIf}
FunctionEnd
!macroend

!insertmacro DefineRemoveDesktopShortcut ""
!insertmacro DefineRemoveDesktopShortcut "un."

Section "Uninstall"
  ; 卸载器没有应用层帮它先请一遍，所以自己请：不带 /F 的 taskkill 只发 WM_CLOSE，
  ; 未保存的窗口会弹出自己的提示。还留着就不继续删——硬删会把用户正在编辑的内容一起
  ; 带走，而应用已经要卸载了，恢复快照也没人去开。
  nsExec::ExecToLog '"$SYSDIR\taskkill.exe" /IM velora.exe /T'
  Pop $0
  Sleep 300
  Delete "$SMPROGRAMS\Velora\Velora.lnk"
  Delete "$SMPROGRAMS\Velora\卸载 Velora.lnk"
  RMDir "$SMPROGRAMS\Velora"
  Delete "$INSTDIR\velora.exe"
  ; 删不掉就是还被锁着。这时别往下走：留下的半套卸载比「先关掉再来一次」更糟。
  IfFileExists "$INSTDIR\velora.exe" 0 velora_uninstall_can_delete
    IfSilent velora_uninstall_stop
    MessageBox MB_OK|MB_ICONEXCLAMATION "还有 Velora 窗口在运行（可能有未保存的内容）。请先关闭它们，再重新卸载。"
  velora_uninstall_stop:
    Quit
  velora_uninstall_can_delete:
  Call un.RemoveDesktopShortcut
  !insertmacro UnregisterMarkdownExtension ".md"
  !insertmacro UnregisterMarkdownExtension ".markdown"
  DeleteRegValue HKCU "Software\RegisteredApplications" "Velora"
  DeleteRegKey HKCU "Software\Classes\${VELORA_PROGID}"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
  Delete "$INSTDIR\LICENSE-APACHE"
  Delete "$INSTDIR\BUILD-INPUTS.json"
  Delete "$INSTDIR\THIRD-PARTY.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\velora"
  DeleteRegKey HKCU "Software\velora"
SectionEnd
