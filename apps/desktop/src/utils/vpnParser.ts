// 纯函数：解析购买的 VPN 节点 URI、Base64 订阅内容与简易 Clash YAML proxies 段

export interface K30VpnNode {
  id: string;
  name: string;
  protocol: string;
  uri: string;
  group: string;
  rawConfig?: Record<string, unknown> | null;
}

const SUPPORTED_SCHEMES = [
  'vless://',
  'vmess://',
  'ss://',
  'ssr://',
  'trojan://',
  'hysteria2://',
  'hy2://',
  'socks5://',
  'http://',
  'https://'
];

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

function extractNodeNameFromUri(uri: string, fallbackIndex: number): string {
  const hashIdx = uri.indexOf('#');
  if (hashIdx !== -1 && hashIdx + 1 < uri.length) {
    const rawName = uri.slice(hashIdx + 1).trim();
    try {
      return decodeURIComponent(rawName).trim() || `节点 ${fallbackIndex + 1}`;
    } catch {
      return rawName || `节点 ${fallbackIndex + 1}`;
    }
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
    out.push({
      id: `vpn-${simpleHash(line)}`,
      name,
      protocol: normalizeProtocol(rawProto),
      uri: line,
      group: group.trim()
    });
  }
  return out;
}

function parseInlineYamlObject(raw: string): Record<string, unknown> | null {
  const inner = raw.trim().replace(/^\{|\}$/g, '').trim();
  if (!inner) return null;
  const obj: Record<string, unknown> = {};
  const pairs = inner.match(/(?:[^,"']+|"[^"]*"|'[^']*')+/g) ?? [];
  for (const pair of pairs) {
    const colon = pair.indexOf(':');
    if (colon === -1) continue;
    const k = pair.slice(0, colon).trim().replace(/^['"]|['"]$/g, '');
    let v: string | number | boolean = pair.slice(colon + 1).trim().replace(/^['"]|['"]$/g, '');
    if (v === 'true') v = true;
    else if (v === 'false') v = false;
    else if (/^\d+$/.test(v)) v = Number(v);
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
    // 遇到下一个顶层键则结束 proxies 段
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
        rawConfig: obj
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
