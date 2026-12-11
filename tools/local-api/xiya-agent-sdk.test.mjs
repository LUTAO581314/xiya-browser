import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import {
  XiyaApiError,
  attachHumanizerToCdpSession,
  createXiyaAgentClient,
  gaussianPointInBox,
  generateWindMousePath,
  inertialWheelFrames,
  logNormalTypingPlan,
} from './xiya-agent-sdk.mjs';

const SERVICE = 'xiya-browser-local';
const TOKEN = 'sdk-test-token';

async function createTempDataDir(t) {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'xiya-agent-sdk-test-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  return dir;
}

async function startMockServer(t, dir, options = {}) {
  const instanceId = randomUUID();
  const recordedTools = [];
  const recordedRest = [];
  let authenticated = 0;
  let initialized = 0;

  const server = http.createServer(async (req, res) => {
    function respond(status, payload) {
      res.writeHead(status, { 'Content-Type': 'application/json' });
      res.end(payload === undefined ? '' : JSON.stringify(payload));
    }

    if (req.url === '/health') {
      assert.equal(req.headers.authorization, undefined);
      respond(200, {
        ok: true,
        data: {
          service: SERVICE,
          instanceId,
          version: '0.2.0',
          kernelVersion: '148.0.0.0',
          runningSessions: 1,
        },
        error: null,
      });
      return;
    }

    authenticated += 1;
    if (req.headers.authorization !== `Bearer ${TOKEN}`) {
      respond(401, { ok: false, data: null, error: 'Unauthorized' });
      return;
    }

    if (req.url !== '/mcp') {
      let raw = '';
      for await (const chunk of req) raw += chunk;
      const body = raw ? JSON.parse(raw) : null;
      recordedRest.push({ method: req.method, url: req.url, body });

      if (options.onRest) {
        const custom = options.onRest({ method: req.method, url: req.url, body });
        if (custom) {
          respond(custom.status ?? 200, custom.payload);
          return;
        }
      }

      if (req.url.startsWith('/api/v1/profiles/prof-demo/inspection?')) {
        respond(200, {
          ok: true,
          data: {
            profileId: 'prof-demo',
            status: 'online',
            reason: 'Matched title',
            observedAt: '2026-12-12T00:00:00Z',
          },
          error: null,
        });
        return;
      }

      respond(200, { ok: true, data: { route: req.url, method: req.method }, error: null });
      return;
    }

    let incoming = '';
    for await (const chunk of req) incoming += chunk;
    const { id, method, params } = JSON.parse(incoming);

    if (method === 'initialize') {
      initialized += 1;
      respond(200, {
        jsonrpc: '2.0',
        id,
        result: {
          protocolVersion: '2025-11-25',
          capabilities: { tools: {} },
          serverInfo: { name: SERVICE, version: '0.2.0' },
        },
      });
      return;
    }
    if (method === 'notifications/initialized') {
      respond(202);
      return;
    }
    if (options.failOnCall?.()) {
      req.socket.destroy();
      return;
    }
    if (method === 'ping') {
      respond(200, { jsonrpc: '2.0', id, result: {} });
      return;
    }
    if (method === 'tools/list') {
      respond(200, {
        jsonrpc: '2.0',
        id,
        result: { tools: [{ name: 'list_profiles' }, { name: 'manage_guardrails' }] },
      });
      return;
    }
    if (method === 'tools/call') {
      recordedTools.push({ name: params.name, args: params.arguments });
      if (options.onToolCall) {
        const custom = options.onToolCall(params.name, params.arguments);
        if (custom) {
          respond(200, { jsonrpc: '2.0', id, result: custom });
          return;
        }
      }
      respond(200, {
        jsonrpc: '2.0',
        id,
        result: {
          content: [
            {
              type: 'text',
              text: JSON.stringify({ tool: params.name, args: params.arguments }),
            },
          ],
          isError: false,
        },
      });
      return;
    }
    respond(200, {
      jsonrpc: '2.0',
      id,
      error: { code: -32601, message: 'Method not found' },
    });
  });

  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => server.close(resolve)));
  const port = server.address().port;

  async function publish(overrideId = instanceId) {
    await writeFile(
      path.join(dir, 'api.endpoint.json'),
      JSON.stringify({ service: SERVICE, port, instanceId: overrideId }),
    );
    await writeFile(path.join(dir, 'api.port'), `${port}\n`);
  }

  return {
    instanceId,
    port,
    publish,
    recordedTools,
    recordedRest,
    getCounts: () => ({ authenticated, initialized }),
  };
}

