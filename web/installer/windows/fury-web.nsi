; SPDX-License-Identifier: AGPL-3.0-or-later
; Copyright 2026 Bogdan Shapovalov and the Fury authors
;
; The Windows installer of the web console (web/installer/README.md).
;
;   makensis -DVERSION=0.8.4 -DAGENT=path\fury-agent.exe -DLAUNCHER=path\fury-web.exe fury-web.nsi
;
; Silent: FuryWeb-Setup-x.y.z-x64.exe /S [/NODOCKER]
;
; Per user, like Docker Desktop's own recommended mode: no administrator
; prompt for anything but WSL 2, which only Windows can install. What it does:
;
; - fury-agent.exe and fury-web.exe into %LOCALAPPDATA%\Programs\FuryWeb.
;   fury-web.exe is the windowless launcher the icons and the login item run.
; - A desktop icon and a Start menu entry, and a Run key that starts the
;   console at sign-in without opening a page.
; - Docker Desktop, when it is not there: downloaded from Docker and installed
;   per user. WSL 2 first if it is missing, which needs a restart.
;
; The images are not in here (the browser one is about 3 GB). The console
; downloads them the first time its page is opened.
;
; UTF-8 with a BOM: makensis reads a file without one in the system code page.

Unicode true
ManifestDPIAware true

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"

!ifndef VERSION
  !error "pass -DVERSION=x.y.z"
!endif
!ifndef AGENT
  !define AGENT "fury-agent.exe"
!endif
!ifndef LAUNCHER
  !define LAUNCHER "fury-web.exe"
!endif
!ifndef ICON
  !define ICON "..\..\..\desktop\src-tauri\icons\icon.ico"
!endif
!ifndef OUTFILE
  !define OUTFILE "FuryWeb-Setup-${VERSION}-x64.exe"
!endif

!define APPNAME "Fury Web"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\FuryWeb"
!define RUNKEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define DOCKER_URL "https://desktop.docker.com/win/main/amd64/Docker%20Desktop%20Installer.exe"

Name "${APPNAME}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\FuryWeb"
InstallDirRegKey HKCU "${UNINSTKEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma
BrandingText "Fury Web ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=2052 "ProductName" "${APPNAME}"
VIAddVersionKey /LANG=2052 "FileDescription" "Fury 网页环境安装程序"
VIAddVersionKey /LANG=2052 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=2052 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=2052 "LegalCopyright" "AGPL-3.0-or-later"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_ABORTWARNING
!define MUI_COMPONENTSPAGE_SMALLDESC
!define MUI_WELCOMEPAGE_TITLE "安装 Fury 网页环境"
!define MUI_WELCOMEPAGE_TEXT "Fury 网页环境在 Docker 里运行彼此隔离的浏览器环境，用本机浏览器里的控制台管理。$\r$\n$\r$\n本程序安装控制台，并在需要时安装 Docker Desktop。第一次打开控制台时会自动下载运行环境所需的镜像（约 3 GB）。"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\fury-web.exe"
!define MUI_FINISHPAGE_RUN_TEXT "现在打开控制台"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

; System32 as a 64-bit program sees it: this installer is 32-bit, and
; Windows shows a 32-bit program SysWOW64 instead, which has no wsl.exe and
; whose PowerShell cannot read a 64-bit process's path.
Var Sys

!macro StopOurAgent un
Function ${un}StopOurAgent
  ; Only the agent in this directory: the Fury desktop app has its own
  ; fury-agent.exe, which must keep running.
  nsExec::Exec `"$Sys\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -Command "Get-Process fury-agent -ErrorAction SilentlyContinue | Where-Object { $$_.Path -like '$INSTDIR\*' } | Stop-Process -Force"`
  Pop $0
  ; Stop-Process returns before Windows lets go of the file.
  Sleep 1000
FunctionEnd
!macroend
!insertmacro StopOurAgent ""
!insertmacro StopOurAgent "un."

!macro SetSys
  ${If} ${IsWow64}
    StrCpy $Sys "$WINDIR\Sysnative"
  ${Else}
    StrCpy $Sys "$SYSDIR"
  ${EndIf}
!macroend

Function un.onInit
  !insertmacro SetSys
FunctionEnd

; $0 = 1 when Docker Desktop is installed, per user or for all users.
Function DockerInstalled
  StrCpy $0 0
  ${If} ${FileExists} "$LOCALAPPDATA\Programs\DockerDesktop\Docker Desktop.exe"
    StrCpy $0 1
  ${EndIf}
  ${If} ${FileExists} "$PROGRAMFILES64\Docker\Docker\Docker Desktop.exe"
    StrCpy $0 1
  ${EndIf}
FunctionEnd

Section "Fury 网页环境控制台（必需）" SecCore
  SectionIn RO
  SetOutPath "$INSTDIR"
  Call StopOurAgent
  File "/oname=fury-agent.exe" "${AGENT}"
  File "/oname=fury-web.exe" "${LAUNCHER}"
  File "/oname=fury.ico" "${ICON}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "$SMPROGRAMS\Fury Web"
  CreateShortcut "$SMPROGRAMS\Fury Web\Fury Web.lnk" "$INSTDIR\fury-web.exe" "" "$INSTDIR\fury.ico"
  CreateShortcut "$SMPROGRAMS\Fury Web\卸载 Fury Web.lnk" "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "${UNINSTKEY}" "DisplayName" "${APPNAME}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTKEY}" "Publisher" "Fury"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayIcon" "$INSTDIR\fury.ico"
  WriteRegStr HKCU "${UNINSTKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoRepair" 1
