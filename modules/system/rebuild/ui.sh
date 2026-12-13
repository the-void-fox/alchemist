# Общее для rebuild, desktop-env и bash-theme: цвета, сообщения и откат
# пульта, если пересборка после его правки не удалась.

c_info=$'\e[38;5;117m' c_ok=$'\e[38;5;156m' c_warn=$'\e[38;5;229m'
c_err=$'\e[38;5;203m' c_dim=$'\e[38;5;248m' c_off=$'\e[0m'

info() { printf '%s  %s%s\n' "$c_info" "$*" "$c_off"; }
ok() { printf '%s  %s%s\n' "$c_ok" "$*" "$c_off"; }
warn() { printf '%s  %s%s\n' "$c_warn" "$*" "$c_off"; }
dim() { printf '%s  %s%s\n' "$c_dim" "$*" "$c_off"; }
fail() {
  printf '%s  ✗ %s%s\n' "$c_err" "$*" "$c_off" >&2
  exit 1
}

# Есть ли $1 среди остальных аргументов.
contains() {
  local needle=$1 item
  shift
  for item; do [[ $item == "$needle" ]] && return 0; done
  return 1
}

# Атомарная запись: если пульт — symlink, заменяем его цель, не саму ссылку.
write_panel() {
  local source=$1 target dir temp
  target=$(readlink -f -- "$PANEL") || return 1
  [[ -f $target ]] || return 1
  dir=$(dirname -- "$target")
  temp=$(mktemp "$dir/.alchemist-panel.XXXXXX") || return 1
  if ! cat "$source" > "$temp" || ! chmod --reference="$target" "$temp" || ! mv -fT -- "$temp" "$target"; then
    rm -f "$temp"
    return 1
  fi
}

# Предложить пересборку после правки пульта ($PANEL). Сборка не удалась —
# вернуть пульт из копии $1. $2 — сообщение для коммита.
offer_rebuild() {
  local backup=$1 message=$2 answer="" before after
  before=$(sha256sum "$PANEL")
  read -rp "  Применить сейчас (rebuild)? [y/N] " answer || true
  if [[ $answer != [yYдД]* ]]; then
    dim "Применить позже: rebuild"
    return 1
  fi
  if rebuild -m "$message" --no-commit; then
    return 0
  fi
  after=$(sha256sum "$PANEL")
  if [[ $before != "$after" ]]; then
    warn "Сборка не удалась; пульт изменился во время сборки, поэтому откат не тронул его."
    return 1
  fi
  if ! write_panel "$backup"; then
    warn "Сборка не удалась; не удалось восстановить пульт, копия: $backup"
    return 2
  fi
  warn "Сборка не удалась — вернул пульт как было."
  return 1
}
