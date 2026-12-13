# Шифрованная копия ключей Secure Boot.

umask 077
dest=${1:-}
if [[ -z $dest ]]; then
  echo "Использование: secureboot-backup <каталог-назначения>" >&2
  echo "Например: secureboot-backup /run/media/$USER/USB" >&2
  exit 2
fi
[[ -d $dest && -w $dest ]] || { echo "Каталог недоступен для записи: $dest" >&2; exit 1; }

out="$dest/secureboot-$(date +%F-%H%M%S).tar.gz.gpg"
[[ ! -e $out ]] || { echo "Файл уже существует: $out" >&2; exit 1; }
work=$(mktemp -d "$dest/.secureboot.XXXXXX")
trap 'rm -rf "$work"' EXIT
encrypted=$work/secureboot.tar.gz.gpg

echo "Читаю /etc/secureboot (нужен root) и шифрую в $out"
sudo "$(command -v tar)" -czf - -C /etc secureboot \
  | gpg --symmetric --cipher-algo AES256 -o "$encrypted"
[[ -s $encrypted ]] || { echo "GPG не создал резервную копию." >&2; exit 1; }
mv -T -n -- "$encrypted" "$out"
[[ ! -e $encrypted ]] || { echo "Файл уже существует: $out" >&2; exit 1; }
echo "Готово: $out"
echo "Проверка: gpg --decrypt '$out' | tar -tzf -"
