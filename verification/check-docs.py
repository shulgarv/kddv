"""Проверка документации KDDV в рабочем дереве или в индексе Git."""

import argparse
import posixpath
import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import unquote

# Мягкий и жёсткий пределы: строки, затем символы (не байты).
BUDGETS = {
    "AGENTS.md": (120, 150, 7200, 9000),
    "native/README.md": (150, 180, 9000, 10800),
    "native/docs/architecture.md": (150, 200, 9000, 12000),
    "native/docs/testing.md": (160, 220, 9600, 13200),
    "native/docs/development.md": (80, 120, 4800, 7200),
}
CONTEXT_WARNING = 15000
TASKS = "native/tasks/"
ROW = re.compile(r"\|\s*([☑☐])\s*\|\s*\[(N\d+[a-z]+\d*)\b[^]]*]\(\2\.md\)\s*\|\s*([^|]+)\|")
STATUS = re.compile(
    r"(?:активная|следующая)\s+(?:карточка|задача)\s*[:—-]?\s*N\d+[a-z]+"
    r"|\bN\d+[a-z]+\d*\s*[:—-]?\s*(?:[✓☑☐]|выполнен|заверш[её]н|готов[ао]?\b)", re.I
)


def git(*args):
    return subprocess.check_output(["git", *args]).decode("utf-8")


def snapshot(staged):
    options = [] if staged else ["--others", "--exclude-standard"]
    files = set(git("ls-files", "-z", "--cached", *options).split("\0")) - {""}
    if not staged:
        files = {f for f in files if Path(f).is_file() and not Path(f).is_symlink()}
    docs = {}
    for path in sorted(files):
        if path.endswith(".md"):
            docs[path] = git("show", ":" + path) if staged else Path(path).read_text(encoding="utf-8")
    return files, docs


def prose(text):
    """Исключить примеры кода, сохранив номера строк."""
    fence = None
    for number, line in enumerate(text.splitlines(), 1):
        if fence:
            if line.strip().startswith(fence):
                fence = None
        elif match := re.match(r"\s*(```+|~~~+)", line):
            fence = match[1]
        else:
            yield number, line


def anchors(lines):
    ids = set()
    for _, line in lines:
        if heading := re.match(r"^#{1,6}\s+(.+)", line):
            title = re.sub(r"\[([^]]+)]\([^)]+\)", r"\1", heading[1]).strip()
            base = re.sub(r"[^\w -]", "", title.lower()).replace(" ", "-")
            slug = base
            i = 0
            while slug in ids:
                i += 1
                slug = f"{base}-{i}"
            ids.add(slug)
    return ids


def check_links(files, pages, errors):
    ids = {path: anchors(lines) for path, lines in pages.items()}
    for path, lines in pages.items():
        for number, line in lines:
            plain = re.sub(r"`[^`]*`", "", line)
            for url in re.findall(r"(?:\]\(|^\s*\[[^]]+]:\s*)<?([^>\s)]+)", plain):
                if re.match(r"(?:[a-zA-Z][\w+.-]*:|//)", url):
                    continue
                name, _, fragment = url.partition("#")
                name = unquote(name.split("?")[0])
                base = posixpath.dirname(path)
                target = posixpath.normpath(posixpath.join(base, name)) if name else path
                if target not in files and not any(f.startswith(target + "/") for f in files):
                    errors.append(f"{path}:{number}: нет цели {url}")
                elif fragment and target in ids and unquote(fragment) not in ids[target]:
                    errors.append(f"{path}:{number}: нет якоря {url}")


def dependencies(package, field):
    for part in field.split(","):
        dep = part.strip()
        if dep in ("—", "-"):
            continue
        if not dep.startswith("N"):
            dep = package + dep
        # N10r0–r3 означает все четыре карточки, а не только концы диапазона.
        match = re.fullmatch(r"(N\d+)([a-z]+)(\d+)[–-]\2(\d+)", dep)
        if not match:
            yield dep
            continue
        try:
            first, last = int(match[3]), int(match[4])
        except ValueError:
            yield dep
            continue
        if not 0 <= last - first <= 1000:
            yield dep  # Некорректный диапазон не пройдёт проверку ID.
            continue
        for i in range(first, last + 1):
            yield f"{match[1]}{match[2]}{i}"


