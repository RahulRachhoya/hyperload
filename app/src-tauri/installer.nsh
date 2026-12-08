; Connect HyperLoad to the browsers at install time, and disconnect on uninstall.
!macro NSIS_HOOK_POSTINSTALL
  nsExec::Exec '"$INSTDIR\HyperLoad.exe" --register'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::Exec '"$INSTDIR\HyperLoad.exe" --unregister'
!macroend
