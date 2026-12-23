# FLAKE, HOST, LOCAL_INPUTS, AUTO_COMMIT и COMMIT_PATHS приходят из ./default.nix.
# Сборка от пользователя; root нужен только для активации.

usage() {
  cat <<EOF

${c_info}  rebuild [switch|boot|test|build] [параметры]${c_off}

    -m, --message ТЕКСТ  текст коммита; подразумевает --commit
    -u, --update         сначала обновить входы флейка (flake.lock)
    -c, --check          только проверить обновления входов (также update --check)
    -l, --local ВХОД     собрать с локальной копией входа; можно повторять
    -H, --heavy          одна сборка на все ядра — для одного тяжёлого пакета
        --commit         после switch/boot закоммитить только явные пути
        --commit-path ПУТЬ  файл, уже подготовленный в Git; можно повторять
        --no-commit      не коммитить, даже если включён autoCommit
    -h, --help           эта справка

    rebuild --window …   то же без терминала: так собирает окно настроек

${c_dim}  По умолчанию коммитов нет. Git-индекс не меняется автоматически.
  Локальные копии (custom.rebuild.localInputs): ${!LOCAL_INPUTS[*]}${c_off}

EOF
}

((EUID != 0)) || fail "Запускай без sudo: root нужен только для активации, пароль спрошу сам."

mode=switch
message=""
update=false
check=false
mode_set=false
message_set=false
heavy=false
commit=${AUTO_COMMIT:-false}
commit_set=false
paths_set=false
locals=()
commit_paths=()
if declare -p COMMIT_PATHS >/dev/null 2>&1; then commit_paths=("${COMMIT_PATHS[@]}"); fi
pathspecs=()
check_dir=""
snapshot_root=""
list_file=""
keepalive=""

cleanup() {
  if [[ -n $keepalive ]]; then kill "$keepalive" 2>/dev/null || true; fi
  if [[ -n $check_dir ]]; then rm -rf "$check_dir"; fi
  if [[ -n $snapshot_root ]]; then rm -rf "$snapshot_root"; fi
  if [[ -n $list_file ]]; then rm -f "$list_file"; fi
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

while (($#)); do
  case $1 in
    switch | boot | test | build) mode=$1; mode_set=true ;;
    -m | --message)
      (($# > 1)) || fail "После $1 нужен текст."
      message=$2; message_set=true; shift ;;
    -u | --update) update=true ;;
    -c | --check) check=true ;;
    -l | --local)
      (($# > 1)) || fail "После $1 нужно имя входа: ${!LOCAL_INPUTS[*]}"
      locals+=("$2"); shift ;;
    -H | --heavy) heavy=true ;;
    --commit) commit=true; commit_set=true ;;
    --commit-path)
      (($# > 1)) || fail "После $1 нужен путь к одному файлу."
      commit_paths+=("$2"); paths_set=true; shift ;;
    --no-commit) commit=false; commit_set=true ;;
    -h | --help) usage; exit 0 ;;
    *) usage; fail "Неизвестный аргумент: $1" ;;
  esac
  shift
done