def check_packages(docs, pages, errors, warnings):
    tasks = {Path(p).stem: p for p in pages if p.startswith(TASKS)}
    current = [
        match[1] for _, line in pages.get("native/README.md", [])
        if (match := re.search(r"Текущий пакет:.*?\[(N\d+)\b[^]]*\]\(tasks/\1\.md\)", line))
    ]
    if len(current) != 1:
        errors.append("native/README.md: нужна одна ссылка «Текущий пакет»")
    # N06a–N06d1 предшествуют появлению пакетов. Новая карточка без
    # родительского пакета — ошибка, как и удаление таблицы целиком.
    packages = set(current)
    for key, path in tasks.items():
        parent = re.fullmatch(r"(N\d+)[a-z]+\d*", key)
        if parent and parent[1] != "N06":
            packages.add(parent[1])
        if re.fullmatch(r"N\d+", key) and any(
            re.match(r"\|\s*(Готово|☑|☐)", line) for _, line in pages[path]
        ):
            packages.add(key)
    ready = {
        key: not re.search(r"(?im)^(?:# .*?— |\*\*)отложен", docs[path])
        for key, path in tasks.items() if re.fullmatch(r"N\d+", key) and key not in packages
    }
    context = {}
    for package in sorted(packages, key=lambda key: (len(key), key)):
        if package not in tasks:
            errors.append(f"{package}: отсутствует файл пакета")
            continue
        path = tasks[package]
        seen = set()
        in_table = False
        for number, line in pages[path]:
            if re.fullmatch(r"\|\s*Готово\s*\|\s*Карточка\s*\|\s*Зависит от\s*\|\s*", line):
                in_table = True
                continue
            if not line.startswith("|"):
                in_table = False
            if not in_table or re.fullmatch(r"[| :\-]+", line):
                continue
            row = ROW.fullmatch(line.rstrip())
            where = f"{path}:{number}"
            if not row or not re.fullmatch(package + r"[a-z]+\d*", row[2]):
                errors.append(f"{where}: неверная строка таблицы {package}")
                continue
            mark, card, deps = row.groups()
            if card in seen or card not in tasks:
                errors.append(f"{where}: повтор или нет файла {card}")
                continue
            if not re.match(r"# " + card + r"\b", docs[tasks[card]]):
                errors.append(f"{where}: неверный заголовок {card}")
            for dep in dependencies(package, deps):
                if dep not in ready:
                    errors.append(f"{where}: {card} зависит от отсутствующей или более поздней {dep}")
                elif mark == "☑" and not ready[dep]:
                    errors.append(f"{where}: {card} отмечена до завершения {dep}")
            seen.add(card)
            ready[card] = mark == "☑"
            if package in current:
                context[card] = sum(len(docs.get(p, "")) for p in ("AGENTS.md", path, tasks[card]))
        if not seen:
            errors.append(f"{path}: пустой пакет")
        for missing in sorted(k for k in tasks if re.fullmatch(package + r"[a-z]+\d*", k) and k not in seen):
            errors.append(f"{path}: в таблице нет {missing}")
        ready[package] = all(ready[k] for k in seen)
    for card, size in context.items():
        if size > CONTEXT_WARNING:
            warnings.append(f"{card}: обязательный контекст {size} > {CONTEXT_WARNING} символов")
    if context:
        card = next((k for k in context if not ready[k]), None)
        if card:
            print(f"Контекст {card}: {context[card]} символов (правила + пакет + карточка)")
        else:
            print(f"Пакет закрыт. Максимальный контекст: {max(context.values())} символов")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--staged", action="store_true", help="проверить индекс, не рабочие файлы")
    args = parser.parse_args()
    files, docs = snapshot(args.staged)
    pages = {p: list(prose(s)) for p, s in docs.items()}
    errors, warnings = [], []
    for path, (soft, hard, soft_chars, hard_chars) in BUDGETS.items():
        if path not in docs:
            errors.append(f"{path}: обязательный документ отсутствует")
            continue
        lines, chars = len(docs[path].splitlines()), len(docs[path])
        if lines > soft or chars > soft_chars:
            fatal = lines > hard or chars > hard_chars
            limits = (hard, hard_chars) if fatal else (soft, soft_chars)
            (errors if fatal else warnings).append(
                f"{path}: {lines} строк, {chars} символов; пределы {limits[0]} / {limits[1]}"
            )
    for path, lines in pages.items():
        if "/history/" in path:
            continue
        for number, line in lines:
            label = re.sub(r"[`*\[\]]|\([^)]+\.md\)", "", line)
            if STATUS.search(label) or (
                re.match(r"\|\s*[☑☐]", line) and not re.fullmatch(TASKS + r"N\d+\.md", path)
            ):
                errors.append(f"{path}:{number}: статус карточки хранится только в таблице пакета")
            if path in BUDGETS or path == "README.md":
                for module in re.findall(r"`([\w/]+\.rs)`", line):
                    if path == "README.md" and not module.startswith("native/src/"):
                        continue
                    target = module.removeprefix("native/").removeprefix("src/")
                    if "native/src/" + target not in files:
                        errors.append(f"{path}:{number}: нет модуля {module}")
    check_links(files, pages, errors)
    check_packages(docs, pages, errors, warnings)
    for problem in warnings:
        print("Предупреждение:", problem, file=sys.stderr)
    for problem in errors:
        print("Ошибка:", problem, file=sys.stderr)
    print(f"Markdown: {len(docs)} файлов, ошибок: {len(errors)}, предупреждений: {len(warnings)}")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
