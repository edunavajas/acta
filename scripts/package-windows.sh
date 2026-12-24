#!/usr/bin/env bash
# Crea el instalador de Windows (NSIS, sin firma). Se ejecuta en Windows, con Git Bash y Visual Studio.
# Lo usan ci.yml y release.yml.
set -euo pipefail
cd "$(dirname "$0")/.."
TAURI=apps/desktop/src-tauri

cargo build --locked --release -p acta-win
mkdir -p "$TAURI/binaries"
cp target/release/acta-win.exe "$TAURI/binaries/acta-win-x86_64-pc-windows-msvc.exe"

# Las bibliotecas de Visual C++ van junto a acta: un Windows recién instalado no las
# trae y sin ellas acta ni se abre. Los equipos de GitHub sí, así que aquí no se nota.
VS="$(cygpath -u "$("/c/Program Files (x86)/Microsoft Visual Studio/Installer/vswhere.exe" -latest -products '*' -property installationPath)")"
CRT="$(printf '%s\n' "$VS"/VC/Redist/MSVC/*/x64/Microsoft.VC*.CRT | sort -V | tail -n 1)"
mkdir -p "$TAURI/windows-crt"
cp "$CRT"/{msvcp140,msvcp140_1,vcruntime140,vcruntime140_1}.dll "$TAURI/windows-crt/"

# onnxruntime (búsqueda por significado) usa la CRT dinámica, al revés que el sidecar.
(
  cd apps/desktop
  pnpm install --frozen-lockfile
  RUSTFLAGS="-C target-feature=-crt-static" pnpm exec tauri build --bundles nsis --no-sign \
    --features local-embeddings --config src-tauri/tauri.bundle.windows.conf.json
)

# Si una dependencia nueva pide otra biblioteca de Visual C++, se sabe aquí y no en el equipo de alguien.
DUMPBIN="$(printf '%s\n' "$VS"/VC/Tools/MSVC/*/bin/Hostx64/x64/dumpbin.exe | sort -V | tail -n 1)"
missing=0
for exe in target/release/acta-desktop.exe target/release/acta-win.exe; do
  imports="$("$DUMPBIN" -nologo -dependents "$exe" | tr -d '\r' | tr '[:upper:]' '[:lower:]')"
  for dll in $(grep -oE '(msvcp|vcruntime|concrt|vcomp|vccorlib|mfc)[a-z0-9_]*\.dll' <<<"$imports" | sort -u); do
    if [[ -f "$TAURI/windows-crt/$dll" ]]; then
      echo "✓ $exe usa $dll y va en el instalador"
    else
      echo "::error::$exe necesita $dll y no va en el instalador (scripts/package-windows.sh y tauri.bundle.windows.conf.json)"
      missing=1
    fi
  done
done
exit "$missing"
