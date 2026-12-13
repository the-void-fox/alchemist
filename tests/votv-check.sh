#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/bin" "$tmp/src" "$tmp/data" "$tmp/game"
cat > "$tmp/src/YeetPatch.sh" <<'EOF'
#!/usr/bin/env bash
INSTALL_DIR=""
SAVEGAME_DIR=""
printf '%s|%s|%s\n' "$INSTALL_DIR" "$SAVEGAME_DIR" "$*" >> "$VOTV_LOG"
EOF
# В Nix sandbox нет /usr/bin/env; подставляем путь к текущему Bash.
sed -i "1c#!$BASH" "$tmp/src/YeetPatch.sh"
chmod +x "$tmp/src/YeetPatch.sh"
tar -cf "$tmp/archive.tar" -C "$tmp/src" .
cat > "$tmp/bin/curl" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >> "$CURL_LOG"
while (($#)); do
  case $1 in -o) out=$2; shift;; esac
  shift
done
cp "$ARCHIVE" "$out"
EOF
sed -i "1c#!$BASH" "$tmp/bin/curl"
chmod +x "$tmp/bin/curl"
export PATH="$tmp/bin:$PATH" ARCHIVE="$tmp/archive.tar" CURL_LOG="$tmp/curl.log" VOTV_LOG="$tmp/votv.log"
export VOTV_HOME="$tmp/game with spaces" XDG_DATA_HOME="$tmp/data" DESYNC="$tmp/desync" YEETPATCH_URL=https://example.invalid/archive
: > "$CURL_LOG"; : > "$VOTV_LOG"
: > "$DESYNC"; chmod +x "$DESYNC"
run() { bash -euo pipefail "$root/modules/apps/votv/votv.sh" "$@"; }
if YEETPATCH_SHA256='' run install >/dev/null 2>&1; then echo 'пустой хэш принят' >&2; exit 1; fi
[[ ! -s $CURL_LOG ]]
export YEETPATCH_SHA256
YEETPATCH_SHA256=$(sha256sum "$ARCHIVE" | cut -d' ' -f1)
run yeetpatch >/dev/null
cache="$XDG_DATA_HOME/yeetpatch/$YEETPATCH_SHA256"
[[ -L $cache && -f $cache/YeetPatch.sh && -f $cache/.votv-archive.tar ]]
run install --flag >/dev/null
[[ $(wc -l < "$CURL_LOG") == 1 ]]
grep -Fq "$VOTV_HOME/game|$VOTV_HOME/prefix/drive_c/users/steamuser/AppData/Local/VotV/Saved|install --flag" "$VOTV_LOG"
# Повреждённый кэш не запускается; явное обновление чинит его.
printf broken > "$cache/YeetPatch.sh"
if run install >/dev/null 2>&1; then echo 'повреждённый кэш принят' >&2; exit 1; fi
run yeetpatch >/dev/null
[[ $(wc -l < "$CURL_LOG") == 2 ]]
# Неверный хэш не публикует кэш.
export YEETPATCH_SHA256=0000000000000000000000000000000000000000000000000000000000000000
if run yeetpatch >/dev/null 2>&1; then echo 'неверный хэш принят' >&2; exit 1; fi
[[ ! -e $XDG_DATA_HOME/yeetpatch/$YEETPATCH_SHA256 ]]
# Ссылка в архиве отклоняется даже при совпавшем хэше.
mkdir "$tmp/linksrc"
cp "$tmp/src/YeetPatch.sh" "$tmp/linksrc/"
ln -s /etc/passwd "$tmp/linksrc/link"
tar -cf "$tmp/link.tar" -C "$tmp/linksrc" .
ARCHIVE=$tmp/link.tar
YEETPATCH_SHA256=$(sha256sum "$ARCHIVE" | cut -d' ' -f1)
if run yeetpatch >/dev/null 2>&1; then echo 'ссылка в архиве принята' >&2; exit 1; fi
[[ ! -e $XDG_DATA_HOME/yeetpatch/$YEETPATCH_SHA256 ]]
# Внутренние пути не могут подменяться содержимым архива.
mkdir "$tmp/reserved"
cp "$tmp/src/YeetPatch.sh" "$tmp/reserved/"
printf bad > "$tmp/reserved/.YeetPatch-votv.sh"
tar -cf "$tmp/reserved.tar" -C "$tmp/reserved" .
ARCHIVE=$tmp/reserved.tar
YEETPATCH_SHA256=$(sha256sum "$ARCHIVE" | cut -d' ' -f1)
if run yeetpatch >/dev/null 2>&1; then echo 'зарезервированное имя принято' >&2; exit 1; fi
[[ ! -e $XDG_DATA_HOME/yeetpatch/$YEETPATCH_SHA256 ]]
echo 'VotV: все тесты пройдены'
