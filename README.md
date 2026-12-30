# domaid

## English summary

domaid is an open verification framework with one rule: the AI proposes tests, but only observed execution records decide pass/fail. Results are reported in four separated categories — observed fact, AI estimate, human claim, and unconfirmed — so a reader can see exactly what was actually run.

**Why.** AI agents have made it possible to build software without being able to maintain it or assure its quality, and quality-assurance tooling is rarely offered to individuals. domaid works on two questions: how to assure quality, and how far a developer's responsibility should extend in a world of repeated cyberattacks.

**Where it is going.** Applying domaid to research software is only the first level. The destination is a check that an individual can run before publishing, which catches dangerous initial states before an incident — so that software built with AI by a non-expert does not become a weapon by accident.

**What exists today, and what does not.** Today domaid derives checks from ingested guidelines, runs the target in a test environment, and compares runs before and after a fix. A first pre-publication check exists: `domaid prepublish DIR [--url http://localhost:PORT]` covers five items (default credentials, admin pages/APIs/files reachable without authentication, databases published beyond loopback, secrets in the repository, internal details in error responses), runs without PostgreSQL, the AI agent or an API key, prints in English or Japanese, never reports "safe", and can be run from a browser screen with `domaid prepublish DIR --serve`; it does not start the target itself and its false-positive rate has not been measured ([docs/prepublish-check.md](docs/prepublish-check.md), Japanese). domaid does not yet have a lightweight install for individuals (it needs a source build and does not build on Windows; the rest of domaid also needs PostgreSQL and Docker), a non-Japanese interface outside that one command, or learned retrieval. The gaps are listed in [docs/requirements.md](docs/requirements.md) (Japanese).

Licensed under MIT. Documentation is currently in Japanese; an English getting-started guide is planned.

## AI×実測で行う、ドメイン知識を活かすシステム検証基盤

**分野ごとのガイドライン・規制・公開基準を基に検証を組み立て、対象のアプリを実際に動かして確かめる基盤です。**

AIエージェントがガイドラインとコードを照らし合わせて検証案を作り、検証基盤がアプリを試験環境で動かして、記録した事実だけで判定します。法務担当やQAエンジニアが充分ではない開発組織でも、決まりの多い分野のシステムを作れるようにすることを目指しています。

名前の domaid は domain（専門分野）と aid（支援）を合わせたもので、ドメイン知識を持つ人を支援する基盤という意味です。2026年12月に mugiurushi から改名しました。基盤の本体は特定の分野に依存させず、分野ごとの文書と見本を差し替えて使います。最初に取り組んだ分野は医療です。

## 背景

医療、金融、行政のように決まりの多い分野では、守るべきガイドラインや規制が何重にもあります。既存の大手事業者は過去の導入の知見を活かせますが、新規参入の開発者は、どの要件が自分のシステムに当てはまるのか、それをどう確かめればよいのかを手探りで探すことになり、導入に自信が持てません。

足りない知見は、AIと実測による検証で補えばよい。そうすれば、小さなチームもその分野の現場の力になれる、と考えています。

### 最初の分野：医療

![医療DXの代表例：電子カルテの導入状況](docs/images/hackathon/slide-03.png)

医療DXは急速に進んでおり、電子カルテの周りにも、予約、問診、番号呼び出し、院内の連絡など、多くの情報システムがあります。

![医療システム開発への参入障壁](docs/images/hackathon/slide-08.png)

医療情報システムには、3省2ガイドラインをはじめ、個人情報の保護、診療録の保存、場合によっては医療機器の規制、導入先の接続や運用の条件まで、守るべき決まりが何重にもあります。

## しくみ

![AIエージェントと検証基盤の両輪](docs/images/hackathon/slide-10.png)

AIエージェントと検証基盤の2つが両輪になって動きます。AIエージェントは検証案を作るだけで、合否は判定しません。判定するのは、実際に動かした記録を見る検証基盤です。

### AIエージェント：検証案を組み立てる

![AIエージェントが検証案を組み立てるしくみ](docs/images/hackathon/slide-11.png)

GitHub上のコードを受け取り、取り込んだガイドライン・規制・公開基準を基に、次の順で検証案を作ります。照合に使う文書には分野が付いていて、分野を問わない文書（OWASP、NIST、IPA、個人情報保護法の通則編）と、分野ごとの文書（医療なら3省2ガイドライン、医療機器の規制など）を分けています。

1. コードに関係しそうな記述を集める
2. 不足・逸脱がありそうな点を挙げる
3. そこを突く試験を考える

