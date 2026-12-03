#!/bin/bash
# SOLO para la máquina desechable de GitHub: da a acta los permisos que en un Mac de verdad da la persona.
[ "$GITHUB_ACTIONS" = true ] || { echo "solo en GitHub Actions"; exit 1; }
APP="$1"
pon() { # base servicio
  for c in "com.edunavajas.acta|0" "acta_desktop|0" "$APP/Contents/MacOS/acta-desktop|1" "$APP/Contents/MacOS/acta-mac|1"; do
    sudo sqlite3 "$1" "INSERT OR REPLACE INTO access(service,client,client_type,auth_value,auth_reason,auth_version,indirect_object_identifier,flags,last_modified) VALUES('$2','${c%|*}',${c#*|},2,3,1,'UNUSED',0,strftime('%s','now'));"
  done
}
U="$HOME/Library/Application Support/com.apple.TCC/TCC.db"; S="/Library/Application Support/com.apple.TCC/TCC.db"
for s in kTCCServiceMicrophone kTCCServiceAudioCapture; do pon "$U" $s; pon "$S" $s; done
for s in kTCCServiceScreenCapture kTCCServiceAccessibility; do pon "$S" $s; done
sudo killall tccd 2>/dev/null; sleep 2; echo "permisos puestos"