test('discovers endpoint, recovers from port rotation, and refuses mismatched instanceId', async (t) => {
  const dir = await createTempDataDir(t);
  let fail = false;
  const first = await startMockServer(t, dir, { failOnCall: () => fail });
  const second = await startMockServer(t, dir);
  await first.publish();

  const client = createXiyaAgentClient({ dataDir: dir, token: TOKEN });
  const health = await client.health();
  assert.equal(health.service, SERVICE);
  assert.equal(health.version, '0.2.0');

  assert.deepEqual(await client.ping(), {});
  const toolsList = await client.tools();
  assert.equal(toolsList.tools.length, 2);
  assert.equal(first.getCounts().initialized, 1);

  fail = true;
  const pending = client.listProfiles();
  await new Promise((resolve) => setTimeout(resolve, 60));
  await second.publish();
  const res = await pending;
  assert.equal(res.tool, 'list_profiles');
  assert.equal(second.getCounts().initialized, 1);

  // Mismatched discovery instanceId must fail without sending Bearer token.
  const thirdDir = await createTempDataDir(t);
  const third = await startMockServer(t, thirdDir);
  await third.publish(randomUUID());
  const untrustedClient = createXiyaAgentClient({ dataDir: thirdDir, token: TOKEN });
  await assert.rejects(untrustedClient.listProfiles(), /instance identity/);
  assert.equal(third.getCounts().authenticated, 0);
});

