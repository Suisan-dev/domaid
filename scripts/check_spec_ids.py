#!/usr/bin/env python3
"""テスト設計（docs/テスト設計/）のIDと、テストコードに付けたIDの対応を確かめる。

確かめること:
  1. テスト設計のIDの形式（{No.3桁}[略号]-{分類}{連番2桁}）と、ファイル名の番号との一致、重複
  2. テストに付けたIDが、テスト設計にあるか
  3. テストを書き始めたAPI（そのAPIのIDが1つでもテストにある）で、テスト設計のIDにテストがあるか
     （tests/spec_pending.txt に載せたID、実環境で確かめるR、は除く）
  4. spec_pending.txt のIDがテスト設計にあり、まだテストがないか

テストへのIDの付け方（どれでも読める）:
  Python:              @pytest.mark.spec("012-B03", "012-D01")
  TypeScript/Swift/Rust: テストの直前に  // spec: 012-B03 012-D01
  そのほか:            # spec: 012-B03

使い方:
  python3 scripts/check_spec_ids.py                 # すべて確かめる
  python3 scripts/check_spec_ids.py --format-only   # 1. だけ（コミット時のフック用）
  python3 scripts/check_spec_ids.py --tests tests --tests apps/api/tests
"""

from __future__ import annotations

import argparse
import re
import sys
from collections import defaultdict
from pathlib import Path

SPEC_DIR = Path("docs/テスト設計")
PENDING_FILE = Path("tests/spec_pending.txt")
DEFAULT_TEST_DIRS = ["tests", "src", "tools"]  # domaid: Rust の単体・結合と、tools/ の node --test・画面の試験
TEST_SUFFIXES = {".py", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".swift", ".rs", ".kt", ".dart"}
SKIP_DIRS = {"node_modules", ".venv", "venv", ".git", "build", "dist", "target", ".build", "__pycache__"}
SKIP_SPEC_FILES = {"README.md", "_テンプレート.md"}

ID_RE = re.compile(r"^(?P<no>\d{3}[a-z]?)-(?P<cat>[NVABESDR])(?P<seq>\d{2})$")
# 表の1列目がこの形なら、テストパターンの行とみなす。正しい形（ID_RE）より広くとり、
# 012-N1・012-n01・012-N001 のような書き誤りを読み飛ばさずにエラーにする
ID_LIKE_RE = re.compile(r"\d{1,4}[A-Za-z]?-[A-Za-z]{1,3}\d{1,4}")
FILE_NO_RE = re.compile(r"^No\.(\d{3})")
PYTEST_MARK_RE = re.compile(r"mark\.spec\(([^)]*)\)")
COMMENT_MARK_RE = re.compile(r"(?://|#)\s*spec:\s*(.+)")
QUOTED_RE = re.compile(r"[\"']([^\"']+)[\"']")


def read_spec_ids(spec_dir: Path) -> tuple[dict[str, Path], list[str]]:
    """テスト設計の表の1列目にあるIDを集める。戻り値は (ID→ファイル, エラー)。"""
    ids: dict[str, Path] = {}
    errors: list[str] = []
    if not spec_dir.is_dir():
        return ids, errors
    for path in sorted(spec_dir.rglob("*.md")):
        if path.name in SKIP_SPEC_FILES or "html" in path.parts:
            continue
        file_no = FILE_NO_RE.match(path.name)
        for lineno, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if not line.startswith("|"):
                continue
            first = line.strip("|").split("|")[0].strip().strip("`")
            if not ID_LIKE_RE.fullmatch(first):
                continue
            m = ID_RE.match(first)
            where = f"{path}:{lineno}"
            if m is None:
                errors.append(f"{where}: IDの形式が違う（{{番号3桁}}-{{分類}}{{連番2桁}}。分類はN/V/A/B/E/S/D/R）: {first}")
                continue
            if file_no and not m.group("no").startswith(file_no.group(1)):
                errors.append(f"{where}: ファイル名の番号（No.{file_no.group(1)}）とIDの番号が違う: {first}")
            if first in ids:
                errors.append(f"{where}: IDが重複している（最初は {ids[first]}）: {first}")
                continue
            ids[first] = path
    return ids, errors


