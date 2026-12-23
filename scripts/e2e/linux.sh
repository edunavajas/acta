#!/usr/bin/env bash
# Escritorio y sonido virtuales para la prueba de principio a fin en Linux.
# Uso: dbus-run-session -- scripts/e2e/linux.sh <orden…>
set -euo pipefail
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-$(mktemp -d)}"
export XDG_SESSION_TYPE=x11 DISPLAY=:99
chmod 700 "$XDG_RUNTIME_DIR"
PIDS=()
trap 'kill "${PIDS[@]}" 2>/dev/null || true' EXIT
start() { "$@" >>/tmp/escritorio.log 2>&1 & PIDS+=($!); }

start Xvfb :99 -screen 0 1440x900x24
sleep 1
start openbox
start pipewire
sleep 1
start wireplumber
start pipewire-pulse
for _ in $(seq 30); do pactl info >/dev/null 2>&1 && break; sleep 0.5; done

# Altavoces: salida nula. Micrófono: lo que suena en `micro`, como una entrada.
pactl load-module module-null-sink sink_name=altavoces sink_properties=device.description=Altavoces
pactl load-module module-null-sink sink_name=micro sink_properties=device.description=Micro
pactl load-module module-remap-source master=micro.monitor source_name=microfono source_properties=device.description=Microfono
pactl set-default-sink altavoces
pactl set-default-source microfono
pactl list short sources
"$@"
