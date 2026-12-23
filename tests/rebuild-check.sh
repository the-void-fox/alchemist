#!/usr/bin/env bash
# Запуск: bash tests/rebuild-check.sh (Nix не нужен, команды подменены).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
cleanup() {
  local status=$?
  if ((status != 0)) && [[ -f $tmp/out ]]; then
    echo 'Last rebuild output:' >&2
    cat "$tmp/out" >&2
  fi
  rm -rf "$tmp"
}
trap cleanup EXIT
mkdir -p "$tmp/flake/modules/security/usbguard" "$tmp/flake/private" "$tmp/flake/sal" "$tmp/bin"
cat > "$tmp/flake/flake.nix" <<'EOF'
{ outputs = _: {}; }
EOF
cat > "$tmp/flake/flake.lock" <<'JSON'
{"nodes":{"root":{"inputs":{"example":"example"}},"example":{"locked":{"rev":"old"}}},"root":"root","version":7}
JSON
cp "$tmp/flake/flake.lock" "$tmp/original.lock"
printf 'tracked\n' > "$tmp/flake/tracked.txt"
printf 'foreign\n' > "$tmp/flake/foreign.txt"
printf 'public\n' > "$tmp/flake/public.txt"
cat > "$tmp/flake/.gitignore" <<'EOF'
/configuration.nix
/hardware-configuration.nix
/modules/security/usbguard/allowed.rules
/private/
/sal/
EOF
printf 'private config\n' > "$tmp/flake/configuration.nix"
printf '{ font.size = 14; }\n' > "$tmp/flake/sal/mercurius.nix"
printf 'half-written\n' > "$tmp/flake/sal/.mercurius.nix.42.tmp"
printf 'private hardware\n' > "$tmp/flake/hardware-configuration.nix"
printf 'private usb\n' > "$tmp/flake/modules/security/usbguard/allowed.rules"
printf 'private secret\n' > "$tmp/flake/private/secret"
git -C "$tmp/flake" init -q
git -C "$tmp/flake" config user.email test@example.invalid
git -C "$tmp/flake" config user.name Test
git -C "$tmp/flake" add .gitignore flake.nix flake.lock tracked.txt foreign.txt public.txt
git -C "$tmp/flake" commit -qm initial
cat > "$tmp/bin/nix" <<'EOF_NIX'
#!/usr/bin/env bash
set -eu
printf 'nix %s\n' "$*" >> "$CALLS"
if [[ ${SCENARIO:-} == error ]]; then exit 42; fi
if [[ $* == *--output-lock-file* ]]; then
  [[ $1 == flake && $2 == update && $3 == --flake && $4 == . && $5 == --output-lock-file ]]
  case ${SCENARIO:-same} in
    same) jq . flake.lock > "$6" ;;
    changed) jq '.nodes.example.locked.rev = "new"' flake.lock > "$6" ;;
    invalid) echo invalid > "$6" ;;
    empty) : ;;
  esac