if $message_set && ! $commit_set; then commit=true; fi
if $check && { $mode_set || $message_set || $heavy || ((${#locals[@]})) || $paths_set || { $commit_set && $commit; }; }; then
  fail "--check нельзя сочетать с режимом сборки, --message, --local, --heavy или коммитом."
fi
if $commit && [[ $mode == test || $mode == build ]]; then
  fail "Коммит доступен только после switch или boot. Используй --no-commit."
fi
if $commit && ((${#commit_paths[@]} == 0)); then
  fail "Коммит требует явные файлы: --commit-path <файл> (можно повторять)."
fi

cd "$FLAKE"

# Пакеты с версией вне флейка: pkgs/<имя>.update.sh пишет адрес и хеш в
# свой JSON (у Hydra в имени файла каждого релиза свой коммит — руками не
# угнаться). Ходят в сеть только здесь, при update. Ошибка одного —
# предупреждение: сборка останется на прежней версии.
run_updaters() {
  local updater
  for updater in pkgs/*.update.sh; do
    [[ -f $updater ]] || continue
    bash "$updater" "$@" || warn "Не обновился ${updater#pkgs/}: остаётся прежняя версия."
  done
}

if $check; then
  [[ -f flake.lock ]] || fail "Нет flake.lock — сравнивать не с чем."
  check_dir=$(mktemp -d)
  check_lock=$check_dir/flake.lock
  info "🔎 Проверяю обновления входов флейка"
  nix flake update --flake . --output-lock-file "$check_lock" || fail "Не удалось проверить обновления."
  [[ -s $check_lock ]] || fail "Nix не создал файл для сравнения."
  if jq -e -n --slurpfile old flake.lock --slurpfile new "$check_lock" '$old[0] == $new[0]' >/dev/null; then
    ok "✓ Обновлений входов нет."
  else
    status=$?
    ((status == 1)) || fail "Не удалось сравнить файлы блокировки."
    warn "Доступны изменения входов (подробности ниже):"
    jq -r -n --slurpfile old flake.lock --slurpfile new "$check_lock" '
      (($old[0].nodes | keys_unsorted) + ($new[0].nodes | keys_unsorted) | unique)[] as $name
      | select($old[0].nodes[$name] != $new[0].nodes[$name])
      | "  • \($name)"
    ' || fail "Не удалось прочитать изменения входов."
    diff -u --label flake.lock --label 'flake.lock (после обновления)' flake.lock "$check_lock" || {
      status=$?
      ((status == 1)) || fail "Не удалось показать изменения."
    }
    dim "Для установки: update"
  fi
  run_updaters --check
  exit 0
fi

for name in "${locals[@]}"; do
  path=${LOCAL_INPUTS[$name]:-}
  [[ -n $path ]] || fail "Локальной копии «$name» нет. Есть: ${!LOCAL_INPUTS[*]}"
  [[ -d $path ]] || fail "Локальная копия «$name» не найдена: $path"
  git -C "$path" rev-parse --is-inside-work-tree >/dev/null 2>&1 || fail "Локальная копия «$name» не является Git-репозиторием: $path"
  untracked=$(git -C "$path" ls-files --others --exclude-standard) || fail "Не удалось проверить Git в «$name»."
  if [[ -n $untracked ]]; then
    mapfile -t files <<<"$untracked"
    list=""
    for file in "${files[@]:0:15}"; do list+=$'\n'"      $file"; done
    ((${#files[@]} <= 15)) || list+=$'\n'"      … и ещё $((${#files[@]} - 15))"
    fail "В «$name» есть файлы, которых git не знает, — сборка их не увидит:$list
    Добавь их явно (коммитить не обязательно): git -C $path add -- <файлы>"
  fi
  dim "🧪 $name ← $path"
done

if $commit; then
  for path in "${commit_paths[@]}"; do
    [[ $path != /* && $path != . && $path != .. && $path != ../* && $path != */../* ]] || fail "Путь коммита должен быть внутри репозитория: $path"
    [[ ! -d $path ]] || fail "Коммит принимает отдельные файлы, не каталоги: $path"
    if git check-ignore -q --no-index -- "$path"; then
      fail "Личный или игнорируемый файл нельзя коммитить через rebuild: $path"
    else
      status=$?
      ((status == 1)) || fail "Не удалось проверить .gitignore для $path."
    fi
    pathspec=":(literal)$path"
    if ! contains "$pathspec" "${pathspecs[@]}"; then pathspecs+=("$pathspec"); fi
    if ! git ls-files --error-unmatch -- "$pathspec" >/dev/null 2>&1; then
      if git diff --cached --quiet -- "$pathspec"; then
        fail "Путь не подготовлен в Git: $path; сначала git add -- $path."
      else
        status=$?
        ((status == 1)) || fail "Не удалось проверить индекс для $path."
      fi
    fi
    if git diff --quiet -- "$pathspec"; then :; else
      status=$?
      ((status == 1)) || fail "Не удалось проверить рабочее дерево для $path."
      fail "В $path есть неподготовленные изменения; сначала git add -- $path."
    fi
  done
fi

if $update; then
  info "🔄 Обновляю входы флейка"
  nix flake update --flake . || fail "Не удалось обновить входы флейка."
  run_updaters
fi

# Git-флейк не видит ignored configuration.nix. Копируем рабочее дерево без
# .git, включая только явно разрешённые приватные файлы, чтобы Nix видел их,
# но Git-индекс оставался нетронутым.
copy_file() {
  local file=$1 dereference=${2:-false}
  [[ -e $file || -L $file ]] || return 0
  mkdir -p "$snapshot_root/$(dirname "$file")"
  if $dereference; then cp -aL -- "$file" "$snapshot_root/$file"; else cp -a -- "$file" "$snapshot_root/$file"; fi
}

snapshot_root=$(mktemp -d)
list_file=$(mktemp)
if ! git ls-files -z --cached --others --exclude-standard >"$list_file"; then
  fail "Не удалось прочитать список файлов Git."
fi
while IFS= read -r -d '' file; do copy_file "$file"; done <"$list_file"
rm -f "$list_file"
list_file=""
for file in flake.nix flake.lock; do copy_file "$file"; done
for file in configuration.nix hardware-configuration.nix modules/security/usbguard/allowed.rules; do copy_file "$file" true; done
# Значения Соли (sal/<программа>.nix): в Git их нет, а сборке они нужны.
# Временные .*.tmp, которые Соль оставляет при сбое записи, сюда не попадут.
for file in sal/*.nix; do copy_file "$file" true; done
[[ -f $snapshot_root/flake.nix ]] || fail "В снимке нет flake.nix."

args=(--flake "path:$snapshot_root#$HOST" --diff)
for name in "${locals[@]}"; do
  path=${LOCAL_INPUTS[$name]}
  args+=(--override-input "$name" "git+file://$path")
done
if $heavy; then
  cores=$(nproc)
  args+=(--cores "$cores" --max-jobs 1)
  warn "⚡ --heavy: одна сборка на $cores ядер"
fi

window_phase build
if [[ ${REBUILD_WINDOW:-} == inside && $mode != build ]]; then
  # Из окна сначала собираем: паролю незачем ждать сборку, а прервать её
  # можно, пока ничего не применяется.
  info "🔨 Собираю систему"
  build=(--no-link "path:$snapshot_root#nixosConfigurations.$HOST.config.system.build.toplevel")
  for name in "${locals[@]}"; do build+=(--override-input "$name" "git+file://${LOCAL_INPUTS[$name]}"); done
  if $heavy; then build+=(--cores "$cores" --max-jobs 1); fi
  nix build "${build[@]}" || fail "Сборка упала. Система прежняя."
  window_phase password
  sudo -A -v -p "Применить новую систему" || fail "Без пароля систему не применить: она прежняя."
  window_phase apply
  args+=(--sudo)
elif [[ $mode != build ]]; then
  args+=(--sudo)
  sudo -v || fail "Без sudo систему не применить."
  while sleep 60; do sudo -n -v 2>/dev/null || exit; done &
  keepalive=$!
fi

info "🔨 nixos-rebuild $mode"
echo
if ! nixos-rebuild "$mode" "${args[@]}"; then
  echo
  fail "Сборка упала. Git-индекс не менялся."
fi
echo

if [[ $mode == test || $mode == build ]]; then
  ok "✓ $mode прошёл. Коммит не создаётся."
  exit 0
fi
if ! $commit; then
  ok "✓ Система применена. Коммит отключён; используй --commit --commit-path <файл> для подготовленных изменений."
  exit 0
fi
if git diff --cached --quiet -- "${pathspecs[@]}"; then
  warn "ℹ Нет подготовленных изменений по указанным путям — коммитить нечего."
  exit 0
else
  status=$?
  ((status == 1)) || fail "Не удалось проверить индекс Git."
fi

adjectives=("Лазурный" "Хрустальный" "Полночный" "Янтарный" "Шёлковый" "Изумрудный" "Бархатный" "Туманный" "Снежный" "Закатный" "Лунный" "Огненный" "Стальной" "Сиреневый" "Грозовой" "Медный" "Звёздный" "Малиновый" "Северный" "Багряный" "Перламутровый" "Дымчатый" "Коралловый" "Сосновый" "Песчаный" "Озёрный" "Вечерний" "Утренний" "Морозный" "Терракотовый" "Бирюзовый" "Кленовый" "Васильковый" "Золотой" "Сапфировый")
nouns=("Барсук" "Сокол" "Лис" "Енот" "Олень" "Тигр" "Ворон" "Кит" "Дельфин" "Сова" "Рысь" "Журавль" "Выдра" "Ёж" "Зубр" "Феникс" "Дракон" "Грифон" "Единорог" "Пегас" "Манул" "Капибара" "Леопард" "Хорёк" "Ягуар" "Гепард" "Аксолотль" "Лемур" "Альбатрос" "Фламинго" "Скат" "Краб" "Богомол" "Светлячок" "Стрекоза")
codename="${adjectives[RANDOM % ${#adjectives[@]}]} ${nouns[RANDOM % ${#nouns[@]}]}"
notes=()
if $update; then notes+=("обновление"); fi
if ((${#locals[@]})); then notes+=("локально: ${locals[*]}"); fi
if [[ -n $message ]]; then notes+=("$message"); fi
note=""
for part in "${notes[@]}"; do note+="${note:+; }$part"; done
# Без даты в заголовке и в UTC: конфиг публичный, а дата и часовой пояс
# коммита выдают, где и когда ты работаешь.
subject="$codename${note:+: $note}"
# --only оставляет чужие staged файлы в индексе и не включает их в коммит.
TZ=UTC git commit --only -q -m "$subject" -- "${pathspecs[@]}" || fail "Система применена, но коммит не удался."
echo
ok "✓ Коммит: ${c_warn}$subject"
echo
