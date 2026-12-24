; Al actualizar, el instalador propone desinstalar antes la versión que hay, y eso
; borra «Abrir acta al iniciar sesión». Se apunta al empezar y se repone al acabar.
Var ActaAlIniciar

!define MUI_CUSTOMFUNCTION_GUIINIT ActaApuntaInicio
Function ActaApuntaInicio
  ReadRegStr $ActaAlIniciar HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "acta"
FunctionEnd

!macro NSIS_HOOK_POSTINSTALL
  StrCmp $ActaAlIniciar "" acta_inicio_apagado
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "acta" "$ActaAlIniciar"
  acta_inicio_apagado:
!macroend
