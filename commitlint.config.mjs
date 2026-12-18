// コミットメッセージの型を検査する。例: "feat(cli): バックアップ(No.510)の出力先の検査を足す"
// 2026-12-18 から適用する。それより前の型なしのコミットは書き換えない
// 工程ごとに型を変える：docs（テスト設計・設計書）→ test（落ちるテスト）→ feat（実装）
const config = {
  extends: ['@commitlint/config-conventional'],
  rules: {
    'type-enum': [
      2,
      'always',
      ['feat', 'fix', 'docs', 'style', 'refactor', 'perf', 'test', 'build', 'ci', 'chore', 'revert'],
    ],
    // 日本語の件名を許すため、大文字・小文字の決まりは外す
    'subject-case': [0],
    // 日本語の本文は空白で折り返さないため、行の長さの上限は外す
    'body-max-line-length': [0],
    'footer-max-line-length': [0],
  },
};

export default config;