test('covers all 21 MCP tools, REST endpoints, and guardrail error propagation', async (t) => {
  const dir = await createTempDataDir(t);
  const mock = await startMockServer(t, dir, {
    onToolCall(name, args) {
      if (name === 'page_navigate' && args.url.includes('captcha')) {
        return {
          content: [{ type: 'text', text: 'NEEDS_HUMAN_TAKEOVER: Turnstile challenge detected' }],
          isError: true,
        };
      }
      if (name === 'human_click' && args.selector === '#rate-limited') {
        return {
          content: [{ type: 'text', text: 'RATE_LIMIT_COOLDOWN: Hourly action budget exceeded' }],
          isError: true,
        };
      }
      return null;
    },
    onRest({ url }) {
      if (url === '/api/v1/profiles/prof-demo/guardrails') {
        return {
          status: 429,
          payload: {
            ok: false,
            data: null,
            error: 'RATE_LIMIT_COOLDOWN: Cooldown active for 25 minutes',
          },
        };
      }
      return null;
    },
  });
  await mock.publish();

  const client = createXiyaAgentClient({ dataDir: dir, token: TOKEN });

  await client.listProfiles();
  await client.listProxies();
  await client.testProxy('px-1');
  await client.createProfile({ name: 'TikTok US', group: 'US', tags: ['warm'], platform: 'tiktok' });
  await client.bindProxy('prof-demo', 'px-1');
  await client.bindProxy('prof-demo', null);
  await client.updateProfileTags('prof-demo', ['vip', 'verified']);
  await client.checkConsistency('prof-demo');
  await client.launchProfile('prof-demo', { mode: 'agent', restartIfRunning: true });
  await client.listSessions();

  const inspection = await client.inspect('prof-demo', 'Dashboard');
  assert.equal(inspection.status, 'online');

  await client.injectCookies('prof-demo', { cookies: 'sid=abc', url: 'https://example.com' });
  await client.exportCookies('prof-demo', true);
  await client.exportStorageState('prof-demo', { includeIndexedDb: false });
  await client.importStorageState('prof-demo', { cookies: [], origins: [] }, { navigateOrigin: false });
  await client.pageNavigate('prof-demo', 'https://example.com/feed', { timeoutMs: 12000 });
  await client.pageSnapshot('prof-demo', { maxNodes: 64 });
  await client.pageScreenshot('prof-demo', { format: 'jpeg', quality: 75 });

  await client.humanClick('prof-demo', 101);
  await client.humanClick('prof-demo', '#submit');
  await client.humanClick('prof-demo', { selector: '.btn', button: 'right', clickCount: 2 });
  await client.humanType('prof-demo', 'hello world', 'input[name="q"]');
  await client.humanType('prof-demo', 'updated', { backendNodeId: 88, clearFirst: true });
  await client.humanScroll('prof-demo', { deltaY: 420, deltaX: -15 });

  await client.getGuardrails('prof-demo');
  await client.configureGuardrails('prof-demo', { maxActionsPerHour: 80, quietHoursEnabled: true });
  await client.requestHumanTakeover('prof-demo', '2FA required');
  await client.clearHumanTakeover('prof-demo');
  await client.resetCooldown('prof-demo');
  await client.closeProfile('prof-demo');

  const calledNames = mock.recordedTools.map((entry) => entry.name);
  assert.deepEqual(calledNames, [
    'list_profiles',
    'list_proxies',
    'test_proxy',
    'create_profile',
    'bind_proxy',
    'bind_proxy',
    'update_profile_tags',
    'check_profile_consistency',
    'launch_profile',
    'list_sessions',
    'inject_cookies',
    'export_cookies',
    'export_storage_state',
    'import_storage_state',
    'page_navigate',
    'page_snapshot',
    'page_screenshot',
    'human_click',
    'human_click',
    'human_click',
    'human_type',
    'human_type',
    'human_scroll',
    'manage_guardrails',
    'manage_guardrails',
    'manage_guardrails',
    'manage_guardrails',
    'manage_guardrails',
    'close_profile',
  ]);

  assert.equal(mock.recordedTools[4].args.proxyId, 'px-1');
  assert.equal(mock.recordedTools[5].args.proxyId, null);
  assert.deepEqual(mock.recordedTools[17].args, { profileId: 'prof-demo', backendNodeId: 101 });
  assert.deepEqual(mock.recordedTools[19].args, {
    profileId: 'prof-demo',
    selector: '.btn',
    button: 'right',
    clickCount: 2,
  });
  assert.deepEqual(mock.recordedTools[21].args, {
    profileId: 'prof-demo',
    text: 'updated',
    backendNodeId: 88,
    clearFirst: true,
  });
  assert.deepEqual(mock.recordedTools[23].args, { profileId: 'prof-demo', action: 'get' });
  assert.deepEqual(mock.recordedTools[25].args, {
    profileId: 'prof-demo',
    action: 'request_takeover',
    reason: '2FA required',
  });

  // Error propagation: NEEDS_HUMAN_TAKEOVER and RATE_LIMIT_COOLDOWN (MCP + REST).
  await assert.rejects(
    client.pageNavigate('prof-demo', 'https://example.com/captcha'),
    (err) => err instanceof XiyaApiError && err.code === 'NEEDS_HUMAN_TAKEOVER' && /Turnstile/.test(err.message),
  );
  await assert.rejects(
    client.humanClick('prof-demo', '#rate-limited'),
    (err) => err instanceof XiyaApiError && err.code === 'RATE_LIMIT_COOLDOWN' && /Hourly action budget/.test(err.message),
  );
  await assert.rejects(
    client.rest('GET', '/api/v1/profiles/prof-demo/guardrails'),
    (err) => err instanceof XiyaApiError && err.code === 'RATE_LIMIT_COOLDOWN' && err.status === 429,
  );

  // Client-side validation guards.
  await assert.rejects(client.inspect('bad-id'), /Invalid profile id/);
  await assert.rejects(client.testProxy('bad-px'), /Invalid proxy id/);
  await assert.rejects(client.humanClick('prof-demo', {}), /backendNodeId or selector/);
  await assert.rejects(client.humanScroll('prof-demo', { deltaY: Number.NaN }), /finite numbers/);
});

