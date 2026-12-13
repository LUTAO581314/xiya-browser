import { randomInt } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import http from 'node:http';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';

const SERVICE = 'xiya-browser-local';
const MCP_VERSION = '2025-11-25';
const SUPPORTED_MCP_VERSIONS = ['2025-11-25', '2025-06-18', '2025-03-26'];
const INSTANCE_PATTERN = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/;
const PROFILE_PATTERN = /^prof-[A-Za-z0-9-]{1,123}$/;
const PROXY_PATTERN = /^px-[A-Za-z0-9-]{1,125}$/;
const MAX_RESPONSE = 16 * 1024 * 1024;
const DEFAULT_TIMEOUT_MS = 30_000;
const DOWNLOAD_TIMEOUT_MS = 300_000;
const HEALTH_TIMEOUT_MS = 4_000;
const NON_RETRYABLE_STATUSES = new Set([400, 401, 403, 404, 409, 422, 429]);
const TEAM_POST_STATUSES = new Set(['pending', 'claimed', 'published', 'needs_review']);

export class XiyaApiError extends Error {
  constructor(message, { code = 'XIYA_API_ERROR', status, rpcCode, details } = {}) {
    super(message);
    this.name = 'XiyaApiError';
    this.code = code;
    if (status !== undefined) this.status = status;
    if (rpcCode !== undefined) this.rpcCode = rpcCode;
    if (details !== undefined) this.details = details;
  }
}

function classifyErrorCode(message, fallback) {
  if (typeof message === 'string') {
    if (message.includes('NEEDS_HUMAN_TAKEOVER')) return 'NEEDS_HUMAN_TAKEOVER';
    if (message.includes('RATE_LIMIT_COOLDOWN')) return 'RATE_LIMIT_COOLDOWN';
  }
  return fallback;
}

function assertProfileId(profileId) {
  if (typeof profileId !== 'string' || !PROFILE_PATTERN.test(profileId)) {
    throw new XiyaApiError('Invalid profile id', { code: 'INVALID_ARGUMENT' });
  }
}

function assertProxyId(proxyId) {
  if (typeof proxyId !== 'string' || !PROXY_PATTERN.test(proxyId)) {
    throw new XiyaApiError('Invalid proxy id', { code: 'INVALID_ARGUMENT' });
  }
}

function assertPlainObject(value, name) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new XiyaApiError(`${name} must be a plain object`, { code: 'INVALID_ARGUMENT' });
  }
}

function assertNonEmptyString(value, name) {
  if (typeof value !== 'string' || !value.trim()) {
    throw new XiyaApiError(`${name} must be a non-empty string`, { code: 'INVALID_ARGUMENT' });
  }
}

function defaultRng() {
  return randomInt(0, 0x1_0000_0000) / 0x1_0000_0000;
}

function clamp(value, min, max) {
  return Math.min(max, Math.max(min, value));
}

function boxMullerNormal(rng = defaultRng) {
  const u1 = Math.max(1e-12, rng());
  const u2 = rng();
  const radius = Math.sqrt(-2 * Math.log(u1));
  const theta = 2 * Math.PI * u2;
  return [radius * Math.cos(theta), radius * Math.sin(theta)];
}

async function readJsonBody(res) {
  const chunks = [];
  let size = 0;
  for await (const chunk of res) {
    size += chunk.length;
    if (size > MAX_RESPONSE) {
      res.destroy();
      throw new XiyaApiError('Xiya response exceeds size limit', { code: 'RESPONSE_TOO_LARGE' });
    }
    chunks.push(chunk);
  }
  const raw = Buffer.concat(chunks).toString('utf8');
  if (!raw) return null;
  return JSON.parse(raw);
}

function request(port, pathname, { method, headers = {}, body, timeoutMs = DEFAULT_TIMEOUT_MS } = {}) {
  const payload = body === undefined ? null : Buffer.from(JSON.stringify(body));
  const resolvedMethod = method ?? (payload ? 'POST' : 'GET');
  const reqHeaders = payload
    ? {
        ...headers,
        'Content-Type': 'application/json',
        'Content-Length': payload.length,
      }
    : { ...headers };

  return new Promise((resolve, reject) => {
    const req = http.request(
      {
        hostname: '127.0.0.1',
        port,
        path: pathname,
        method: resolvedMethod,
        agent: false,
        signal: AbortSignal.timeout(timeoutMs),
        headers: reqHeaders,
      },
      async (res) => {
        try {
          if (res.statusCode === 202 || res.statusCode === 204) {
            res.resume();
            resolve(null);
            return;
          }

          const contentType = String(res.headers['content-type'] ?? '');
          const isJson = contentType.startsWith('application/json');

          if (res.statusCode < 200 || res.statusCode >= 300) {
            let parsed = null;
            if (isJson) {
              try {
                parsed = await readJsonBody(res);
              } catch {
                parsed = null;
              }
            } else {
              res.destroy();
            }
            const serverMessage =
              typeof parsed?.error === 'string' && parsed.error.length > 0
                ? parsed.error
                : `Xiya HTTP ${res.statusCode}`;
            const err = new XiyaApiError(serverMessage, {
              code: classifyErrorCode(serverMessage, 'HTTP_ERROR'),
              status: res.statusCode,
              details: parsed,
            });
            throw err;
          }

          if (!isJson) {
            res.destroy();
            throw new XiyaApiError('Unexpected response format from Xiya', {
              code: 'UNEXPECTED_CONTENT_TYPE',
            });
          }

          resolve(await readJsonBody(res));
        } catch (err) {
          reject(err);
        }
      },
    );

    req.on('error', reject);
    req.end(payload ?? undefined);
  });
}

