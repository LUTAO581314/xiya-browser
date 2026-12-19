// 纯函数：解析购买的 VPN 节点 URI、Base64 订阅内容与简易 Clash YAML proxies 段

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

export function isK30SupportedProtocol(p: string): boolean {
  return K30_SUPPORTED_PROTOCOLS.has((p || '').trim().toLowerCase());
}

function simpleHash(input: string): string {
  let h = 2166136261;
  for (let i = 0; i < input.length; i++) {
    h ^= input.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return (h >>> 0).toString(16).padStart(8, '0');
}

function normalizeProtocol(scheme: string): string {
  const s = scheme.toLowerCase();
  if (s === 'ss') return 'shadowsocks';
  if (s === 'hy2') return 'hysteria2';
  if (s === 'https') return 'http';
  return s;
}

function safeDecodeBase64(input: string): string | null {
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

function parseUriLines(text: string, group: string): K30VpnNode[] {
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
    out.push({
      id: `vpn-${simpleHash(line)}`,
      name,
      protocol: normalizeProtocol(rawProto),
      uri: line,
      group: group.trim(),
      server,
      port,
      isInfo: isInfoNode(name)
    });
  }
  return out;
}

function splitTopLevelCommas(input: string): string[] {
  const parts: string[] = [];
  let current = '';
  let depth = 0;
  let quote: '"' | "'" | null = null;
  for (let i = 0; i < input.length; i++) {
    const ch = input[i];
    if (quote) {
      current += ch;
      if (ch === quote && input[i - 1] !== '\\') quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      current += ch;
      continue;
    }
    if (ch === '{' || ch === '[') depth++;
    else if (ch === '}' || ch === ']') depth = Math.max(0, depth - 1);
    if (ch === ',' && depth === 0) {
      if (current.trim()) parts.push(current.trim());
      current = '';
      continue;
    }
    current += ch;
  }
  if (current.trim()) parts.push(current.trim());
  return parts;
}

function parseInlineYamlValue(rawVal: string): unknown {
  const trimmed = rawVal.trim();
  if (trimmed.startsWith('{') && trimmed.endsWith('}')) {
    return parseInlineYamlObject(trimmed) ?? {};
  }
  if (trimmed.startsWith('[') && trimmed.endsWith(']')) {
    const inner = trimmed.slice(1, -1).trim();
    if (!inner) return [];
    return splitTopLevelCommas(inner).map((item) => parseInlineYamlValue(item));
  }
  const unquoted = trimmed.replace(/^['"]|['"]$/g, '');
  if (unquoted === 'true') return true;
  if (unquoted === 'false') return false;
  if (/^-?\d+$/.test(unquoted)) return Number(unquoted);
  return unquoted;
}

function parseInlineYamlObject(raw: string): Record<string, unknown> | null {
  const trimmed = raw.trim();
  const start = trimmed.indexOf('{');
  const end = trimmed.lastIndexOf('}');
  if (start === -1 || end <= start) return null;
  const inner = trimmed.slice(start + 1, end).trim();
  if (!inner) return null;
  const obj: Record<string, unknown> = {};
  for (const pair of splitTopLevelCommas(inner)) {
    const colon = pair.indexOf(':');
    if (colon === -1) continue;
    const k = pair.slice(0, colon).trim().replace(/^['"]|['"]$/g, '');
    const v = parseInlineYamlValue(pair.slice(colon + 1));
    if (k) obj[k] = v;
  }
  return Object.keys(obj).length > 0 ? obj : null;
}

function parseClashYamlProxies(text: string, group: string): K30VpnNode[] {
  const lines = text.split(/\r?\n/);
  const proxiesIdx = lines.findIndex((l) => /^proxies\s*:/i.test(l.trim()));
  if (proxiesIdx === -1) return [];
  const out: K30VpnNode[] = [];
  for (let i = proxiesIdx + 1; i < lines.length; i++) {
    const rawLine = lines[i];
    const trimmed = rawLine.trim();
    if (!trimmed || trimmed.startsWith('#')) continue;
    if (!rawLine.startsWith(' ') && !rawLine.startsWith('\t') && !trimmed.startsWith('-')) break;
    if (trimmed.startsWith('- {') || trimmed.startsWith('-{')) {
      const obj = parseInlineYamlObject(trimmed.slice(trimmed.indexOf('{')));
      if (!obj) continue;
      const type = normalizeProtocol(String(obj.type ?? '').trim());
      const server = String(obj.server ?? '').trim();
      const port = Number(obj.port ?? 0);
      const name = String(obj.name ?? `${server}:${port}`).trim();
      if (!type || !server || !port) continue;
      const syntheticUri = `${type}://${server}:${port}#${encodeURIComponent(name)}`;
      out.push({
        id: `vpn-${simpleHash(JSON.stringify(obj))}`,
        name,
        protocol: type,
        uri: syntheticUri,
        group: group.trim(),
        rawConfig: obj,
        server,
        port,
        isInfo: isInfoNode(name)
      });
    }
  }
  return out;
}

/**
 * 自动识别并解析 VPN 节点输入（支持：明文多行 URI、Base64 订阅内容、Clash YAML inline proxies）。
 */
export function parseVpnInput(raw: string, group = '默认订阅'): K30VpnNode[] {
  const trimmed = raw.trim();
  if (!trimmed) return [];

  // 1. 直接解析明文 URI 行
  const direct = parseUriLines(trimmed, group);
  if (direct.length > 0) return direct;

  // 2. 尝试解析 Clash / mihomo YAML proxies 段
  if (/^proxies\s*:/im.test(trimmed)) {
    const yamlNodes = parseClashYamlProxies(trimmed, group);
    if (yamlNodes.length > 0) return yamlNodes;
  }

  // 3. 尝试 Base64 解码后再按 URI 行解析
  const decoded = safeDecodeBase64(trimmed);
  if (decoded) {
    return parseUriLines(decoded, group);
  }
  return [];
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
