import { readFile } from 'node:fs/promises';
import http from 'node:http';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';

const service = 'xiya-browser-local';
const mcpVersion = '2025-11-25';
const instancePattern = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/;
const profilePattern = /^prof-[A-Za-z0-9-]{1,123}$/;
const maxResponse = 4 * 1024 * 1024;

function request(port, pathname, headers = {}, message) {
  const payload = message === undefined ? null : Buffer.from(JSON.stringify(message));
  return new Promise((resolve, reject) => {
    const req = http.request({
      hostname: '127.0.0.1',
      port,
      path: pathname,
      method: payload ? 'POST' : 'GET',
      agent: false,
      signal: AbortSignal.timeout(4000),
      headers: payload ? {
        ...headers,
        'Content-Type': 'application/json',
        'Content-Length': payload.length,
      } : headers,
    }, async (res) => {
      try {
        if (res.statusCode < 200 || res.statusCode >= 300) {
          const error = new Error('Xiya HTTP ' + res.statusCode);
          error.status = res.statusCode;
          res.destroy();
          throw error;
        }
        if (res.statusCode === 202 || res.statusCode === 204) {
          res.resume();
          resolve(null);
          return;
        }
        if (!String(res.headers['content-type']).startsWith('application/json')) {
          res.destroy();
          throw new Error('Unexpected response format from Xiya');
        }
        const chunks = [];
        let size = 0;
        for await (const chunk of res) {
          size += chunk.length;
          if (size > maxResponse) throw new Error('Xiya response exceeds size limit');
          chunks.push(chunk);
        }
        resolve(JSON.parse(Buffer.concat(chunks).toString('utf8')));
      } catch (error) {
        reject(error);
      }
    });
    req.on('error', reject);
    req.end(payload ?? undefined);
  });
}

export function createXiyaClient({ dataDir, token = process.env.XIYA_API_TOKEN } = {}) {
  const directory = dataDir ?? process.env.XIYA_DATA_DIR ??
    (process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, 'XiyaBrowser', 'data'));
  if (!directory) throw new Error('Set XIYA_DATA_DIR to the Xiya data directory');
  let negotiated;
  let sequence = 0;

  async function discover() {
    const [portText, descriptor] = await Promise.all([
      readFile(path.join(directory, 'api.port'), 'utf8'),
      readFile(path.join(directory, 'api.endpoint.json'), 'utf8'),
    ]);
    const port = Number(portText.trim());
    const endpoint = JSON.parse(descriptor);
    if (!/^\d{1,5}$/.test(portText.trim()) || port < 1 || port > 65535 ||
        endpoint.service !== service || endpoint.port !== port ||
        !instancePattern.test(endpoint.instanceId)) {
      throw new Error('Xiya endpoint discovery is stale or incomplete');
    }
    const result = await request(port, '/health');
    if (result?.ok !== true || result.data?.service !== service ||
        result.data?.instanceId !== endpoint.instanceId) {
      throw new Error('Xiya instance identity did not match discovery');
    }
    return { ...endpoint, health: result.data };
  }

  async function readWithRecovery(read) {
    for (let attempt = 0; ; attempt++) {
      try {
        return await read(await discover());
      } catch (error) {
        negotiated = undefined;
        if (attempt === 3 || [400, 401, 403].includes(error.status)) throw error;
        await delay(150 * 2 ** attempt);
      }
    }
  }

  function auth() {
    if (!token || /[\r\n]/.test(token)) throw new Error('Set XIYA_API_TOKEN using Xiya’s local API panel');
    return { Authorization: 'Bearer ' + token };
  }

  async function rpc(endpoint, method, params, version, notification = false) {
    const result = await request(endpoint.port, '/mcp', {
      ...auth(),
      Accept: 'application/json, text/event-stream',
      ...(version ? { 'MCP-Protocol-Version': version } : {}),
    }, {
      jsonrpc: '2.0',
      ...(notification ? {} : { id: ++sequence }),
      method,
      ...(params ? { params } : {}),
    });
    if (!notification && (!result?.result || result.error)) throw new Error('MCP request failed: ' + method);
    return result?.result;
  }

  async function mcpRead(method, params) {
    return readWithRecovery(async (endpoint) => {
      if (negotiated?.instanceId !== endpoint.instanceId) {
        const result = await rpc(endpoint, 'initialize', {
          protocolVersion: mcpVersion,
          capabilities: {},
          clientInfo: { name: 'xiya-local-client', version: '1.0.0' },
        });
        if (result.serverInfo?.name !== service || !['2025-11-25', '2025-06-18', '2025-03-26'].includes(result.protocolVersion)) {
          throw new Error('Unexpected MCP identity or protocol version');
        }
        await rpc(endpoint, 'notifications/initialized', undefined, result.protocolVersion, true);
        negotiated = { instanceId: endpoint.instanceId, version: result.protocolVersion };
      }
      return rpc(endpoint, method, params, negotiated.version);
    });
  }

  async function get(pathname) {
    return readWithRecovery(async (endpoint) => {
      const result = await request(endpoint.port, pathname, auth());
      if (result.ok !== true) throw new Error('Xiya read request failed');
      return result.data;
    });
  }

  return {
    health: () => readWithRecovery(({ health }) => health),
    profiles: () => get('/api/v1/profiles'),
    sessions: () => get('/api/v1/sessions'),
    inspect(profileId, successTitle = '') {
      if (!profilePattern.test(profileId)) throw new Error('Invalid profile id');
      return get('/api/v1/profiles/' + profileId + '/inspection?' + new URLSearchParams({ successTitle }));
    },
    ping: () => mcpRead('ping'),
    tools: () => mcpRead('tools/list'),
    async mcpProfiles() {
      const result = await mcpRead('tools/call', { name: 'list_profiles', arguments: {} });
      if (result.isError) throw new Error('MCP list_profiles failed');
      return JSON.parse(result.content[0].text);
    },
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [command = 'health', profileId, successTitle] = process.argv.slice(2);
  const client = createXiyaClient();
  const commands = {
    health: () => client.health(),
    profiles: () => client.profiles(),
    sessions: () => client.sessions(),
    inspect: () => client.inspect(profileId ?? '', successTitle),
    ping: () => client.ping(),
    tools: () => client.tools(),
    'mcp-profiles': () => client.mcpProfiles(),
  };
  try {
    if (!Object.hasOwn(commands, command)) throw new Error('Use health, profiles, sessions, inspect, ping, tools, or mcp-profiles');
    console.log(JSON.stringify(await commands[command](), null, 2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