/**
 * Create a closed-loop Xiya Browser agent client over local discovery + Bearer auth.
 */
export function createXiyaAgentClient({
  dataDir,
  token = process.env.XIYA_API_TOKEN,
  timeoutMs = DEFAULT_TIMEOUT_MS,
} = {}) {
  const directory =
    dataDir ??
    process.env.XIYA_DATA_DIR ??
    (process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, 'XiyaBrowser', 'data'));
  if (!directory) {
    throw new Error('Set XIYA_DATA_DIR to the Xiya data directory');
  }

  let negotiated;
  let sequence = 0;

  async function discover() {
    const [portText, descriptor] = await Promise.all([
      readFile(path.join(directory, 'api.port'), 'utf8'),
      readFile(path.join(directory, 'api.endpoint.json'), 'utf8'),
    ]);
    const trimmedPort = portText.trim();
    const port = Number(trimmedPort);
    const endpoint = JSON.parse(descriptor);
    if (
      !/^\d{1,5}$/.test(trimmedPort) ||
      port < 1 ||
      port > 65535 ||
      endpoint.service !== SERVICE ||
      endpoint.port !== port ||
      !INSTANCE_PATTERN.test(endpoint.instanceId)
    ) {
      throw new XiyaApiError('Xiya endpoint discovery is stale or incomplete', {
        code: 'DISCOVERY_INVALID',
      });
    }
    const result = await request(port, '/health', { timeoutMs: HEALTH_TIMEOUT_MS });
    if (
      result?.ok !== true ||
      result.data?.service !== SERVICE ||
      result.data?.instanceId !== endpoint.instanceId
    ) {
      throw new XiyaApiError('Xiya instance identity did not match discovery', {
        code: 'DISCOVERY_MISMATCH',
      });
    }
    return { ...endpoint, health: result.data };
  }

  function authHeaders() {
    if (!token || /[\r\n]/.test(token)) {
      throw new XiyaApiError('Set XIYA_API_TOKEN using Xiya’s local API panel', {
        code: 'MISSING_TOKEN',
      });
    }
    return { Authorization: 'Bearer ' + token };
  }

  async function withRecovery(operation, { retryable = false } = {}) {
    for (let attempt = 0; ; attempt++) {
      try {
        return await operation(await discover());
      } catch (err) {
        negotiated = undefined;
        const transportPreConnect =
          err?.code === 'ECONNREFUSED' ||
          err?.code === 'DISCOVERY_INVALID' ||
          err?.code === 'DISCOVERY_MISMATCH';
        const nonRetryable =
          NON_RETRYABLE_STATUSES.has(err?.status) ||
          err?.code === 'INVALID_ARGUMENT' ||
          err?.code === 'MISSING_TOKEN' ||
          err?.code === 'MCP_TOOL_ERROR' ||
          err?.code === 'MCP_RPC_ERROR' ||
          err?.code === 'NEEDS_HUMAN_TAKEOVER' ||
          err?.code === 'RATE_LIMIT_COOLDOWN' ||
          (!retryable && !transportPreConnect);
        if (attempt === 3 || nonRetryable) {
          throw err;
        }
        await delay(150 * 2 ** attempt);
      }
    }
  }

  async function rpc(endpoint, method, params, version, notification = false, reqTimeoutMs = timeoutMs) {
    const result = await request(endpoint.port, '/mcp', {
      method: 'POST',
      timeoutMs: reqTimeoutMs,
      headers: {
        ...authHeaders(),
        Accept: 'application/json, text/event-stream',
        ...(version ? { 'MCP-Protocol-Version': version } : {}),
      },
      body: {
        jsonrpc: '2.0',
        ...(notification ? {} : { id: ++sequence }),
        method,
        ...(params !== undefined ? { params } : {}),
      },
    });

    if (notification) return null;
    if (result?.error) {
      const msg = result.error.message || `MCP request failed: ${method}`;
      throw new XiyaApiError(msg, {
        code: classifyErrorCode(msg, 'MCP_RPC_ERROR'),
        rpcCode: result.error.code,
        details: result.error,
      });
    }
    if (!result?.result) {
      throw new XiyaApiError(`MCP request failed: ${method}`, { code: 'MCP_RPC_ERROR' });
    }
    return result.result;
  }

  async function mcpRequest(method, params, reqTimeoutMs = timeoutMs, { retryable = false } = {}) {
    return withRecovery(async (endpoint) => {
      if (negotiated?.instanceId !== endpoint.instanceId) {
        const initResult = await rpc(
          endpoint,
          'initialize',
          {
            protocolVersion: MCP_VERSION,
            capabilities: {},
            clientInfo: { name: 'xiya-agent-sdk', version: '0.3.0' },
          },
          undefined,
          false,
          reqTimeoutMs,
        );
        if (
          initResult.serverInfo?.name !== SERVICE ||
          !SUPPORTED_MCP_VERSIONS.includes(initResult.protocolVersion)
        ) {
          throw new XiyaApiError('Unexpected MCP identity or protocol version', {
            code: 'MCP_PROTOCOL_ERROR',
          });
        }
        await rpc(endpoint, 'notifications/initialized', undefined, initResult.protocolVersion, true);
        negotiated = { instanceId: endpoint.instanceId, version: initResult.protocolVersion };
      }
      return rpc(endpoint, method, params, negotiated.version, false, reqTimeoutMs);
    }, { retryable });
  }

  async function callTool(name, args = {}, reqTimeoutMs = timeoutMs, { retryable = false } = {}) {
    const result = await mcpRequest('tools/call', { name, arguments: args }, reqTimeoutMs, { retryable });
    const text = result?.content?.[0]?.text ?? '';
    if (result?.isError) {
      const message = text || `MCP tool ${name} failed`;
      throw new XiyaApiError(message, {
        code: classifyErrorCode(message, 'MCP_TOOL_ERROR'),
        details: result,
      });
    }
    if (!text) return null;
    try {
      return JSON.parse(text);
    } catch {
      return text;
    }
  }

  async function rest(method, pathname, body, reqTimeoutMs = timeoutMs, { retryable } = {}) {
    const isRead = retryable ?? (method === 'GET' || method === 'HEAD');
    return withRecovery(async (endpoint) => {
      const result = await request(endpoint.port, pathname, {
        method,
        headers: authHeaders(),
        body,
        timeoutMs: reqTimeoutMs,
      });
      if (result === null) return null;
      if (result.ok !== true) {
        const message = result.error || 'Xiya REST request failed';
        throw new XiyaApiError(message, {
          code: classifyErrorCode(message, 'XIYA_REST_ERROR'),
          details: result,
        });
      }
      return result.data;
    }, { retryable: isRead });
  }

  return {
    health: async () => withRecovery(({ health }) => health, { retryable: true }),
    ping: async () => mcpRequest('ping', undefined, timeoutMs, { retryable: true }),
    tools: async () => mcpRequest('tools/list', undefined, timeoutMs, { retryable: true }),
    callTool,
    rest,

    listProfiles: async () => callTool('list_profiles', {}, timeoutMs, { retryable: true }),
    listProxies: async () => callTool('list_proxies', {}, timeoutMs, { retryable: true }),
    async testProxy(proxyId) {
      assertProxyId(proxyId);
      return callTool('test_proxy', { proxyId });
    },
    async createProfile(attrs) {
      if (!attrs || typeof attrs !== 'object' || Array.isArray(attrs)) {
        throw new XiyaApiError('attrs must be a plain object', { code: 'INVALID_ARGUMENT' });
      }
      return callTool('create_profile', attrs);
    },
    async bindProxy(profileId, proxyId) {
      assertProfileId(profileId);
      if (proxyId !== null && proxyId !== undefined) {
        assertProxyId(proxyId);
      }
      return callTool('bind_proxy', { profileId, proxyId: proxyId ?? null });
    },
    async updateProfileTags(profileId, tags) {
      assertProfileId(profileId);
      if (!Array.isArray(tags) || tags.some((tag) => typeof tag !== 'string')) {
        throw new XiyaApiError('tags must be an array of strings', { code: 'INVALID_ARGUMENT' });
      }
      return callTool('update_profile_tags', { profileId, tags });
    },
    async checkConsistency(profileId) {
      assertProfileId(profileId);
      return callTool('check_profile_consistency', { profileId }, timeoutMs, { retryable: true });
    },
    async launchProfile(profileId, { mode = 'agent', restartIfRunning = false } = {}) {
      assertProfileId(profileId);
      return callTool('launch_profile', { profileId, mode, restartIfRunning });
    },
    async closeProfile(profileId) {
      assertProfileId(profileId);
      return callTool('close_profile', { profileId });
    },
    listSessions: async () => callTool('list_sessions', {}, timeoutMs, { retryable: true }),
    async inspect(profileId, successTitle = '') {
      assertProfileId(profileId);
      const qs = new URLSearchParams({ successTitle }).toString();
      return rest('GET', `/api/v1/profiles/${profileId}/inspection?${qs}`);
    },
    async injectCookies(profileId, { cookies, url } = {}) {
      assertProfileId(profileId);
      return callTool('inject_cookies', {
        profileId,
        ...(cookies !== undefined ? { cookies } : {}),
        ...(url !== undefined ? { url } : {}),
      });
    },
    async exportCookies(profileId, save = false) {
      assertProfileId(profileId);
      return callTool('export_cookies', { profileId, save: Boolean(save) }, timeoutMs, { retryable: !save });
    },
    async exportStorageState(profileId, { includeIndexedDb = true } = {}) {
      assertProfileId(profileId);
      return callTool('export_storage_state', {
        profileId,
        includeIndexedDb: Boolean(includeIndexedDb),
      }, timeoutMs, { retryable: true });
    },
    async importStorageState(profileId, storageState, { navigateOrigin = true } = {}) {
      assertProfileId(profileId);
      if (!storageState || typeof storageState !== 'object') {
        throw new XiyaApiError('storageState must be an object', { code: 'INVALID_ARGUMENT' });
      }
      return callTool('import_storage_state', {
        profileId,
        storageState,
        navigateOrigin: Boolean(navigateOrigin),
      });
    },
    async pageNavigate(profileId, url, { timeoutMs: navTimeoutMs } = {}) {
      assertProfileId(profileId);
      if (typeof url !== 'string' || !url) {
        throw new XiyaApiError('url must be a non-empty string', { code: 'INVALID_ARGUMENT' });
      }
      const args = {
        profileId,
        url,
        ...(navTimeoutMs !== undefined ? { timeoutMs: navTimeoutMs } : {}),
      };
      const reqTimeout =
        navTimeoutMs !== undefined ? Math.max(timeoutMs, navTimeoutMs + 5_000) : timeoutMs;
      return callTool('page_navigate', args, reqTimeout);
    },
    async pageSnapshot(profileId, { maxNodes = 80 } = {}) {
      assertProfileId(profileId);
      return callTool('page_snapshot', { profileId, maxNodes }, timeoutMs, { retryable: true });
    },
    async pageScreenshot(profileId, { format = 'png', quality = 85 } = {}) {
      assertProfileId(profileId);
      return callTool('page_screenshot', { profileId, format, quality }, timeoutMs, { retryable: true });
    },
    async humanClick(profileId, target) {
      assertProfileId(profileId);
      const args = { profileId };
      if (typeof target === 'string') {
        args.selector = target;
      } else if (typeof target === 'number' && Number.isInteger(target)) {
        args.backendNodeId = target;
      } else if (target && typeof target === 'object') {
        if (target.backendNodeId !== undefined) args.backendNodeId = target.backendNodeId;
        if (target.selector !== undefined) args.selector = target.selector;
        if (target.button !== undefined) args.button = target.button;
        if (target.clickCount !== undefined) args.clickCount = target.clickCount;
      }
      if (args.backendNodeId === undefined && typeof args.selector !== 'string') {
        throw new XiyaApiError('humanClick target requires backendNodeId or selector', {
          code: 'INVALID_ARGUMENT',
        });
      }
      return callTool('human_click', args);
    },
    async humanType(profileId, text, targetOrOpts) {
      assertProfileId(profileId);
      if (typeof text !== 'string') {
        throw new XiyaApiError('text must be a string', { code: 'INVALID_ARGUMENT' });
      }
      const args = { profileId, text };
      if (typeof targetOrOpts === 'string') {
        args.selector = targetOrOpts;
      } else if (typeof targetOrOpts === 'number' && Number.isInteger(targetOrOpts)) {
        args.backendNodeId = targetOrOpts;
      } else if (targetOrOpts && typeof targetOrOpts === 'object') {
        if (targetOrOpts.selector !== undefined) args.selector = targetOrOpts.selector;
        if (targetOrOpts.backendNodeId !== undefined) args.backendNodeId = targetOrOpts.backendNodeId;
        if (targetOrOpts.clearFirst !== undefined) args.clearFirst = Boolean(targetOrOpts.clearFirst);
      }
      const reqTimeout = Math.max(timeoutMs, 15_000 + String(text).length * 220);
      return callTool('human_type', args, reqTimeout);
    },
    async humanScroll(profileId, scrollOpts) {
      assertProfileId(profileId);
      const deltaY = typeof scrollOpts === 'number' ? scrollOpts : scrollOpts?.deltaY;
      const deltaX = typeof scrollOpts === 'number' ? 0 : (scrollOpts?.deltaX ?? 0);
      if (!Number.isFinite(deltaY) || !Number.isFinite(deltaX)) {
        throw new XiyaApiError('deltaY and deltaX must be finite numbers', {
          code: 'INVALID_ARGUMENT',
        });
      }
      return callTool('human_scroll', { profileId, deltaY, deltaX });
    },
    async getGuardrails(profileId) {
      assertProfileId(profileId);
      return callTool('manage_guardrails', { profileId, action: 'get' }, timeoutMs, { retryable: true });
    },
    async configureGuardrails(profileId, guardrails) {
      assertProfileId(profileId);
      if (!guardrails || typeof guardrails !== 'object' || Array.isArray(guardrails)) {
        throw new XiyaApiError('guardrails must be an object', { code: 'INVALID_ARGUMENT' });
      }
      return callTool('manage_guardrails', { profileId, action: 'configure', guardrails });
    },
    async requestHumanTakeover(profileId, reason = '') {
      assertProfileId(profileId);
      return callTool('manage_guardrails', {
        profileId,
        action: 'request_takeover',
        reason: String(reason),
      });
    },
    async clearHumanTakeover(profileId) {
      assertProfileId(profileId);
      return callTool('manage_guardrails', { profileId, action: 'clear_takeover' });
    },
    async resetCooldown(profileId) {
      assertProfileId(profileId);
      return callTool('manage_guardrails', { profileId, action: 'reset_cooldown' });
    },
    async listTeamPosts(filter = {}) {
      assertPlainObject(filter, 'filter');
      const { group, status, profileId, platform, limit } = filter;
      if (group !== undefined && group !== null && typeof group !== 'string') {
        throw new XiyaApiError('group must be a string', { code: 'INVALID_ARGUMENT' });
      }
      if (status !== undefined && status !== null && typeof status !== 'string') {
        throw new XiyaApiError('status must be a string', { code: 'INVALID_ARGUMENT' });
      }
      if (profileId !== undefined && profileId !== null) {
        if (typeof profileId !== 'string') {
          throw new XiyaApiError('Invalid profile id', { code: 'INVALID_ARGUMENT' });
        }
        if (profileId !== '') {
          assertProfileId(profileId);
        }
      }
      if (platform !== undefined && platform !== null && typeof platform !== 'string') {
        throw new XiyaApiError('platform must be a string', { code: 'INVALID_ARGUMENT' });
      }
      if (limit !== undefined && limit !== null && (!Number.isInteger(limit) || limit <= 0)) {
        throw new XiyaApiError('limit must be a positive integer', { code: 'INVALID_ARGUMENT' });
      }
      return callTool('list_team_posts', {
        ...(group !== undefined && group !== null ? { group } : {}),
        ...(status !== undefined && status !== null ? { status } : {}),
        ...(profileId !== undefined && profileId !== null && profileId !== '' ? { profileId } : {}),
        ...(platform !== undefined && platform !== null ? { platform } : {}),
        ...(limit !== undefined && limit !== null ? { limit } : {}),
      }, timeoutMs, { retryable: true });
    },
    async downloadTeamMedia(options = {}) {
      assertPlainObject(options, 'options');
      const { postId, mediaId, claimForProfileId, saveAsPath, timeoutMs: downloadTimeoutMs } = options;
      if (mediaId !== undefined && mediaId !== null) {
        assertNonEmptyString(mediaId, 'mediaId');
      }
      if (postId !== undefined && postId !== null) {
        assertNonEmptyString(postId, 'postId');
      }
      if ((mediaId === undefined || mediaId === null) && (postId === undefined || postId === null)) {
        throw new XiyaApiError('downloadTeamMedia requires mediaId or postId', {
          code: 'INVALID_ARGUMENT',
        });
      }
      if (claimForProfileId !== undefined && claimForProfileId !== null) {
        assertProfileId(claimForProfileId);
      }
      if (saveAsPath !== undefined && saveAsPath !== null) {
        assertNonEmptyString(saveAsPath, 'saveAsPath');
      }
      if (
        downloadTimeoutMs !== undefined &&
        (!Number.isFinite(downloadTimeoutMs) || downloadTimeoutMs <= 0)
      ) {
        throw new XiyaApiError('timeoutMs must be a positive number', { code: 'INVALID_ARGUMENT' });
      }
      const reqTimeout = downloadTimeoutMs ?? Math.max(timeoutMs, DOWNLOAD_TIMEOUT_MS);
      return callTool(
        'download_team_media',
        {
          ...(postId !== undefined && postId !== null ? { postId } : {}),
          ...(mediaId !== undefined && mediaId !== null ? { mediaId } : {}),
          ...(claimForProfileId !== undefined && claimForProfileId !== null
            ? { claimForProfileId }
            : {}),
          ...(saveAsPath !== undefined && saveAsPath !== null ? { saveAsPath } : {}),
        },
        reqTimeout,
      );
    },
    async updateTeamPostStatus(postId, update = {}) {
      assertNonEmptyString(postId, 'postId');
      assertPlainObject(update, 'update');
      const { status, profileId, publishedUrl, note } = update;
      if (typeof status !== 'string' || !TEAM_POST_STATUSES.has(status)) {
        throw new XiyaApiError('status must be one of pending, claimed, published, needs_review', {
          code: 'INVALID_ARGUMENT',
        });
      }
      if (profileId !== undefined && profileId !== null) {
        assertProfileId(profileId);
      }
      if (publishedUrl !== undefined && publishedUrl !== null && typeof publishedUrl !== 'string') {
        throw new XiyaApiError('publishedUrl must be a string', { code: 'INVALID_ARGUMENT' });
      }
      if (note !== undefined && note !== null && typeof note !== 'string') {
        throw new XiyaApiError('note must be a string', { code: 'INVALID_ARGUMENT' });
      }
      return callTool('update_team_post_status', {
        postId,
        status,
        ...(profileId !== undefined && profileId !== null ? { profileId } : {}),
        ...(publishedUrl !== undefined && publishedUrl !== null ? { publishedUrl } : {}),
        ...(note !== undefined && note !== null ? { note } : {}),
      });
    },
    async pageUploadFiles(profileId, files, target = {}) {
      assertProfileId(profileId);
      if (
        !Array.isArray(files) ||
        files.length === 0 ||
        files.some((file) => typeof file !== 'string' || !file.trim())
      ) {
        throw new XiyaApiError('files must be a non-empty array of local file paths', {
          code: 'INVALID_ARGUMENT',
        });
      }
      const args = { profileId, files: [...files] };
      if (typeof target === 'string') {
        assertNonEmptyString(target, 'selector');
        args.selector = target;
      } else if (typeof target === 'number') {
        if (!Number.isInteger(target)) {
          throw new XiyaApiError('backendNodeId must be an integer', { code: 'INVALID_ARGUMENT' });
        }
        args.backendNodeId = target;
      } else if (target !== undefined && target !== null) {
        assertPlainObject(target, 'target');
        if (target.backendNodeId !== undefined && target.backendNodeId !== null) {
          if (!Number.isInteger(target.backendNodeId)) {
            throw new XiyaApiError('backendNodeId must be an integer', { code: 'INVALID_ARGUMENT' });
          }
          args.backendNodeId = target.backendNodeId;
        }
        if (target.selector !== undefined && target.selector !== null) {
          assertNonEmptyString(target.selector, 'selector');
          args.selector = target.selector;
        }
      }
      return callTool('page_upload_files', args);
    },
    async sendTeamMessage(message = {}) {
      assertPlainObject(message, 'message');
      const { channelGroup = '*', body, postId } = message;
      assertNonEmptyString(channelGroup, 'channelGroup');
      assertNonEmptyString(body, 'body');
      if (postId !== undefined && postId !== null) {
        assertNonEmptyString(postId, 'postId');
      }
      return rest('POST', '/api/v1/team-hub/messages', {
        channelGroup,
        body,
        ...(postId !== undefined && postId !== null ? { postId } : {}),
      });
    },
  };
}

