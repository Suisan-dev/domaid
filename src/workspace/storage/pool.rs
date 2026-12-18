//! PostgreSQL への接続を使い回す。
//!
//! 要求ごとに接続すると、TLS の握手と認証（SCRAM）が毎回かかり、遠い PostgreSQL では1回の読み書きより重い。
//! そこで、使い終わった接続を取っておき、次の要求で使う。同時に開く接続の数には上限
//! （`DOMAID_DATABASE_MAX_CONNECTIONS`、既定 10）を設け、PostgreSQL の `max_connections` を使い切らないようにする。
//! 上限に達したら、接続が返るのを `WAIT` だけ待ち、それでも空かなければ「混み合っています」で止める。
//!
//! トランザクションの途中で手放された接続（失敗やパニックで COMMIT・ROLLBACK まで行かなかったもの）は、
//! 次の利用者が前の利用者のトランザクションの中で動いてしまうので、取っておかずに閉じる。
//! そのため、トランザクションは `Pooled::begin`・`Pooled::end` で始めて終える。
use postgres::Client;
use std::{
    collections::HashMap,
    io,
    ops::{Deref, DerefMut},
    sync::{Condvar, Mutex, OnceLock},
    time::{Duration, Instant},
};

/// 同時に開く接続の数の上限。
pub const DATABASE_MAX_CONNECTIONS: &str = "DOMAID_DATABASE_MAX_CONNECTIONS";
const DEFAULT_MAX: usize = 10;
/// 接続が空くのを待つ時間。同じ事例の更新を待つ時間（lock_timeout）とそろえる。
const WAIT: Duration = Duration::from_secs(5);

/// 接続先の URL と認証局のファイル。違う接続先の接続は使い回さない。
pub(super) type Key = (String, Option<String>);

pub(super) struct Pool {
    max: usize,
    wait: Duration,
    state: Mutex<State>,
    returned: Condvar,
}
#[derive(Default)]
struct State {
    open: usize,
    idle: HashMap<Key, Vec<Client>>,
}

fn poisoned<T>(_: T) -> io::Error {
    io::Error::other("lock poisoned")
}

impl Pool {
    pub(super) fn new(max: usize, wait: Duration) -> Self {
        Self {
            max,
            wait,
            state: Mutex::new(State::default()),
            returned: Condvar::new(),
        }
    }

    /// 環境変数の上限で作った、プロセスに1つのプール。
    pub(super) fn global() -> io::Result<&'static Self> {
        static POOL: OnceLock<Pool> = OnceLock::new();
        if let Some(pool) = POOL.get() {
            return Ok(pool);
        }
        let max = match std::env::var(DATABASE_MAX_CONNECTIONS) {
            Ok(value) if !value.trim().is_empty() => value
                .trim()
                .parse::<usize>()
                .ok()
                .filter(|max| *max > 0)
                .ok_or_else(|| {
                    io::Error::other(format!(
                        "{DATABASE_MAX_CONNECTIONS} には1以上の整数を指定してください"
                    ))
                })?,
            _ => DEFAULT_MAX,
        };
        Ok(POOL.get_or_init(|| Self::new(max, WAIT)))
    }

    /// 取っておいた接続を返す。なければ `make` で新しく開く。上限に達していれば、返るのを待つ。
    pub(super) fn get(
        &'static self,
        key: Key,
        make: impl FnOnce() -> io::Result<Client>,
    ) -> io::Result<Pooled> {
        let deadline = Instant::now() + self.wait;
        let mut state = self.state.lock().map_err(poisoned)?;
        loop {
            while let Some(client) = state.idle.get_mut(&key).and_then(Vec::pop) {
                if client.is_closed() {
                    // サーバーの再起動などで切れていた。数えるのをやめて次を見る。
                    state.open -= 1;
                    continue;
                }
                return Ok(self.lend(key, client));
            }
            if state.open < self.max {
                state.open += 1;
                drop(state);
                return match make() {
                    Ok(client) => Ok(self.lend(key, client)),
                    Err(error) => {
                        self.forget();
                        Err(error)
                    }
                };
            }
            // 上限に達していても、別の接続先の空いた接続があれば閉じて枠を空ける。
            if let Some(other) = state.idle.values_mut().find(|clients| !clients.is_empty()) {
                other.pop();
                state.open -= 1;
                continue;
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "事例の保存先への接続が混み合っています。しばらくしてから再試行してください",
                ));
            }
            state = self
                .returned
                .wait_timeout(state, deadline - now)
                .map_err(poisoned)?
                .0;
        }
    }

    fn lend(&'static self, key: Key, client: Client) -> Pooled {
        Pooled {
            pool: self,
            key: Some(key),
            client: Some(client),
            in_transaction: false,
        }
    }

    /// 閉じた接続を数えるのをやめ、待っている要求に知らせる。
    fn forget(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.open -= 1;
        }
        self.returned.notify_one();
    }

    fn give_back(&self, key: Key, client: Client) {
        if let Ok(mut state) = self.state.lock() {
            state.idle.entry(key).or_default().push(client);
        }
        self.returned.notify_one();
    }

    #[cfg(test)]
    pub(super) fn counts(&self) -> (usize, usize) {
        let state = self.state.lock().unwrap();
        (state.open, state.idle.values().map(Vec::len).sum())
    }
}

