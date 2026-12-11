import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { createXiyaClient } from './xiya-client.mjs';

const execute = promisify(execFile);
const name = 'xiya-browser-local';
const token = 'local-test-token';
const report = {
  profileId: 'prof-fixture', status: 'checkpoint', reason: 'Test page needs review',
  observedAt: '2026-12-10T10:00:00Z',
};

async function mock(t, dir, options = {}) {
  const counts = { authenticated: 0, initialized: 0 };
  const instanceId = randomUUID();
  const server = http.createServer(async (req, res) => {
    function respond(status, data) {
      res.writeHead(status, { 'Content-Type': 'application/json' });
      res.end(data === undefined ? '' : JSON.stringify(data));
    }
    if (req.url === '/health') {
      assert.equal(req.headers.authorization, undefined);
      respond(200, { ok: true, data: { service: name, instanceId } });
      return;
    }
    counts.authenticated++;
    if (req.headers.authorization !== 'Bearer ' + token) {
      respond(401);
      return;
    }
    if (req.url.startsWith('/api/v1/profiles/prof-fixture/inspection?')) {
      respond(200, { ok: true, data: report });
      return;
    }
    if (req.url !== '/mcp') {
      respond(200, { ok: true, data: [] });
      return;
    }
    let incoming = '';
    for await (const chunk of req) incoming += chunk;
    const { id, method } = JSON.parse(incoming);
    if (method === 'initialize') {
      counts.initialized++;
      respond(200, { jsonrpc: '2.0', id, result: {
        serverInfo: { name }, protocolVersion: '2025-11-25',
      } });
    } else if (method === 'notifications/initialized') {
      respond(202);
    } else if (options.fail?.()) {
      req.socket.destroy();
    } else {
      respond(200, { jsonrpc: '2.0', id, result: method === 'tools/list' ? { tools: [] } : {} });
    }
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => server.close(resolve)));
  const port = server.address().port;
  async function publish(id = instanceId) {
    await writeFile(path.join(dir, 'api.endpoint.json'), JSON.stringify({ service: name, port, instanceId: id }));
    await writeFile(path.join(dir, 'api.port'), port + '\n');
  }
  return { counts, publish };
}

async function directory(t) {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'xiya-client-test-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  return dir;
}

test('discovers a new port, then renegotiates after a socket failure', async (t) => {
  const dir = await directory(t);
  let fail = false;
  const first = await mock(t, dir, { fail: () => fail });
  const second = await mock(t, dir);
  await first.publish();
  const client = createXiyaClient({ dataDir: dir, token });
  assert.deepEqual(await client.tools(), { tools: [] });
  assert.equal(first.counts.initialized, 1);
  fail = true;
  const read = client.tools();
  // The first server drops the established request while the second publishes a new port.
  await new Promise((resolve) => setTimeout(resolve, 80));
  await second.publish();
  assert.deepEqual(await read, { tools: [] });
  assert.equal(second.counts.initialized, 1);
  assert.deepEqual(await client.inspect('prof-fixture'), report);
});

test('never sends a Bearer token to a mismatched discovery instance', async (t) => {
  const dir = await directory(t);
  const server = await mock(t, dir);
  await server.publish(randomUUID());
  const client = createXiyaClient({ dataDir: dir, token });
  await assert.rejects(client.profiles(), /instance identity/);
  assert.equal(server.counts.authenticated, 0);
});

test('PowerShell 5.1 and 7 can discover, negotiate and round-trip DPAPI reports', {
  skip: process.platform !== 'win32' || process.env.XIYA_TEST_POWERSHELL !== '1',
}, async (t) => {
  const dir = await directory(t);
  const server = await mock(t, dir);
  await server.publish();
  const script = fileURLToPath(new URL('./Get-XiyaLocalApi.ps1', import.meta.url));
  for (const shell of ['powershell.exe', 'pwsh.exe']) {
    const invoke = async (...args) => {
      const { stdout } = await execute(shell, ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', script, ...args], {
        env: { ...process.env, XIYA_API_TOKEN: token, XIYA_DATA_DIR: dir }, timeout: 20000,
      });
      return JSON.parse(stdout);
    };
    assert.deepEqual(await invoke('-Command', 'mcp-tools'), { tools: [] });
    const protectedFile = path.join(dir, shell + '.dpapi');
    assert.deepEqual(await invoke('-Command', 'inspect', '-ProfileId', 'prof-fixture', '-ProtectedReportPath', protectedFile), report);
    assert.equal((await readFile(protectedFile)).includes(Buffer.from(report.reason)), false);
    assert.deepEqual(await invoke('-Command', 'read-report', '-ProtectedReportPath', protectedFile), report);
  }
});
