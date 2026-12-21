// 纯函数：解析购买的 VPN 节点 URI、Base64 订阅内容与节点协议支持

export interface K30VpnNode {
  id: string;
  name: string;
  protocol: string;
  uri: string;
  group: string;
  rawConfig?: Record<string, unknown> | null;
  subscriptionId?: string;
  subscriptionName?: string;
  server?: string;
  port?: number;
  latencyMs?: number | null;
  lastCheckedAt?: number | null;
  probeError?: string | null;
  isInfo?: boolean;
}

export interface K30VpnSubscription {
  id: string;
  name: string;
  url: string;
  updatedAt: number;
  nodeCount: number;
  trafficInfo: string;
}

export interface SubscriptionFetchMeta {
  content: string;
  userinfo: string;
  contentType: string;
  viaRelay?: boolean;
  relayName?: string | null;
}

export interface K30GlobalDefaultProxy {
  source: 'proxy' | 'vpn';
  id: string;
  label: string;
  transitProxyId?: string | null;
}

const SUPPORTED_SCHEMES = [
  'vless://',
  'vmess://',
  'ss://',
  'ssr://',
  'trojan://',
  'hysteria2://',
  'hy2://',
  'anytls://',
  'socks5://',
  'http://',
  'https://'
];

const K30_SUPPORTED_PROTOCOLS = new Set([
  'shadowsocks',
  'ss',
  'vmess',
  'vless',
  'trojan',
  'hysteria2',
  'hy2',
  'anytls',
  'socks5',
  'http',
  'https'
]);

// 真机协议矩阵（K30 1.1.9.3.1）：
// - SOCKS5 / VLESS / Hysteria2（双形态 payload）可用；
// - anytls 返回 ok + healthy:true 但容器流量超时，已确认在该固件不可用；
// - trojan 不在 OpenAPI proxyType 枚举内且已确认不可用，与 anytls 一样按不支持处理。
// isK30SupportedProtocol 保留既有节点协议集合以兼容旧节点库；警告/禁用由 k30ProtocolWarning 驱动。
export interface K30ProtocolWarning {
  level: 'unsupported' | 'experimental';
  protocol: string;
  message: string;
}

export function k30ProtocolWarning(protocol: string): K30ProtocolWarning | undefined {
  const normalized = (protocol || '').trim().toLowerCase();
  if (normalized === 'anytls') {
    return {
      level: 'unsupported',
      protocol: normalized,
      message:
        'ANYTLS 在当前 K30 固件实测返回 ok 且 healthy:true，但容器无法出网（流量超时），已确认不可用；请改用 SOCKS5 / VLESS / Hysteria2'
    };
  }
  if (normalized === 'trojan') {
    return {
      level: 'unsupported',
      protocol: normalized,
      message:
        'TROJAN 在当前 K30 固件不支持，必断网，请更换节点（仅支持 SOCKS5 / HTTP / VLESS / Hysteria2 / VMess / Shadowsocks）'
    };
  }
  return undefined;
}

export interface K30ProtocolSupport {
  supported: boolean;
  /** 是否可在当前 K30 固件上绑定使用（受支持且未被 k30ProtocolWarning 标记为 unsupported）。 */
  usable: boolean;
  experimental: boolean;
  warning?: K30ProtocolWarning;
  reason?: string;
}

export function getK30ProtocolSupport(p: string): K30ProtocolSupport {
  const normalized = (p || '').trim().toLowerCase();
  const supported = K30_SUPPORTED_PROTOCOLS.has(normalized);
  const warning = k30ProtocolWarning(normalized);
  const usable = supported && warning?.level !== 'unsupported';
  return {
    supported,
    usable,
    experimental: warning?.level === 'experimental',
    ...(warning ? { warning } : {}),
    reason: warning?.message ??
      (supported
        ? undefined
        : `K30 CBS 不支持 ${normalized ? normalized.toUpperCase() : '未知'} 协议，仅支持 shadowsocks / vmess / vless / hysteria2 / socks5 / http 等`)
  };
}

