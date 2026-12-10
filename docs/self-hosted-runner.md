# Mac mini のVMでCIを動かす（セルフホステッドの実行環境）

GitHub Actions のジョブを、GitHubが用意する実行環境（`ubuntu-latest`）と、Mac mini の中に作るUbuntuのVMとで切り替えるための手引きです。

## 目的と前提

- 2026-12-09、リポジトリを非公開にした。非公開のリポジトリでは、GitHubが用意する実行環境の利用時間が、Freeプランの無料枠（月2,000分）から引かれる。CIの利用時間を節約するため、Mac mini のVMで実行環境を動かす（本人の依頼、2026-12-09）。
- セルフホステッドの実行環境の利用時間は、2026-12-09時点のGitHubの料金の資料（[GitHub Actions billing](https://docs.github.com/en/billing/concepts/product-billing/github-actions)）では無料に含まれる。2026年3月から1分$0.002を課金する案は延期され、新しい日付は示されていない（[2026 pricing changes for GitHub Actions](https://github.com/resources/insights/2026-pricing-changes-for-github-actions)、2025-12-15の記載）。料金は変わることがあるため、切り替える前に資料を確かめる。
- ワークフローは `sudo` で apt を使い（`npx playwright install-deps chromium`、`.github/scripts/chromium-sandbox.sh`）、毎週のワークフローは Docker を使う。このため、macOS の上で実行環境を直接動かしてもCIは通らない。Linux（Ubuntu）のVMの中で動かす。

## 切り替えの仕組み

5本のワークフロー（`.github/workflows/`）のすべてのジョブが、次の式で実行環境を選ぶ。

```yaml
runs-on: ${{ vars.CI_RUNNER && fromJSON(vars.CI_RUNNER) || 'ubuntu-latest' }}
```

- リポジトリの変数 `CI_RUNNER` がないとき：存在しない値の参照は空の文字列になり、空の文字列は偽として扱われるので、`ubuntu-latest` で動く（[Contexts](https://docs.github.com/en/actions/reference/workflows-and-actions/contexts)、[Expressions](https://docs.github.com/en/actions/reference/workflows-and-actions/expressions)）。
- `CI_RUNNER` に `["self-hosted","linux","arm64"]` のようなJSONの配列を入れたとき：`fromJSON` が配列に変え、ジョブはそのラベルを**すべて**持つ実行環境を待つ（[Workflow syntax](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax)：「jobs will be queued on runners that have all the labels that you specify」）。`self-hosted` は先頭に置く。
- `CI_RUNNER` は5本で共通。PRのCIだけ、毎週のワークフローだけ、という切り替えはできない。
- `CI_RUNNER` の値がJSONでないと、`fromJSON` が失敗してワークフローが始まらない。`self-hosted` のような裸の文字列は入れない。

`runs-on` で `vars` の文脈を使えることは、資料の「Context availability」の表で確かめた。`fromJSON` の配列を `runs-on` 全体に渡す書き方と、`&&`・`||` が真偽値でなくどちらかの値を返す動作は、資料の本文では確かめられていない。`actionlint` v1.7.7 の検査は通る。実際のジョブで確かめる（[確認の状況](#確認の状況)）。

### キャッシュのキー

Rust（`~/.cargo`、`target`）と Playwright のブラウザ（`~/.cache/ms-playwright`）のキャッシュのキーに、`runner.arch` を入れている。GitHubのキャッシュはリポジトリで共有されるため、キーにアーキテクチャがないと、x64 で作ったブラウザを arm64 の実行環境が復元し、キャッシュに当たったと判定してインストールを飛ばし、起動できないブラウザで試験することになる。キーを変えた直後の1回は、どちらの実行環境でもキャッシュに当たらない。

## 切り替える・戻す

切り替える前に、VMの実行環境がGitHubの Settings → Actions → Runners で「Idle」になっていることを確かめる。

1. Settings → Secrets and variables → Actions → Variables で、リポジトリの変数 `CI_RUNNER` を作る。値は、実行環境の画面に出ているラベルに合わせる（例：`["self-hosted","linux","arm64"]`）。
2. PRのCIを再実行するか、新しいコミットをpushする。ジョブの「Set up job」に実行環境の名前が出ることを確かめる。

戻すときは、変数 `CI_RUNNER` を消す。次に始まるジョブから `ubuntu-latest` で動く。すでに実行環境を待っているジョブは、変数を消しても待ち続けるので、取り消して再実行する。

### Mac mini が止まっているとき

条件に合う実行環境がオンラインでないと、ジョブは実行環境が戻るまで待ち続ける。24時間を超えて待つと、ジョブは失敗する（[Self-hosted runners](https://docs.github.com/en/actions/reference/runners/self-hosted-runners)：「If the job remains queued for more than 24 hours, the job will fail.」）。Mac mini の停止、スリープ、ネットワークの切断、VMの停止、実行環境のサービスの停止のどれでも同じことが起きる。急ぐときは変数 `CI_RUNNER` を消して、ジョブを取り消してから再実行する。

実行環境が1つなら、ジョブは1つずつ順に動く。PRの `rust` と `e2e`、毎週の4本（日曜18:00 UTC、Mac mini の時刻では月曜3:00 JST）は、同時に始まっても順番に処理される。

## VMを作る（提案。2026-12-09時点で未実行）

この節は、Mac mini で実行していない手順の案です。Mac mini のCPU、メモリ、空き容量、入っている仮想化の道具は、まだ確かめていません。道具を入れる前に、本人が何を入れるかを決めます。

### 道具の選び方

| 道具 | 本体のファイルとの隔離 | amd64のエミュレーション | 備考 |
|---|---|---|---|
| Lima | 既定ではホームを読み取り専用でマウントする。`plain: true` でマウントを止める | `vmType: vz` で Rosetta を使える（Apple Silicon、macOS 13以降） | オープンソース。コマンドで作り直せる |
| UTM | 共有フォルダを設定しなければ、本体のファイルは見えない | Apple の仮想化で Rosetta を使う設定がある（未確認） | 画面で操作する。作業の記録が手順に残りにくい |
| OrbStack | Linuxのマシンから Mac のファイルが見える作りになっている（隔離の設定は未確認） | Rosetta を使う | 商用の製品。個人の利用の条件を確かめる |

Apple Silicon なら、Lima を `vmType: vz`、Rosetta、`plain: true` で使う案を勧めます。実行環境は本体のファイルに触れてはいけないので、Lima の既定のホームのマウントを必ず止めます。Intel の Mac mini なら、VMは x64 になり、amd64 のイメージはエミュレーションなしで動きます。

### Lima で作る例（Apple Silicon）

Mac mini 側で実行する。設定ファイルは本体のホームの外に置いてもよい。

```yaml
# mugiurushi-runner.yaml
base: template:ubuntu-24.04
vmType: vz
plain: true          # ホームのマウント、ポートの転送などを止める
cpus: 6              # Mac mini の性能を確かめてから決める
memory: 12GiB
disk: 120GiB
vmOpts:
  vz:
    rosetta:
      enabled: true  # amd64 のバイナリを Rosetta で動かす
      binfmt: true
```

```bash
limactl create --name=mugiurushi-runner ./mugiurushi-runner.yaml
```

```bash
limactl start mugiurushi-runner
```

Lima の版によって、Rosetta の設定の場所（`vmOpts.vz.rosetta` か、古い版の最上位の `rosetta`）と、`template:` の書き方が違う。`limactl --version` と、その版の既定のテンプレートを見て合わせる（[Multi-arch](https://lima-vm.io/docs/config/multi-arch/)、[Plain mode](https://lima-vm.io/docs/config/plain/)）。

作ったら、VMの中で本体のファイルが見えないことを確かめる。

```bash
limactl shell mugiurushi-runner -- sh -c 'mount | grep -Ei "virtiofs|9p|sshfs|reverse-sshfs" || echo "no host mounts"'
```

### VMの中の準備

以下はVMの中で実行する。実行環境は専用の利用者 `runner` で動かす。

```bash
sudo adduser --disabled-password --gecos "" runner
```

```bash
echo 'runner ALL=(ALL) NOPASSWD:ALL' | sudo tee /etc/sudoers.d/runner && sudo chmod 440 /etc/sudoers.d/runner
```

`npx playwright install-deps chromium` と `chromium-sandbox.sh` がパスワードなしの `sudo` を使うため、`runner` に与える。これでジョブはVMの中で管理者の権限を持つ。VMそのものが本体との境界になる。

```bash
sudo apt-get update && sudo apt-get install -y build-essential pkg-config git curl ca-certificates python3 python3-venv docker.io apparmor-utils
```

```bash
sudo usermod -aG docker runner
```

`docker` グループに入った利用者は、VMの中で管理者と同じことができる。

Rust は `runner` で入れ、`rust-toolchain.toml` の版（2026-12-09時点で `1.99.0`）に合わせる。ワークフローも各ジョブで `rustup toolchain install 1.99.0` を実行する。

```bash
sudo -iu runner sh -c 'curl --proto =https --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.99.0 -c rustfmt -c clippy'
```

Node.js 24 は、ワークフローが `actions/setup-node` で `24.19.0` を取ってくるので、VMに入れなくてもジョブは動く。手で試験を動かすときだけ入れる。Python 3 は Ubuntu 24.04 に入っている `python3` を使う。

amd64 のエミュレーションを確かめる。

```bash
sudo docker run --rm --platform linux/amd64 python:3.12-slim python -c 'import platform; print(platform.machine())'
```

`x86_64` と出れば、amd64 のコンテナが動いている。

## 実行環境を登録する

登録トークンは、本人が GitHub の Settings → Actions → Runners → New self-hosted runner の画面で発行する。トークンは1時間で切れる。トークンはチャット、リポジトリ、PR、作業の記録に書かない。下の手順では `--token` を付けずに `config.sh` を起動し、入力を求められたときに貼り付ける。こうするとシェルの履歴にも残らない。

1. 同じ画面の「Download」に出ている、Linux・ARM64 の `actions-runner-linux-arm64-<版>.tar.gz` の取得とSHA-256の確認のコマンドを、`runner` で実行する（展開先は `/home/runner/actions-runner`）。
2. 登録する。

```bash
sudo -iu runner bash -c 'source ~/.cargo/env && cd ~/actions-runner && ./config.sh --url https://github.com/Suisan-neki/mugiurushi --name mac-mini-vm --work _work'
```

`config.sh` は、そのときの `PATH` を実行環境の設定に記録する。`~/.cargo/bin` を `PATH` に入れてから実行するのはこのためである。

3. 登録したら、Settings → Actions → Runners に出るラベルを確かめる。ラベルの大文字・小文字の扱いと、自動で付くラベルの一覧は、資料で確かめられていない。`CI_RUNNER` の値は、画面に出たラベルに合わせる。
4. サービスとして動かす（[Configuring the self-hosted runner application as a service](https://docs.github.com/en/actions/how-tos/manage-runners/self-hosted-runners/configure-the-application)）。

```bash
cd /home/runner/actions-runner && sudo ./svc.sh install runner
```

```bash
cd /home/runner/actions-runner && sudo ./svc.sh start
```

```bash
cd /home/runner/actions-runner && sudo ./svc.sh status
```

### 更新

実行環境のプログラムは、既定では新しい版を自分で取ってきて更新する。GitHubは古い版の実行環境を受け付けなくなることがあるので、Settings → Actions → Runners で「Offline」になったら、VMの中で `sudo ./svc.sh status` とサービスの記録（`journalctl -u 'actions.runner.*'`）を見る。

Ubuntu の更新はVMの中で `sudo apt-get update && sudo apt-get upgrade` を実行する。ジョブの実行中に再起動しない。

### 登録を外す

GitHub の Settings → Actions → Runners で実行環境を消すか、VMの中で削除用のトークンを使って `./config.sh remove` を実行する。そのあと `sudo ./svc.sh uninstall` でサービスを外す。VMを捨てるときは、Mac mini で `limactl delete mugiurushi-runner` を実行する。

## Mac mini を止めない設定

Mac mini 側の設定。

```bash
sudo pmset -a sleep 0 disksleep 0
```

```bash
sudo pmset -a autorestart 1
```

1行目はスリープを止め、2行目は停電のあとに電源が戻ったら起動させる（`autorestart` を使えるかは機種による）。設定は `pmset -g` で確かめる。

Mac mini を再起動すると、VMは止まったままになる。Lima の `limactl start-at-login` で、ログインのときにVMを起動できる（版によってコマンドがない。`limactl --help` で確かめる）。ログインのときに起動する作りなので、Mac mini の再起動のあとに誰もログインしないと、VMは起動しない。

## 残り続けるVMで起きること

GitHubの実行環境はジョブごとに捨てられるが、VMは残り続ける。GitHubの資料も、セルフホステッドの実行環境はジョブごとに新しい環境になる保証がなく、ワークフローの中の信頼できないコードで乗っ取られたままになりうる、と書いている（[Self-hosted runners](https://docs.github.com/en/actions/reference/runners/self-hosted-runners)）。

- **Docker の資源**：ジョブを取り消すと、実行環境のプログラムは最初の合図から10秒で実行器を強制終了する。これはVMでも同じである。回収が10秒で終わらない試行では、コンテナ・ネットワーク・ボリュームが残る。GitHubの実行環境では環境ごと捨てられるが、VMではそれが次のジョブまで残る。ジョブの前後で資源を消す手順は作っていない（[実装の判断](implementation-decisions.md)）。`tools/environment-smoke.mjs` は `eel-env-` で始まるコンテナが残っていると失敗する。残ったときはVMの中で `docker ps -a` を見てから消す。
- **ディスク**：`~/.cargo`、`~/.cache/ms-playwright`、Docker のイメージがたまる。空きは `df -h` と `docker system df` で見る。
- **AppArmor**：`chromium-sandbox.sh` が読み込んだプロファイル `mugiurushi-chromium` は、VMを再起動するまで残る。次のジョブは同じ名前で置き換える。
- **非公開のリポジトリ**：GitHubは、セルフホステッドの実行環境を非公開のリポジトリだけで使うよう勧めている。リポジトリを公開に戻すときは、先に `CI_RUNNER` を消す。

## 確認の状況

2026-12-09時点。

| 項目 | 状況 |
|---|---|
| 変更後のワークフローの `actionlint` v1.7.7 の検査 | クラウドのセッションで実行し、通った。`rust.yml` は、actionlint がYAMLのアンカーに対応していないため、アンカーを展開した写しで検査した |
| `CI_RUNNER` がないときに `ubuntu-latest` で動くこと | 未確認。PRのCIで確かめる |
| `CI_RUNNER` を設定したときにVMで動くこと | 未確認。VMを作っていない |
| Mac mini のCPU・メモリ・空き容量・仮想化の道具 | 未確認。クラウドのセッションから Mac mini でコマンドを動かせなかった |
| PRのCI（`rust.yml`）がVMで通ること | 未確認 |
| 毎週の4本がVMで通ること | 未確認。下を参照 |

### arm64 のVMで通らない見込みのもの（コードから推定、未実行）

- `environments.yml`（`ohif-build`）と `monai-workflow.yml`：レシピ（`examples/ohif-build/recipe.json`、`examples/monai-*/recipe.json`）が `linux/amd64` を指定し、`tools/environment-runner.py` はコンテナの中が `x86_64` でないと失敗する。x86_64 用のホイールや `@pnpm/exe.linux-x64` も固定している。amd64 のエミュレーション（Rosetta または QEMU）がなければ通らない。エミュレーションがあっても、遅くなって `timeout-minutes` を超えるおそれがある。
- `openemr-soap.yml` の `manual-trial`：`tools/openemr-trial.py` が OpenEMR、MariaDB、入口のコンテナに `linux/amd64` を指定する。同じくエミュレーションが要る。
- 固定したイメージ（`tests/containers.rs` など）が arm64 を含むかは、確かめていない。

## 関係する文書

- [開発・実行の手引き](development-guide.md) の「確認」：手元で実行する確認の一覧
- `.github/workflows/rust.yml`：PRで必須の確認の一覧
- [実装の判断](implementation-decisions.md)：取り消しの合図と資源の回収