/// プールから借りた接続。手放すと、トランザクションの外にあり切れていなければプールに戻る。
pub(super) struct Pooled {
    pool: &'static Pool,
    key: Option<Key>,
    client: Option<Client>,
    in_transaction: bool,
}
impl Pooled {
    /// トランザクションを始める（`BEGIN ...`）。終えるまでは、手放してもプールに戻さない。
    pub(super) fn begin(&mut self, sql: &str) -> Result<(), postgres::Error> {
        self.in_transaction = true;
        self.batch_execute(sql)
    }
    /// トランザクションを終える（`COMMIT` か `ROLLBACK`）。成功したときだけ、プールに戻せる状態にする。
    pub(super) fn end(&mut self, sql: &str) -> Result<(), postgres::Error> {
        self.batch_execute(sql)?;
        self.in_transaction = false;
        Ok(())
    }
}
impl Deref for Pooled {
    type Target = Client;
    fn deref(&self) -> &Client {
        self.client.as_ref().expect("接続は手放すまで持っている")
    }
}
impl DerefMut for Pooled {
    fn deref_mut(&mut self) -> &mut Client {
        self.client.as_mut().expect("接続は手放すまで持っている")
    }
}
impl Drop for Pooled {
    fn drop(&mut self) {
        let (Some(client), Some(key)) = (self.client.take(), self.key.take()) else {
            return;
        };
        if self.in_transaction || client.is_closed() {
            drop(client);
            self.pool.forget();
        } else {
            self.pool.give_back(key, client);
        }
    }
}

#[cfg(test)]
mod tests {
    //! DOMAID_DATABASE_URL の PostgreSQL を使う。試験ごとに別のプールを作る。
    use super::*;

    fn pool(max: usize, wait: Duration) -> &'static Pool {
        Box::leak(Box::new(Pool::new(max, wait)))
    }
    fn get(pool: &'static Pool) -> io::Result<Pooled> {
        let url = super::super::database_url()?;
        pool.get((url.clone(), None), || {
            Client::connect(&url, postgres::NoTls).map_err(io::Error::other)
        })
    }
    fn backend(client: &mut Pooled) -> i32 {
        client
            .query_one("SELECT pg_backend_pid()", &[])
            .unwrap()
            .get(0)
    }

    #[test]
    fn a_returned_connection_is_used_again() {
        let pool = pool(2, Duration::from_secs(1));
        let mut first = get(pool).unwrap();
        let pid = backend(&mut first);
        drop(first);
        assert_eq!(pool.counts(), (1, 1));
        assert_eq!(backend(&mut get(pool).unwrap()), pid);
    }

    #[test]
    fn a_connection_left_inside_a_transaction_is_closed_instead_of_reused() {
        let pool = pool(2, Duration::from_secs(1));
        let mut first = get(pool).unwrap();
        let pid = backend(&mut first);
        first.begin("BEGIN").unwrap();
        drop(first);
        assert_eq!(pool.counts(), (0, 0));
        let mut second = get(pool).unwrap();
        assert_ne!(backend(&mut second), pid);
        // 終えたトランザクションの接続は戻る。
        second.begin("BEGIN").unwrap();
        second.end("COMMIT").unwrap();
        drop(second);
        assert_eq!(pool.counts(), (1, 1));
    }

    #[test]
    fn requests_beyond_the_limit_wait_and_then_give_up() {
        let pool = pool(1, Duration::from_millis(300));
        let held = get(pool).unwrap();
        let started = Instant::now();
        let error = get(pool).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(started.elapsed() >= Duration::from_millis(300));
        // 返ってくれば、待っていた要求が受け取る。
        let pool = self::pool(1, Duration::from_secs(5));
        let held_long = get(pool).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                drop(held_long);
            });
            get(pool).unwrap();
        });
        drop(held);
    }

    #[test]
    fn a_failed_connection_does_not_use_up_the_limit() {
        let pool = pool(1, Duration::from_millis(100));
        for _ in 0..3 {
            let error = pool
                .get(("postgresql://invalid".into(), None), || {
                    Err(io::Error::other("接続できない"))
                })
                .err()
                .unwrap();
            assert_eq!(error.to_string(), "接続できない");
        }
        assert_eq!(pool.counts(), (0, 0));
        get(pool).unwrap();
    }
}
