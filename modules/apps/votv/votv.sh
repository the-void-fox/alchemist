# votv — Voices of the Void. PROTON, DESYNC, YEETPATCH_URL и YEETPATCH_SHA256
# приходят из ./default.nix. Игра: ~/Games/VotV, другое место — VOTV_HOME.

root=${VOTV_HOME:-$HOME/Games/VotV}
game=$root/game
exe=$game/WindowsNoEditor/VotV.exe
prefix=$root/prefix
saves=$prefix/drive_c/users/steamuser/AppData/Local/VotV/Saved
yeet_dir=${XDG_DATA_HOME:-$HOME/.local/share}/yeetpatch

usage() {
  cat <<EOF

  votv              запустить игру
  votv update       обновить установленную версию до последней
  votv install      поставить любую версию из каталога
  votv yeetpatch    скачать и проверить закреплённый YeetPatch
  votv icon         достать значок ярлыка из VotV.exe
  votv help         эта справка

  Игра:        $game
  Сохранения:  $saves

EOF
}

fail() {
  echo "votv: $*" >&2
  exit 1
}

verify_archive() {
  local archive=$1 hash=${YEETPATCH_SHA256,,}
  [[ -f $archive ]] || fail "Нет архива YeetPatch в кэше."
  printf '%s  %s\n' "$hash" "$archive" | sha256sum -c - >/dev/null \
    || fail "SHA-256 YeetPatch не совпал; архив не распакован."
}

script_member() {
  python3 - "$1" <<'PY'
import posixpath
import sys
import tarfile

try:
    with tarfile.open(sys.argv[1]) as archive:
        seen = set()
        scripts = []
        for item in archive.getmembers():
            name = item.name
            path = posixpath.normpath(name)
            if name.startswith("/") or ".." in name.split("/") or path.startswith("../"):
                raise ValueError("небезопасный путь в архиве")
            if path in seen and path != ".":
                raise ValueError("повторяющийся путь в архиве")
            seen.add(path)
            if item.issym() or item.islnk() or not (item.isfile() or item.isdir()):
                raise ValueError("архив содержит ссылки или специальные файлы")
            if path in (".votv-archive.tar", ".YeetPatch-votv.sh", "desync"):
                raise ValueError("зарезервированное имя в архиве: " + path)
            if path == "YeetPatch.sh" and item.isfile():
                scripts.append(name)
        if len(scripts) != 1:
            raise ValueError("в архиве должен быть ровно один YeetPatch.sh")
        print(scripts[0])
except (OSError, ValueError, tarfile.TarError) as error:
    print(f"YeetPatch: {error}", file=sys.stderr)
    sys.exit(1)
PY
}

fetch_yeetpatch() (
  [[ -n ${YEETPATCH_SHA256:-} ]] || fail "Задай custom.apps.votv.yeetpatchHash (SHA-256); непроверенный скрипт не запускается."
  [[ $YEETPATCH_SHA256 =~ ^[0-9a-fA-F]{64}$ ]] || fail "Неверный SHA-256 YeetPatch."
  local hash cache tmp stage="" old="" member
  hash=${YEETPATCH_SHA256,,}
  cache=$yeet_dir/$hash
  if [[ ${1:-} != --refresh && -f $cache/YeetPatch.sh && -f $cache/.votv-archive.tar ]]; then
    verify_archive "$cache/.votv-archive.tar"
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    member=$(script_member "$cache/.votv-archive.tar")
    tar -xOf "$cache/.votv-archive.tar" "$member" >"$tmp/script"
    cmp -s "$tmp/script" "$cache/YeetPatch.sh" || fail "Кэш YeetPatch повреждён; выполни votv yeetpatch для повторной загрузки."
    return 0
  fi
  echo "Скачиваю и проверяю YeetPatch: $YEETPATCH_URL"
  mkdir -p "$yeet_dir"
  tmp=$(mktemp -d "$yeet_dir/.download.XXXXXX")
  trap 'rm -rf "$tmp"; if [[ -n ${stage:-} ]]; then rm -rf "$stage"; fi' EXIT
  curl -fsSL "$YEETPATCH_URL" -o "$tmp/archive.tar"
  verify_archive "$tmp/archive.tar"
  member=$(script_member "$tmp/archive.tar")
  stage=$(mktemp -d "$yeet_dir/.cache-$hash.XXXXXX")
  tar -xf "$tmp/archive.tar" -C "$stage" --no-same-owner --no-same-permissions
  [[ -f $stage/YeetPatch.sh ]] || fail "В проверенном архиве нет YeetPatch.sh."
  mv "$tmp/archive.tar" "$stage/.votv-archive.tar"
  if [[ -L $cache ]]; then old=$(readlink "$cache"); fi
  if [[ -e $cache && ! -L $cache ]]; then mv "$cache" "$tmp/old-cache"; fi
  ln -s "${stage##*/}" "$tmp/link"
  mv -Tf "$tmp/link" "$cache"
  stage=""
  if [[ $old == .cache-$hash.* && -d $yeet_dir/$old ]]; then rm -rf "${yeet_dir:?}/$old"; fi
)

