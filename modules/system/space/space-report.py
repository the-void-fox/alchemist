#!/usr/bin/env python3
"""Read-only report for installed Nix packages; sizes are NAR estimates."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

MANIFEST = "/etc/space-report-packages.json"
SYSTEM = "/run/current-system"


def size_str(size):
    value = float(size)
    for unit in ("Б", "КиБ", "МиБ", "ГиБ", "ТиБ"):
        if value < 1024 or unit == "ТиБ":
            return f"{value:.1f} {unit}" if unit != "Б" else f"{size} Б"
        value /= 1024


def color(size, text, enabled):
    # Абсолютная шкала, чтобы цвет был сопоставим между запусками.
    if not enabled:
        return text
    code = 196 if size >= 2 * 1024**3 else 208 if size >= 1024**3 else 220 if size >= 256 * 1024**2 else 114
    return f"\033[38;5;{code}m{text}\033[0m"


def path_info(paths):
    result = subprocess.run(
        ["nix", "--offline", "path-info", "--json", "--recursive", *paths],
        text=True, stdout=subprocess.PIPE, check=True,
    )
    data = json.loads(result.stdout)
    # Старые Nix возвращают объект по путям, новые — список с полем path.
    if isinstance(data, list):
        data = {item["path"]: item for item in data}
    if not isinstance(data, dict):
        raise ValueError("неожиданный формат nix path-info")
    return data


def closure(root, graph):
    result = set()
    stack = [root]
    while stack:
        path = stack.pop()
        if path in result:
            continue
        if path not in graph:
            raise ValueError(f"Nix не вернул данные о {path}")
        result.add(path)
        stack.extend(graph[path]["references"])
    return result


def total(paths, graph):
    return sum(graph[path]["narSize"] for path in paths)


def parse_flatpak_size(text):
    match = re.fullmatch(r"\s*([0-9]+(?:\.[0-9]+)?)\s*([KMGT]?i?B|bytes?)\s*", text, re.I)
    if not match:
        return None
    number, unit = match.groups()
    unit = unit.upper()
    if unit in ("B", "BYTE", "BYTES"):
        return int(float(number))
    power = "KMGT".index(unit[0]) + 1
    return int(float(number) * (1024 if "I" in unit else 1000) ** power)


def flatpaks(limit, use_color):
    if not shutil.which("flatpak"):
        print("\nFlatpak: команда не установлена.")
        return
    env = dict(os.environ, LC_ALL="C")
    result = subprocess.run(
        ["flatpak", "list", "--app", "--columns=application,installation,size"],
        env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    )
    print("\n══ Flatpak: размер приложения по данным Flatpak ══")
    if result.returncode:
        print("  Не удалось получить список:", result.stderr.strip(), file=sys.stderr)
        return
    if not result.stdout.strip():
        print("  Нет установленных приложений.")
        return
    # Flatpak печатает собственные размеры; runtime и данные сюда не входят.
    rows = []
    for line in result.stdout.splitlines():
        columns = line.split("\t")
        if len(columns) != 3:
            print(f"  Не удалось разобрать строку Flatpak: {line}", file=sys.stderr)
            continue
        name, installation, text = columns
        rows.append((parse_flatpak_size(text), name, installation, text))
    rows.sort(key=lambda row: (row[0] is None, -(row[0] or 0), row[1]))
    for size, name, installation, text in rows[:limit]:
        label = color(size, text, use_color) if size is not None else text
        print(f"  {label}  {name}  ({installation})")
    if limit is not None and len(rows) > limit:
        print(f"  ... ещё {len(rows) - limit}; полный список: space-report --all")


def report(manifest, system, limit, use_color):
    with open(manifest, encoding="utf-8") as stream:
        groups = json.load(stream)
    roots = {os.path.realpath(system)}
    for packages in groups.values():
        roots.update(item["path"] for item in packages)
    graph = path_info(sorted(roots))

    print("ОТЧЁТ О МЕСТЕ — активная конфигурация (без удаления файлов)")
    print("Размер Nix — оценка по NAR: программа + зависимости, не точный размер на диске.")
    print("Общие зависимости входят в несколько программ и групп: размеры нельзя складывать.")
    print("Цвет: зелёный < 256 МиБ, жёлтый ≥ 256 МиБ, оранжевый ≥ 1 ГиБ, красный ≥ 2 ГиБ.")
    all_paths = set()
    for key, title in (("system", "Системные пакеты"), ("home", "Программы Home Manager")):
        entries = {}
        for item in groups[key]:
            entries.setdefault(item["path"], item["name"])
        rows = []
        group_paths = set()
        for path, name in entries.items():
            paths = closure(path, graph)
            group_paths.update(paths)
            rows.append((total(paths, graph), name, path))
        all_paths.update(group_paths)
        print(f"\n══ {title}: {size_str(total(group_paths, graph))} уникальных путей Nix ══")
        print("  Размер с зависимостями  Программа (версия / store path)")
        for size, name, path in sorted(rows, key=lambda row: (-row[0], row[1], row[2]))[:limit]:
            label = color(size, f"{size_str(size):>12}", use_color)
            print(f"  {label}  {name}  [{Path(path).name}]")
        if limit is not None and len(rows) > limit:
            print(f"  ... ещё {len(rows) - limit}; полный список: space-report --all")
    print(f"\nОбе группы вместе (без двойного счёта путей): {size_str(total(all_paths, graph))}")

    # Службы и ядро могут не входить в systemPackages; отдельные крупные пути
    # помогают их заметить, не выдавая зависимости за приложения.
    system_paths = closure(os.path.realpath(system), graph)
    print(f"\n══ Крупнейшие отдельные пути текущей системы (без зависимостей) ══")
    largest = sorted(system_paths, key=lambda path: (-graph[path]["narSize"], path))
    for path in largest[:limit]:
        size = graph[path]["narSize"]
        label = color(size, f"{size_str(size):>12}", use_color)
        print(f"  {label}  {Path(path).name}")
    print(f"  Все пути текущей системы вместе: {size_str(total(system_paths, graph))}")
    flatpaks(limit, use_color)
    print("\nНе учтены старые поколения, кэш сборок, Flatpak runtime, игры, модели и другие данные пользователей.")
    print("Удаление пакета не обязательно освободит весь показанный размер: зависимости и старые поколения могут его удерживать.")
    print("Команда ничего не удаляет. Для поиска больших данных проверь также ~/.local/share и ~/.cache.")


def main():
    parser = argparse.ArgumentParser(description="Показать, какие программы и пути Nix занимают больше всего места.")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--all", action="store_true", help="показать все программы и пути")
    group.add_argument("--limit", type=int, default=20, metavar="N", help="строк в каждом списке (по умолчанию 20)")
    args = parser.parse_args()
    if args.limit < 1:
        parser.error("--limit должен быть больше нуля")
    try:
        report(MANIFEST, SYSTEM, None if args.all else args.limit, sys.stdout.isatty() and "NO_COLOR" not in os.environ)
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as error:
        print(f"Ошибка отчёта: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
