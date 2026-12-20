// K30 代理请求 extra 清洗、旧缓存节点修复与下发配置体检

import type { K30VpnNode } from '../../utils/vpnUriParser';

const K30_NULLISH_STRINGS = new Set(['null', 'undefined', 'none', '~']);

export interface K30ProxyConfigProblem {
  kind: 'unsupported_protocol' | 'missing_fields';
  protocol: string;
  detail: string;
  message: string;
}

/** 判断 K30 代理 extra 字段是否为空值 / 占位字符串。 */
export function isK30EmptyValue(value: unknown): boolean {
  if (value === null || value === undefined) return true;
  if (typeof value === 'string') {
    const trimmed = value.trim();
    if (!trimmed) return true;
    return K30_NULLISH_STRINGS.has(trimmed.toLowerCase());
  }
  return false;
}

function sanitizeK30ExtraList(list: unknown[]): unknown[] {
  const out: unknown[] = [];
  for (const item of list) {
    if (isK30EmptyValue(item)) continue;
    if (Array.isArray(item)) {
      const nested = sanitizeK30ExtraList(item);
      if (nested.length > 0) out.push(nested);
    } else if (item && typeof item === 'object') {
      const nested = sanitizeK30Extra(item as Record<string, unknown>);
      if (Object.keys(nested).length > 0) out.push(nested);
    } else {
      out.push(item);
    }
  }
  return out;
}

/** 递归清洗 K30 代理 extra：丢弃 null/undefined/空串/"null"/"undefined"/"none"/"~"，保留 false 与 0。 */
export function sanitizeK30Extra(
  extra: Record<string, unknown> | null | undefined
): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  if (!extra || typeof extra !== 'object' || Array.isArray(extra)) return out;
  for (const [key, value] of Object.entries(extra)) {
    if (!key || isK30EmptyValue(value)) continue;
    if (Array.isArray(value)) {
      const arr = sanitizeK30ExtraList(value);
      if (arr.length > 0) out[key] = arr;
    } else if (value && typeof value === 'object') {
      const nested = sanitizeK30Extra(value as Record<string, unknown>);
      if (Object.keys(nested).length > 0) out[key] = nested;
    } else {
      out[key] = value;
    }
  }
  return out;
}

function parseScalarField(raw: string, field: string): string | undefined {
  const lower = raw.toLowerCase();
  const needle = field.toLowerCase();
  let from = 0;
  while (from < raw.length) {
    const idx = lower.indexOf(needle, from);
    if (idx < 0) break;
    const after = raw.slice(idx + field.length).trimStart();
    if (after.startsWith(':')) {
      const value = after.slice(1).trimStart();
      const end = value.search(/[\s,}\]\[{]/);
      const token = (end < 0 ? value : value.slice(0, end)).replace(/^['"]|['"]$/g, '').trim();
      if (token && !K30_NULLISH_STRINGS.has(token.toLowerCase())) return token;
    }
    from = idx + field.length;
  }
  return undefined;
}

function normalizeHeadersMap(source: Record<string, unknown>): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [key, value] of Object.entries(source)) {
    if (typeof value !== 'string' || !value.trim()) continue;
    out[key] = value.trim();
  }
  return out;
}

/**
 * 修复旧缓存节点（localStorage / 旧解析器）里的 `ws-opts` 与 `headers` 字符串形态，
 * 例如 `"{ path: /3021/index"` 与 `"{ Host: example.com } }"`，并递归清洗空占位值。
 */
