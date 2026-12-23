#!/usr/bin/env bash
# Escritorio Wayland (sway sin pantalla) con su portal, para probar las capturas.
# Uso: dbus-run-session -- scripts/e2e/wayland.sh <orden…>
set -euo pipefail
XDG_RUNTIME_DIR="$(mktemp -d)"
XDG_CONFIG_HOME="$(mktemp -d)"
export XDG_RUNTIME_DIR XDG_CONFIG_HOME XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=sway
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
unset DISPLAY
mkdir -p "$XDG_CONFIG_HOME/xdg-desktop-portal" "$XDG_CONFIG_HOME/xdg-desktop-portal-wlr"
printf '[preferred]\ndefault=wlr\n' > "$XDG_CONFIG_HOME/xdg-desktop-portal/portals.conf"
# Sin nadie que elija: el portal comparte la única pantalla.
printf '[screencast]\noutput_name=HEADLESS-1\nchooser_type=none\nmax_fps=10\n' > "$XDG_CONFIG_HOME/xdg-desktop-portal-wlr/config"
printf 'output HEADLESS-1 resolution 1280x800 bg #00aa00 solid_color\n' > "$XDG_CONFIG_HOME/sway.conf"
PIDS=()
trap 'kill "${PIDS[@]}" 2>/dev/null || true' EXIT
start() { "$@" >>/tmp/wayland.log 2>&1 & PIDS+=($!); }
start pipewire
sleep 1
start wireplumber
start sway -c "$XDG_CONFIG_HOME/sway.conf"
for _ in $(seq 40); do
  WAYLAND_DISPLAY="$(cd "$XDG_RUNTIME_DIR" && find . -maxdepth 1 -name 'wayland-?' -printf '%f')"
  [[ -n "$WAYLAND_DISPLAY" ]] && break
  sleep 0.25
done
export WAYLAND_DISPLAY
dbus-update-activation-environment --all
start /usr/libexec/xdg-desktop-portal-wlr -l DEBUG
sleep 1
start /usr/libexec/xdg-desktop-portal
sleep 2
"$@" || { tail -60 /tmp/wayland.log; exit 1; }
