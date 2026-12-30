// 公開前チェックの画面（No.606）を、実際の domaid とブラウザで確かめる。
// 対象は、この試験の中で作る架空のリポジトリと、架空の応答を返す手元のサーバー。PostgreSQL も AI エージェントも使わない。
// spec: 606-N01 606-N02 606-N03 606-N06 606-V03 606-S03 606-D01
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdtemp, rm, writeFile, readdir } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { resolve, join } from 'node:path';
import { chromium } from 'playwright';

const root = resolve(import.meta.dirname, '..');
const binary = process.env.REVIEW_BINARY || join(root, 'target/debug/domaid');
const temporary = await mkdtemp(join(tmpdir(), 'domaid-prepublish-ui-'));
// 架空の値。秘密情報の検査（gitleaks）が取り違えないよう、実行時に組み立てる。
const secret = ['q8Zr2Lm9', 'Xc4Vb7Nn1Kp0'].join('');
await writeFile(join(temporary, 'docker-compose.yml'), 'services:\n  db:\n    image: postgres:16\n    ports:\n      - "5432:5432"\n    environment:\n      POSTGRES_PASSWORD: postgres\n');
await writeFile(join(temporary, '.env'), `SESSION_SECRET=${secret}\n`);
const filesBefore = (await readdir(temporary)).sort();

// 架空の対象。/.env と /api/users に認証なしで応え、/admin は Basic 認証で admin/admin を通し、ほかは内部の情報つきの 500。
const target = createServer((request, response) => {
  const send = (status, body, headers = {}) => { response.writeHead(status, { 'Content-Type': 'text/plain', ...headers }); response.end(body); };
  const path = (request.url || '/').split('?')[0];
  // 最初の要求だけ少し待たせ、実行中の画面の状態を確かめられるようにする。
  if (path === '/') return setTimeout(() => send(200, 'synthetic clinic'), 800);
  if (path === '/.env') return send(200, 'SESSION_SECRET=synthetic\n');
  if (path === '/api/users') return send(200, '[{"name":"synthetic user"}]');
  if (path === '/admin') {
    if (request.headers.authorization === 'Basic ' + Buffer.from('admin:admin').toString('base64')) return send(200, 'admin console');
    return send(401, 'auth', { 'WWW-Authenticate': 'Basic realm="x"' });
  }
  send(500, 'Traceback (most recent call last):\n  File "/srv/app/main.py"');
});
await new Promise(done => target.listen(0, '127.0.0.1', () => done(undefined)));
const targetAddress = target.address();
assert.ok(targetAddress && typeof targetAddress === 'object');
const targetUrl = `http://127.0.0.1:${targetAddress.port}`;