/**
 * Generate a WindMouse pointer trajectory between `from` and `to` in integer CSS pixels.
 * Never teleports and emits continuous non-zero movementX/movementY deltas on motion steps.
 */
export function generateWindMousePath(from, to, options = {}) {
  if (!from || !to || !Number.isFinite(from.x) || !Number.isFinite(from.y) ||
      !Number.isFinite(to.x) || !Number.isFinite(to.y)) {
    throw new RangeError('from and to must contain finite x and y coordinates');
  }

  const gravity = options.gravity ?? 9;
  const wind = options.wind ?? 3;
  const minWait = options.minWait ?? 2;
  const maxWait = options.maxWait ?? 12;
  const initialMaxStep = Math.max(1.5, options.maxStep ?? 12);
  const targetArea = Math.max(1, options.targetArea ?? 10);
  const rng = options.rng ?? defaultRng;

  const startX = Math.round(from.x);
  const startY = Math.round(from.y);
  const targetX = Math.round(to.x);
  const targetY = Math.round(to.y);

  const path = [{ x: startX, y: startY, movementX: 0, movementY: 0, delayMs: 0 }];
  if (startX === targetX && startY === targetY) {
    return path;
  }

  const sqrt3 = Math.sqrt(3);
  const sqrt5 = Math.sqrt(5);
  const totalDistance = Math.hypot(targetX - startX, targetY - startY);
  const maxIterations = Math.max(200, Math.ceil(totalDistance * 4));

  let currentX = startX;
  let currentY = startY;
  let prevX = startX;
  let prevY = startY;
  let windX = 0;
  let windY = 0;
  let velocityX = 0;
  let velocityY = 0;
  let maxStep = initialMaxStep;

  function appendStep(nextX, nextY) {
    const mx = nextX - prevX;
    const my = nextY - prevY;
    if (mx === 0 && my === 0) return;

    const progress = totalDistance > 0
      ? 1 - Math.hypot(targetX - nextX, targetY - nextY) / totalDistance
      : 1;
    // Slight Fitts ease-out near target while keeping waits within [minWait, maxWait].
    const easeFactor = 0.25 + 0.75 * clamp(progress, 0, 1);
    const delayMs = Math.max(1, Math.round(minWait + (maxWait - minWait) * easeFactor * (0.65 + 0.35 * rng())));
    path.push({ x: nextX, y: nextY, movementX: mx, movementY: my, delayMs });
    prevX = nextX;
    prevY = nextY;
  }

  for (let i = 0; i < maxIterations; i++) {
    const dist = Math.hypot(targetX - currentX, targetY - currentY);
    if (dist < 1) break;

    const windMag = Math.min(wind, dist);
    if (dist >= targetArea) {
      windX = windX / sqrt3 + ((2 * rng() - 1) * windMag) / sqrt5;
      windY = windY / sqrt3 + ((2 * rng() - 1) * windMag) / sqrt5;
    } else {
      windX /= sqrt3;
      windY /= sqrt3;
      maxStep = maxStep < 3 ? rng() * 3 + 3 : Math.max(1.5, maxStep / sqrt5);
    }

    velocityX += windX + (gravity * (targetX - currentX)) / dist;
    velocityY += windY + (gravity * (targetY - currentY)) / dist;

    const velMag = Math.hypot(velocityX, velocityY);
    if (velMag > maxStep) {
      const capped = maxStep / 2 + rng() * (maxStep / 2);
      velocityX = (velocityX / velMag) * capped;
      velocityY = (velocityY / velMag) * capped;
    }

    currentX += velocityX;
    currentY += velocityY;

    const candidateX = Math.round(currentX);
    const candidateY = Math.round(currentY);
    if (candidateX !== prevX || candidateY !== prevY) {
      // Subdivide if a single step exceeded initialMaxStep so the cursor never teleports.
      const stepDist = Math.hypot(candidateX - prevX, candidateY - prevY);
      if (stepDist > initialMaxStep) {
        const segments = Math.ceil(stepDist / initialMaxStep);
        const originX = prevX;
        const originY = prevY;
        for (let s = 1; s <= segments; s++) {
          const t = s / segments;
          appendStep(
            Math.round(originX + (candidateX - originX) * t),
            Math.round(originY + (candidateY - originY) * t),
          );
        }
      } else {
        appendStep(candidateX, candidateY);
      }
    }
  }

  // Smoothly finish any remaining fractional gap to exact target integer coordinate.
  const remainingDist = Math.hypot(targetX - prevX, targetY - prevY);
  if (remainingDist > 0) {
    const stepCap = Math.max(2, Math.min(initialMaxStep, 4));
    const segments = Math.max(1, Math.ceil(remainingDist / stepCap));
    const originX = prevX;
    const originY = prevY;
    for (let s = 1; s <= segments; s++) {
      const t = s / segments;
      appendStep(
        Math.round(originX + (targetX - originX) * t),
        Math.round(originY + (targetY - originY) * t),
      );
    }
  }

  return path;
}

