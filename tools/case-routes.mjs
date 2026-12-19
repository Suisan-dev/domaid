// 試験の道具から、事例に属する API と画面を事例IDの下で呼ぶ（docs/詳細設計/API設計/事例.md の「事例の経路」）。
import { mkdirSync, readFileSync, renameSync } from 'node:fs';
import { join } from 'node:path';
import { routeFor } from '../ui/api.js';

/** CLI の case init で作った事例を、データの保存先の cases/{case_id} へ移し、事例IDを返す。 */
export function placeCase(caseDir, data) {
  const { case_id: id } = JSON.parse(readFileSync(join(caseDir, 'case.json'), 'utf8'));
  mkdirSync(join(data, 'cases'), { recursive: true });
  renameSync(caseDir, join(data, 'cases', id));
  return id;
}

/** 画面版のサーバーで、事例が1つのとき / が移す先（/cases/{case_id}/）から事例IDを読む。 */
export async function appCaseId(url) {
  const response = await fetch(url + '/', { redirect: 'manual' });
  const match = (response.headers.get('location') || '').match(/^\/cases\/([0-9a-f-]{36})\/$/);
  if (response.status !== 303 || !match) throw new Error(`事例の画面へ移せませんでした（HTTP ${response.status}）`);
  return match[1];
}

/** 経路（/api/v1/...）を、事例 id の下へ直した完全な URL にする関数。 */
export function caseUrl(url, id) {
  return path => url + routeFor(path, id);
}
