//! セッションIDの標本（#381）。基盤が対象のコンテナへ同じ要求を決めた回数だけ送り、応答の
//! `Set-Cookie` から指定した名前の Cookie の値を集めて、統計だけを記録する。値そのものは記録しない。
//! 設計：docs/understand-and-test.md の「セッションIDの標本」。
use crate::container::{ContainerSpec, HttpOp, ReadyCheck};
use crate::error::invalid;
use crate::trial::Expectation;
use crate::trial::Observed;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    time::{Duration, Instant},
};

pub const MIN_COUNT: u32 = 100;
pub const MAX_COUNT: u32 = 2000;

/// コンテナの設定に書く、標本の集め方。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSample {
    /// 送る要求。基盤のHTTP操作と同じ形。
    pub request: HttpOp,
    /// 値を集める Cookie の名前。
    pub cookie: String,
    /// 送る要求の数。
    pub count: u32,
}

/// 集めた標本の統計。Cookie の値は含まない。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SampleRead {
    pub performed: bool,
    pub requested: u32,
    pub collected: u32,
    pub duplicates: u32,
    pub length_min: Option<usize>,
    pub length_max: Option<usize>,
    pub alphabet: usize,
    /// 文字の位置ごとの分布から見積もったエントロピー（ビット）の合計。小数第1位まで。
    pub entropy_bits: f64,
    pub detail: String,
}

/// 試験の設定を検査する。
pub fn validate(sample: &SessionSample, spec: &ContainerSpec) -> io::Result<()> {
    crate::container::validate_http(&sample.request, spec)?;
    let tls = spec.services.iter().any(|s| {
        s.name == sample.request.service && matches!(s.ready, ReadyCheck::Http { tls: true, .. })
    });
    if tls {
        return Err(invalid(
            "セッションIDの標本は、平文の HTTP の待ち受けだけに対応しています",
        ));
    }
    if sample.cookie.is_empty()
        || sample.cookie.len() > 128
        || !sample
            .cookie
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?={}".contains(&b))
    {
        return Err(invalid(
            "セッションIDの標本の Cookie の名前を確認してください",
        ));
    }
    if !(MIN_COUNT..=MAX_COUNT).contains(&sample.count) {
        return Err(invalid(format!(
            "セッションIDの標本の数は{MIN_COUNT}以上{MAX_COUNT}以下にしてください"
        )));
    }
    Ok(())
}

/// 集めた値から統計を出す。値は返さない。
pub fn statistics(requested: u32, values: &[String]) -> SampleRead {
    let mut seen = BTreeSet::new();
    let mut duplicates = 0u32;
    let mut alphabet = BTreeSet::new();
    let mut positions: Vec<BTreeMap<char, u32>> = vec![];
    for value in values {
        if !seen.insert(value.as_str()) {
            duplicates += 1;
        }
        for (i, c) in value.chars().enumerate() {
            alphabet.insert(c);
            if positions.len() <= i {
                positions.push(BTreeMap::new());
            }
            *positions[i].entry(c).or_default() += 1;
        }
    }
    let lengths = values.iter().map(|v| v.chars().count());
    let entropy: f64 = positions
        .iter()
        .map(|counts| {
            let total: u32 = counts.values().sum();
            counts
                .values()
                .map(|&n| {
                    let p = f64::from(n) / f64::from(total);
                    -p * p.log2()
                })
                .sum::<f64>()
        })
        .sum();
    SampleRead {
        performed: true,
        requested,
        collected: values.len() as u32,
        duplicates,
        length_min: lengths.clone().min(),
        length_max: lengths.max(),
        alphabet: alphabet.len(),
        entropy_bits: (entropy * 10.0).round() / 10.0,
        detail: String::new(),
    }
}

/// 標本を集める。`fetch` は要求を1回送り、指定した名前の Cookie の値（無ければ `None`）を返す。
/// `fetch` には待機上限までの残りの時間を渡し、1回の要求はその中で終える。
/// 待機上限を過ぎたら、集めた分だけで統計を出す。値は統計を出した後に捨てる。
pub fn collect(
    sample: &SessionSample,
    limit: Duration,
    mut fetch: impl FnMut(Duration) -> io::Result<Option<String>>,
) -> SampleRead {
    let started = Instant::now();
    let mut values = Vec::with_capacity(sample.count as usize);
    let (mut requested, mut missing, mut failed, mut timed_out) = (0u32, 0u32, None, false);
    while requested < sample.count {
        let remaining = limit.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            timed_out = true;
            break;
        }
        requested += 1;
        match fetch(remaining) {
            Ok(Some(value)) => values.push(value),
            Ok(None) => missing += 1,
            Err(error) => {
                failed = Some(error.to_string());
                break;
            }
        }
    }
    let mut read = statistics(requested, &values);
    drop(values);
    let mut notes = vec![format!(
        "基盤が {} {} を{requested}回送り、Cookie {} の値を{}個集めた（値は記録しない）",
        sample.request.method, sample.request.path, sample.cookie, read.collected
    )];
    if missing > 0 {
        notes.push(format!("{missing}回の応答に、その名前の Cookie が無かった"));
    }
    if let Some(error) = failed {
        notes.push(format!("要求に失敗したので集めるのをやめた: {error}"));
    }
    if timed_out {
        notes.push("試行の待機上限の中で集め終わらなかった".into());
    }
    read.performed = requested > 0;
    read.detail = notes.join("。");
    read
}