/**
 * Sample an integer CSS pixel coordinate inside [15%, 85%] of `box` using Box-Muller Gaussian.
 */
export function gaussianPointInBox(box, sigma = 0.18, rng = defaultRng) {
  if (
    !box ||
    !Number.isFinite(box.x) ||
    !Number.isFinite(box.y) ||
    !Number.isFinite(box.width) ||
    !Number.isFinite(box.height) ||
    box.width < 0 ||
    box.height < 0
  ) {
    throw new RangeError('box must have finite x, y and non-negative width, height');
  }

  const [z0, z1] = boxMullerNormal(rng);
  const nx = clamp(0.5 + z0 * sigma, 0.15, 0.85);
  const ny = clamp(0.5 + z1 * sigma, 0.15, 0.85);

  const minX = Math.ceil(box.x + box.width * 0.15);
  const maxX = Math.floor(box.x + box.width * 0.85);
  const minY = Math.ceil(box.y + box.height * 0.15);
  const maxY = Math.floor(box.y + box.height * 0.85);

  const rawX = Math.round(box.x + nx * box.width);
  const rawY = Math.round(box.y + ny * box.height);

  const x = minX <= maxX ? clamp(rawX, minX, maxX) : Math.round(box.x + box.width * 0.5);
  const y = minY <= maxY ? clamp(rawY, minY, maxY) : Math.round(box.y + box.height * 0.5);

  return { x, y };
}

