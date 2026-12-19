// @ts-check
// HTTP操作と長い処理の待受を共通化する。DOMには文字だけを挿入する。
export class ApiError extends Error {
  /** @param {string} message @param {number} status */
  constructor(message, status) { super(message); this.status = status; }
}
// 事例に属する API（/api/v1/ の後ろ）。サーバーの `case_route`（src/review.rs）と同じ一覧。
// これらはページの事例ID（/cases/{case_id}/）の下へ送る。docs/詳細設計/API設計/事例.md の「経路の分類」。
const CASE_ROUTES = new Set(['case', 'change', 'compare', 'backup', 'execution', 'execute', 'agent/propose', 'agent/explain', 'agent/flow-scan', 'agent/investigate', 'agent/plan', 'flow', 'link-changes', 'architecture', 'report', 'report-html', 'system-diagram/dialogue']);
/** 開いているページの事例ID。事例の画面は /cases/{case_id}/ の下にある。 @returns {string} */
export function caseId() {
  const match = location.pathname.match(/^\/cases\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\//);
  if (!match) throw new ApiError('事例の画面ではありません（/cases/{case_id}/ を開いてください）', 400);
  return match[1];
}
/** 事例の画面の基点（/cases/{case_id}/）。 @returns {string} */
export function caseBase() { return `/cases/${caseId()}/`; }
/** 同じ事例の画面のURL（name は workbench、flow など。空は最初の画面）。 @param {string} name @returns {URL} */
export function screenUrl(name) { return new URL(caseBase() + name, location.origin); }
/** 事例に属する API の経路か。 @param {string} path @returns {boolean} */
export function isCaseRoute(path) {
  if (!path.startsWith('/api/v1/')) return false;
  const route = path.slice('/api/v1/'.length).split('?')[0];
  return CASE_ROUTES.has(route) || route.startsWith('browser-screenshot/');
}
/** 事例に属する API を、事例 id の下へ直す。ほかの経路はそのまま。 @param {string} path @param {string} id @returns {string} */
export function routeFor(path, id) {
  return isCaseRoute(path) ? `/api/v1/cases/${id}/${path.slice('/api/v1/'.length)}` : path;
}
/** 事例に属する API を、開いているページの事例IDの下へ直す。 @param {string} path @returns {string} */
export function routed(path) { return isCaseRoute(path) ? routeFor(path, caseId()) : path; }
/** @returns {string} */
function token() {
  const meta = document.querySelector('meta[name="review-token"]');
  if (!(meta instanceof HTMLMetaElement)) throw Error('操作トークンを読み取れません');
  return meta.content;
}
/** @param {Response} response @returns {Promise<any>} */
async function decode(response) {
  let data;
  try { data = await response.json(); } catch { throw new ApiError(`サーバーの応答を読み取れませんでした（HTTP ${response.status}）`, response.status); }
  if (!response.ok) throw new ApiError(data?.error || `HTTP ${response.status}`, response.status);
  return data;
}
/** @param {string} method @param {string} path @param {unknown} [body] @param {string} [operationToken] @returns {Promise<any>} */
export async function apiRequest(method, path, body, operationToken = token()) {
  const headers = { 'X-Review-Token': operationToken, ...(body !== undefined ? { 'Content-Type': 'application/json' } : {}), ...(method === 'POST' ? { Prefer: 'respond-async' } : {}) };
  const response = await fetch(routed(path), { method, headers, body: body !== undefined ? JSON.stringify(body) : undefined });
  let data = await decode(response);
  if (response.status !== 202 || data?.kind !== 'request') return data;
  if (!/^\d+$/.test(data.id)) throw new ApiError('処理の識別子が不正です', 500);
  const jobPath = '/api/v1/jobs/' + data.id;
  const notice = typeof document === 'undefined' ? null : document.createElement('div');
  const label = typeof document === 'undefined' ? null : document.createElement('span');
  if (notice && label) {
    notice.className = 'request-job note'; notice.setAttribute('role', 'status');
    const cancel = document.createElement('button'); cancel.type = 'button'; cancel.textContent = '結果の待受を中止';
    cancel.title = '送信済みのAI処理と保存は完了する場合があります';
    cancel.addEventListener('click', async () => {
      cancel.disabled = true;
      try { await decode(await fetch(jobPath, { method: 'DELETE', headers: { 'X-Review-Token': operationToken, 'Content-Type': 'application/json' } })); }
      catch (error) { if (label) label.textContent = error instanceof Error ? error.message : String(error); }
    });
    notice.append(label, document.createTextNode(' '), cancel);
    document.getElementById('status')?.after(notice);
  }
  let delay = 50;
  try {
    while (data.status === 'queued' || data.status === 'running') {
      if (label) label.textContent = data.status === 'queued' ? '処理の開始を待っています' : '読取・AI処理を実行しています';
      await new Promise(resolve => setTimeout(resolve, delay));
      delay = Math.min(delay * 2, 500);
      data = await decode(await fetch(jobPath, { headers: { 'X-Review-Token': operationToken } }));
    }
    if (data.status === 'cancelled') throw new Error('結果の待受を中止しました。送信済みの処理と保存は完了する場合があります');
    if (data.status !== 'completed' || typeof data.response_status !== 'number') throw new ApiError('処理状態を読み取れません', 500);
    if (data.response_status >= 400) throw new ApiError(data.result?.error || `HTTP ${data.response_status}`, data.response_status);
    return data.result;
  } finally { notice?.remove(); }
}
