#!/usr/bin/env python3
"""作業単位を毎回同じ形で始めるための雛形を作る。

一覧（docs/基本設計/API一覧.md など）の行から、テスト設計のファイルを雛形から作り、
ブランチ名・コミットの形・次にやることを表示する。git の操作はしない（表示だけ）。

使い方:
  python3 scripts/new_unit.py --no 510 --name バックアップ --doc 事例 --slug case-backup
  python3 scripts/new_unit.py --no 510 --name バックアップ --doc 事例 --slug case-backup --dry-run

  --no    一覧の番号（3桁にそろえる）
  --name  一覧の名前（テスト設計のファイル名と見出しに使う）
  --doc   詳細設計の文書名（docs/詳細設計/API設計/<doc>.md、docs/テスト設計/<doc>/）
  --slug  ブランチ名に使う英語（小文字・ハイフン）
"""

from __future__ import annotations

import argparse
import datetime as dt
import re
import sys
from pathlib import Path

TEST_DESIGN_DIR = Path("docs/テスト設計")
TEMPLATE = TEST_DESIGN_DIR / "_テンプレート.md"
# 単位の一覧。docs/作業単位.md の「1単位とは」の表に、画面一覧などほかの一覧を足したら、ここにも足す
LIST_FILES = [Path("docs/基本設計/API一覧.md"), Path("docs/基本設計/機能一覧.md")]  # API と、CLI のコマンド・画面
SLUG_RE = re.compile(r"^[a-z0-9]+(-[a-z0-9]+)*$")
BAD_NAME_RE = re.compile(r"[\\/:*?\"<>|\s]")


def find_in_list(no3: str) -> tuple[Path, str] | None:
    """一覧に、その番号の行があるかを探す。"""
    for path in LIST_FILES:
        if not path.is_file():
            continue
        for line in path.read_text(encoding="utf-8").splitlines():
            cells = [c.strip() for c in line.strip("|").split("|")]
            if line.startswith("|") and cells and cells[0] in {no3, f"No.{no3}", str(int(no3))}:
                return path, line.strip()
    return None


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--no", required=True)
    p.add_argument("--name", required=True)
    p.add_argument("--doc", required=True)
    p.add_argument("--slug", required=True)
    p.add_argument("--dry-run", action="store_true", help="ファイルを作らず、作るものだけ表示する")
    a = p.parse_args()

    errors: list[str] = []
    if not a.no.isdigit() or len(a.no) > 3:
        errors.append(f"--no は3桁までの数字にする: {a.no}")
    if not SLUG_RE.match(a.slug):
        errors.append(f"--slug は小文字の英数字とハイフンにする: {a.slug}")
    for label, value in (("--name", a.name), ("--doc", a.doc)):
        if BAD_NAME_RE.search(value) or value in {".", ".."}:
            errors.append(f"{label} に空白や / などの記号は使えない: {value}")
    if not TEMPLATE.is_file():
        errors.append(f"雛形がない: {TEMPLATE}")
    if errors:
        for e in errors:
            print(f"NG  {e}", file=sys.stderr)
        return 1

    no3 = a.no.zfill(3)
    no_int = int(no3)
    target = TEST_DESIGN_DIR / a.doc / f"No.{no3}_{a.name}.md"
    branch = f"feature/{a.slug}-no{no_int}"

    hit = find_in_list(no3)
    if hit is None:
        print(f"NG  一覧（{', '.join(str(x) for x in LIST_FILES)}）に No.{no3} の行がない。先に一覧へ足す", file=sys.stderr)
        return 1
    print(f"一覧: {hit[0]}\n  {hit[1]}")

    existing = sorted(TEST_DESIGN_DIR.rglob(f"No.{no3}_*.md"))
    if existing:
        print(f"テスト設計は既にある（作らない）: {existing[0]}")
    else:
        today = dt.date.today().isoformat()
        text = TEMPLATE.read_text(encoding="utf-8")
        text = (
            text.replace("No.<3桁> <API名>", f"No.{no3} {a.name}", 1)
            .replace("<文書名>", a.doc)
            .replace("No.<番号>", f"No.{no_int}")
            .replace("<YYYY-MM-DD>", today)
            .replace("<000>-", f"{no3}-")
        )
        if a.dry_run:
            print(f"作る（--dry-run なので作らない）: {target}")
        else:
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(text, encoding="utf-8")
            print(f"作った: {target}")

    print(
        "\n次にやること（git の操作はしていない）:\n"
        f"  git fetch origin && git switch -c {branch} origin/main\n"
        f"  /test-design No.{no_int}\n"
        f"  /api-implement No.{no_int}\n"
        f"  /unit done No.{no_int}\n"
        "\nコミットの形:\n"
        f"  docs(<領域>): {a.name}(No.{no_int})のテスト設計を作り、決めごとを設計書に書く\n"
        f"  test(<領域>): {a.name}(No.{no_int})のテストを先に書く\n"
        f"  feat(<領域>): {a.name}(No.{no_int})を実装する"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
