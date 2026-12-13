# Шифрованная копия заголовка LUKS. Заголовок содержит мастер-ключ в обёртке.

umask 077
dest=${1:-}
part=${2:-}
if [[ -z $dest ]]; then
  echo "Использование: luks-header-backup <каталог-назначения> [LUKS-раздел]" >&2
  echo "Например: luks-header-backup /run/media/$USER/USB" >&2
  exit 2
fi
[[ -d $dest && -w $dest ]] || { echo "Каталог недоступен для записи: $dest" >&2; exit 1; }

if [[ -z $part ]]; then
  source=$(findmnt -no SOURCE / || true)
  source=${source%%\[*}
  if [[ $source == /dev/mapper/* ]]; then
    name=${source##*/}
  elif [[ $source == /dev/dm-* ]]; then
    name=$(sudo "$(command -v dmsetup)" info -c --noheadings -o name "$source" 2>/dev/null || true)
  else
    name=""
  fi
  if [[ -n $name ]]; then
    part=$(sudo "$(command -v cryptsetup)" status "$name" 2>/dev/null | grep -oP '^\s*device:\s*\K\S+' || true)
  fi
fi
if [[ -z $part ]]; then
  echo "Не удалось определить LUKS-раздел автоматически; передай его вторым аргументом." >&2
  echo "Пример: luks-header-backup '$dest' /dev/sdXN" >&2
  exit 1
fi

out="$dest/luks-header-$(date +%F-%H%M%S).img.gpg"
[[ ! -e $out ]] || { echo "Файл уже существует: $out" >&2; exit 1; }
work=$(mktemp -d)
output_dir=""
cleanup() {
  if [[ -n ${work:-} ]]; then
    if [[ -f $work/header.img ]]; then shred -u "$work/header.img" 2>/dev/null || rm -f "$work/header.img" || true; fi
    rm -rf "$work" || true
  fi
  if [[ -n ${output_dir:-} ]]; then rm -rf "$output_dir" || true; fi
}
trap cleanup EXIT
output_dir=$(mktemp -d "$dest/.luks-header.XXXXXX")
header=$work/header.img
encrypted=$output_dir/header.img.gpg

echo "Раздел: $part"
echo "Снимаю заголовок (нужен root) и шифрую в $out"
# cryptsetup использует O_EXCL: путь назначения должен ещё не существовать.
sudo "$(command -v cryptsetup)" luksHeaderBackup "$part" \
  --header-backup-file "$header" --batch-mode
sudo "$(command -v chown)" "$(id -u):$(id -g)" "$header"
gpg --symmetric --cipher-algo AES256 -o "$encrypted" "$header"
[[ -s $encrypted ]] || { echo "GPG не создал резервную копию." >&2; exit 1; }
mv -T -n -- "$encrypted" "$out"
[[ ! -e $encrypted ]] || { echo "Файл уже существует: $out" >&2; exit 1; }

echo "Готово: $out"
echo "Проверка: gpg --decrypt '$out' >/dev/null"
echo "Храни отдельно от диска. Старый пароль остаётся действительным с этой копией."