export function normalizeK30VpnNodeExtra(
  rawConfig: Record<string, unknown> | null | undefined
): Record<string, unknown> {
  if (!rawConfig || typeof rawConfig !== 'object' || Array.isArray(rawConfig)) return {};
  const raw: Record<string, unknown> = { ...rawConfig };
  const network = typeof raw.network === 'string' ? raw.network.trim().toLowerCase() : '';
  const rawWs = raw['ws-opts'];
  const wsOpts: Record<string, unknown> = {};
  let path =
    typeof raw.path === 'string' && !isK30EmptyValue(raw.path)
      ? raw.path.trim()
      : undefined;
  const headers: Record<string, string> = {};

  if (rawWs && typeof rawWs === 'object' && !Array.isArray(rawWs)) {
    for (const [key, value] of Object.entries(rawWs as Record<string, unknown>)) {
      if (key === 'path' || key === 'headers' || isK30EmptyValue(value)) continue;
      wsOpts[key] = value;
    }
    const wsObj = rawWs as Record<string, unknown>;
    if (typeof wsObj.path === 'string' && !isK30EmptyValue(wsObj.path)) {
      path = wsObj.path.trim();
    }
    const wsHeaders = wsObj.headers;
    if (wsHeaders && typeof wsHeaders === 'object' && !Array.isArray(wsHeaders)) {
      Object.assign(headers, normalizeHeadersMap(wsHeaders as Record<string, unknown>));
    } else if (typeof wsHeaders === 'string') {
      const host = parseScalarField(wsHeaders, 'host');
      if (host) headers.Host = host;
    }
  } else if (typeof rawWs === 'string' && !isK30EmptyValue(rawWs)) {
    const parsedPath = parseScalarField(rawWs, 'path');
    if (parsedPath) path = parsedPath;
    const parsedHost = parseScalarField(rawWs, 'host');
    if (parsedHost) headers.Host = parsedHost;
  }

  const rawHeaders = raw.headers;
  if (rawHeaders && typeof rawHeaders === 'object' && !Array.isArray(rawHeaders)) {
    for (const [key, value] of Object.entries(rawHeaders as Record<string, unknown>)) {
      if (!(key in headers)) {
        const normalized = normalizeHeadersMap({ [key]: value });
        Object.assign(headers, normalized);
      }
    }
  } else if (typeof rawHeaders === 'string') {
    const host = parseScalarField(rawHeaders, 'host');
    if (host && !('Host' in headers)) headers.Host = host;
  }
  if (typeof raw.host === 'string' && !('Host' in headers) && !isK30EmptyValue(raw.host)) {
    headers.Host = raw.host.trim();
  }
  delete raw.headers;

  const hostEntries = Object.entries(headers).filter(([, value]) => value.length > 0);
  if (hostEntries.length > 0) {
    wsOpts.headers = Object.fromEntries(hostEntries);
  }
  if (path) wsOpts.path = path;
  if (rawWs !== undefined && rawWs !== null && !isK30EmptyValue(rawWs)) {
    delete raw['ws-opts'];
    if (Object.keys(wsOpts).length > 0) raw['ws-opts'] = wsOpts;
  } else if (network === 'ws' && Object.keys(wsOpts).length > 0) {
    raw['ws-opts'] = wsOpts;
  }
  if (path && !raw.path) raw.path = path;

  const cleaned = sanitizeK30Extra(raw);
  const insecure = raw['skip-cert-verify'] ?? raw.insecure ?? raw.allowInsecure;
  if (cleaned['skip-cert-verify'] === undefined && insecure === true) {
    cleaned['skip-cert-verify'] = true;
  }
  return cleaned;
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function firstString(obj: Record<string, unknown> | null, keys: string[]): string {
  if (!obj) return '';
  for (const key of keys) {
    const value = obj[key];
    if (typeof value === 'string' && value.trim()) return value.trim();
  }
  return '';
}

function normalizeProtocolLabel(raw: string): string {
  const lower = raw.trim().toLowerCase();
  if (lower === 'hy2' || lower === 'hysteria2') return 'hysteria2';
  if (lower === 'shadowsocks') return 'ss';
  if (lower === 'socks' || lower === 'socks5h') return 'socks5';
  return lower;
}

function proxyProtocolFromMap(map: Record<string, unknown> | null): string {
  return normalizeProtocolLabel(
    firstString(map, ['proxyType', 'proxy_type', 'proxyName', 'type'])
  );
}

export function extractK30ProxyProtocol(
  proxyRaw: Record<string, unknown> | null | undefined,
  hint?: string
): string {
  const hinted = normalizeProtocolLabel(hint || '');
  if (hinted) return hinted;
  const root = asRecord(proxyRaw);
  if (!root) return '';
  const direct = proxyProtocolFromMap(root);
  if (direct) return direct;
  const nodes = Array.isArray(root.nodes) ? root.nodes : [];
  for (const item of nodes) {
    const protocol = proxyProtocolFromMap(asRecord(item));
    if (protocol) return protocol;
  }
  return proxyProtocolFromMap(asRecord(root.transit));
}

/**
 * 检测云手机列表上“已下发但必断网”的配置：
 * anytls / trojan 在当前 K30 固件不支持，或缺少 server/port/uuid/ws path 等必要字段。
 */
export function detectK30ProxyConfigProblem(
  proxyRaw: Record<string, unknown> | null | undefined,
  protocolHint?: string
): K30ProxyConfigProblem | null {
  const root = asRecord(proxyRaw);
  const protocol = extractK30ProxyProtocol(root, protocolHint);
  if (protocol === 'anytls' || protocol === 'trojan') {
    return {
      kind: 'unsupported_protocol',
      protocol,
      detail: protocol,
      message: '当前绑定协议 K30 不支持，必断网，请更换节点'
    };
  }
  if (!root) return null;
  const firstNode = Array.isArray(root.nodes) ? asRecord(root.nodes[0]) : null;
  const server =
    firstString(root, ['server', 'ip', 'host']) || firstString(firstNode, ['server', 'ip', 'host']);
  const port =
    (typeof root.port === 'number' ? root.port : 0) ||
    (typeof firstNode?.port === 'number' ? (firstNode.port as number) : 0);
  if (!protocol) {
    return {
      kind: 'missing_fields',
      protocol,
      detail: 'protocol',
      message: '已下发配置缺失必要字段，必断网，请更换节点'
    };
  }
  if (!server || !port) {
    return {
      kind: 'missing_fields',
      protocol,
      detail: 'server/port',
      message: '已下发配置缺失必要字段，必断网，请更换节点'
    };
  }
  const network =
    firstString(root, ['network']) || firstString(firstNode, ['network']);
  const uuid = firstString(root, ['uuid']) || firstString(firstNode, ['uuid']);
  if ((protocol === 'vless' || protocol === 'vmess') && !uuid) {
    return {
      kind: 'missing_fields',
      protocol,
      detail: 'uuid',
      message: '已下发配置缺失必要字段，必断网，请更换节点'
    };
  }
  const wsOpts = asRecord(root['ws-opts']) ?? asRecord(firstNode?.['ws-opts']);
  const path =
    firstString(root, ['path']) ||
    firstString(firstNode, ['path']) ||
    firstString(wsOpts, ['path']);
  if (network.toLowerCase() === 'ws' && !path) {
    return {
      kind: 'missing_fields',
      protocol,
      detail: 'ws.path',
      message: '已下发配置缺失必要字段，必断网，请更换节点'
    };
  }
  if (protocol === 'hysteria2') {
    const sni = firstString(root, ['sni', 'servername']) || firstString(firstNode, ['sni', 'servername']);
    if (!sni) {
      return {
        kind: 'missing_fields',
        protocol,
        detail: 'sni',
        message: '已下发配置缺失必要字段，必断网，请更换节点'
      };
    }
  }
  return null;
}

export function vpnNodeRawConfig(node: Pick<K30VpnNode, 'rawConfig'>): Record<string, unknown> {
  return node.rawConfig && typeof node.rawConfig === 'object'
    ? (node.rawConfig as Record<string, unknown>)
    : {};
}