# YeetPatch берёт папки только из строк в начале своего текста. Запускается
# копия с вписанными путями; оригинал остаётся как есть.
yeetpatch() {
  [[ -n ${YEETPATCH_SHA256:-} ]] || fail "Задай custom.apps.votv.yeetpatchHash (SHA-256); непроверенный скрипт не запускается."
  local hash cache script line game_q saves_q
  hash=${YEETPATCH_SHA256,,}
  cache=$yeet_dir/$hash
  fetch_yeetpatch
  ln -sfnT "$DESYNC" "$cache/desync"
  script=$cache/.YeetPatch-votv.sh
  printf -v game_q '%q' "$game"
  printf -v saves_q '%q' "$saves"
  while IFS= read -r line || [[ -n $line ]]; do
    case $line in
      'INSTALL_DIR=""') printf 'INSTALL_DIR=%s\n' "$game_q" ;;
      'SAVEGAME_DIR=""') printf 'SAVEGAME_DIR=%s\n' "$saves_q" ;;
      *) printf '%s\n' "$line" ;;
    esac
  done < "$cache/YeetPatch.sh" > "$script"
  if ! grep -q '^INSTALL_DIR=' "$script" || ! grep -q '^SAVEGAME_DIR=' "$script"; then
    fail "Новый YeetPatch задаёт папки иначе — votv надо поправить."
  fi
  bash "$script" "$@"
}

icon() {
  [[ -f $exe ]] || return 0
  local dir=${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/64x64/apps tmp
  tmp=$(mktemp -d)
  if wrestool -x -t 14 "$exe" >"$tmp/votv.ico" 2>/dev/null &&
    icotool -x -w 64 "$tmp/votv.ico" -o "$tmp/votv.png" 2>/dev/null; then
    mkdir -p "$dir"
    mv "$tmp/votv.png" "$dir/votv.png"
  fi
  rm -rf "$tmp"
}

play() {
  [[ -f $exe ]] || fail "Игры нет в $game. Поставить: votv install"
  icon
  WINEPREFIX=$prefix GAMEID=umu-default PROTONPATH=$PROTON exec umu-run "$exe" "$@"
}

case ${1:-play} in
  play) shift || true; play "$@" ;;
  update)
    shift
    pause=false
    if [[ ${1:-} == --pause ]]; then pause=true; shift; fi
    status=0
    yeetpatch update "$exe" || status=$?
    icon
    if $pause; then read -rp "Enter — закрыть окно " _ || true; fi
    exit "$status"
    ;;
  install) shift; yeetpatch install "$@"; icon ;;
  yeetpatch) fetch_yeetpatch --refresh ;;
  icon) icon ;;
  help | -h | --help) usage ;;
  *) usage; exit 1 ;;
esac