let child, browser;
function start() {
  // データベースと AI エージェントの設定を外して起動する。
  const env = { ...process.env };
  for (const name of ['DOMAID_DATABASE_URL', 'EEL_AGENT_URL', 'EEL_AGENT_TOKEN_FILE']) delete env[name];
  child = spawn(binary, ['prepublish', temporary, '--serve', '--port', '0', '--lang', 'ja'], { stdio: ['ignore', 'pipe', 'pipe'], env });
  return new Promise((done, reject) => {
    let out = '', error = '';
    const timer = setTimeout(() => reject(Error(error || 'startup timeout')), 15000);
    child.stderr.on('data', part => error += part);
    child.stdout.on('data', part => { out += part; const match = /http:\/\/127\.0\.0\.1:\d+/.exec(out); if (match) { clearTimeout(timer); done(match[0]); } });
    child.once('exit', () => { clearTimeout(timer); reject(Error(error || 'server stopped')); });
    child.once('error', error => { clearTimeout(timer); reject(error); });
  });
}
try {
  const url = await start();
  browser = await chromium.launch({ headless: true, executablePath: process.env.REVIEW_BROWSER_EXECUTABLE || undefined, args: ['--no-sandbox'] });
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  page.setDefaultTimeout(30000);
  const errors = []; page.on('pageerror', error => errors.push(error.message));
  page.on('console', message => { if (message.type() === 'error') errors.push(message.text()); });
  await page.goto(url + '/');

  // 606-N01：画面が開き、対象のディレクトリと日本語の文が出る。
  await page.getByRole('heading', { level: 1, name: '公開前チェック' }).waitFor();
  assert.match(await page.locator('#root').innerText(), /domaid-prepublish-ui-/);
  const run = page.getByRole('button', { name: 'チェックを実行する' });
  await run.waitFor();

  // 606-N02：URL を入れずに実行すると、ファイルで分かる項目は「見つけた」、動かして確かめる項目は「確かめていない」。
  await run.click();
  await page.locator('#result:not([hidden])').waitFor();
  const state = item => page.locator(`.prepublish-item[data-item="${item}"]`).getAttribute('data-state');
  assert.equal(await state('secrets_in_repository'), 'found');
  assert.equal(await state('database_exposure'), 'found');
  assert.equal(await state('unauthenticated_access'), 'not_checked');
  assert.equal(await state('error_leak'), 'not_checked');
  assert.equal(await page.locator('.prepublish-item').count(), 5);
  await page.getByText('--url が無いので、動かして確かめていない').first().waitFor();

  // 606-V03：手元でない URL は断り、理由を画面に出す。結果は前のまま。
  await page.locator('#target-url').fill('http://example.invalid');
  await run.click();
  await page.locator('#alert').getByText('手元で動かしている対象', { exact: false }).waitFor();
  assert.equal(await state('error_leak'), 'not_checked');

  // 606-N03：手元の対象の URL を入れて実行すると、5項目とも「見つけた」になり、根拠の種類が出る。
  await page.locator('#target-url').fill(targetUrl);
  await run.click();
  // 606-N06：実行中は、実行のボタンと言語の選択を使えなくする。終わると戻る。
  await page.locator('#status').getByText('確かめています', { exact: false }).waitFor();
  assert.equal(await page.locator('#language').isDisabled(), true);
  assert.equal(await run.isDisabled(), true);
  await page.locator('.prepublish-item[data-item="error_leak"][data-state="found"]').waitFor();
  for (const item of ['default_credentials', 'unauthenticated_access', 'database_exposure', 'secrets_in_repository', 'error_leak']) assert.equal(await state(item), 'found', item);
  await page.getByText('動かして観測した').first().waitFor();
  await page.getByText('ファイルを読んだ').first().waitFor();
  await page.getByText('GET /.env -> 200').waitFor();
  assert.equal(await page.locator('#alert').innerText(), '');
  assert.equal(await page.locator('#language').isDisabled(), false);
  assert.equal(await page.locator('#verdict').getAttribute('data-found'), 'true');
  // 606-D01：「安全」とは出さず、見つからなかったことは安全を意味しないと書く。
  await page.getByText('見つからなかったことは、安全であることを意味しません。', { exact: false }).waitFor();
  // 606-S03：秘密の値そのものは画面に出さない。
  assert.ok(!(await page.locator('body').innerText()).includes(secret));
  if (process.env.PREPUBLISH_SCREENSHOT) await page.screenshot({ path: process.env.PREPUBLISH_SCREENSHOT + '-ja.png', fullPage: true });

  // 606-N01：言語を英語に切り替えると、画面の文と結果が英語になる。
  await page.locator('#language').selectOption('en');
  await page.getByRole('heading', { level: 1, name: 'Pre-publication check' }).waitFor();
  await page.getByText('observed on the running target').first().waitFor();
  await page.getByText('Finding nothing does not mean the software is safe.', { exact: false }).waitFor();
  assert.equal(await page.locator('html').getAttribute('lang'), 'en');
  if (process.env.PREPUBLISH_SCREENSHOT) await page.screenshot({ path: process.env.PREPUBLISH_SCREENSHOT + '-en.png', fullPage: true });

  // 606-D01：対象のディレクトリには何も書いていない。
  assert.deepEqual((await readdir(temporary)).sort(), filesBefore);
  assert.deepEqual(errors, []);
  console.log('公開前チェックの画面: ブラウザで、ファイルだけの実行・URLつきの実行・誤った URL・英語への切り替えを確かめた');
} finally {
  await browser?.close();
  if (child && child.exitCode === null) { const ended = new Promise(done => child.once('exit', done)); child.kill('SIGTERM'); await ended; }
  await new Promise(done => target.close(() => done(undefined)));
  await rm(temporary, { recursive: true, force: true });
}
