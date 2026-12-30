use domaid::error::invalid;
mod case;
mod environment;
use domaid::review;
use std::{collections::BTreeMap, io, path::PathBuf};

const HELP: &str = "domaid
  app DATA_DIR [--port 8765] [--execution-mode local|bubblewrap] [--public-url URL --allow-github-users LOGIN[,LOGIN...]]
  ai init|test [--data-dir data/app]
  api DATA_DIR --token-file NEW_FILE [--port 8765] [--repository-root DIR --execution-mode local|bubblewrap]
  case init CASE_DIR [--file SPEC_JSON | --id CASE_ID --title TEXT] [--actor TEXT] [--reason TEXT]
  case show CASE_DIR
  case apply CASE_DIR CHANGE_JSON
  case import CASE_DIR RUN_DIR --condition CHECK_ID --actor TEXT --reason TEXT [--use-run-context true|false]
  case execute CASE_DIR RECIPE_JSON --repository-root DIR --mode local|bubblewrap --actor TEXT --reason TEXT
  case report CASE_DIR --output NEW_FILE [--format json|html]
  case backup CASE_DIR --output NEW_JSON
  case restore NEW_CASE_DIR BACKUP_JSON
  case migrate CASE_DIR
  case own CASE_DIR --github-user LOGIN
  case compare CASE_DIR --before EVIDENCE_ID --after EVIDENCE_ID --condition CHECK_ID
  case draft CASE_DIR --evidence EVIDENCE_ID
  case rejudge CASE_DIR --evidence EVIDENCE_ID --without METHOD[,METHOD...] --actor TEXT --reason TEXT
  repo prepare NEW_DIR RECIPE_JSON
  environment inspect|run|show|compare ...
  requirement-map DOCUMENT_ID [--json]
  prepublish DIR [--url http://localhost:PORT] [--lang ja|en] [--json]
  prepublish DIR --serve [--port 8766] [--lang ja|en]

事例は DOMAID_DATABASE_URL の PostgreSQL に保存します。古い保存形式（SQLite・JSON）の事例は case migrate で移します。
prepublish（公開前チェック）は、PostgreSQL・AIエージェント・APIキーが無くても動きます。危険な状態を見つけたら終了コード3で終わります。--serve を付けると、同じチェックをブラウザの画面から実行できます。
引数なしで現在のアプリを起動します。local方式はOSによる隔離を行いません。";

fn print_json(value: &impl serde::Serialize) -> io::Result<()> {
    println!(
        "{}",
        serde_json::to_string_pretty(value).map_err(io::Error::other)?
    );
    Ok(())
}
fn required(options: &BTreeMap<String, String>, name: &str) -> io::Result<String> {
    options
        .get(name)
        .cloned()
        .ok_or_else(|| invalid(format!("{name}が必要です")))
}
fn port(options: &BTreeMap<String, String>) -> io::Result<u16> {
    options.get("--port").map_or(Ok(8765), |value| {
        value.parse().map_err(|_| invalid("ポートは0〜65535です"))
    })
}
fn options(args: &[String], allowed: &[&str]) -> io::Result<BTreeMap<String, String>> {
    let mut parsed = BTreeMap::new();
    let (pairs, remainder) = args.as_chunks::<2>();
    for pair in pairs {
        if !allowed.contains(&pair[0].as_str()) {
            return Err(invalid(format!("不明なオプション: {}", pair[0])));
        }
        if parsed.insert(pair[0].clone(), pair[1].clone()).is_some() {
            return Err(invalid(format!("重複した指定: {}", pair[0])));
        }
    }
    if !remainder.is_empty() {
        return Err(invalid("オプションには値が必要です"));
    }
    Ok(parsed)
}
fn output(options: &BTreeMap<String, String>) -> PathBuf {
    options
        .get("--output")
        .map_or_else(|| PathBuf::from("runs"), PathBuf::from)
}
pub fn run(args: &[String]) -> io::Result<()> {
    let Some(command) = args.first() else {
        return review::serve_app(
            PathBuf::from("data/app"),
            8765,
            domaid::execution::ExecutionMode::Local,
            None,
        );
    };
    match command.as_str() {
        "help" | "--help" | "-h" if args.len() == 1 => println!("{HELP}"),
        "ai" if args.len() >= 2 && matches!(args[1].as_str(), "init" | "test") => {
            let opts = options(&args[2..], &["--data-dir"])?;
            let data = opts
                .get("--data-dir")
                .map_or_else(|| PathBuf::from("data/app"), PathBuf::from);
            let path = data.join("ai.json");
            if args[1] == "init" {
                domaid::ai::initialize_connection(&path)?;
                println!(
                    "運営者用の設定ファイルを作成しました: {}\nモデル名とAPIキーをこのファイルへ記入し、ai testで接続を確認してください。",
                    path.display()
                );
            } else {
                let config = domaid::ai::Config::for_app(&data)?.ok_or_else(|| {
                    invalid("AI未設定です。ai initで運営者用の設定ファイルを作成してください")
                })?;
                let result = config.test_connection()?;
                println!("{}", result["message"].as_str().unwrap_or_default());
            }
        }
        "case" => case::run(&args[1..])?,
        // 試験用のネットワークの中で、対象とDBの間の中継として動く。設定は環境変数で受け取る。
        "relay" if args.len() == 1 => {
            let config = std::env::var(domaid::relay::CONFIG_VARIABLE)
                .map_err(|_| invalid("中継の設定がありません"))?;
            domaid::relay::serve(serde_json::from_str(&config).map_err(io::Error::other)?)?
        }
        "environment" => environment::run(&args[1..])?,
        // No.517 要求の地図を読む。AIエージェントの設定は画面版と同じ環境変数で受け取り、何も保存しない。
        "requirement-map" if args.len() >= 2 && !args[1].starts_with("--") => {
            let json = match &args[2..] {
                [] => false,
                [flag] if flag == "--json" => true,
                _ => return Err(invalid("使い方: requirement-map DOCUMENT_ID [--json]")),
            };
            let agent = domaid::agent::Config::from_env()?;
            let map =
                domaid::requirement_map::read(agent.as_ref(), &format!("document_id={}", args[1]))?;
            if json {
                print_json(&map)?;
            } else {
                print!("{}", domaid::requirement_map::text(&map));
            }
        }
        // No.519 公開前チェック。データベースにも AI にも接続しない。
        "prepublish" if args.len() >= 2 && !args[1].starts_with("--") => {
            let (flags, rest): (Vec<&String>, Vec<&String>) = args[2..]
                .iter()
                .partition(|arg| matches!(arg.as_str(), "--json" | "--serve"));
            let rest: Vec<String> = rest.into_iter().cloned().collect();
            let serve = flags.iter().any(|flag| flag.as_str() == "--serve");
            let json = flags.iter().any(|flag| flag.as_str() == "--json");
            if flags.len() > usize::from(serve) + usize::from(json) || (serve && json) {
                return Err(invalid(
                    "--json と --serve は一度ずつ、どちらか一方だけ指定できます",
                ));
            }
            let allowed: &[&str] = if serve {
                &["--port", "--lang"]
            } else {
                &["--url", "--lang"]
            };
            let opts = options(&rest, allowed)?;
            let lang = match opts.get("--lang") {
                Some(value) => domaid::prepublish::Lang::parse(value)
                    .ok_or_else(|| invalid("--lang は ja か en を指定してください"))?,
                None => domaid::prepublish::Lang::from_env(),
            };
            if serve {
                // No.606 公開前チェックの画面。事例の画面（8765）と重ならないよう、既定のポートを分ける。
                let port = opts.get("--port").map_or(Ok(8766), |value| {
                    value.parse().map_err(|_| invalid("ポートは0〜65535です"))
                })?;
                return review::prepublish::serve(std::path::Path::new(&args[1]), port, lang);
            }
            let url = opts
                .get("--url")
                .map(|value| domaid::prepublish::local_url(value))
                .transpose()?;
            let report = domaid::prepublish::check(std::path::Path::new(&args[1]), url.as_deref())?;
            if !json {
                print!("{}", domaid::prepublish::render(&report, lang));
            } else {
                print_json(&report)?;
            }
            if report.found() {
                std::process::exit(3);
            }
        }
        "api" if args.len() >= 2 => {
            let opts = options(
                &args[2..],
                &[
                    "--port",
                    "--token-file",
                    "--repository-root",
                    "--execution-mode",
                ],
            )?;
            let port = port(&opts)?;
            let token_file = opts
                .get("--token-file")
                .ok_or_else(|| invalid("新規の--token-fileが必要です"))?;
            let execution = match (opts.get("--repository-root"), opts.get("--execution-mode")) {
                (None, None) => None,
                (Some(root), Some(mode)) => Some((PathBuf::from(root), mode.parse()?)),
                _ => return Err(invalid("実行にはリポジトリと方式の両方が必要です")),
            };
            review::serve_api(
                PathBuf::from(&args[1]),
                port,
                PathBuf::from(token_file),
                execution,
            )?;
        }
        "repo" if args.len() == 4 && args[1] == "prepare" => {
            let recipe = domaid::recording::read_json(&PathBuf::from(&args[3]))?;
            domaid::execution::prepare_repository(&PathBuf::from(&args[2]), &recipe)?;
            println!(
                "固定コミットを取得しました: {}。checkoutと対象コードの実行は行っていません。",
                args[2]
            );
        }
        "app" if args.len() >= 2 => {
            let opts = options(
                &args[2..],
                &[
                    "--port",
                    "--execution-mode",
                    "--public-url",
                    "--allow-github-users",
                ],
            )?;
            let port = port(&opts)?;
            let mode = opts
                .get("--execution-mode")
                .map_or(Ok(domaid::execution::ExecutionMode::Local), |m| m.parse())?;
            let login = review::login::configure(
                opts.get("--public-url").map(String::as_str),
                opts.get("--allow-github-users").map(String::as_str),
                &|name| std::env::var(name).ok(),
            )?;
            review::serve_app(PathBuf::from(&args[1]), port, mode, login)?;
        }
        _ => return Err(invalid(format!("引数を確認してください\n{HELP}"))),
    }
    Ok(())
}
