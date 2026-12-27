"""了承済みの試験を引き継ぐ再試験の比較実験（Suisan-dev/domaid#390）の集計。入力は CSV で、domaid 本体には接続しない。"""

import csv, sys, math
from pathlib import Path
from collections import Counter
from statistics import median

fields = "組ID 条件 群 順番 修正前 対象版 試験版 要求ID 実行 比較先 同等性 比較表示 AI送信回数 所要秒 手修正数 根拠".split()
conditions = {
    "改善あり": ("満たす", "解消"),
    "改善なし": ("満たさない", "継続"),
    "記録不足": ("未確認", "未確認"),
}


def plan():
    for j, c in enumerate(conditions):
        for i in range(5):
            for pos, g in enumerate("AB" if (5 * j + i) % 2 == 0 else "BA", 1):
                yield dict(zip(fields, [f"P{5 * j + i + 1:02d}", c, g, str(pos), "満たさない"] + [""] * 11))


def write(path, rows):
    with open(path, "x", encoding="utf-8-sig", newline="") as f:
        w = csv.DictWriter(f, fields)
        w.writeheader()
        w.writerows(rows)


def state(r):
    if not any(r[k] for k in fields[5:]):
        return "未記入"
    if not all(r[k] for k in fields[5:]):
        raise ValueError("記入途中。測れない負担には NA を入力")
    if r["実行"] not in ("実行", "未実行"):
        raise ValueError("実行")
    if r["比較先"] not in ("満たす", "満たさない", "未確認", "未実行"):
        raise ValueError("比較先")
    if r["同等性"] not in ("同等", "別条件", "不明"):
        raise ValueError("同等性")
    if r["比較表示"] not in ("解消", "継続", "未確認", "対応なし", "未実行"):
        raise ValueError("比較表示")
    if (r["実行"] == "未実行") != (r["比較先"] == "未実行"):
        raise ValueError("実行と比較先が矛盾")
    for k in fields[12:15]:
        if r[k] == "NA":
            continue
        x = float(r[k]) if k == "所要秒" else int(r[k])
        if not math.isfinite(x) or x < 0:
            raise ValueError(k)
    if r["実行"] == "未実行":
        return "未実行"
    if r["同等性"] != "同等":
        return "対応要確認"
    return "正解" if (r["比較先"], r["比較表示"]) == conditions[r["条件"]] else "不一致"


def analyze(rows):
    ref = {(r["組ID"], r["群"]): r for r in plan()}
    got = {}
    for r in rows:
        key = r["組ID"], r["群"]
        if key not in ref or key in got:
            raise ValueError(str(key) + " 組・群が不正または重複")
        if any(r[k] != ref[key][k] for k in fields[:5]):
            raise ValueError(str(key) + " 固定列に変更")
        if set(r) != set(fields) or None in r.values():
            raise ValueError(str(key) + " 列数")
        try:
            got[key] = (r, state(r))
        except ValueError as e:
            raise ValueError(str(key) + " " + str(e)) from e
    if got.keys() != ref.keys():
        raise ValueError("計画の30行をすべて残してください")
    out = []
    for c in conditions:
        ids = [i for i, g in ref if ref[i, g]["条件"] == c and g == "A"]
        out.append("【" + c + "】")
        for g in "AB":
            sub = [got[i, g] for i in ids]
            cnt = Counter(st for _, st in sub)
            total = 5 - cnt["未記入"]
            if not total:
                out.append(g + "  未記入 5/5")
                continue
            false = sum(r["比較表示"] == "解消" and st != "正解" for r, st in sub)
            other = sum(r["比較先"] == "満たす" and r["比較表示"] != "解消" for r, st in sub)
            out.append(
                f"{g}  記入 {total}/5、正解 {cnt['正解']}/5、不適切な解消 {false}/5、単体で満たすが解消表示なし {other}/5、未実行 {cnt['未実行']}/5、対応要確認 {cnt['対応要確認']}/5"
            )
        count = Counter()
        for i in ids:
            a, b = [got[i, g][1] for g in "AB"]
            label = (
                "記入待ち"
                if "未記入" in (a, b)
                else ("両方" if b == "正解" else "Aのみ")
                if a == "正解"
                else ("Bのみ" if b == "正解" else "両方とも不正解")
            )
            count[label] += 1
        out.append(
            "正解した群　"
            + "、".join(f"{k} {count[k]}" for k in ("Aのみ", "Bのみ", "両方", "両方とも不正解", "記入待ち"))
        )
    for g in "AB":
        for k in fields[12:15]:
            nums = [
                float(r[k])
                for (i, grp), (r, st) in got.items()
                if grp == g and st != "未記入" and r[k] != "NA"
            ]
            if nums:
                out.append(f"{g}  {k}の中央値 {median(nums):g}（記録 {len(nums)}/15）")
    return "\n".join(out)


if __name__ == "__main__":
    p = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).with_name("plan.csv")
    with p.open(encoding="utf-8-sig", newline="") as f:
        print(analyze(list(csv.DictReader(f))))