test('covers v0.2.3 Team Hub and file upload SDK methods (MCP + REST)', async (t) => {
  const dir = await createTempDataDir(t);
  const mock = await startMockServer(t, dir, {
    onToolCall(name, args) {
      if (name === 'list_team_posts') {
        return {
          content: [
            {
              type: 'text',
              text: JSON.stringify({
                posts: [
                  {
                    id: 'post-1',
                    group: args.group ?? 'US',
                    platform: args.platform ?? 'tiktok',
                    status: args.status ?? 'pending',
                    title: 'Morning Launch',
                    media: [{ id: 'med-1', fileName: 'clip.mp4', sizeBytes: 1024 }],
                  },
                ],
              }),
            },
          ],
          isError: false,
        };
      }
      if (name === 'download_team_media') {
        if (args.mediaId === 'med-purged') {
          return {
            content: [{ type: 'text', text: '该视频已发布并完成自动空间清理' }],
            isError: true,
          };
        }
        return {
          content: [
            {
              type: 'text',
              text: JSON.stringify({
                localPath: args.saveAsPath ?? 'C:\\cache\\med-1-clip.mp4',
                fileName: 'clip.mp4',
                mimeType: 'video/mp4',
                sizeBytes: 1024,
                sha256: 'abc123',
              }),
            },
          ],
          isError: false,
        };
      }
      if (name === 'update_team_post_status') {
        return {
          content: [
            {
              type: 'text',
              text: JSON.stringify({
                id: args.postId,
                status: args.status,
                publishedUrl: args.publishedUrl ?? null,
              }),
            },
          ],
          isError: false,
        };
      }
      if (name === 'page_upload_files') {
        return {
          content: [
            {
              type: 'text',
              text: JSON.stringify({ uploaded: args.files.length, files: args.files }),
            },
          ],
          isError: false,
        };
      }
      return null;
    },
    onRest({ method, url, body }) {
      if (method === 'POST' && url === '/api/v1/team-hub/messages') {
        if (body?.channelGroup === 'forbidden') {
          return {
            status: 403,
            payload: { ok: false, data: null, error: 'Viewer cannot post messages' },
          };
        }
        return {
          status: 201,
          payload: {
            ok: true,
            data: {
              id: 42,
              channelGroup: body.channelGroup,
              body: body.body,
              postId: body.postId ?? null,
              kind: 'chat',
            },
            error: null,
          },
        };
      }
      return null;
    },
  });
  await mock.publish();

  const client = createXiyaAgentClient({ dataDir: dir, token: TOKEN });

  const allPosts = await client.listTeamPosts();
  assert.equal(allPosts.posts[0].id, 'post-1');

  const filteredPosts = await client.listTeamPosts({
    group: 'US',
    status: 'pending',
    profileId: 'prof-demo',
    platform: 'tiktok',
    limit: 20,
  });
  assert.equal(filteredPosts.posts[0].platform, 'tiktok');

  const media = await client.downloadTeamMedia({
    postId: 'post-1',
    mediaId: 'med-1',
    claimForProfileId: 'prof-demo',
    saveAsPath: 'C:\\tmp\\clip.mp4',
  });
  assert.equal(media.localPath, 'C:\\tmp\\clip.mp4');
  assert.equal(media.sha256, 'abc123');

  await client.downloadTeamMedia({ mediaId: 'med-2' });

  const claimed = await client.updateTeamPostStatus('post-1', {
    status: 'claimed',
    profileId: 'prof-demo',
    note: 'Claimed by agent',
  });
  assert.equal(claimed.status, 'claimed');

  const published = await client.updateTeamPostStatus('post-1', {
    status: 'published',
    profileId: 'prof-demo',
    publishedUrl: 'https://www.tiktok.com/@demo/video/123',
    note: 'Uploaded cleanly',
  });
  assert.equal(published.status, 'published');
  assert.equal(published.publishedUrl, 'https://www.tiktok.com/@demo/video/123');

  const uploadDefault = await client.pageUploadFiles('prof-demo', ['C:\\tmp\\clip.mp4']);
  assert.equal(uploadDefault.uploaded, 1);

  await client.pageUploadFiles('prof-demo', ['C:\\tmp\\a.mp4', 'C:\\tmp\\b.jpg'], {
    selector: 'input[type="file"]',
    backendNodeId: 77,
  });
  await client.pageUploadFiles('prof-demo', ['C:\\tmp\\a.mp4'], 'input.upload');
  await client.pageUploadFiles('prof-demo', ['C:\\tmp\\a.mp4'], 99);

  const msgDefault = await client.sendTeamMessage({ body: 'Starting upload batch' });
  assert.equal(msgDefault.channelGroup, '*');
  assert.equal(msgDefault.body, 'Starting upload batch');

  const msgScoped = await client.sendTeamMessage({
    channelGroup: 'US',
    body: 'Published post-1',
    postId: 'post-1',
  });
  assert.equal(msgScoped.channelGroup, 'US');
  assert.equal(msgScoped.postId, 'post-1');

  assert.deepEqual(
    mock.recordedTools.map((entry) => entry.name),
    [
      'list_team_posts',
      'list_team_posts',
      'download_team_media',
      'download_team_media',
      'update_team_post_status',
      'update_team_post_status',
      'page_upload_files',
      'page_upload_files',
      'page_upload_files',
      'page_upload_files',
    ],
  );
  assert.deepEqual(mock.recordedTools[0].args, {});
  assert.deepEqual(mock.recordedTools[1].args, {
    group: 'US',
    status: 'pending',
    profileId: 'prof-demo',
    platform: 'tiktok',
    limit: 20,
  });
  assert.deepEqual(mock.recordedTools[2].args, {
    postId: 'post-1',
    mediaId: 'med-1',
    claimForProfileId: 'prof-demo',
    saveAsPath: 'C:\\tmp\\clip.mp4',
  });
  assert.deepEqual(mock.recordedTools[3].args, { mediaId: 'med-2' });
  assert.deepEqual(mock.recordedTools[5].args, {
    postId: 'post-1',
    status: 'published',
    profileId: 'prof-demo',
    publishedUrl: 'https://www.tiktok.com/@demo/video/123',
    note: 'Uploaded cleanly',
  });
  assert.deepEqual(mock.recordedTools[6].args, {
    profileId: 'prof-demo',
    files: ['C:\\tmp\\clip.mp4'],
  });
  assert.deepEqual(mock.recordedTools[7].args, {
    profileId: 'prof-demo',
    files: ['C:\\tmp\\a.mp4', 'C:\\tmp\\b.jpg'],
    backendNodeId: 77,
    selector: 'input[type="file"]',
  });
  assert.deepEqual(mock.recordedTools[8].args, {
    profileId: 'prof-demo',
    files: ['C:\\tmp\\a.mp4'],
    selector: 'input.upload',
  });
  assert.deepEqual(mock.recordedTools[9].args, {
    profileId: 'prof-demo',
    files: ['C:\\tmp\\a.mp4'],
    backendNodeId: 99,
  });

  assert.deepEqual(mock.recordedRest, [
    {
      method: 'POST',
      url: '/api/v1/team-hub/messages',
      body: { channelGroup: '*', body: 'Starting upload batch' },
    },
    {
      method: 'POST',
      url: '/api/v1/team-hub/messages',
      body: { channelGroup: 'US', body: 'Published post-1', postId: 'post-1' },
    },
  ]);

  // Error propagation and validation guards.
  await assert.rejects(
    client.downloadTeamMedia({ mediaId: 'med-purged' }),
    (err) => err instanceof XiyaApiError && err.code === 'MCP_TOOL_ERROR' && /自动空间清理/.test(err.message),
  );
  await assert.rejects(
    client.sendTeamMessage({ channelGroup: 'forbidden', body: 'Blocked' }),
    (err) => err instanceof XiyaApiError && err.status === 403 && /Viewer/.test(err.message),
  );
  await assert.rejects(client.listTeamPosts({ profileId: 'bad-id' }), /Invalid profile id/);
  await assert.rejects(client.listTeamPosts({ limit: 0 }), /positive integer/);
  await assert.rejects(client.downloadTeamMedia({}), /requires mediaId or postId/);
  await assert.rejects(
    client.downloadTeamMedia({ mediaId: 'med-1', claimForProfileId: 'bad-id' }),
    /Invalid profile id/,
  );
  await assert.rejects(
    client.updateTeamPostStatus('', { status: 'published' }),
    /postId must be a non-empty string/,
  );
  await assert.rejects(
    client.updateTeamPostStatus('post-1', { status: 'archived' }),
    /pending, claimed, published, needs_review/,
  );
  await assert.rejects(client.pageUploadFiles('prof-demo', []), /non-empty array/);
  await assert.rejects(
    client.pageUploadFiles('prof-demo', ['C:\\tmp\\a.mp4'], { backendNodeId: 1.5 }),
    /integer/,
  );
  await assert.rejects(client.sendTeamMessage({ body: '   ' }), /body must be a non-empty string/);
});