def iter_test_files(dirs: list[str]):
    for d in dirs:
        root = Path(d)
        if not root.is_dir():
            continue
        for path in root.rglob("*"):
            if path.suffix not in TEST_SUFFIXES or not path.is_file():
                continue
            if any(part in SKIP_DIRS for part in path.parts):
                continue
            yield path


def read_test_ids(dirs: list[str]) -> dict[str, list[str]]:
    """テストに付けたIDを集める。戻り値は ID→[場所]。"""
    found: dict[str, list[str]] = defaultdict(list)
    seen: set[Path] = set()
    for path in iter_test_files(dirs):
        if path in seen:
            continue
        seen.add(path)
        try:
            text = path.read_text(encoding="utf-8")
        except (UnicodeDecodeError, OSError):
            continue
        for lineno, line in enumerate(text.splitlines(), 1):
            values: list[str] = []
            for m in PYTEST_MARK_RE.finditer(line):
                values += QUOTED_RE.findall(m.group(1))
            m = COMMENT_MARK_RE.search(line)
            if m:
                values += re.split(r"[\s,]+", m.group(1).strip())
            for v in values:
                v = v.strip()
                if v:
                    found[v].append(f"{path}:{lineno}")
    return found


def read_pending(path: Path) -> tuple[dict[str, str], list[str]]:
    pending: dict[str, str] = {}
    errors: list[str] = []
    if not path.is_file():
        return pending, errors
    for lineno, raw in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split(maxsplit=1)
        sid = parts[0]
        if not ID_RE.match(sid):
            errors.append(f"{path}:{lineno}: IDの形式が違う: {sid}")
            continue
        if len(parts) < 2:
            errors.append(f"{path}:{lineno}: 理由が書かれていない: {sid}")
        pending[sid] = parts[1] if len(parts) > 1 else ""
    return pending, errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--tests", action="append", help="テストを探すフォルダ（複数可）")
    parser.add_argument("--format-only", action="store_true", help="テスト設計の形式だけを確かめる")
    args = parser.parse_args()

    spec_ids, errors = read_spec_ids(SPEC_DIR)
    if args.format_only:
        return report(errors, f"テスト設計のID {len(spec_ids)} 件の形式を確かめた")

    test_ids = read_test_ids(args.tests or DEFAULT_TEST_DIRS)
    pending, pending_errors = read_pending(PENDING_FILE)
    errors += pending_errors

    for sid, places in sorted(test_ids.items()):
        if not ID_RE.match(sid):
            errors.append(f"{places[0]}: テストのIDの形式が違う: {sid}")
        elif sid not in spec_ids:
            errors.append(f"{places[0]}: テスト設計にないID: {sid}")

    started = {ID_RE.match(s).group("no") for s in test_ids if ID_RE.match(s) and s in spec_ids}
    missing = [
        s for s in sorted(spec_ids)
        if ID_RE.match(s).group("no") in started
        and ID_RE.match(s).group("cat") != "R"
        and s not in test_ids
        and s not in pending
    ]
    for s in missing:
        errors.append(f"{spec_ids[s]}: テストがない（後回しなら {PENDING_FILE} に理由つきで載せる）: {s}")

    for sid in sorted(pending):
        if sid not in spec_ids:
            errors.append(f"{PENDING_FILE}: テスト設計にないID: {sid}")
        elif sid in test_ids:
            errors.append(f"{PENDING_FILE}: テストがあるので一覧から消す: {sid}")

    covered = sum(1 for s in spec_ids if s in test_ids)
    summary = (
        f"テスト設計 {len(spec_ids)} 件、うちテストあり {covered} 件、後回し {len(pending)} 件。"
        f"テストを書き始めたAPI {len(started)} 本"
    )
    return report(errors, summary)


def report(errors: list[str], summary: str) -> int:
    for e in errors:
        print(f"NG  {e}", file=sys.stderr)
    print(summary)
    if errors:
        print(f"NG {len(errors)} 件", file=sys.stderr)
        return 1
    print("OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
