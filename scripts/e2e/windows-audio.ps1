# Tarjetas de sonido virtuales para la prueba de principio a fin en Windows:
# Scream como altavoces y VB-CABLE como micrófono.
$ErrorActionPreference = "Stop"
$work = Join-Path $env:RUNNER_TEMP "sonido"
New-Item -ItemType Directory -Force $work | Out-Null
Set-Service Audiosrv -StartupType Automatic
Start-Service AudioEndpointBuilder, Audiosrv

function Trust($file) {
  $cert = (Get-AuthenticodeSignature $file).SignerCertificate
  if (-not $cert) { Write-Host "sin firma: $file"; return }
  Write-Host "$file firmado por $($cert.Subject), hasta $($cert.NotAfter)"
  $store = [System.Security.Cryptography.X509Certificates.X509Store]::new("TrustedPublisher", "LocalMachine")
  $store.Open("ReadWrite"); $store.Add($cert); $store.Close()
}

Invoke-WebRequest "https://github.com/duncanthrax/scream/releases/download/4.0/Scream4.0.zip" -OutFile "$work\scream.zip"
Expand-Archive "$work\scream.zip" "$work\scream" -Force
$inf = Get-ChildItem "$work\scream" -Recurse -Filter Scream.inf | Where-Object FullName -Match "x64" | Select-Object -First 1
$devcon = Get-ChildItem "$work\scream" -Recurse -Filter "devcon-x64.exe" | Select-Object -First 1
Get-ChildItem $inf.DirectoryName -Include *.cat, *.sys -Recurse | ForEach-Object { Trust $_.FullName }
& $devcon.FullName install $inf.FullName "*Scream"
Write-Host "Scream: $LASTEXITCODE"

Invoke-WebRequest "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack45.zip" -OutFile "$work\cable.zip"
Expand-Archive "$work\cable.zip" "$work\cable" -Force
Get-ChildItem "$work\cable" -Include *.cat, *.sys -Recurse | ForEach-Object { Trust $_.FullName }
Start-Process "$work\cable\VBCABLE_Setup_x64.exe" -ArgumentList "-i", "-h" -Wait
Start-Sleep 5

Install-Module AudioDeviceCmdlets -Force -Scope CurrentUser
Get-AudioDevice -List | Format-Table Index, Default, Type, Name
$speakers = Get-AudioDevice -List | Where-Object { $_.Type -eq "Playback" -and $_.Name -match "Scream" } | Select-Object -First 1
$mic = Get-AudioDevice -List | Where-Object { $_.Type -eq "Recording" -and $_.Name -match "CABLE Output" } | Select-Object -First 1
if (-not $speakers -or -not $mic) { throw "faltan las tarjetas virtuales (altavoces: $speakers; micrófono: $mic)" }
Set-AudioDevice -ID $speakers.ID | Out-Null
Set-AudioDevice -ID $mic.ID | Out-Null
Set-AudioDevice -PlaybackVolume 100
Set-AudioDevice -RecordingVolume 100
Get-AudioDevice -List | Format-Table Index, Default, Type, Name