/// 対象へ要求を1回送り、`Set-Cookie` から指定した名前の Cookie の値を読む。Cookie は持たずに送り、
/// リダイレクトは追わない。1回の要求は `remaining`（最大10秒）の中で終える。
pub fn fetch_cookie(
    port: u16,
    op: &HttpOp,
    body: Option<&[u8]>,
    cookie: &str,
    remaining: Duration,
) -> io::Result<Option<String>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(remaining.min(Duration::from_secs(10))))
        .build()
        .into();
    let url = format!("http://127.0.0.1:{port}{}", op.path);
    let response = match op.method.as_str() {
        "GET" => agent.get(&url).call(),
        method => {
            let request = if method == "PUT" {
                agent.put(&url)
            } else {
                agent.post(&url)
            };
            let request = match &op.content_type {
                Some(kind) => request.header("Content-Type", kind),
                None => request,
            };
            request.send(body.unwrap_or(b""))
        }
    }
    .map_err(io::Error::other)?;
    Ok(response
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|h| h.to_str().ok())
        .find_map(|h| {
            let pair = h.split(';').next()?.trim();
            let (name, value) = pair.split_once('=')?;
            (name.trim() == cookie).then(|| value.trim().to_owned())
        }))
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Condition {
    Collected(u32),
    Duplicates(u32),
    EntropyBits(f64),
}

fn condition(text: &str) -> Option<Condition> {
    if let Some(n) = text.strip_prefix("collected>=") {
        return n.parse().ok().map(Condition::Collected);
    }
    if let Some(n) = text.strip_prefix("duplicates=") {
        return n.parse().ok().map(Condition::Duplicates);
    }
    if let Some(n) = text.strip_prefix("entropy_bits>=") {
        return n
            .parse::<f64>()
            .ok()
            .filter(|b| b.is_finite() && *b >= 0.0 && !n.starts_with('+'))
            .map(Condition::EntropyBits);
    }
    None
}

/// 判定条件の文と期待を受け付けるか。
pub fn accepts(text: &str, expect: Expectation) -> bool {
    condition(text).is_some() && matches!(expect, Expectation::Equal | Expectation::NotEqual)
}