export function isK30ProtocolUsable(p: string): boolean {
  return getK30ProtocolSupport(p).usable;
}

export function isK30SupportedProtocol(p: string): boolean {
  return K30_SUPPORTED_PROTOCOLS.has((p || '').trim().toLowerCase());
}

export function simpleHash(input: string): string {
  let h = 2166136261;
  for (let i = 0; i < input.length; i++) {
    h ^= input.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return (h >>> 0).toString(16).padStart(8, '0');
}

export function normalizeProtocol(scheme: string): string {
  const s = scheme.toLowerCase();
  if (s === 'ss') return 'shadowsocks';
  if (s === 'hy2') return 'hysteria2';
  if (s === 'https') return 'http';
  return s;
}

export function safeDecodeBase64(input: string): string | null {
  const cleaned = input.replace(/\s+/g, '');
  if (!cleaned || cleaned.length < 8) return null;
  if (!/^[A-Za-z0-9+/=_-]+$/.test(cleaned)) return null;
  try {
    const normalized = cleaned.replace(/-/g, '+').replace(/_/g, '/');
    const pad = normalized.length % 4;
    const padded = pad === 0 ? normalized : normalized + '='.repeat(4 - pad);
    const bin = atob(padded);
    const bytes = Uint8Array.from(bin, (c) => c.charCodeAt(0));
    return new TextDecoder('utf-8', { fatal: false }).decode(bytes);
  } catch {
    return null;
  }
}

export function safeDecodeLabel(raw: string): string {
  const s = raw.trim();
  if (!s) return '';
  try {
    return decodeURIComponent(s);
  } catch {
    return s.replace(/%([0-9A-Fa-f]{2})/g, (_m, hex: string) => {
      try {
        return String.fromCharCode(parseInt(hex, 16));
      } catch {
        return `%${hex}`;
      }
    });
  }
}

export function isInfoNode(name: string): boolean {
  return /剩余流量|已用流量|总流量|套餐到期|到期时间|距离下次重置|下次重置|官网|公告|通知|如果很少节点|expire|reset|traffic/i.test(
    name || ''
  );
}

function extractNodeNameFromUri(uri: string, fallbackIndex: number): string {
  const hashIdx = uri.indexOf('#');
  if (hashIdx !== -1 && hashIdx + 1 < uri.length) {
    const rawName = uri.slice(hashIdx + 1).trim();
    const decoded = safeDecodeLabel(rawName);
    return decoded || `节点 ${fallbackIndex + 1}`;
  }
  if (uri.toLowerCase().startsWith('vmess://')) {
    const decoded = safeDecodeBase64(uri.slice(8));
    if (decoded) {
      try {
        const obj = JSON.parse(decoded) as Record<string, unknown>;
        if (typeof obj.ps === 'string' && obj.ps.trim()) return obj.ps.trim();
        if (typeof obj.add === 'string' && obj.add.trim()) return obj.add.trim();
      } catch {
        // 忽略无效 vmess JSON
      }
    }
  }
  const atIdx = uri.lastIndexOf('@');
  const tail = atIdx !== -1 ? uri.slice(atIdx + 1) : uri.slice(uri.indexOf('://') + 3);
  const hostPort = tail.split(/[/?#]/)[0]?.trim();
  return hostPort || `节点 ${fallbackIndex + 1}`;
}

export function extractServerPort(
  uri: string,
  rawConfig?: Record<string, unknown> | null
): { server: string; port: number } {
  if (rawConfig) {
    const s = typeof rawConfig.server === 'string' ? rawConfig.server.trim() : '';
    const p = Number(rawConfig.port ?? 0);
    if (s && p > 0) return { server: s, port: p };
  }

  const trimmed = (uri ?? '').trim();
  if (!trimmed) return { server: '', port: 0 };
  const lower = trimmed.toLowerCase();

  // --- vmess:// base64 JSON ---
  if (lower.startsWith('vmess://')) {
    const decoded = safeDecodeBase64(trimmed.slice(8));
    if (decoded) {
      try {
        const obj = JSON.parse(decoded) as Record<string, unknown>;
        const server = String(obj.add ?? '').trim();
        const port = Number(obj.port ?? 0);
        if (server && port > 0) return { server, port };
      } catch {
        // ignore
      }
    }
  }

  // --- ssr:// base64 ---
  if (lower.startsWith('ssr://')) {
    const decoded = safeDecodeBase64(trimmed.slice(6));
    if (decoded) {
      const firstPart = decoded.split('/?')[0] ?? decoded;
      if (firstPart.startsWith('[')) {
        const closeIdx = firstPart.indexOf(']');
        if (closeIdx !== -1) {
          const server = firstPart.slice(1, closeIdx);
          const rest = firstPart.slice(closeIdx + 1);
          if (rest.startsWith(':')) {
            const port = Number(rest.slice(1).split(':')[0]);
            if (server && port > 0) return { server, port };
          }
        }
      } else {
        const parts = firstPart.split(':');
        if (parts.length >= 2) {
          const server = parts[0];
          const port = Number(parts[1]);
          if (server && port > 0) return { server, port };
        }
      }
    }
  }

  // --- ss:// SIP002 / legacy ---
  if (lower.startsWith('ss://')) {
    const withoutScheme = trimmed.slice(5);
    const hashIdx = withoutScheme.indexOf('#');
    const beforeHash = hashIdx !== -1 ? withoutScheme.slice(0, hashIdx) : withoutScheme;

    const atIdx = beforeHash.lastIndexOf('@');
    if (atIdx !== -1) {
      const hostPart = beforeHash.slice(atIdx + 1).split(/[/?]/)[0] ?? '';
      if (hostPart.startsWith('[')) {
        const closeIdx = hostPart.indexOf(']');
        if (closeIdx !== -1) {
          const server = hostPart.slice(1, closeIdx);
          const rest = hostPart.slice(closeIdx + 1);
          if (rest.startsWith(':')) {
            const port = Number(rest.slice(1));
            if (server && port > 0) return { server, port };
          }
        }
      } else {
        const colonIdx = hostPart.lastIndexOf(':');
        if (colonIdx !== -1) {
          const server = hostPart.slice(0, colonIdx);
          const port = Number(hostPart.slice(colonIdx + 1));
          if (server && port > 0) return { server, port };
        }
      }
    }

    // Legacy base64(method:password@server:port)
    const legacyDecoded = safeDecodeBase64(beforeHash);
    if (legacyDecoded) {
      const atIdx2 = legacyDecoded.lastIndexOf('@');
      if (atIdx2 !== -1) {
        const hostPart = legacyDecoded.slice(atIdx2 + 1).split(/[/?]/)[0] ?? '';
        const colonIdx = hostPart.lastIndexOf(':');
        if (colonIdx !== -1) {
          const server = hostPart.slice(0, colonIdx);
          const port = Number(hostPart.slice(colonIdx + 1));
          if (server && port > 0) return { server, port };
        }
      }
    }
  }

  // --- Generic URL parse for standard schemes ---
  try {
    const url = new URL(trimmed);
    const server = url.hostname.replace(/^\[|\]$/g, '');
    const port = url.port ? Number(url.port) : 0;
    if (server) return { server, port };
  } catch {
    // fall through to manual parse
  }

  // --- Manual fallback ---
  const schemeIdx = trimmed.indexOf('://');
  if (schemeIdx !== -1) {
    const rest = trimmed.slice(schemeIdx + 3);
    const hashIdx = rest.indexOf('#');
    const beforeHash = hashIdx !== -1 ? rest.slice(0, hashIdx) : rest;
    const atIdx = beforeHash.lastIndexOf('@');
    const hostSeg = (atIdx !== -1 ? beforeHash.slice(atIdx + 1) : beforeHash).split(/[/?]/)[0] ?? '';
    if (hostSeg.startsWith('[')) {
      const closeIdx = hostSeg.indexOf(']');
      if (closeIdx !== -1) {
        const server = hostSeg.slice(1, closeIdx);
        const rest2 = hostSeg.slice(closeIdx + 1);
        const port = rest2.startsWith(':') ? Number(rest2.slice(1)) : 0;
        return { server, port };
      }
    }
    const colonIdx = hostSeg.lastIndexOf(':');
    if (colonIdx !== -1) {
      const server = hostSeg.slice(0, colonIdx);
      const port = Number(hostSeg.slice(colonIdx + 1));
      return { server, port };
    }
    return { server: hostSeg, port: 0 };
  }

  return { server: '', port: 0 };
}

export function parseUriLines(text: string, group: string): K30VpnNode[] {
  const out: K30VpnNode[] = [];
  const lines = text.split(/\r?\n/);
  for (const rawLine of lines) {
    const line = rawLine.trim();
    if (!line || line.startsWith('#')) continue;
    const lower = line.toLowerCase();
    const matchedScheme = SUPPORTED_SCHEMES.find((s) => lower.startsWith(s));
    if (!matchedScheme) continue;
    const rawProto = matchedScheme.slice(0, -3);
    const name = extractNodeNameFromUri(line, out.length);
    const { server, port } = extractServerPort(line);
    const rawConfig = buildVpnRawConfigFromUri(line);
    out.push({
      id: `vpn-${simpleHash(line)}`,
      name,
      protocol: normalizeProtocol(rawProto),
      uri: line,
      group: group.trim(),
      server,
      port,
      ...(rawConfig ? { rawConfig } : {}),
      isInfo: isInfoNode(name)
    });
  }
  return out;
}

function decodeUriPart(raw: string): string {
  try {
    return decodeURIComponent(raw || '');
  } catch {
    return raw || '';
  }
}

function firstQueryValue(params: URLSearchParams, names: string[]): string {
  for (const name of names) {
    const value = params.get(name);
    if (value && value.trim()) return value.trim();
  }
  return '';
}

function splitAlpn(raw: string): string[] {
  return raw
    .split(',')
    .map((item) => item.trim())
    .filter(Boolean);
}

function parseShadowsocksRawConfig(uri: string): Record<string, unknown> | null {
  const withoutScheme = uri.slice('ss://'.length);
  const hashIdx = withoutScheme.indexOf('#');
  const beforeHash = hashIdx >= 0 ? withoutScheme.slice(0, hashIdx) : withoutScheme;
  const [mainPart, queryPart = ''] = beforeHash.split('?');
  let userInfo = '';
  let hostPort = '';
  const atIdx = mainPart.lastIndexOf('@');
  if (atIdx >= 0) {
    userInfo = mainPart.slice(0, atIdx);
    hostPort = mainPart.slice(atIdx + 1);
  } else {
    const decoded = safeDecodeBase64(mainPart);
    if (!decoded) return null;
    const decodedAt = decoded.lastIndexOf('@');
    if (decodedAt >= 0) {
      userInfo = decoded.slice(0, decodedAt);
      hostPort = decoded.slice(decodedAt + 1);
    }
  }
  hostPort = hostPort.split('/')[0] || '';
  let decodedUser = decodeUriPart(userInfo);
  if (!decodedUser.includes(':')) {
    const decoded = safeDecodeBase64(decodedUser);
    if (decoded) decodedUser = decoded;
  }
  const colonIdx = decodedUser.indexOf(':');
  if (colonIdx <= 0) return null;
  const cipher = decodedUser.slice(0, colonIdx);
  const password = decodeUriPart(decodedUser.slice(colonIdx + 1));
  const hostMatch = hostPort.match(/^(\[[^\]]+\]|[^:]+):(\d+)$/);
  if (!hostMatch) return null;
  const server = hostMatch[1].replace(/^\[|\]$/g, '');
  const port = Number(hostMatch[2]);
  if (!server || !Number.isInteger(port) || port < 1 || port > 65535) return null;
  const raw: Record<string, unknown> = { type: 'ss', server, port, cipher, password };
  const query = new URLSearchParams(queryPart);
  const plugin = query.get('plugin');
  if (plugin) raw.plugin = plugin;
  return raw;
}

function parseVmessRawConfig(uri: string): Record<string, unknown> | null {
  const withoutScheme = uri.slice('vmess://'.length);
  const hashIdx = withoutScheme.indexOf('#');
  const beforeHash = hashIdx >= 0 ? withoutScheme.slice(0, hashIdx) : withoutScheme;
  const beforeQuery = beforeHash.split('?')[0] ?? beforeHash;
  const decoded = safeDecodeBase64(beforeQuery);
  if (!decoded) return null;
  try {
    const obj = JSON.parse(decoded) as Record<string, unknown>;
    const server = String(obj.add ?? '').trim();
    const port = Number(obj.port ?? 0);
    const uuid = String(obj.id ?? '').trim();
    if (!server || !Number.isInteger(port) || port < 1 || port > 65535 || !uuid) return null;
    const raw: Record<string, unknown> = { type: 'vmess', server, port, uuid };
    const cipher = String(obj.scy ?? obj.security ?? '').trim();
    if (cipher) raw.cipher = cipher;
    const alterId = Number(obj.aid ?? obj.alterId ?? 0);
    if (Number.isFinite(alterId)) raw.alterId = alterId;
    const network = String(obj.net ?? obj.network ?? '').trim().toLowerCase();
    if (network) raw.network = network;
    const tlsRaw = obj.tls;
    if (tlsRaw === true || ['tls', 'true'].includes(String(tlsRaw ?? '').toLowerCase())) {
      raw.tls = true;
    }
    const host = String(obj.host ?? '').trim();
    const sni = String(obj.sni ?? '').trim() || host;
    if (sni) raw.servername = sni;
    const path = String(obj.path ?? '').trim();
    const alpnRaw = obj.alpn;
    const alpn = Array.isArray(alpnRaw)
      ? alpnRaw.map(String).map((item) => item.trim()).filter(Boolean)
      : splitAlpn(String(alpnRaw ?? ''));
    if (alpn.length > 0) raw.alpn = alpn;
    const fp = String(obj.fp ?? obj.fingerprint ?? '').trim();
    if (fp) raw['client-fingerprint'] = fp;
    if (network === 'ws' && (path || host)) {
      raw['ws-opts'] = {
        ...(path ? { path } : {}),
        ...(host ? { headers: { Host: host } } : {})
      };
    }
    return raw;
  } catch {
    return null;
  }
}

/** Build the structured Clash-style rawConfig from a plain URI. */
export function buildVpnRawConfigFromUri(uri: string): Record<string, unknown> | null {
  const trimmed = (uri || '').trim();
  const schemeEnd = trimmed.indexOf('://');
  if (schemeEnd <= 0) return null;
  const scheme = trimmed.slice(0, schemeEnd).toLowerCase();
  if (scheme === 'ss') return parseShadowsocksRawConfig(trimmed);
  if (scheme === 'vmess') return parseVmessRawConfig(trimmed);
  if (scheme === 'ssr') return null;

  let url: URL;
  try {
    url = new URL(trimmed);
  } catch {
    return null;
  }
  const server = url.hostname.replace(/^\[|\]$/g, '').trim();
  const schemeDefaultPort = scheme === 'https' ? 443 : scheme === 'http' ? 80 : 0;
  const port = Number(url.port || schemeDefaultPort);
  if (!server || !Number.isInteger(port) || port < 1 || port > 65535) return null;
  const normalized = normalizeProtocol(scheme);
  const user = decodeUriPart(url.username || '');
  const pass = decodeUriPart(url.password || '');
  const query = url.searchParams;

  if (normalized === 'socks5' || normalized === 'http') {
    const raw: Record<string, unknown> = { type: normalized, server, port };
    if (user) {
      raw.username = user;
      raw.account = user;
      if (pass) raw.password = pass;
    } else {
      raw.account = '';
    }
    if (scheme === 'https') raw.tls = true;
    return raw;
  }

  if (normalized === 'vless') {
    if (!user) return null;
    const raw: Record<string, unknown> = { type: 'vless', server, port, uuid: user };
    const network = firstQueryValue(query, ['type', 'network']).toLowerCase();
    const security = firstQueryValue(query, ['security']).toLowerCase();
    const sni = firstQueryValue(query, ['sni', 'peer', 'servername']);
    const flow = firstQueryValue(query, ['flow']);
    const fingerprint = firstQueryValue(query, ['fp', 'fingerprint']);
    const publicKey = firstQueryValue(query, ['pbk']);
    const shortId = firstQueryValue(query, ['sid']);
    const wsPath = firstQueryValue(query, ['path']);
    const wsHost = firstQueryValue(query, ['host']);
    const grpcService = firstQueryValue(query, ['serviceName', 'grpc-service-name']);
    const alpn = firstQueryValue(query, ['alpn']);
    const insecure = firstQueryValue(query, ['insecure', 'allowInsecure']).toLowerCase();
    if (network) raw.network = network;
    if (security === 'tls' || security === 'reality') raw.tls = true;
    if (sni) raw.servername = sni;
    if (flow) raw.flow = flow;
    if (fingerprint) raw['client-fingerprint'] = fingerprint;
    if (insecure === '1' || insecure === 'true') raw['skip-cert-verify'] = true;
    if (alpn) {
      const list = splitAlpn(alpn);
      if (list.length > 0) raw.alpn = list;
    }
    if (publicKey) {
      raw['reality-opts'] = {
        'public-key': publicKey,
        ...(shortId ? { 'short-id': shortId } : {})
      };
    }
    if (network === 'grpc' && grpcService) {
      raw['grpc-opts'] = { 'grpc-service-name': grpcService };
    }
    if (network === 'ws' && (wsPath || wsHost)) {
      raw['ws-opts'] = {
        ...(wsPath ? { path: wsPath } : {}),
        ...(wsHost ? { headers: { Host: wsHost } } : {})
      };
    }
    return raw;
  }

  if (normalized === 'hysteria2' || normalized === 'anytls' || normalized === 'trojan') {
    const raw: Record<string, unknown> = { type: normalized, server, port };
    const secret = pass ? `${user}:${pass}` : user;
    if (secret) raw.password = secret;
    const sni = firstQueryValue(query, ['sni', 'peer', 'servername']);
    const insecure = firstQueryValue(query, ['insecure', 'allowInsecure']).toLowerCase();
    const fingerprint = firstQueryValue(query, ['fp', 'fingerprint']);
    const alpn = firstQueryValue(query, ['alpn']);
    if (sni) raw.sni = sni;
    if (insecure === '1' || insecure === 'true') raw['skip-cert-verify'] = true;
    if (fingerprint) raw['client-fingerprint'] = fingerprint;
    if (alpn) {
      const list = splitAlpn(alpn);
      if (list.length > 0) raw.alpn = list;
    }
    if (normalized === 'hysteria2') {
      const obfs = firstQueryValue(query, ['obfs']);
      const obfsPassword = firstQueryValue(query, ['obfs-password']);
      if (obfs) raw.obfs = obfs;
      if (obfsPassword) raw['obfs-password'] = obfsPassword;
    }
    return raw;
  }

  return null;
}

/** 脱敏展示 VPN URI，避免在界面或日志中回显密码 / UUID / 密钥。 */
export function maskVpnUri(uri: string): string {
  const trimmed = uri.trim();
  if (!trimmed) return '';
  const lower = trimmed.toLowerCase();
  if (lower.startsWith('vmess://') || lower.startsWith('ss://') || lower.startsWith('ssr://')) {
    const idx = trimmed.indexOf('://');
    return `${trimmed.slice(0, idx + 3)}***REDACTED***`;
  }
  return trimmed
    .replace(/(:\/\/[^:@/\s]+:)([^@/\s]+)(@)/, '$1***$3')
    .replace(/(:\/\/)([0-9a-fA-F-]{16,})(@)/, '$1***$3');
}

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(2)} MB`;
  return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

export function parseSubscriptionUserinfo(header: string): string {
  if (!header) return '';
  const parts = header
    .split(/[;,]/)
    .map((p) => p.trim())
    .filter(Boolean);
  const data: Record<string, string> = {};
  for (const part of parts) {
    const eq = part.indexOf('=');
    if (eq === -1) continue;
    data[part.slice(0, eq).trim().toLowerCase()] = part.slice(eq + 1).trim();
  }
  const upload = Number(data.upload ?? 0);
  const download = Number(data.download ?? 0);
  const total = Number(data.total ?? 0);
  const expire = Number(data.expire ?? 0);
  const segments: string[] = [];
  if (total > 0) {
    const used =
      (Number.isFinite(upload) ? upload : 0) + (Number.isFinite(download) ? download : 0);
    segments.push(`已用 ${formatBytes(used)} / 总 ${formatBytes(total)}`);
  }
  if (expire > 0) {
    const d = new Date(expire * 1000);
    if (!isNaN(d.getTime())) {
      segments.push(`到期 ${d.toLocaleDateString()}`);
    }
  }
  return segments.join(' · ');
}

export function extractTrafficSummaryFromNodes(nodes: K30VpnNode[]): string {
  if (!nodes || nodes.length === 0) return '';
  const infoNodes = nodes.filter((n) => n.isInfo || isInfoNode(n.name));
  if (infoNodes.length === 0) return '';
  return infoNodes
    .map((n) => n.name.trim())
    .filter(Boolean)
    .join(' · ');
}

export function formatCleanNodeSubtitle(node: K30VpnNode): string {
  const proto = (node.protocol || '').toUpperCase();
  const host = node.server || '';
  const port = node.port || 0;
  if (host && port > 0) return `${proto} · ${host}:${port}`;
  if (host) return `${proto} · ${host}`;
  return proto || node.name || '';
}

export function deriveSubscriptionName(url: string): string {
  const trimmed = (url ?? '').trim();
  if (!trimmed) return '未命名订阅';
  try {
    const u = new URL(trimmed);
    const queryName = (
      u.searchParams.get('name') ||
      u.searchParams.get('title') ||
      ''
    ).trim();
    if (queryName) return queryName;
    const pathParts = u.pathname.split('/').filter(Boolean);
    const last = pathParts[pathParts.length - 1] || '';
    if (last && last.length <= 24 && !last.includes('.')) {
      return `${u.hostname} · ${last}`;
    }
    return u.hostname || trimmed;
  } catch {
    return trimmed;
  }
}

export function formatLatencyTone(node: K30VpnNode): {
  text: string;
  colorVar: string;
  ok: boolean;
} {
  const latency = node.latencyMs;
  if (latency === null || latency === undefined) {
    if (node.probeError) return { text: node.probeError.includes('超时') ? '超时' : '失败', colorVar: 'var(--danger)', ok: false };
    return { text: '未测', colorVar: 'var(--muted)', ok: false };
  }
  if (latency < 200) return { text: `${Math.round(latency)}ms`, colorVar: 'var(--success)', ok: true };
  if (latency < 600) return { text: `${Math.round(latency)}ms`, colorVar: 'var(--warning)', ok: true };
  return { text: `${Math.round(latency)}ms`, colorVar: 'var(--danger)', ok: true };
}
