"""Автономные проверки на синтетическом репозитории, без сети и Rust."""

import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = """# N12 — пример
| Готово | Карточка | Зависит от |
| --- | --- | --- |
| ☑ | [N12r0](N12r0.md) | — |
| ☑ | [N12r1](N12r1.md) | r0 |
| ☐ | [N12a](N12a.md) | N12r0–r1 |
| ☐ | [N12b](N12b.md) | a, r1 |
"""


class DocsTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        self.env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
        self.git("init", "-q")
        self.write("AGENTS.md", "# Правила\n")
        self.write("native/README.md", "**Текущий пакет:** [N12](tasks/N12.md)\n")
        for name in ("architecture", "development", "testing"):
            self.write(f"native/docs/{name}.md", "# Документ\n")
        self.write("native/tasks/N12.md", PACKAGE)
        for card in ("N12r0", "N12r1", "N12a", "N12b"):
            self.write(f"native/tasks/{card}.md", f"# {card} — пример\n")

    def git(self, *args):
        subprocess.run(["git", *args], cwd=self.root, env=self.env, check=True)

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def check_docs(self, status, *messages, hook=False):
        cmd = [sys.executable, ROOT / "verification/check-docs.py"]
        if hook:
            cmd = ["git", "-c", "core.hooksPath=.githooks", "hook", "run", "pre-commit"]
        run = subprocess.run(cmd, cwd=self.root, env=self.env, text=True,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.assertEqual(run.returncode, status, run.stdout)
        for message in messages:
            self.assertIn(message, run.stdout)

    def test_links_anchors_and_examples(self):
        self.write("README.md", "# Обзор КТ\n# Обзор КТ\n[тест](#обзор-кт-1)\n"
                   "[внешняя](https://example.org)\n```\n[пример](missing.md)\n```\n")
        self.check_docs(0, "Контекст N12a", "предупреждений: 0")
        self.write("README.md", "[1](missing.md) [2](native/README.md#нет)\n")
        self.check_docs(1, "нет цели missing.md", "нет якоря")

    def test_budgets(self):
        for text, status in [("я\n" * 121, 0), ("я\n" * 151, 1),
                             ("я" * 7201, 0), ("я" * 9001, 1)]:
            with self.subTest(size=len(text)):
                self.write("AGENTS.md", text)
                self.check_docs(status, "Ошибка:" if status else "Предупреждение:")

    def test_history_and_requirements_are_not_capped(self):
        self.write("native/docs/history/N12.md", "N12a выполнена\n" * 2000)
        self.write("native/tasks/N12a.md", "# N12a\n" + "Условие\n" * 2000)
        self.check_docs(0, "Предупреждение: N12a: обязательный контекст")

    def test_status_and_module(self):
        self.write("native/docs/architecture.md", "Активная карточка — [N12a](../tasks/N12a.md)\n"
                   "`tests/unknown.rs`\n")
        self.check_docs(1, "статус карточки", "нет модуля tests/unknown.rs")

    def test_dependencies_and_table(self):
        for before, after, error in [
            ("a, r1", "b", "более поздней N12b"),
            ("N12r0–r1", "N12r0–r2", "более поздней N12r2"),
            ("☐ | [N12b]", "☑ | [N12b]", "до завершения N12a"),
            ("[N12a](N12a.md)", "[N12b](N12b.md)", "повтор"),
            ("[N12b](N12b.md)", "[N12b](N12a.md)", "неверная строка"),
        ]:
            with self.subTest(after=after):
                self.write("native/tasks/N12.md", PACKAGE.replace(before, after))
                self.check_docs(1, error)

    def test_closed_package_and_next_package(self):
        self.write("native/tasks/N12.md", PACKAGE.replace("☐", "☑"))
        self.check_docs(0, "Пакет закрыт")
        self.write("native/tasks/N13.md", PACKAGE.replace("N12", "N13").replace("— |", "N12 |"))
        for card in ("N13r0", "N13r1", "N13a", "N13b"):
            self.write(f"native/tasks/{card}.md", f"# {card} — пример\n")
        self.write("native/README.md", "**Текущий пакет:** [N13](tasks/N13.md)\n")
        self.check_docs(0, "Контекст N13a")
        self.write("native/tasks/N12.md", PACKAGE)
        self.check_docs(1, "до завершения N12")

    def test_missing_and_orphan_cards(self):
        (self.root / "native/tasks/N12a.md").unlink()
        self.write("native/tasks/N12c.md", "# N12c\n")
        self.check_docs(1, "нет файла N12a", "в таблице нет N12c")

    def test_hook_checks_index_not_worktree(self):
        for name in (".githooks/pre-commit", "verification/check-docs.py"):
            (self.root / name).parent.mkdir(exist_ok=True)
            shutil.copy(ROOT / name, self.root / name)
        self.write("AGENTS.md", "[ссылка](missing.md)\n")
        self.git("add", ".")
        self.write("missing.md", "# Добавлен только в рабочем дереве\n")
        self.check_docs(0)
        self.check_docs(1, "нет цели missing.md", hook=True)
        self.git("add", "missing.md")
        (self.root / "missing.md").unlink()
        self.check_docs(0, "ошибок: 0", hook=True)
        self.check_docs(1, "нет цели missing.md")


if __name__ == "__main__":
    unittest.main()