照合の前に、リポジトリの特徴（診療の情報を扱う、医療機器にあたる、決済を扱う など）を推定できます。依存関係の定義、ファイルのパス、システムの説明から手がかりを探し、どこに当たったかと一緒に示します。推定は候補で、照合に使う特徴は人が確かめて決めます。照合には、分野を問わない文書と、決めた特徴に当てはまる分野の文書だけを使います。特徴を決めなければ、これまでどおり一覧のすべての文書で照合します。

AIエージェントは別のリポジトリ（domaid-ai）にあります。AIエージェントの側には、一覧に文書がない特徴について公開されている文書の候補を探し、人が了承したものを取り込むしくみもあります（domaid の画面からはまだ使えません）。

### 検証基盤：実測で判定する

![検証基盤が実測で判定するしくみ](docs/images/hackathon/slide-12.png)

検証案を受け取り、次の順で確かめます。検証基盤はこのリポジトリにあり、Rustで書いています。

1. 試験環境で対象アプリを動かす
2. 応答・ログ・保存データを記録する
3. 期待した動作と、実際の記録を比べる

結果は、試験条件を「満たす」「満たさない」「未確認」のいずれかで示します。記録が足りずに判定できない場合は「未確認」として残します。開発者には、判定の根拠と修正用のプロンプトを検証結果として返します。

## 画期的なポイント

![ガイドラインを基に検証を組み立てる](docs/images/hackathon/slide-14.png)

ガイドラインを人が読み解いて確認項目を作るのではなく、ガイドラインを基に検証を組み立て、実際に動かして確かめます。そして、ガイドラインの部分を差し替えれば、同じしくみをどんなニッチな産業にも広げていけます。

## 目指す未来

![医療情報システム市場の参入障壁を下げる（医療の例）](docs/images/hackathon/slide-15.png)

1. 技術力や知見は充分だが、法務担当やQAエンジニアが充分ではない開発組織も、決まりの多い分野に参入できる
2. その分野の市場が、開かれたものになる
3. 利用する側（医療なら医療機関）は、多くの選択肢から製品を選べるようになる

## ここまでの成果

架空の診療所アプリを対象に、ガイドラインとの照合から、検証案の作成、試験の実行、修正用プロンプトの表示までを、実際のモデルと実際の試験の実行で一気通貫に動かしました。4件の試験すべてで、担当外の職員への表示、操作の記録の欠落、保存先の外のファイル名の受け付けといった、ガイドラインから外れた動作を見つけています（[記録](docs/validation-clinic-demo-2026-11-07.md)）。

## 見本

- 分野を問わない見本は `examples/` の直下にあります（番号の呼び出し、観測の種類の見本など）。
- 医療の見本は `examples/medical/` にまとめています（OpenEMR、OpenMRS、OpenELIS、OHIF、MONAI、架空の診療所・問診）。本体（`src/`・`ui/`）はこのディレクトリに依存させず、外しても組み立てられることをCIで確かめています。

## これから

方針（2026年12月30日）：軸は、品質保証と、開発者がどこまでの責任を負うべきかを定義し直すことの2つです。研究ソフトウェアへの適用は最初の段で、到達点は、公開前に個人が実行できるチェックで、危険な初期状態を事故の前に捕まえることです。今の実装との差は [docs/requirements.md](docs/requirements.md) にあります。

公開前チェックの最初の版があります。`domaid prepublish DIR [--url http://localhost:PORT]` は、既定の認証情報、認証なしで届く管理画面・API・ファイル、外から届くデータベース、リポジトリに入った秘密の値、エラー画面に出る内部の情報の5項目を確かめます。PostgreSQL・AIエージェント・APIキーが無くても動きます。`domaid prepublish DIR --serve` で起動すると、同じチェックをブラウザの画面から実行できます（日本語・英語）。対象の起動は利用者が行い、誤検出の割合はまだ測っていません（[公開前チェック](docs/prepublish-check.md)）。

- **検証案から試験まで、全自動へ。** AIエージェントが組み立てた検証案を、そのまま試験の設定に落とし込み、ボタン一つで実測まで走らせます。
- **直して、また確かめる。** 修正用プロンプトで直した版を同じ条件で試し直し、前回の結果と比べて、確かに直ったことを示せるようにします。
- **特許の文書から、先人の工夫を学ぶ。** 公開されている特許の文書を照合に使う文書として取り込みます。既存の製品が個人情報や記録の扱いにどう配慮してきたかを読み、確かめ方のヒントにします。
- **ほかの分野へ。** 金融や行政をはじめ、決まりの多い分野の文書と見本を足し、参入障壁を下げていきます。

## 開発者向けの資料

- [開発の手引き](docs/development-guide.md)
- [構成](docs/architecture.md)
- [リポジトリの構成](docs/repository-architecture.md)
