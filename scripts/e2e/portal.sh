#!/usr/bin/env bash
# Portal y PipeWire de verdad con un escritorio de mentira detrás (portal.py),
# que contesta «sí, comparte» y emite una pantalla verde. sway, GNOME y KDE no
# sirven en un runner: piden tarjeta gráfica o a alguien que pulse «Compartir».
# Uso: dbus-run-session -- scripts/e2e/portal.sh <orden…>
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
XDG_RUNTIME_DIR="$(mktemp -d)"
XDG_CONFIG_HOME="$(mktemp -d)"
XDG_DATA_HOME="$(mktemp -d)"
ACTA_DATA_DIR="$(mktemp -d)"
XDG_DESKTOP_PORTAL_DIR="$(mktemp -d)"
export XDG_RUNTIME_DIR XDG_CONFIG_HOME XDG_DATA_HOME ACTA_DATA_DIR XDG_DESKTOP_PORTAL_DIR
export XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=prueba
mkdir -p "$XDG_CONFIG_HOME/xdg-desktop-portal"
printf '[preferred]\ndefault=prueba\n' > "$XDG_CONFIG_HOME/xdg-desktop-portal/portals.conf"
printf '[portal]\nDBusName=org.freedesktop.impl.portal.desktop.prueba\nInterfaces=org.freedesktop.impl.portal.ScreenCast;\nUseIn=prueba\n' \
  > "$XDG_DESKTOP_PORTAL_DIR/prueba.portal"
cp "$XDG_DESKTOP_PORTAL_DIR/prueba.portal" "$XDG_CONFIG_HOME/xdg-desktop-portal/"
PIDS=()
trap 'kill "${PIDS[@]}" 2>/dev/null || true' EXIT
start() { "$@" >>/tmp/portal.log 2>&1 & PIDS+=($!); }
dbus-update-activation-environment --all
start pipewire
sleep 1
start wireplumber
sleep 1
start gst-launch-1.0 videotestsrc is-live=true pattern=solid-color foreground-color=0xff00aa00 \
  ! video/x-raw,format=BGRx,width=1280,height=720,framerate=10/1 \
  ! pipewiresink mode=provide stream-properties="props,node.name=pantalla-de-prueba,media.class=Video/Source"
node=""
for _ in $(seq 40); do
  node="$(pw-dump | jq -r '.[] | select(.info.props."node.name" == "pantalla-de-prueba") | .id' | head -1)"
  [[ -n "$node" ]] && break
  sleep 0.25
done
echo "pantalla de prueba: nodo $node"
start /usr/bin/python3 "$here/portal.py" "$node"
sleep 1
start /usr/libexec/xdg-desktop-portal -v -r
sleep 2
"$@" || { pw-dump | jq -c '.[] | [.id, .type, .info.props."node.name"]'; tail -80 /tmp/portal.log; exit 1; }
