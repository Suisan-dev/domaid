// @ts-check
// 公開前チェックの画面（No.606）。対象のディレクトリは起動のときに決まり、ここからは URL と言語だけを送る。
// 画面には文字だけを挿入する。文はサーバーの1か所（src/prepublish.rs の text）から受け取る。
import { apiRequest } from '/ui/api.js';

/** @param {string} id @returns {HTMLElement} */
function element(id) {
  const found = document.getElementById(id);
  if (!found) throw Error('画面の部品がありません: ' + id);
  return found;
}
/** @param {string} tag @param {string} text @param {string} [className] @returns {HTMLElement} */
function make(tag, text, className) {
  const node = document.createElement(tag);
  node.textContent = text;
  if (className) node.className = className;
  return node;
}

const form = /** @type {HTMLFormElement} */ (element('check-form'));
const input = /** @type {HTMLInputElement} */ (element('target-url'));
const button = /** @type {HTMLButtonElement} */ (element('run'));
const language = /** @type {HTMLSelectElement} */ (element('language'));
/** @type {Record<string, string>} */
let text = {};
/** 最後に実行したチェックの URL。言語を切り替えたときに、同じ条件で表示し直すために持つ。 @type {string | null} */
let lastUrl = null;
let running = false;

/** @param {unknown} error */
function fail(error) {
  element('status').textContent = '';
  element('alert').textContent = error instanceof Error ? error.message : String(error);
}

/** 画面の文を読み込む。lang が空なら、起動のときの言語。 @param {string} lang */
async function loadText(lang) {
  const info = await apiRequest('GET', '/api/v1/prepublish' + (lang ? '?lang=' + encodeURIComponent(lang) : ''));
  text = info.text;
  document.documentElement.lang = info.lang;
  language.value = info.lang;
  document.title = 'domaid｜' + text.title;
  element('title').textContent = text.title;
  element('lead').textContent = text.ui_lead;
  element('root-label').textContent = text.target_dir;
  element('root').textContent = info.root;
  element('scope-note').textContent = text.ui_scope_note;
  element('url-label').textContent = text.ui_url_label;
  element('url-help').textContent = text.ui_url_help;
  element('language-label').textContent = text.ui_lang_label;
  element('result-heading').textContent = text.ui_result_heading;
  button.textContent = text.ui_run;
  button.disabled = running;
}

/** @param {any} item @returns {HTMLElement} */
function itemSection(item) {
  const section = document.createElement('section');
  section.className = 'prepublish-item';
  section.dataset.item = item.item;
  section.dataset.state = item.state;
  const heading = make('h3', item.title);
  heading.append(' ', make('span', item.state_label, 'prepublish-state'));
  section.append(heading);
  if (item.findings.length) {
    const list = document.createElement('ul');
    list.className = 'prepublish-findings';
    for (const finding of item.findings) {
      const row = document.createElement('li');
      row.append(make('strong', finding.text), ' ', make('span', finding.basis, 'prepublish-basis'), ' ', make('code', finding.location));
      if (finding.review_note) row.append(make('span', finding.review_note, 'prepublish-review'));
      list.append(row);
    }
    section.append(list);
  }
  if (item.truncated) section.append(make('p', item.truncated, 'note'));
  const details = document.createElement('details');
  // 確かめていないことがある項目は、見落とさないよう開いておく。
  details.open = item.state !== 'not_found' || item.not_checked.length > 0;
  details.append(make('summary', text.ui_details));
  for (const [label, lines] of [[item.checked_label, item.checked], [item.not_checked_label, item.not_checked]]) {
    if (!lines.length) continue;
    details.append(make('h4', label));
    const list = document.createElement('ul');
    for (const line of lines) list.append(make('li', line));
    details.append(list);
  }
  section.append(details);
  return section;
}

/** @param {any} result */
function show(result) {
  const display = result.display;
  const verdict = element('verdict');
  verdict.textContent = result.found ? text.ui_done_found : text.ui_done_not_found;
  verdict.dataset.found = String(result.found);
  const summary = element('summary');
  summary.replaceChildren(...display.summary.map((/** @type {string} */ line) => make('li', line)));
  if (display.files_skipped) summary.append(make('li', display.files_skipped));
  element('items').replaceChildren(...display.items.map(itemSection));
  element('closing').textContent = display.closing;
  element('result').hidden = false;
}

/** @param {string | null} url @param {boolean} focus */
async function check(url, focus) {
  running = true;
  button.disabled = true;
  // 実行中に言語を変えると、結果だけが前の言語で出てしまうので、終わるまで選べなくする。
  language.disabled = true;
  element('alert').textContent = '';
  element('status').textContent = text.ui_running;
  try {
    const result = await apiRequest('POST', '/api/v1/prepublish', { url, lang: language.value });
    lastUrl = url;
    show(result);
    element('status').textContent = '';
    if (focus) element('result-heading').focus();
  } catch (error) {
    fail(error);
  } finally {
    running = false;
    button.disabled = false;
    language.disabled = false;
  }
}

form.addEventListener('submit', event => {
  event.preventDefault();
  if (running) return;
  const url = input.value.trim();
  check(url === '' ? null : url, true);
});
language.addEventListener('change', async () => {
  try {
    await loadText(language.value);
    // 結果を出したあとなら、同じ条件でもう一度確かめて、選んだ言語で表示し直す。
    if (!element('result').hidden && !running) await check(lastUrl, false);
  } catch (error) {
    fail(error);
  }
});
loadText('').catch(fail);
