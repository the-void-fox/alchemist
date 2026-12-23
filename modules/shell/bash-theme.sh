# bash-theme — тема оболочки. PANEL, AVAILABLE и CURRENT приходят из ./default.nix.
#
# Выбор лежит в Соли и виден сразу, в новом окне. Строка custom.shell.theme в
# пульте сильнее: пока она есть, меняется она, и нужен rebuild.

usage() {
  cat <<EOF

${c_info}  bash-theme — тема оболочки${c_off}

    bash-theme list        все темы
    bash-theme current     включённая
    bash-theme set ТЕМА    сменить

EOF
}

# Тема из Соли; нет выбора — остаётся CURRENT.
load_salt() {
  local value
  value=$(sal get system shell.theme 2>/dev/null) || return 0
  value=${value//\"/}
  if contains "$value" "${AVAILABLE[@]}"; then CURRENT=$value; fi
}

# Строка темы в пульте.
pinned() {
  [[ -f $PANEL ]] && grep -qE '^[[:space:]]*custom\.shell\.theme[[:space:]]*=' "$PANEL"
}

load_current() {
  [[ -f $PANEL ]] || return 1
  local value
  value=$(sed -nE 's/^[[:space:]]*custom\.shell\.theme[[:space:]]*=[[:space:]]*"([^"]*)";.*/\1/p' "$PANEL")
  [[ -n $value && $value != *$'\n'* ]] || return 1
  CURRENT=$value
}

list() {
  echo
  info "🎨 Темы:"
  local theme
  for theme in "${AVAILABLE[@]}"; do
    if [[ $theme == "$CURRENT" ]]; then ok "  ● $theme  (включена)"; else dim "  ○ $theme"; fi
  done
  echo
}

set_theme() {
  local theme=$1 backup line tmp status=0
  if ! contains "$theme" "${AVAILABLE[@]}"; then list; fail "Темы «$theme» нет."; fi
  if ! pinned; then
    load_salt
    if [[ $theme == "$CURRENT" ]]; then warn "ℹ Тема «$theme» уже включена."; return; fi
    sal set system shell.theme "$theme" || fail "Соль не записала тему."
    ok "✓ Тема: $CURRENT → $theme"
    ok "Она уже в новом окне терминала; баннер входа, sudo и VoidDash — после rebuild."
    return
  fi
  load_current || fail "Строку custom.shell.theme в $PANEL не разобрать: нужно custom.shell.theme = \"…\";"
  if [[ $theme == "$CURRENT" ]]; then warn "ℹ Тема «$theme» уже включена."; return; fi
  line='^([[:space:]]*custom\.shell\.theme[[:space:]]*=[[:space:]]*)"[^"]*";'
  backup=$(mktemp)
  tmp=$(mktemp)
  cp "$PANEL" "$backup" || { rm -f "$backup" "$tmp"; fail "Не удалось прочитать $PANEL"; }
  sed -E "s/$line/\1\"$theme\";/" "$PANEL" >"$tmp" || { rm -f "$backup" "$tmp"; fail "Не удалось записать $PANEL"; }
  write_panel "$tmp" || { rm -f "$backup" "$tmp"; fail "Не удалось записать $PANEL"; }
  rm -f "$tmp"
  ok "✓ Тема: $CURRENT → $theme"
  offer_rebuild "$backup" "тема: $theme" || status=$?
  if ((status == 0)); then ok "Новая тема — в новом окне терминала."; fi
  if ((status != 2)); then rm -f "$backup"; fi
}

if pinned; then load_current || true; else load_salt; fi
case ${1:-help} in
  list | ls | l) list ;;
  current | c) info "🎨 Тема: $CURRENT" ;;
  set | s)
    (($# == 2)) || fail "Укажи ровно одну тему: ${AVAILABLE[*]}"
    set_theme "$2" ;;
  help | -h | --help) usage ;;
  *) usage; exit 1 ;;
esac
