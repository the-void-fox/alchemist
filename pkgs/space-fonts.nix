# Space Grotesk и Space Mono — шрифты оболочки (тема Mercurius). В nixpkgs
# их нет по отдельности, а google-fonts тянет весь репозиторий Google Fonts
# ради двух файлов. Берём два шрифта с закреплённого коммита.
{
  lib,
  stdenvNoCC,
  fetchurl,
}:

let
  rev = "99c71a05dd6b9e1224bd42d3ecef52ad91f72f65";
  file =
    path: name: hash:
    fetchurl {
      url = "https://raw.githubusercontent.com/google/fonts/${rev}/ofl/${path}";
      inherit name hash;
    };
  fonts = [
    # Переменный по насыщенности: от 300 до 700 — один файл.
    (file "spacegrotesk/SpaceGrotesk%5Bwght%5D.ttf" "SpaceGrotesk.ttf"
      "sha256-rK1t4fyTQ29cDx9BN3Ue8E8a6jBj5wNlNZcP/PvXn3I="
    )
    (file "spacemono/SpaceMono-Regular.ttf" "SpaceMono-Regular.ttf"
      "sha256-lYN+GCuu6tqDNo93SNsoNX8KG3XGuE/3Blte35M8jhg="
    )
    (file "spacemono/SpaceMono-Bold.ttf" "SpaceMono-Bold.ttf"
      "sha256-QF5z1Br7flkG784gajJq9clW844lXzVCHCYOhh5ZnFk="
    )
    (file "spacemono/SpaceMono-Italic.ttf" "SpaceMono-Italic.ttf"
      "sha256-7KJkyGkKkf6DfRmmut8tiJYWEMTIqvyxllJhkqnyWMU="
    )
    (file "spacemono/SpaceMono-BoldItalic.ttf" "SpaceMono-BoldItalic.ttf"
      "sha256-zcyV7d7jEoealyhJTllfWRyxWfPydtebxYZz3sflcTg="
    )
  ];
  license = file "spacegrotesk/OFL.txt" "OFL.txt" "sha256-VkzlZcNxxeW78oYAZWWnyapVqfVufKWNVuBdZJ3WGnI=";
in
stdenvNoCC.mkDerivation {
  pname = "space-fonts";
  version = "0-unstable-2026-12-15";
  dontUnpack = true;
  installPhase = ''
    runHook preInstall
    ${lib.concatMapStrings (f: ''
      install -Dm644 ${f} $out/share/fonts/truetype/${f.name}
    '') fonts}
    install -Dm644 ${license} $out/share/licenses/space-fonts/OFL.txt
    runHook postInstall
  '';

  meta = {
    description = "Space Grotesk и Space Mono — шрифты Florian Karsten и Colophon";
    license = lib.licenses.ofl;
    platforms = lib.platforms.all;
  };
}
