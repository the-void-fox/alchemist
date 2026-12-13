# desktop-env — какие сессии видны в окне входа.
# PANEL, AVAILABLE и CURRENT приходят из ./default.nix; CURRENT обновляется из файла.

usage() {
  cat <<EOF

${c_info}  desktop-env — сессии в окне входа${c_off}

    desktop-env list             все сессии
    desktop-env current          включённые в пульте
    desktop-env set СЕССИЯ…      заменить список целиком
    desktop-env add СЕССИЯ       добавить
    desktop-env remove СЕССИЯ    убрать

EOF
}

load_current() {
  [[ -f $PANEL ]] || return 1
  local parsed
  parsed=$(awk '
    function scan(line, i,c) {
      for (i=1; i<=length(line); i++) {
        c=substr(line,i,1)
        if (quoted) {
          if (escaped) { token=token c; escaped=0; continue }
          if (c=="\\") { escaped=1; continue }
          if (c=="\"") { print token; token=""; quoted=0; continue }
          token=token c; continue
        }
        if (c=="#") return
        if (c=="\"") { quoted=1; token=""; continue }
        if (c=="]") { closed=1; inside=0; return }
      }
    }
    /^[[:space:]]*custom\.desktop\.sessions[[:space:]]*=[[:space:]]*\[/ {
      found++; if (found>1) exit 2
      inside=1; line=$0; sub(/^[^[]*\[/,"",line); scan(line); next
    }
    inside { scan($0) }
    END { if (found!=1 || !closed) exit 1 }
  ' "$PANEL") || return 1
  CURRENT=()
  if [[ -n $parsed ]]; then mapfile -t CURRENT <<<"$parsed"; fi
}

list() {
  echo
  info "Сессии:"
  local s
  for s in "${AVAILABLE[@]}"; do
    if contains "$s" "${CURRENT[@]}"; then ok "  ● $s  (включена)"; else dim "  ○ $s"; fi
  done
  echo
}

check() {
  contains "$1" "${AVAILABLE[@]}" && return
  list
  fail "Сессии «$1» нет."
}

apply() {
  local backup tmp status=0
  backup=$(mktemp)
  tmp=$(mktemp)
  cp "$PANEL" "$backup" || { rm -f "$backup" "$tmp"; fail "Не удалось прочитать $PANEL"; }
  if ! SESSIONS="$*" awk '
    /^[[:space:]]*custom\.desktop\.sessions[[:space:]]*=[[:space:]]*\[/ {
      indent=substr($0,1,match($0,/[^[:space:]]/)-1)
      n=split(ENVIRON["SESSIONS"],s," ")
      if (n==1) print indent "custom.desktop.sessions = [ \"" s[1] "\" ];"
      else {
        print indent "custom.desktop.sessions = ["
        for (i=1;i<=n;i++) print indent "  \"" s[i] "\""
        print indent "];"
      }
      skip=($0 !~ /\][[:space:]]*;[[:space:]]*(#.*)?$/)
      found++; next
    }
    skip { if ($0 ~ /^[[:space:]]*\][[:space:]]*;[[:space:]]*(#.*)?$/) skip=0; next }
    { print }
    END { exit (found!=1) }
  ' "$PANEL" >"$tmp"; then
    rm -f "$tmp" "$backup"
    fail "В $PANEL нет единственной строки custom.desktop.sessions = [ … ];"
  fi
  write_panel "$tmp" || { rm -f "$backup" "$tmp"; fail "Не удалось записать $PANEL"; }
  rm -f "$tmp"
  ok "✓ Сессии: $*"
  offer_rebuild "$backup" "сессии: $*" || status=$?
  if ((status == 0)); then ok "Готово: новые сессии — в окне входа после выхода из текущей."; fi
  if ((status != 2)); then rm -f "$backup"; fi
}

# Для list/current можно показать активную конфигурацию, если пульта нет.
# Для правок требуется актуальный файл, иначе можно потерять ожидающие изменения.
if [[ -f $PANEL ]]; then load_current || true; fi
case ${1:-help} in
  list | ls | l) list ;;
  current | c) printf '%s\n' "${CURRENT[@]}" ;;
  set | s)
    shift
    (($#)) || fail "Укажи хотя бы одну сессию."
    load_current || fail "В $PANEL нет списка custom.desktop.sessions."
    unique=()
    for session; do
      check "$session"
      if contains "$session" "${unique[@]}"; then fail "Сессия «$session» указана дважды."; fi
      unique+=("$session")
    done
    apply "${unique[@]}" ;;
  add | a)
    (($# == 2)) || fail "Укажи ровно одну сессию."
    load_current || fail "В $PANEL нет списка custom.desktop.sessions."
    check "$2"
    if contains "$2" "${CURRENT[@]}"; then warn "ℹ $2 уже включена."; exit 0; fi
    apply "${CURRENT[@]}" "$2" ;;
  remove | rm | r)
    (($# == 2)) || fail "Укажи ровно одну сессию."
    load_current || fail "В $PANEL нет списка custom.desktop.sessions."
    contains "$2" "${CURRENT[@]}" || fail "$2 и так не включена."
    rest=()
    for session in "${CURRENT[@]}"; do [[ $session == "$2" ]] || rest+=("$session"); done
    ((${#rest[@]})) || fail "Последнюю сессию убрать нельзя — войти будет не во что."
    apply "${rest[@]}" ;;
  help | -h | --help) usage ;;
  *) usage; exit 1 ;;
esac