test('gaussianPointInBox samples integer points strictly within [0.15..0.85] across 200 samples', () => {
  const boxes = [
    { x: 100, y: 200, width: 120, height: 44 },
    { x: 17, y: 33, width: 51, height: 21 },
  ];
  for (const box of boxes) {
    const minX = box.x + box.width * 0.15;
    const maxX = box.x + box.width * 0.85;
    const minY = box.y + box.height * 0.15;
    const maxY = box.y + box.height * 0.85;
    for (let i = 0; i < 200; i++) {
      const pt = gaussianPointInBox(box, 0.25);
      assert.equal(Number.isInteger(pt.x), true);
      assert.equal(Number.isInteger(pt.y), true);
      assert.ok(pt.x >= minX && pt.x <= maxX, `x=${pt.x} out of [${minX}, ${maxX}]`);
      assert.ok(pt.y >= minY && pt.y <= maxY, `y=${pt.y} out of [${minY}, ${maxY}]`);
    }
  }
});

test('generateWindMousePath emits integer steps from start to end without teleporting', () => {
  const from = { x: 40, y: 60 };
  const to = { x: 640, y: 420 };
  const maxStep = 12;
  const path = generateWindMousePath(from, to, { maxStep });

  assert.ok(path.length > 10);
  assert.deepEqual({ x: path[0].x, y: path[0].y }, from);
  assert.deepEqual({ x: path.at(-1).x, y: path.at(-1).y }, to);

  for (let i = 0; i < path.length; i++) {
    const pt = path[i];
    assert.equal(Number.isInteger(pt.x), true);
    assert.equal(Number.isInteger(pt.y), true);
    if (i > 0) {
      const prev = path[i - 1];
      assert.equal(pt.movementX, pt.x - prev.x);
      assert.equal(pt.movementY, pt.y - prev.y);
      assert.ok(pt.movementX !== 0 || pt.movementY !== 0, 'moving step must have non-zero delta');
      const stepDist = Math.hypot(pt.movementX, pt.movementY);
      assert.ok(stepDist <= maxStep + 1, `step jumped ${stepDist}px > ${maxStep + 1}px`);
      assert.ok(pt.delayMs > 0);
    }
  }

  const stationary = generateWindMousePath(from, from);
  assert.equal(stationary.length, 1);
  assert.deepEqual(stationary[0], { x: 40, y: 60, movementX: 0, movementY: 0, delayMs: 0 });
});

