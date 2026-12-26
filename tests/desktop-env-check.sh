#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
panel=$tmp/configuration.nix
cat > "$panel" <<'EOF'
{
  custom.desktop.sessions = [
    "hyprstack"
    "niri"
  ];
  custom.shell.theme = "minimal";
}
EOF
run_desktop() {
  PANEL=$panel bash -euo pipefail -c '
    ui=$1; script=$2; shift 2
    AVAILABLE=(hyprstack niri mango driftwm ryoku); CURRENT=(hyprstack niri)
    CONFLICTS=("ryoku|hyprstack|один каталог" "ryoku|niri|один каталог")
    source "$ui"; source "$script"' _ "$root/modules/system/rebuild/ui.sh" "$root/modules/desktop/desktop-env.sh" "$@" <<<n
}
run_theme() {
  PANEL=$panel bash -euo pipefail -c '
    ui=$1; script=$2; shift 2
    AVAILABLE=(minimal nixi hacker); CURRENT=minimal
    source "$ui"; source "$script"' _ "$root/modules/system/rebuild/ui.sh" "$root/modules/shell/bash-theme.sh" "$@" <<<n
}
# Несовместимые сессии: ни добавить, ни задать списком — в любом порядке.
cp "$panel" "$tmp/together.before"
if out=$(run_desktop add ryoku 2>&1); then echo 'несовместимая сессия добавлена' >&2; exit 1; fi
[[ $out == *'один каталог'* ]]
if run_desktop set ryoku niri >/dev/null 2>&1; then echo 'несовместимый список принят' >&2; exit 1; fi
if run_desktop set niri mango ryoku >/dev/null 2>&1; then echo 'несовместимый список принят' >&2; exit 1; fi
cmp -s "$panel" "$tmp/together.before"
[[ $(run_desktop list) == *'✕ ryoku'* ]]
run_desktop set ryoku mango >/dev/null
[[ $(run_desktop current | tr '\n' ' ') == 'ryoku mango ' ]]
run_desktop set hyprstack niri >/dev/null
run_desktop add mango >/dev/null
run_desktop add driftwm >/dev/null
grep -q '"mango"' "$panel"
grep -q '"driftwm"' "$panel"
[[ $(run_desktop current | wc -l) == 4 ]]
run_desktop remove niri >/dev/null
! grep -q '"niri"' "$panel"
if run_desktop set mango mango >/dev/null 2>&1; then echo 'дубликат не отклонён' >&2; exit 1; fi
if run_desktop add unknown >/dev/null 2>&1; then echo 'неизвестная сессия не отклонена' >&2; exit 1; fi
run_desktop set mango >/dev/null
if run_desktop remove mango >/dev/null 2>&1; then echo 'последняя сессия удалена' >&2; exit 1; fi
run_theme set nixi >/dev/null
grep -q 'custom.shell.theme = "nixi"' "$panel"
[[ $(run_theme current) == *nixi* ]]
# Симлинк пульта и права цели должны сохраняться при атомарной правке.
chmod 600 "$panel"
ln -s "$panel" "$tmp/link.nix"
panel=$tmp/link.nix
run_theme set hacker >/dev/null
[[ -L $panel ]]
[[ $(stat -c %a "$tmp/configuration.nix") == 600 ]]
[[ -z $(find "$tmp" -name '.alchemist-panel.*' -print) ]]
grep -q 'custom.shell.theme = "hacker"' "$tmp/configuration.nix"
# Без строки в пульте выбор идёт в Соль, а пульт не меняется.
panel=$tmp/free.nix
printf '{\n  # custom.shell.theme = "minimal";\n  # custom.desktop.sessions = [ ];\n}\n' > "$panel"
cp "$panel" "$tmp/free.before"
mkdir "$tmp/bin"
# Путь к bash — свой: в песочнице Nix нет /usr/bin/env.
printf '#!%s\n' "$BASH" > "$tmp/bin/sal"
cat >> "$tmp/bin/sal" <<'EOF'
case $1 in
  get) [[ -s $SALT ]] || exit 1; v=$(<"$SALT"); [[ $v == \[* ]] && printf '%s\n' "$v" || printf '"%s"\n' "$v" ;;
  set) printf '%s' "$4" > "$SALT" ;;
esac
EOF
chmod +x "$tmp/bin/sal"
export SALT=$tmp/salt PATH=$tmp/bin:$PATH
[[ $(run_theme current) == *minimal* ]]
run_theme set nixi >/dev/null
[[ $(<"$SALT") == nixi ]]
[[ $(run_theme current) == *nixi* ]]
cmp -s "$panel" "$tmp/free.before"
if run_theme set unknown >/dev/null 2>&1; then echo 'неизвестная тема не отклонена' >&2; exit 1; fi
[[ $(<"$SALT") == nixi ]]
rm "$SALT"
[[ $(run_desktop current | wc -l) == 2 ]]
run_desktop add mango >/dev/null
[[ $(<"$SALT") == '[ "hyprstack" "niri" "mango" ]' ]]
run_desktop remove niri >/dev/null
[[ $(run_desktop current | tr '\n' ' ') == 'hyprstack mango ' ]]
run_desktop set mango >/dev/null
if run_desktop remove mango >/dev/null 2>&1; then echo 'последняя сессия удалена из Соли' >&2; exit 1; fi
cmp -s "$panel" "$tmp/free.before"
echo 'desktop-env/bash-theme: все тесты пройдены'
