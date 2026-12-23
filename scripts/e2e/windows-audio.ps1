# Tarjetas de sonido virtuales para la prueba de principio a fin en Windows:
# Scream como altavoces y VB-CABLE como micrófono. Solo para runners desechables:
# instala controladores y confía en sus firmantes.
$ErrorActionPreference = "Stop"
$work = Join-Path $env:RUNNER_TEMP "sonido"
New-Item -ItemType Directory -Force $work | Out-Null

function Trust($file) {
  $cert = (Get-AuthenticodeSignature $file).SignerCertificate
  if (-not $cert) { Write-Host "sin firma: $file"; return }
  Write-Host "$(Split-Path $file -Leaf): $($cert.Subject), hasta $($cert.NotAfter)"
  $store = [System.Security.Cryptography.X509Certificates.X509Store]::new("TrustedPublisher", "LocalMachine")
  $store.Open("ReadWrite"); $store.Add($cert); $store.Close()
}

# Con límite: si Windows abre un diálogo de confianza, nadie va a contestarlo.
function Install-Driver($inf, $id) {
  Write-Host "Instalando $inf"
  $p = Start-Process $script:devcon -ArgumentList "install", "`"$inf`"", $id -PassThru -NoNewWindow
  if (-not $p.WaitForExit(90000)) { $p.Kill(); Write-Host "sin respuesta en 90 s"; return $false }
  $ok = @(Get-PnpDevice -Class MEDIA -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains $id -and $_.Status -eq "OK" })
  Write-Host "$id en marcha: $($ok.Count)"
  return $ok.Count -gt 0
}

Invoke-WebRequest "https://github.com/duncanthrax/scream/releases/download/4.0/Scream4.0.zip" -OutFile "$work\scream.zip"
Expand-Archive "$work\scream.zip" "$work\scream" -Force
Invoke-WebRequest "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip" -OutFile "$work\cable.zip"
Expand-Archive "$work\cable.zip" "$work\cable" -Force
Install-Module AudioDeviceCmdlets -Force -Scope CurrentUser
$devcon = (Get-ChildItem "$work\scream" -Recurse -Filter "devcon-x64.exe" | Select-Object -First 1).FullName

# El certificado de Scream caducó el 6-7-2023 y Windows preguntaría: se instala con la fecha de antes.
$inf = Get-ChildItem "$work\scream" -Recurse -Filter Scream.inf | Where-Object FullName -Match "x64" | Select-Object -First 1
Get-ChildItem $inf.DirectoryName -Recurse -Include *.cat, *.sys | ForEach-Object { Trust $_.FullName }
$now = Get-Date
$clock = [System.Diagnostics.Stopwatch]::StartNew()
Set-Date "2023-07-01T12:00:00" | Out-Null
try { $scream = Install-Driver $inf.FullName "*Scream" } finally { Set-Date ($now + $clock.Elapsed) | Out-Null }

if (-not (Install-Driver "$work\cable\vbMmeCable64_win10.inf" "VBAudioVACWDM")) {
  & $devcon remove VBAudioVACWDM
  Get-ChildItem "$work\cable" -Recurse -Include *.cat, *.sys | ForEach-Object { Trust $_.FullName }
  Install-Driver "$work\cable\vbMmeCable64_win7.inf" "VBAudioVACWDM" | Out-Null
}

Set-Service Audiosrv -StartupType Automatic
Restart-Service AudioEndpointBuilder -Force
Start-Service Audiosrv
# Las imágenes de GitHub niegan el micrófono a la cuenta.
$consent = "HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone"
New-Item "$consent\NonPackaged" -Force | Out-Null
Set-ItemProperty $consent Value Allow
Set-ItemProperty "$consent\NonPackaged" Value Allow
Start-Sleep 5

Get-AudioDevice -List | Format-Table Index, Default, Type, Name
$speakers = Get-AudioDevice -List | Where-Object { $_.Type -eq "Playback" -and $_.Name -match "Scream" } | Select-Object -First 1
$mic = Get-AudioDevice -List | Where-Object { $_.Type -eq "Recording" -and $_.Name -match "CABLE Output" } | Select-Object -First 1
if (-not $speakers -or -not $mic) { throw "faltan las tarjetas virtuales (Scream: $scream; altavoces: $($speakers.Name); micrófono: $($mic.Name))" }
Set-AudioDevice -ID $speakers.ID | Out-Null
Set-AudioDevice -ID $mic.ID | Out-Null
Set-AudioDevice -PlaybackVolume 100
Set-AudioDevice -RecordingVolume 100
Get-AudioDevice -List | Format-Table Index, Default, Type, Name
