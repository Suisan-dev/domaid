import unittest
from score import analyze, plan, state


class Study(unittest.TestCase):
    def setUp(self):
        self.rows = list(plan())
        self.a = self.rows[0]
        self.a.update(
            対象版="demo",
            試験版="T1",
            要求ID="R1",
            実行="実行",
            比較先="満たす",
            同等性="同等",
            比較表示="解消",
            AI送信回数="0",
            所要秒="0.3",
            手修正数="0",
            根拠="demo-only",
        )

    def test_zero_calls(self):
        self.assertEqual(state(self.a), "正解")

    def test_plan(self):
        self.assertEqual(len(self.rows), 30)
        self.assertEqual(analyze(self.rows).count("記入待ち 5"), 3)
        self.assertIn("正解 1/5", analyze(self.rows))

    def test_missing(self):
        with self.assertRaises(ValueError):
            analyze(self.rows[1:])

    def test_duplicate(self):
        with self.assertRaises(ValueError):
            analyze(self.rows + [self.a])

    def test_unexecuted(self):
        self.a.update(実行="未実行", 比較先="未実行", 比較表示="未実行")
        self.assertIn("未実行 1/5", analyze(self.rows))

    def test_mismatch(self):
        self.a["同等性"] = "別条件"
        self.assertIn("不適切な解消 1/5", analyze(self.rows))

    def test_bad_count(self):
        self.a["AI送信回数"] = "-2"
        with self.assertRaises(ValueError):
            analyze(self.rows)

    def test_wrong_order(self):
        self.a["順番"] = "2"
        with self.assertRaises(ValueError):
            analyze(self.rows)

    def test_control(self):
        for i in [10, 20]:
            self.rows[i].update({k: v for k, v in self.a.items() if k not in list(self.a)[:5]})
        self.assertEqual(analyze(self.rows).count("不適切な解消 1/5"), 2)
        self.rows[10].update(比較先="満たさない", 比較表示="継続")
        self.rows[20].update(比較先="未確認", 比較表示="未確認")
        self.assertEqual(analyze(self.rows).count("正解 1/5"), 3)

    def test_no_mapping(self):
        self.a["比較表示"] = "対応なし"
        self.assertIn("単体で満たすが解消表示なし 1/5", analyze(self.rows))

    def test_contradiction(self):
        self.a["比較先"] = "未実行"
        with self.assertRaises(ValueError):
            analyze(self.rows)

    def test_pair(self):
        self.rows[1].update({k: v for k, v in self.a.items() if k not in list(self.a)[:5]})
        self.assertIn("両方 1", analyze(self.rows))