/**
 * Build a log-normal typing schedule with hold duration and natural space/punctuation pauses.
 */
export function logNormalTypingPlan(text, options = {}) {
  if (typeof text !== 'string') {
    throw new TypeError('text must be a string');
  }

  const meanIntervalMs = options.meanIntervalMs ?? 85;
  const sigma = options.sigma ?? 0.38;
  const meanHoldMs = options.meanHoldMs ?? 55;
  const holdSigma = options.holdSigma ?? 0.28;
  const spacePauseMs = options.spacePauseMs ?? 45;
  const punctuationPauseMs = options.punctuationPauseMs ?? 130;
  const rng = options.rng ?? defaultRng;

  const chars = Array.from(text);
  const plan = [];

  for (const ch of chars) {
    const [z0, z1] = boxMullerNormal(rng);
    const holdMs = clamp(Math.round(meanHoldMs * Math.exp(holdSigma * z0)), 18, 220);
    let afterMs = clamp(Math.round(meanIntervalMs * Math.exp(sigma * z1)), 22, 480);

    if (/^[A-Z]$/.test(ch)) {
      afterMs += Math.round(10 + rng() * 16);
    }
    if (/^\s$/.test(ch)) {
      afterMs += Math.round(spacePauseMs * (0.7 + 0.6 * rng()));
    } else if (/^[.,!?;:'"()[\]{}，。！？；：、]$/.test(ch)) {
      afterMs += Math.round(punctuationPauseMs * (0.7 + 0.6 * rng()));
    }

    plan.push({
      char: ch,
      holdMs,
      afterMs,
      delayMs: holdMs + afterMs,
    });
  }

  return plan;
}

function splitIntWithDecay(total, count) {
  if (total === 0) return Array(count).fill(0);
  const sign = Math.sign(total);
  const absTotal = Math.abs(total);
  const n = Math.min(count, absTotal);
  const weights = [];
  for (let i = 0; i < n; i++) {
    weights.push(Math.exp(-0.32 * i));
  }
  const weightSum = weights.reduce((a, b) => a + b, 0);
  const parts = weights.map((w) => Math.floor((absTotal * w) / weightSum));
  let assigned = parts.reduce((a, b) => a + b, 0);

  // Ensure every frame on the major axis stays >= 1 and earliest frames remain largest.
  for (let i = 0; i < n; i++) {
    if (parts[i] === 0) {
      parts[i] = 1;
      assigned += 1;
    }
  }
  while (assigned > absTotal) {
    // Trim from the smallest positive elements from the right down to 1.
    let trimmed = false;
    for (let i = n - 1; i >= 0; i--) {
      if (parts[i] > 1) {
        parts[i] -= 1;
        assigned -= 1;
        trimmed = true;
        break;
      }
    }
    if (!trimmed) break;
  }
  let idx = 0;
  while (assigned < absTotal) {
    parts[idx % n] += 1;
    assigned += 1;
    idx += 1;
  }
  // Guarantee monotonic non-increasing order after any remainder distribution.
  parts.sort((a, b) => b - a);
  return parts.map((v) => sign * v);
}

/**
 * Generate segmented ease-out inertial wheel frames whose deltas sum exactly to (deltaX, deltaY).
 */
export function inertialWheelFrames(deltaY, deltaX = 0, options = {}) {
  if (!Number.isFinite(deltaY) || !Number.isFinite(deltaX)) {
    throw new RangeError('deltaY and deltaX must be finite numbers');
  }
  if (deltaY === 0 && deltaX === 0) return [];

  const totalMag = Math.hypot(deltaX, deltaY);
  const targetFrames = options.frames ?? clamp(Math.round(totalMag / 70) + 4, 5, 16);

  const intMode = Number.isInteger(deltaY) && Number.isInteger(deltaX);
  if (intMode) {
    const majorIsY = Math.abs(deltaY) >= Math.abs(deltaX);
    const frameCount = Math.min(targetFrames, Math.max(1, Math.abs(majorIsY ? deltaY : deltaX)));
    const dyParts = splitIntWithDecay(deltaY, frameCount);
    const dxParts = splitIntWithDecay(deltaX, frameCount);

    const len = Math.max(dyParts.length, dxParts.length);
    const frames = [];
    for (let i = 0; i < len; i++) {
      frames.push({
        deltaX: dxParts[i] ?? 0,
        deltaY: dyParts[i] ?? 0,
        delayMs: Math.round(14 + (i / Math.max(1, len - 1)) * 18),
      });
    }

    // Subtle zero-sum micro-drift on the perpendicular axis when moving purely along one axis.
    if (majorIsY && deltaX === 0 && frames.length >= 4 && Math.abs(frames[1].deltaY) - Math.abs(frames[2].deltaY) >= 2) {
      frames[1].deltaX = 1;
      frames[2].deltaX = -1;
    } else if (!majorIsY && deltaY === 0 && frames.length >= 4 && Math.abs(frames[1].deltaX) - Math.abs(frames[2].deltaX) >= 2) {
      frames[1].deltaY = 1;
      frames[2].deltaY = -1;
    }
    return frames;
  }

  // Float delta fallback: exact sum by assigning residual cleanly while preserving decay.
  const weights = [];
  for (let i = 0; i < targetFrames; i++) {
    weights.push(Math.exp(-0.32 * i));
  }
  const weightSum = weights.reduce((a, b) => a + b, 0);
  const frames = [];
  let sumX = 0;
  let sumY = 0;
  for (let i = 0; i < targetFrames; i++) {
    const last = i === targetFrames - 1;
    const dx = last ? deltaX - sumX : (deltaX * weights[i]) / weightSum;
    const dy = last ? deltaY - sumY : (deltaY * weights[i]) / weightSum;
    sumX += dx;
    sumY += dy;
    frames.push({
      deltaX: dx,
      deltaY: dy,
      delayMs: Math.round(14 + (i / Math.max(1, targetFrames - 1)) * 18),
    });
  }
  return frames;
}

function resolveKeyPayload(ch) {
  if (ch === '\n' || ch === '\r') {
    return { key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, text: '\r', unmodifiedText: '\r' };
  }
  if (ch === '\t') {
    return { key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9, text: '\t', unmodifiedText: '\t' };
  }
  if (ch === ' ') {
    return { key: ' ', code: 'Space', windowsVirtualKeyCode: 32, text: ' ', unmodifiedText: ' ' };
  }
  if (/^[a-zA-Z]$/.test(ch)) {
    const codePoint = ch.toUpperCase().charCodeAt(0);
    return { key: ch, code: `Key${ch.toUpperCase()}`, windowsVirtualKeyCode: codePoint, text: ch, unmodifiedText: ch };
  }
  if (/^[0-9]$/.test(ch)) {
    return { key: ch, code: `Digit${ch}`, windowsVirtualKeyCode: ch.charCodeAt(0), text: ch, unmodifiedText: ch };
  }
  const charCode = ch.charCodeAt(0);
  return {
    key: ch,
    ...(charCode <= 127 ? { windowsVirtualKeyCode: charCode } : {}),
    text: ch,
    unmodifiedText: ch,
  };
}

/**
 * Attach physics-based pointer, typing, scroll, and focus emulation helpers to a raw CDP sender.
 */
export function attachHumanizerToCdpSession(
  cdpSend,
  initialCursor = { x: 240, y: 180 },
  options = {},
) {
  if (typeof cdpSend !== 'function') {
    throw new TypeError('cdpSend must be a function(method, params)');
  }

  const rng = options.rng ?? defaultRng;
  const wait = options.wait ?? delay;
  let cursor = {
    x: Math.round(initialCursor.x ?? 240),
    y: Math.round(initialCursor.y ?? 180),
  };

  async function setFocusEmulation(enabled = true) {
    return cdpSend('Emulation.setFocusEmulationEnabled', { enabled: Boolean(enabled) });
  }

  async function humanMoveTo(x, y, moveOptions = {}) {
    const path = generateWindMousePath(cursor, { x, y }, { rng, ...moveOptions });
    let dispatched = 0;
    for (const step of path) {
      if (step.delayMs > 0) {
        await wait(step.delayMs);
      }
      if (step.movementX !== 0 || step.movementY !== 0 || path.length === 1) {
        await cdpSend('Input.dispatchMouseEvent', {
          type: 'mouseMoved',
          x: step.x,
          y: step.y,
          button: 'none',
          buttons: 0,
          pointerType: 'mouse',
        });
        dispatched += 1;
      }
      cursor = { x: step.x, y: step.y };
    }
    return { x: cursor.x, y: cursor.y, steps: dispatched };
  }

  async function humanClickBox(box, clickOptions = {}) {
    const button = clickOptions.button ?? 'left';
    const clickCount = clickOptions.clickCount ?? 1;
    const buttonsMask = button === 'right' ? 2 : button === 'middle' ? 4 : 1;
    const target = gaussianPointInBox(box, clickOptions.sigma ?? 0.18, rng);

    await humanMoveTo(target.x, target.y, clickOptions);
    await wait(Math.round(40 + rng() * 70));

    for (let c = 1; c <= clickCount; c++) {
      await cdpSend('Input.dispatchMouseEvent', {
        type: 'mousePressed',
        x: target.x,
        y: target.y,
        button,
        buttons: buttonsMask,
        clickCount: c,
        pointerType: 'mouse',
      });
      await wait(Math.round(45 + rng() * 60));
      await cdpSend('Input.dispatchMouseEvent', {
        type: 'mouseReleased',
        x: target.x,
        y: target.y,
        button,
        buttons: 0,
        clickCount: c,
        pointerType: 'mouse',
      });
      if (c < clickCount) {
        await wait(Math.round(55 + rng() * 55));
      }
    }

    return { x: target.x, y: target.y, button, clickCount };
  }

  async function humanType(text, typeOptions = {}) {
    const plan = logNormalTypingPlan(text, { rng, ...typeOptions });
    for (const step of plan) {
      const keyPayload = resolveKeyPayload(step.char);
      await cdpSend('Input.dispatchKeyEvent', {
        type: 'keyDown',
        ...keyPayload,
      });
      await wait(step.holdMs);
      await cdpSend('Input.dispatchKeyEvent', {
        type: 'keyUp',
        key: keyPayload.key,
        ...(keyPayload.code ? { code: keyPayload.code } : {}),
        ...(keyPayload.windowsVirtualKeyCode !== undefined
          ? { windowsVirtualKeyCode: keyPayload.windowsVirtualKeyCode }
          : {}),
      });
      await wait(step.afterMs);
    }
    return { typedChars: plan.length };
  }

  async function humanScroll(deltaY, deltaX = 0, scrollOptions = {}) {
    const frames = inertialWheelFrames(deltaY, deltaX, scrollOptions);
    for (const frame of frames) {
      await cdpSend('Input.dispatchMouseEvent', {
        type: 'mouseWheel',
        x: cursor.x,
        y: cursor.y,
        deltaX: frame.deltaX,
        deltaY: frame.deltaY,
        pointerType: 'mouse',
      });
      await wait(frame.delayMs);
    }
    return { deltaX, deltaY, frames: frames.length };
  }

  return {
    setFocusEmulation,
    humanMoveTo,
    humanClickBox,
    humanType,
    humanScroll,
    getCursor: () => ({ ...cursor }),
  };
}