test('inertialWheelFrames sums exactly to (deltaX, deltaY) with decaying magnitudes', () => {
  for (const [dy, dx] of [
    [600, 0],
    [-480, 0],
    [320, 90],
    [0, -250],
    [123.5, -45.25],
  ]) {
    const frames = inertialWheelFrames(dy, dx);
    assert.ok(frames.length >= 4);
    const sumY = frames.reduce((acc, f) => acc + f.deltaY, 0);
    const sumX = frames.reduce((acc, f) => acc + f.deltaX, 0);
    if (Number.isInteger(dy) && Number.isInteger(dx)) {
      assert.equal(sumY, dy);
      assert.equal(sumX, dx);
    } else {
      assert.ok(Math.abs(sumY - dy) < 1e-9);
      assert.ok(Math.abs(sumX - dx) < 1e-9);
    }
    for (let i = 1; i < frames.length; i++) {
      const prevMag = Math.hypot(frames[i - 1].deltaX, frames[i - 1].deltaY);
      const currMag = Math.hypot(frames[i].deltaX, frames[i].deltaY);
      assert.ok(prevMag >= currMag, `expected decay: frame ${i - 1}=${prevMag} < frame ${i}=${currMag}`);
      assert.ok(frames[i].delayMs > 0);
    }
  }
  assert.deepEqual(inertialWheelFrames(0, 0), []);
});

