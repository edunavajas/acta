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
P="$HOME/Library/Group Containers/group.com.apple.replayd/ScreenCaptureApprovals.plist"
mkdir -p "$(dirname "$P")"
for k in com.edunavajas.acta "$APP/Contents/MacOS/acta-desktop" "$APP/Contents/MacOS/acta-mac"; do
  defaults write "$P" "$k" -dict kScreenCaptureApprovalLastAlerted -date "2030-01-01 00:00:00 +0000" kScreenCaptureApprovalLastUsed -date "2030-01-01 00:00:00 +0000" kScreenCapturePrivacyHintDate -date "2030-01-01 00:00:00 +0000" kScreenCapturePrivacyHintPolicy -int 315360000 kScreenCaptureAlertableUsageCount -int 1 || true
done
sudo killall replayd 2>/dev/null
sudo killall tccd 2>/dev/null; sleep 2; echo "permisos puestos"
