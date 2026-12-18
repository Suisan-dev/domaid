# プロジェクト用スキル

| スキル | 何をするか | いつ使うか |
| :--- | :--- | :--- |
| [unit](unit/SKILL.md) | 作業単位を同じ手順で始め（`start`）、同じ条件で終える（`done`） | 一覧の1行の作業を始める・再開する・終えるとき |
| [test-design](test-design/SKILL.md) | 設計書からテスト設計を作る・見直す | テストを書く前 |
| [api-implement](api-implement/SKILL.md) | テスト設計の ID に沿ってテストを先に書き、通るように実装する | テスト設計が決まった後 |
| [swarm](swarm/SKILL.md) | 1つの依頼を担当のパスが重ならないタスクに分け、複数のエージェントで並列に実装する | 大きな依頼を分担するとき（`docs/swarm.md`） |

## 1単位の流れ

```
/unit start No.xx → /test-design No.xx → /api-implement No.xx → /unit done No.xx
```

| 手順 | 止まる場所 | コミット |
| :--- | :--- | :--- |
| `/unit start` | ブランチとテスト設計の雛形を作ったあと | なし |
| `/test-design` | テスト設計と「決めること」の一覧を出したあと | `docs(...)` |
| `/api-implement` | テストを書いて落ちることを確かめたあと、実装して確認を通したあと | `test(...)`、`feat(...)` |
| `/unit done` | 完了の条件の表と PR の本文の案を出したあと | なし |

決まりの本体は [docs/作業単位.md](../../docs/作業単位.md)、文書の層は [docs/README.md](../../docs/README.md)。
