cask "acta" do
  version "0.1.5"
  sha256 "892b5a7aa29378b10d6e40ac1320fbb1796d0d4d971e501921049e63fde1ccac"

  url "https://github.com/edunavajas/acta/releases/download/v#{version}/acta-#{version}-macos-arm64.zip"
  name "acta"
  desc "Grabador de reuniones local: transcribe en tu Mac y redacta el acta"
  homepage "https://github.com/edunavajas/acta"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on arch: :arm64
  depends_on macos: ">= :sonoma"

  app "acta.app"

  zap trash: [
    "~/Library/Application Support/acta",
    "~/Library/Caches/com.edunavajas.acta",
    "~/Library/Preferences/com.edunavajas.acta.plist",
    "~/Library/WebKit/com.edunavajas.acta",
  ]

  caveats <<~EOS
    acta lleva firma propia, pero no está notarizada por Apple: macOS la bloqueará la primera vez.
    Para abrirla: Ajustes del Sistema › Privacidad y seguridad › "Abrir igualmente".
    Alternativa en terminal:
      xattr -dr com.apple.quarantine "#{appdir}/acta.app"

    Si vienes de la 0.1.4 o anterior, hay que dar los permisos una última vez: quita acta con «−» en
    Accesibilidad y en Grabación de pantalla, concédelos en acta › Ajustes › Permisos y reinicia acta.
  EOS
end
