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
    AVAILABLE=(hyprstack niri mango driftwm); CURRENT=(hyprstack niri)
    source "$ui"; source "$script"' _ "$root/modules/system/rebuild/ui.sh" "$root/modules/desktop/desktop-env.sh" "$@" <<<n
}
run_theme() {
  PANEL=$panel bash -euo pipefail -c '
    ui=$1; script=$2; shift 2
    AVAILABLE=(minimal nixi hacker); CURRENT=minimal
    source "$ui"; source "$script"' _ "$root/modules/system/rebuild/ui.sh" "$root/modules/shell/bash-theme.sh" "$@" <<<n
}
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
echo 'desktop-env/bash-theme: все тесты пройдены'
