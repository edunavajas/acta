# Publicar una release de acta

acta se publica en una GitHub Release: un `.zip` con `acta.app`, **con firma propia (certificado autofirmado) y sin notarizar**, y un instalador de Windows **sin firmar**. Un cask de Homebrew en un tap propio apunta al zip. Todo lo hace `.github/workflows/release.yml` al empujar un tag.

## Una sola vez, antes de la primera release

1. **Licencia.** Hecho: GPL-3.0-or-later (`LICENSE`, `Cargo.toml` y `package.json`).
2. **Repo público.** Quien instale por Homebrew descarga el zip sin autenticarse, así que las releases tienen que ser públicas.

3. **Certificado de firma.** Hecho: los secretos `ACTA_SIGN_P12_BASE64` y `ACTA_SIGN_P12_PASSWORD` del repo (ver [Firma](#firma)).

No hace falta crear un repo aparte para Homebrew: este mismo repo es el tap (el cask vive en `Casks/acta.rb`). Ver más abajo.

## Publicar

1. Sube la versión en **tres** sitios (tienen que coincidir): `apps/desktop/src-tauri/tauri.conf.json`, `apps/desktop/package.json` y `version` en `Cargo.toml`. `Cargo.lock` también cambia: los crates `acta-*` llevan la misma versión.
2. Commit, y:

   ```bash
   git tag vX.Y.Z
   git push origin vX.Y.Z
   ```

3. El workflow crea primero el instalador en un runner Windows de GitHub (`scripts/package-windows.sh`, ver [Windows](#windows)). Si falla, no se publica nada. Después, en un runner macOS:
   - falla si faltan los secretos de firma;
   - comprueba que el tag coincide con la versión de `tauri.conf.json`;
   - pasa `scripts/guards.sh`;
   - compila el sidecar Swift y empaqueta con `tauri build --bundles app --no-sign`;
   - aborta si el bundle no trae el sidecar o trae `_CodeSignature`;
   - firma el bundle con el certificado de acta en un llavero temporal, que borra siempre;
   - verifica la firma y el requisito, crea `acta-X.Y.Z-macos-arm64.zip` y su `.sha256`, y repite la verificación sobre el zip descomprimido;
   - genera el cask (`packaging/homebrew/render-cask.sh`);
   - publica la release con el zip, el instalador de Windows, sus hashes y `acta.rb`;
   - hace commit del cask en `Casks/acta.rb` de `main` (con el `GITHUB_TOKEN` del workflow; si `main` tiene protección de rama que bloquea al bot, este paso falla y el cask se copia a mano desde la release).

**Ensayo sin publicar:** Actions › *release* › *Run workflow*. Compila, firma y sube el zip como artefacto, pero no crea la release.

## Firma

macOS guarda cada permiso junto al requisito de firma de la app. Sin firma propia, ese requisito es el cdhash, que cambia en cada versión: para macOS cada una era otra app. Desde la 0.1.5 todas las releases cumplen el mismo:

```text
designated => identifier "com.edunavajas.acta" and certificate leaf = H"9bdc6052a2c586867fb49493373f11ab1e62b4e2"
```

El sidecar `acta-mac` lleva su propio identificador, `com.edunavajas.acta.sidecar`, y el mismo certificado.

- **Certificado:** «acta Self-Signed», autofirmado, RSA de 3072 bits, caduca en diciembre de 2046. La huella SHA-1 es pública y está en `release.yml` (`ACTA_SIGN_SHA1`).
- **Clave privada:** solo en los secretos `ACTA_SIGN_P12_BASE64` y `ACTA_SIGN_P12_PASSWORD`, y en la copia que guarda el mantenedor. Nunca en el repo.
- **No lo regeneres.** Con otro certificado cambia el requisito, y todo el mundo tendría que volver a dar los permisos. Lo mismo pasa si se pierde la clave o si cambia el bundle id.
- **Solo firma `release.yml`.** `scripts/guards.sh` prohíbe firmar desde los scripts y el código, y `ci.yml` no recibe los secretos.
- Sin hardened runtime: solo aporta con notarización, y obligaría a declarar entitlements para el micrófono.

Para comprobar una copia: `codesign --verify --strict acta.app` y `codesign -d -r- acta.app`.

## Windows

`scripts/package-windows.sh` compila el sidecar y crea `acta_X.Y.Z_x64-setup.exe` (NSIS, por usuario, en inglés o español según el sistema). Lo usan `ci.yml`, que además lo instala y lo prueba, y `release.yml`.

- **Bibliotecas de Visual C++.** Van junto a acta. Un Windows recién instalado no las trae y sin ellas acta ni se abre. Los runners de GitHub sí las tienen: por eso el script comprueba qué pide cada ejecutable y falla si falta alguna en el instalador.
- **Sin firma.** Windows avisa con SmartScreen la primera vez (el README explica cómo seguir). Evitarlo exige un certificado de pago.
- **Antes de publicar cambios del instalador o del arranque**, pruébalo en un Windows limpio, no solo en CI.

## Cómo instalan y actualizan los usuarios

```bash
brew tap <usuario>/acta https://github.com/<usuario>/acta     # una sola vez
brew install --cask <usuario>/acta/acta
brew update && brew upgrade --cask acta                        # cuando haya versión nueva
```

La URL es necesaria porque Homebrew, sin ella, buscaría un repo llamado `homebrew-acta`. Según su [documentación](https://docs.brew.sh/How-to-Create-and-Maintain-a-Tap), ese prefijo es una recomendación para poder usar el `brew tap` corto, no un requisito.

`brew upgrade` solo ve versiones nuevas si el cask cambia: por eso el workflow lo actualiza en cada release.

**Inconvenientes de usar el repo principal como tap:**
- el comando de instalación es más largo (lleva la URL);
- `brew tap` clona el repo entero (código, capturas, historial) y cada `brew update` lo actualiza; un repo aparte `homebrew-acta` solo tendría el cask;
- el bot hace commits en `main`.

Si molesta, se pasa a un repo `homebrew-acta`: el comando queda en `brew install --cask <usuario>/acta/acta` sin tap previo, pero el workflow necesita un token con permiso sobre ese repo (secreto del repo principal) para subir el cask.

## Gatekeeper (el peaje de no notarizar)

Un zip descargado de internet lleva cuarentena y macOS bloquea la primera apertura: la firma propia no lo evita, porque no es de Apple ni está notarizada. El usuario tiene que hacer una vez: Ajustes del Sistema › Privacidad y seguridad › **Abrir igualmente** (o `xattr -dr com.apple.quarantine /Applications/acta.app`). El cask lo explica en sus `caveats`.

Decisión pendiente: el cask **no** quita la cuarentena solo. Se podría hacer con un `postflight`, pero implica saltarse Gatekeeper en nombre del usuario. Además, Homebrew ha retirado el soporte oficial de `--no-quarantine`, y no he comprobado que un `postflight` siga funcionando.

Los permisos (micrófono, audio del sistema, accesibilidad, grabación de pantalla) se conservan entre releases firmadas. Al pasar de la 0.1.4 o anterior hay que darlos una última vez (pasos en el README, «Después de actualizar: permisos»).

## Por qué no en homebrew/cask oficial

La documentación de Homebrew exige que la app no obligue a saltarse Gatekeeper, y varios informes indican que los casks sin firmar ni notarizar se están deshabilitando. No lo he podido confirmar en la documentación oficial. Entrar en el repositorio oficial requeriría firmar con un certificado de Apple Developer y notarizar. Con un tap propio no hace falta.

## Por qué se compila en GitHub y no en servidores propios

El sidecar usa Core Audio, ScreenCaptureKit y Accessibility, y el bundle necesita el SDK de macOS: solo se puede compilar en macOS. Un servidor Linux no sirve. Se usa el runner `macos-26` (Apple Silicon, Xcode 26) de GitHub: el mismo Swift que en local. Con `macos-15` (Xcode 16.4, Swift 6.1) el sidecar no compila por la concurrencia estricta.

**Coste:** según la política de GitHub, los runners estándar son gratuitos en repos públicos; en privados los minutos de macOS cuentan por diez. Una compilación completa tarda decenas de minutos, así que conviene comprobarlo en tu plan antes de lanzar muchas en un repo privado. Por eso `ci.yml` solo corre en pull requests y a mano.

## Actualizaciones dentro de la app (no implementado)

El plugin [`tauri-plugin-updater`](https://v2.tauri.app/plugin/updater/) permitiría actualizar sin Homebrew. Requiere:

- un par de claves propio (`tauri signer generate`), con la clave pública en `tauri.conf.json` y la privada como secreto del repo. **Si se pierde la privada, no se podrá actualizar a quien ya tenga la app**;
- subir `.app.tar.gz`, su `.sig` y un `latest.json` a cada release.

La firma del updater es independiente de la de Apple. No he encontrado confirmación de que funcione con una app sin notarizar: habría que probarlo antes de depender de ello. Y si se activa, el cask debería declarar `auto_updates true`.

## Pendiente de comprobar en la primera ejecución real

Los workflows pasan `actionlint`, pero **no se han ejecutado todavía**. Puede fallar:

- el sidecar con el Xcode del runner (`Package.swift` pide `swift-tools-version: 6.0`);
- `cargo test --workspace` en un runner sin dispositivos de audio;
- que la app descomprimida desde el zip abra en Apple Silicon.
