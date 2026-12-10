# 医療の見本

domaid を医療の分野で使う見本と、その試験の固定データをまとめたディレクトリ。2026-12-10 に `examples/` の直下から移した。

domaid の本体（`src/`・`ui/`）は、このディレクトリの内容に依存させない（本人の判断、2026-12-10）。本体の単体試験と `tests/` の一部は、ここの見本を架空の固定データとして読む。

| ディレクトリ | 内容 |
| --- | --- |
| `clinic-tasks` | 架空の診療所の連絡タスク管理（`/flow` のデモ） |
| `monshin` | 架空の診療所の問診（`/flow` の自動実行のデモ） |
| `openemr-browser` | OpenEMR の患者登録・SOAP のブラウザ試験。画面で選ぶ試験の一覧（`soap.catalog.json`）を含む |
| `openmrs-browser` | OpenMRS 3 の患者登録のブラウザ試験 |
| `openelis-browser` | OpenELIS Global 2 の患者登録のブラウザ試験 |
| `ohif-browser`・`ohif-build` | OHIF Viewer の画面の観測と、固定した版の構築 |
| `monai-cpu`・`monai-workflow` | MONAI の CPU 推論と、合成画像での学習・保存・再読込 |
| `investigate-live` | OpenELIS を対象に、操作からコードをたどる往復の実行の見本 |

画面で選べる試験の一覧として使うときは、`EEL_RECIPE_DIR=examples/medical` を指定して起動する。過去の実行の記録（`docs/validation-*.md` など）にある `examples/<名前>` は、移す前のパスである。