SectionEnd

Section "桌面图标" SecDesktop
  CreateShortcut "$DESKTOP\Fury Web.lnk" "$INSTDIR\fury-web.exe" "" "$INSTDIR\fury.ico"
SectionEnd

Section "登录 Windows 时启动控制台" SecAutostart
  WriteRegStr HKCU "${RUNKEY}" "FuryWeb" '"$INSTDIR\fury-web.exe" --background'
SectionEnd

Section "Docker Desktop（没有时下载安装）" SecDocker
  Call DockerInstalled
  ${If} $0 == 1
    DetailPrint "Docker Desktop 已安装"
    Return
  ${EndIf}

  MessageBox MB_OKCANCEL|MB_ICONINFORMATION "将从 Docker 官网下载并安装 Docker Desktop（约 600 MB）。$\r$\n$\r$\n安装即表示同意 Docker 订阅服务协议：个人、教育、非商业用途，以及员工少于 250 人且年收入低于 1000 万美元的公司可以免费使用，其他公司需要购买 Docker 付费订阅。" /SD IDOK IDOK docker_go
  DetailPrint "跳过 Docker Desktop"
  Return
  docker_go:

  ; Docker Desktop runs its Linux containers in WSL 2. A machine without it
  ; gets Docker installed and then a Docker that will not start.
  nsExec::Exec `"$Sys\wsl.exe" --version`
  Pop $1
  ${If} $1 != 0
    MessageBox MB_YESNO|MB_ICONQUESTION "Docker Desktop 需要 WSL 2，这台电脑还没有。$\r$\n$\r$\n现在安装吗？会弹出管理员授权窗口，装完需要重启电脑。" /SD IDYES IDNO wsl_skip
    DetailPrint "正在安装 WSL 2..."
    ExecShellWait "runas" "$Sys\wsl.exe" "--install --no-distribution" SW_SHOWNORMAL
    SetRebootFlag true
    wsl_skip:
  ${EndIf}

  StrCpy $2 "$TEMP\DockerDesktopInstaller.exe"
  DetailPrint "正在下载 Docker Desktop（约 600 MB，窗口里显示进度）..."
  ExecWait `"$Sys\curl.exe" -L --fail --retry 3 -# -o "$2" "${DOCKER_URL}"` $1
  ${If} $1 != 0
    DetailPrint "curl 下载失败（$1），改用 PowerShell..."
    ExecWait `"$Sys\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -Command "$$ProgressPreference='SilentlyContinue'; Invoke-WebRequest -UseBasicParsing -Uri '${DOCKER_URL}' -OutFile '$2'"` $1
  ${EndIf}
  ${If} $1 != 0
  ${OrIfNot} ${FileExists} "$2"
    MessageBox MB_ICONEXCLAMATION "下载 Docker Desktop 失败。$\r$\n$\r$\n可以稍后从 https://www.docker.com/products/docker-desktop/ 手动安装，控制台页面也会提示。" /SD IDOK
    Return
  ${EndIf}

  DetailPrint "正在安装 Docker Desktop（几分钟）..."
  ExecWait `"$2" install --quiet --accept-license --user` $1
  Delete "$2"
  ${If} $1 == 3010
    SetRebootFlag true
  ${ElseIf} $1 != 0
    MessageBox MB_ICONEXCLAMATION "Docker Desktop 没有装好（返回码 $1）。$\r$\n$\r$\n可以稍后从 https://www.docker.com/products/docker-desktop/ 手动安装。" /SD IDOK
  ${Else}
    DetailPrint "Docker Desktop 安装完成"
  ${EndIf}
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} "控制台程序和开始菜单入口。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "在桌面放一个打开控制台的图标。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecAutostart} "登录后在后台启动控制台，不打开页面。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDocker} "环境运行在 Docker 里。已安装时不会重复安装。注意 Docker Desktop 的商业使用条款。"
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; After the sections: it refers to them by index.
Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "Fury 网页环境需要 64 位 Windows 10 或 11。"
    Abort
  ${EndIf}
  !insertmacro SetSys
  Call DockerInstalled
  ${If} $0 == 1
    ; Already there: the section stays in the list, unticked, so nothing is
    ; downloaded for it.
    SectionSetFlags ${SecDocker} 0
  ${EndIf}
  ; For a silent install (/S) by IT that deploys Docker Desktop itself.
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/NODOCKER" $R1
  ${IfNot} ${Errors}
    SectionSetFlags ${SecDocker} 0
  ${EndIf}
FunctionEnd

Section "Uninstall"
  Call un.StopOurAgent
  DeleteRegValue HKCU "${RUNKEY}" "FuryWeb"
  Delete "$DESKTOP\Fury Web.lnk"
  RMDir /r "$SMPROGRAMS\Fury Web"
  Delete "$INSTDIR\fury-agent.exe"
  Delete "$INSTDIR\fury-web.exe"
  Delete "$INSTDIR\fury.ico"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${UNINSTKEY}"
  MessageBox MB_ICONINFORMATION "已卸载 Fury Web。$\r$\n$\r$\n环境数据保留在 $APPDATA\Fury\web；Docker Desktop、镜像和还在运行的环境容器也保留，需要时在 Docker Desktop 里删除。" /SD IDOK
SectionEnd
