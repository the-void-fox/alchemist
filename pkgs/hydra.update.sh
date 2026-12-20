# Hydra Launcher: самый новый релиз с AppImage на GitHub → pkgs/hydra.json
# (версия, адрес, хеш). Руками хеш и имя файла больше не правятся: у каждого
# релиза в имени свой коммит сборки (Hydra-Neo-5.0.3-7b6420b-…), поэтому
# поднять одну версию нельзя — будет 404.
#
# Обычно его зовёт `update` (rebuild --update), а `update --check` — с
# --check. Руками: nix shell nixpkgs#jq -c bash pkgs/hydra.update.sh [--check]
# Нужны curl, jq и nix.
set -euo pipefail

json=$(dirname "$(readlink -f "$0")")/hydra.json
api="https://api.github.com/repos/hydralauncher/hydra/releases?per_page=20"

# «latest» у GitHub до сих пор старая ветка v4 без AppImage, поэтому —
# самый новый не черновой релиз, где есть AppImage.
release=$(curl -fsSL --retry 3 "$api" | jq -c '
  [ .[] | select((.draft or .prerelease) | not)
    | { tag: .tag_name,
        asset: ([ .assets[] | select(.name | test("^Hydra-Neo-.*-x86_64\\.AppImage$")) ][0]) }
    | select(.asset != null) ][0]')
if [[ -z $release || $release == null ]]; then
  echo "hydra: на GitHub нет релиза с AppImage" >&2
  exit 1
fi

version=$(jq -r '.tag | ltrimstr("v")' <<<"$release")
url=$(jq -r '.asset.browser_download_url' <<<"$release")
digest=$(jq -r '.asset.digest // empty' <<<"$release")
current=$(jq -r '.version' "$json")

if [[ $url == "$(jq -r '.url' "$json")" ]]; then
  echo "hydra: $current — новее нет"
  exit 0
fi
if [[ ${1:-} == --check ]]; then
  echo "hydra: есть $version (сейчас $current)"
  exit 0
fi

# Хеш GitHub отдаёт сам — качать 150 МБ ради него не нужно; Nix всё
# равно сверит файл при сборке. Нет хеша — скачать и посчитать.
if [[ $digest == sha256:* ]]; then
  hash=$(nix --extra-experimental-features nix-command hash convert \
    --hash-algo sha256 --to sri "${digest#sha256:}")
else
  hash=$(nix --extra-experimental-features nix-command store prefetch-file \
    --json "$url" | jq -r '.hash')
fi

jq -n --arg version "$version" --arg url "$url" --arg hash "$hash" \
  '{ version: $version, url: $url, hash: $hash }' >"$json.tmp"
mv "$json.tmp" "$json"
echo "hydra: $current → $version"