test('logNormalTypingPlan matches character length with positive delays and punctuation pauses', () => {
  const sample = 'Hello, Xiya!';
  const plan = logNormalTypingPlan(sample);
  assert.equal(plan.length, Array.from(sample).length);
  for (const step of plan) {
    assert.ok(step.holdMs > 0);
    assert.ok(step.afterMs > 0);
    assert.ok(step.delayMs >= step.holdMs + step.afterMs);
  }
  const fixedRng = () => 0.5;
  const plainPlan = logNormalTypingPlan('a', { rng: fixedRng });
  const spacePlan = logNormalTypingPlan(' ', { rng: fixedRng });
  const punctPlan = logNormalTypingPlan('.', { rng: fixedRng });
  assert.ok(spacePlan[0].afterMs > plainPlan[0].afterMs);
  assert.ok(punctPlan[0].afterMs > spacePlan[0].afterMs);
});

test('attachHumanizerToCdpSession emits focus emulation, WindMouse move -> press -> release, keys, and wheel', async () => {
  const calls = [];
  const humanizer = attachHumanizerToCdpSession(
    async (method, params) => {
      calls.push({ method, params });
      return {};
    },
    { x: 100, y: 100 },
    { wait: async () => {} },
  );

  await humanizer.setFocusEmulation(true);
  await humanizer.humanClickBox({ x: 300, y: 240, width: 120, height: 40 }, { button: 'left', clickCount: 1 });
  await humanizer.humanType('Ab!');
  await humanizer.humanScroll(360, 0);

  assert.equal(calls[0].method, 'Emulation.setFocusEmulationEnabled');
  assert.deepEqual(calls[0].params, { enabled: true });

  const mouseEvents = calls.filter((c) => c.method === 'Input.dispatchMouseEvent');
  const firstMovedIdx = mouseEvents.findIndex((c) => c.params.type === 'mouseMoved');
  const pressedIdx = mouseEvents.findIndex((c) => c.params.type === 'mousePressed');
  const releasedIdx = mouseEvents.findIndex((c) => c.params.type === 'mouseReleased');

  assert.ok(firstMovedIdx >= 0);
  assert.ok(pressedIdx > firstMovedIdx, 'mouseMoved must precede mousePressed');
  assert.ok(releasedIdx === pressedIdx + 1, 'mouseReleased must follow mousePressed');
  assert.equal(mouseEvents[pressedIdx].params.buttons, 1);
  assert.equal(mouseEvents[pressedIdx].params.clickCount, 1);
  assert.equal(mouseEvents[releasedIdx].params.buttons, 0);

  const keyEvents = calls.filter((c) => c.method === 'Input.dispatchKeyEvent');
  assert.equal(keyEvents.length, 6);
  assert.deepEqual(
    keyEvents.map((k) => k.params.type),
    ['keyDown', 'keyUp', 'keyDown', 'keyUp', 'keyDown', 'keyUp'],
  );

  const wheelEvents = mouseEvents.filter((c) => c.params.type === 'mouseWheel');
  assert.ok(wheelEvents.length >= 4);
  assert.equal(wheelEvents.reduce((s, w) => s + w.params.deltaY, 0), 360);
  assert.equal(wheelEvents.reduce((s, w) => s + w.params.deltaX, 0), 0);

  // Also verify right-button double-click emits clickCount 1 -> 2 with buttons=2.
  const dblCalls = [];
  const dblHumanizer = attachHumanizerToCdpSession(
    async (method, params) => {
      dblCalls.push({ method, params });
      return {};
    },
    { x: 200, y: 200 },
    { wait: async () => {} },
  );
  await dblHumanizer.humanClickBox(
    { x: 210, y: 210, width: 80, height: 40 },
    { button: 'right', clickCount: 2 },
  );
  const dblPressed = dblCalls.filter(
    (c) => c.method === 'Input.dispatchMouseEvent' && c.params.type === 'mousePressed',
  );
  assert.equal(dblPressed.length, 2);
  assert.equal(dblPressed[0].params.button, 'right');
  assert.equal(dblPressed[0].params.buttons, 2);
  assert.equal(dblPressed[0].params.clickCount, 1);
  assert.equal(dblPressed[1].params.clickCount, 2);
});