fi
EOF_NIX
cat > "$tmp/bin/nixos-rebuild" <<'EOF_REBUILD'
#!/usr/bin/env bash
set -euo pipefail
printf 'nixos-rebuild %s\n' "$*" >> "$CALLS"
for arg in "$@"; do
  case $arg in path:*) snapshot=${arg#path:}; snapshot=${snapshot%%#*};; esac
done
[[ -f $snapshot/flake.nix && -f $snapshot/configuration.nix && -f $snapshot/hardware-configuration.nix && -f $snapshot/modules/security/usbguard/allowed.rules ]]
[[ ! -e $snapshot/.git && ! -e $snapshot/private/secret ]]
[[ -f $snapshot/sal/mercurius.nix && ! -e $snapshot/sal/.mercurius.nix.42.tmp ]]
[[ -f $snapshot/public.txt ]]
printf '%s\n' "$snapshot" > "$SNAPSHOT_REPORT"
[[ ${REBUILD_FAIL:-0} != 1 ]]
EOF_REBUILD
cat > "$tmp/bin/sudo" <<'EOF_SUDO'
#!/usr/bin/env bash
printf 'sudo %s\n' "$*" >> "$CALLS"
EOF_SUDO
# В Nix sandbox нет /usr/bin/env; подставляем путь к текущему Bash.
sed -i "1c#!$BASH" "$tmp/bin/"*
chmod +x "$tmp/bin/"*
export PATH="$tmp/bin:$PATH" FLAKE="$tmp/flake" HOST=test CALLS="$tmp/calls" SNAPSHOT_REPORT="$tmp/snapshot"
run() {
  : > "$CALLS"
  bash -euo pipefail -c 'declare -A LOCAL_INPUTS=(); COMMIT_PATHS=(); ui=$1; script=$2; shift 2; source "$ui"; source "${script%/*}/window.sh"; source "$script"' \
    _ "$root/modules/system/rebuild/ui.sh" "$root/modules/system/rebuild/rebuild.sh" "$@" > "$tmp/out" 2>&1
}
assert_unchanged() {
  cmp "$tmp/original.lock" "$tmp/flake/flake.lock"
  [[ $(wc -l < "$CALLS") == 1 ]]
  grep -q '^nix flake update --flake . --output-lock-file ' "$CALLS"
  local output_lock
  output_lock=$(awk '{print $NF}' "$CALLS")
  [[ ! -e $output_lock ]]
}
export SCENARIO=same
run --update --check
assert_unchanged
grep -q 'Обновлений входов нет' "$tmp/out"
SCENARIO=changed run --check
assert_unchanged
grep -q 'Доступны изменения входов' "$tmp/out"
grep -q '• example' "$tmp/out"
grep -q '"rev": "new"' "$tmp/out"
for scenario in error invalid empty; do
  if SCENARIO=$scenario run -u -c; then echo "Ожидалась ошибка: $scenario" >&2; exit 1; fi
  assert_unchanged
done
for args in 'build --check' '--check -H' '--check -m text' '--check -l example' '--check --commit-path tracked.txt'; do
  # shellcheck disable=SC2086
  if run $args; then echo "Ожидалась ошибка аргументов: $args" >&2; exit 1; fi
  [[ ! -s $CALLS ]]
done
# build не меняет индекс и видит явно разрешённые приватные файлы в снимке.
printf 'foreign change\n' > "$tmp/flake/foreign.txt"
git -C "$tmp/flake" add foreign.txt
before=$(git -C "$tmp/flake" diff --cached --binary)
run build --update
cmp "$tmp/original.lock" "$tmp/flake/flake.lock"
[[ $(git -C "$tmp/flake" diff --cached --binary) == "$before" ]]
! grep -q 'git add' "$CALLS"
grep -q '^nixos-rebuild build ' "$CALLS"
[[ ! -e $(cat "$SNAPSHOT_REPORT") ]]
# По умолчанию switch не коммитит, даже если в индексе чужой файл.
run switch
[[ $(git -C "$tmp/flake" diff --cached --binary) == "$before" ]]
# Явный коммит без путей запрещён.
if run switch --commit >/dev/null 2>&1; then echo 'коммит без путей принят' >&2; exit 1; fi
# Личный файл нельзя коммитить даже явно.
if run switch --commit --commit-path configuration.nix >/dev/null 2>&1; then echo 'личный файл принят в коммит' >&2; exit 1; fi
# Неподготовленные изменения и новые файлы без git add запрещены.
printf 'new\n' > "$tmp/flake/new.txt"
if run switch --commit --commit-path new.txt >/dev/null 2>&1; then echo 'неподготовленный новый файл принят' >&2; exit 1; fi
printf 'tracked change\n' > "$tmp/flake/tracked.txt"
if run switch --commit --commit-path tracked.txt >/dev/null 2>&1; then echo 'неподготовленный путь принят' >&2; exit 1; fi
# После явного add коммитит только указанный файл; чужой staged остаётся.
git -C "$tmp/flake" add tracked.txt
TZ=CET-1 run switch --commit --commit-path tracked.txt # UTC+1 без базы поясов
[[ $(git -C "$tmp/flake" show --pretty=format: --name-only HEAD) == tracked.txt ]]
# Конфиг публичный: коммит в UTC и без даты в заголовке.
[[ $(git -C "$tmp/flake" log -1 --format='%ad %cd' --date=format:%z) == '+0000 +0000' ]]
if git -C "$tmp/flake" log -1 --format=%s | grep -Eq '[0-9]{4}-[0-9]{2}-[0-9]{2}'; then echo 'дата в заголовке коммита' >&2; exit 1; fi
[[ $(git -C "$tmp/flake" diff --cached --name-only) == foreign.txt ]]
# --no-commit подавляет даже -m (так делают desktop-env/bash-theme).
run switch -m note --no-commit
[[ $(git -C "$tmp/flake" diff --cached --name-only) == foreign.txt ]]
# build/test не коммитят даже по явному запросу.
if run build --commit --commit-path tracked.txt >/dev/null 2>&1; then echo 'build разрешил коммит' >&2; exit 1; fi
# Ошибка сборки не меняет индекс.
if REBUILD_FAIL=1 run switch >/dev/null 2>&1; then echo 'ошибка сборки не остановила rebuild' >&2; exit 1; fi
[[ $(git -C "$tmp/flake" diff --cached --name-only) == foreign.txt ]]
# Пакеты с версией вне флейка: update зовёт pkgs/*.update.sh, update --check —
# с --check; упавший — только предупреждение, сборка идёт дальше.
mkdir -p "$tmp/flake/pkgs"
printf 'printf "updater %%s\\n" "$*" >> "$CALLS"\n' > "$tmp/flake/pkgs/demo.update.sh"
SCENARIO=same run --check
grep -qx 'updater --check' "$CALLS"
run build --update
grep -qx 'updater ' "$CALLS"
grep -q '^nixos-rebuild build ' "$CALLS"
run build
if grep -q '^updater' "$CALLS"; then echo 'updater без --update' >&2; exit 1; fi
printf 'exit 1\n' > "$tmp/flake/pkgs/broken.update.sh"
run build --update
grep -q 'Не обновился broken.update.sh' "$tmp/out"
grep -q '^nixos-rebuild build ' "$CALLS"
rm -r "$tmp/flake/pkgs"
# Из окна настроек: отдельный процесс, шаги в журнале, пароль — после сборки.
export XDG_RUNTIME_DIR=$tmp/run ASKPASS=/askpass REBUILD_SELF=$tmp/self
mkdir "$tmp/run"
cat > "$REBUILD_SELF" <<EOF_SELF
set -euo pipefail
declare -A LOCAL_INPUTS=(); COMMIT_PATHS=()
source "$root/modules/system/rebuild/ui.sh"
source "$root/modules/system/rebuild/window.sh"
source "$root/modules/system/rebuild/rebuild.sh"
EOF_SELF
window() { bash "$REBUILD_SELF" "$@" > "$tmp/out" 2>&1; }
steps() { tr -d '\r' < "$tmp/out" | grep '^::' | tr '\n' ' '; }
status=0; window --follow || status=$?
[[ $status == 3 ]]
: > "$CALLS"
window --window switch
[[ $(steps) == '::phase build ::phase password ::phase apply ::exit 0 ' ]]
[[ $(cut -d' ' -f1,2 "$CALLS" | tr '\n' ' ') == 'nix build sudo -A nixos-rebuild switch ' ]]
# Кончилась — следить не за чем; пароль не нужен, если сборка упала.
status=0; window --follow || status=$?
[[ $status == 3 ]]
: > "$CALLS"
SCENARIO=error window --window switch
[[ $(steps) == '::phase build ::exit 1 ' ]]
if grep -q '^sudo\|^nixos-rebuild' "$CALLS"; then echo 'упавшая сборка дошла до sudo' >&2; exit 1; fi
if window --stop; then echo 'остановлено то, что не идёт' >&2; exit 1; fi
# Идёт сборка: вторая не начинается, --stop прерывает, снимок убран.
printf '#!%s\np=${3#path:}; printf "snapshot %%s\\n" "${p%%%%#*}" >> "$CALLS"; sleep 20\n' "$BASH" > "$tmp/bin/nix"
: > "$CALLS"
bash "$REBUILD_SELF" --window switch > "$tmp/first" 2>&1 &
first=$!
for _ in {1..50}; do [[ -s $CALLS ]] && break; sleep 0.1; done
bash "$REBUILD_SELF" --window switch > "$tmp/second" 2>&1 &
second=$!
sleep 0.5
window --stop
wait "$first" "$second"
[[ $(wc -l < "$CALLS") == 1 ]]
for out in first second; do grep -q '^::exit 143' "$tmp/$out"; done
[[ ! -e $(sed -n "s/^snapshot //p" "$CALLS") ]]
if grep -q 'phase apply' "$tmp/first"; then echo 'прерванное применяется' >&2; exit 1; fi
echo 'rebuild: все тесты пройдены'
