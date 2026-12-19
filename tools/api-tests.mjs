import assert from 'node:assert/strict';
import { test } from 'node:test';
import { apiRequest, ApiError, routed } from '../ui/api.js';

const CASE = '0b6f1c1e-6a39-4f53-9c3e-2f0d8a7c5b41';

test('queued API replies retain errors and execution jobs keep their existing contract', async () => {
  const original=globalThis.fetch;
  globalThis.location={pathname:`/cases/${CASE}/workbench`,origin:'http://127.0.0.1:1'};
  try {
    const calls=[];
    const replies=[
      new Response(JSON.stringify({kind:'request',id:'1',status:'queued'}),{status:202}),
      new Response(JSON.stringify({kind:'request',id:'1',status:'completed',response_status:400,result:{error:'invalid source'}})),
    ];
    globalThis.fetch=async(...args)=>{calls.push(args);const reply=replies.shift();assert.ok(reply);return reply;};
    await assert.rejects(()=>apiRequest('POST','/api/v1/understand',{},'test'),error=>error instanceof ApiError && error.status===400 && error.message==='invalid source');
    assert.equal(calls[0][1].headers.Prefer,'respond-async');
    assert.equal(calls[1][0],'/api/v1/jobs/1');
    globalThis.fetch=async(path)=>{calls.push([path]);return new Response(JSON.stringify({status:'running',id:'execution'}),{status:202});};
    assert.deepEqual(await apiRequest('POST','/api/v1/execute',{},'test'),{status:'running',id:'execution'});
    assert.equal(calls.at(-1)[0],`/api/v1/cases/${CASE}/execute`);
    globalThis.fetch=async()=>new Response(JSON.stringify({kind:'request',status:'queued',id:'../case'}),{status:202});
    await assert.rejects(()=>apiRequest('POST','/api/v1/ai',{},'test'),/識別子が不正/);
  } finally {globalThis.fetch=original;delete globalThis.location;}
});

test('case routes go under the case id of the page and server-wide routes stay as they are', () => {
  globalThis.location={pathname:`/cases/${CASE}/flow`,origin:'http://127.0.0.1:1'};
  try {
    assert.equal(routed('/api/v1/case'),`/api/v1/cases/${CASE}/case`);
    assert.equal(routed('/api/v1/report-html?x=1'),`/api/v1/cases/${CASE}/report-html?x=1`);
    assert.equal(routed('/api/v1/browser-screenshot/e1/s1'),`/api/v1/cases/${CASE}/browser-screenshot/e1/s1`);
    for (const path of ['/api/v1/understand','/api/v1/agent','/api/v1/agent/scan','/api/v1/jobs/1','/api/v1/system-diagram/dialogue/read']) assert.equal(routed(path),path);
    globalThis.location={pathname:'/flow',origin:'http://127.0.0.1:1'};
    assert.equal(routed('/api/v1/understand'),'/api/v1/understand');
    assert.throws(()=>routed('/api/v1/case'),error=>error instanceof ApiError && error.status===400);
  } finally {delete globalThis.location;}
});