/// 統計を判定条件と照合する。
pub fn judge(read: Option<&SampleRead>, expect: Expectation, text: &str) -> (Observed, String) {
    let missing = |why: &str| (Observed::NotObserved, why.to_owned());
    let Some(read) = read.filter(|r| r.performed) else {
        return missing("セッションIDの標本を集めていない");
    };
    if read.collected < 2 {
        return missing("集めたセッションIDが2個未満なので、統計を判定しない");
    }
    let Some(condition) = condition(text) else {
        return missing("セッションIDの標本の判定条件の文を読めない");
    };
    let (holds, shown) = match condition {
        Condition::Collected(n) => (read.collected >= n, format!("集めた数は{}", read.collected)),
        Condition::Duplicates(n) => (
            read.duplicates == n,
            format!("同じ値の数は{}", read.duplicates),
        ),
        Condition::EntropyBits(b) => (
            read.entropy_bits >= b,
            format!("見積もったエントロピーは{}ビット", read.entropy_bits),
        ),
    };
    let pass = holds == (expect == Expectation::Equal);
    (if pass { Observed::Pass } else { Observed::Fail }, shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random_hex(seed: &mut u64) -> String {
        // 試験の中だけの擬似乱数（xorshift）。値は架空のもの。
        (0..2)
            .map(|_| {
                *seed ^= *seed << 13;
                *seed ^= *seed >> 7;
                *seed ^= *seed << 17;
                format!("{:016x}", *seed)
            })
            .collect()
    }

    // spec: 007-B22
    #[test]
    fn random_values_have_no_duplicates_and_enough_entropy() {
        let mut seed = 0x9e37_79b9_7f4a_7c15;
        let values: Vec<String> = (0..1000).map(|_| random_hex(&mut seed)).collect();
        let read = statistics(1000, &values);
        assert_eq!(read.collected, 1000);
        assert_eq!(read.duplicates, 0);
        assert_eq!((read.length_min, read.length_max), (Some(32), Some(32)));
        assert!(read.entropy_bits >= 64.0, "{}", read.entropy_bits);
    }

    // spec: 007-B23
    #[test]
    fn sequential_or_constant_values_have_little_entropy() {
        let values: Vec<String> = (1..=1000).map(|n| format!("sess-{n:06}")).collect();
        let read = statistics(1000, &values);
        assert_eq!(read.duplicates, 0);
        assert!(
            read.entropy_bits < 64.0 && read.entropy_bits > 5.0,
            "{}",
            read.entropy_bits
        );
        let same = vec!["eel-test-fixed".to_string(); 1000];
        let read = statistics(1000, &same);
        assert_eq!(read.duplicates, 999);
        assert_eq!(read.entropy_bits, 0.0);
    }

    fn sample(count: u32) -> SessionSample {
        SessionSample {
            request: HttpOp {
                service: "web".into(),
                method: "GET".into(),
                path: "/login".into(),
                body_file: None,
                content_type: None,
            },
            cookie: "session".into(),
            count,
        }
    }

    // spec: 007-B24
    #[test]
    fn statistics_are_judged_against_conditions() {
        let read = SampleRead {
            performed: true,
            requested: 1000,
            collected: 1000,
            duplicates: 0,
            length_min: Some(32),
            length_max: Some(32),
            alphabet: 16,
            entropy_bits: 70.0,
            detail: String::new(),
        };
        for (text, holds) in [
            ("collected>=1000", true),
            ("collected>=1001", false),
            ("duplicates=0", true),
            ("duplicates=1", false),
            ("entropy_bits>=64", true),
            ("entropy_bits>=70.1", false),
        ] {
            let (eq, _) = judge(Some(&read), Expectation::Equal, text);
            let (ne, _) = judge(Some(&read), Expectation::NotEqual, text);
            let want = |pass: bool| if pass { Observed::Pass } else { Observed::Fail };
            assert_eq!(eq, want(holds), "{text}");
            assert_eq!(ne, want(!holds), "{text}");
        }
    }

    // spec: 007-B25
    #[test]
    fn missing_or_tiny_samples_are_not_observed() {
        assert_eq!(
            judge(None, Expectation::Equal, "duplicates=0").0,
            Observed::NotObserved
        );
        let one = statistics(1, &["eel-test-a".to_string()]);
        assert_eq!(
            judge(Some(&one), Expectation::Equal, "duplicates=0").0,
            Observed::NotObserved
        );
    }

    // spec: 007-V16
    #[test]
    fn malformed_conditions_are_rejected() {
        assert!(accepts("entropy_bits>=64", Expectation::Equal));
        assert!(accepts("duplicates=0", Expectation::NotEqual));
        for text in [
            "",
            "entropy=64",
            "entropy_bits>=",
            "entropy_bits>=abc",
            "entropy_bits>=-1",
            "entropy_bits>=NaN",
            "duplicates>=0",
            "collected>=x",
            "collected=1000",
        ] {
            assert!(!accepts(text, Expectation::Equal), "{text}");
        }
        assert!(!accepts("duplicates=0", Expectation::Contains));
    }

    // spec: 007-E02
    #[test]
    fn failures_and_missing_cookies_are_recorded_without_values() {
        let mut n = 0;
        let read = collect(&sample(100), Duration::from_secs(10), |_| {
            n += 1;
            if n % 2 == 0 {
                Ok(None)
            } else {
                Ok(Some(format!("eel-test-value-{n}")))
            }
        });
        assert_eq!((read.requested, read.collected), (100, 50));
        assert!(read.detail.contains("50回の応答"), "{}", read.detail);
        let read = collect(&sample(100), Duration::from_secs(10), |_| {
            Err(io::Error::other("接続できない"))
        });
        assert!(read.performed && read.collected == 0);
        assert!(read.detail.contains("接続できない"));
        // 1回の要求に渡す時間は、待機上限の残りを超えない。上限を過ぎたら集めるのをやめる。
        let mut given = vec![];
        let limited = collect(&sample(100), Duration::from_millis(50), |remaining| {
            given.push(remaining);
            std::thread::sleep(Duration::from_millis(20));
            Ok(Some(format!("eel-test-value-{}", given.len())))
        });
        assert!(
            given.iter().all(|d| *d <= Duration::from_millis(50)),
            "{given:?}"
        );
        assert!(
            limited.requested < 100 && limited.detail.contains("待機上限"),
            "{}",
            limited.detail
        );
        assert_eq!(
            judge(Some(&read), Expectation::Equal, "duplicates=0").0,
            Observed::NotObserved
        );
    }

    // spec: 007-S02
    #[test]
    fn records_do_not_contain_cookie_values() {
        let mut n = 0;
        let read = collect(&sample(100), Duration::from_secs(10), |_| {
            n += 1;
            Ok(Some(format!("EEL-SECRET-SESSION-{n:04}")))
        });
        let recorded = serde_json::to_string(&read).unwrap();
        assert!(!recorded.contains("EEL-SECRET-SESSION"), "{recorded}");
    }
}
