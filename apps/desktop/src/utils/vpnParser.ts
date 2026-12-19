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

// 真机协议矩阵（K30 1.1.9.3.1）：
// - SOCKS5 / VLESS / Hysteria2（双形态 payload）可用；
// - anytls 返回 ok + healthy:true 但容器流量超时，已确认在该固件不可用；
// - trojan 不在 OpenAPI proxyType 枚举内且尚未真机验证，按实验性处理。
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
      level: 'experimental',
      protocol: normalized,
      message:
        'TROJAN 不在 K30 1.1.9.3.1 OpenAPI proxyType 枚举内且尚未真机验证，属于实验性协议，绑定可能失败'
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
      if (quote === "'" && ch === "'" && input[i + 1] === "'") {
        current += input[i + 1];
        i++;
        continue;
      }
      if (ch === quote) {
        if (quote === '"' && input[i - 1] === '\\') continue;
        quote = null;
      }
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

function isQuotedYamlScalar(s: string): boolean {
  return (
    s.length >= 2 &&
    ((s.startsWith('"') && s.endsWith('"')) || (s.startsWith("'") && s.endsWith("'")))
  );
}

function unquoteYamlScalar(raw: string): string {
  const s = raw.trim();
  if (s.length >= 2 && s.startsWith('"') && s.endsWith('"')) {
    return s.slice(1, -1).replace(/\\(["\\/bfnrt])/g, (_m, ch: string) => {
      switch (ch) {
        case 'n':
          return '\n';
        case 't':
          return '\t';
        case 'r':
          return '\r';
        case 'b':
          return '\b';
        case 'f':
          return '\f';
        case '"':
          return '"';
        case '\\':
          return '\\';
        case '/':
          return '/';
        default:
          return ch;
      }
    });
  }
  if (s.length >= 2 && s.startsWith("'") && s.endsWith("'")) {
    return s.slice(1, -1).replace(/''/g, "'");
  }
  return s;
}

export function parseInlineYamlValue(rawVal: string): unknown {
  const trimmed = (rawVal ?? '').trim();
  if (!trimmed) return '';
  if (trimmed.startsWith('{') && trimmed.endsWith('}')) {
    return parseInlineYamlObject(trimmed) ?? {};
  }
  if (trimmed.startsWith('[') && trimmed.endsWith(']')) {
    const inner = trimmed.slice(1, -1).trim();
    if (!inner) return [];
    return splitTopLevelCommas(inner).map((item) => parseInlineYamlValue(item));
  }
  // 带引号的 "null"/'null'/“~” 等一律保持字符串，只有未加引号的才按 YAML 标量解析
  if (isQuotedYamlScalar(trimmed)) {
    return unquoteYamlScalar(trimmed);
  }
  if (trimmed === '~' || trimmed === 'null' || trimmed === 'Null' || trimmed === 'NULL') {
    return null;
  }
  if (trimmed === 'true' || trimmed === 'True' || trimmed === 'TRUE') return true;
  if (trimmed === 'false' || trimmed === 'False' || trimmed === 'FALSE') return false;
  if (/^-?\d+$/.test(trimmed)) return Number(trimmed);
  if (/^-?(?:\d+\.\d+|\.\d+)$/.test(trimmed)) return Number(trimmed);
  return trimmed;
}

function findTopLevelYamlColon(input: string): number {
  let quote: '"' | "'" | null = null;
  let depth = 0;
  for (let i = 0; i < input.length; i++) {
    const ch = input[i];
    if (quote) {
      if (quote === "'" && ch === "'" && input[i + 1] === "'") {
        i++;
        continue;
      }
      if (ch === quote) {
        if (quote === '"' && input[i - 1] === '\\') continue;
        quote = null;
      }
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      continue;
    }
    if (ch === '{' || ch === '[') depth++;
    else if (ch === '}' || ch === ']') depth = Math.max(0, depth - 1);
    else if (ch === ':' && depth === 0) return i;
  }
  return -1;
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
    const colon = findTopLevelYamlColon(pair);
    if (colon === -1) continue;
    const rawKey = pair.slice(0, colon).trim();
    const k = isQuotedYamlScalar(rawKey) ? unquoteYamlScalar(rawKey) : rawKey;
    const v = parseInlineYamlValue(pair.slice(colon + 1));
    if (k) obj[k] = v;
  }
  return Object.keys(obj).length > 0 ? obj : null;
}

interface YamlLineToken {
  indent: number;
  text: string;
}

/** 移除 YAML 行内注释（仅在引号外且前一个字符为空白/行首时把 # 视作注释）。 */
function stripYamlLineComment(line: string): string {
  let quote: '"' | "'" | null = null;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (quote) {
      if (quote === "'" && ch === "'" && line[i + 1] === "'") {
        i++;
        continue;
      }
      if (ch === quote) {
        if (quote === '"' && line[i - 1] === '\\') continue;
        quote = null;
      }
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      continue;
    }
    if (ch === '#' && (i === 0 || /\s/.test(line[i - 1]))) {
      return line.slice(0, i).trimEnd();
    }
  }
  return line.trimEnd();
}

function tokenizeYamlLines(text: string): YamlLineToken[] {
  const tokens: YamlLineToken[] = [];
  const normalized = (text ?? '').replace(/^\uFEFF/, '');
  for (const rawLine of normalized.split(/\r?\n/)) {
    const line = stripYamlLineComment(rawLine);
    if (!line.trim()) continue;
    const leading = line.match(/^[ \t]*/)?.[0] ?? '';
    const indent = leading.replace(/\t/g, '  ').length;
    const content = line.trim();
    if (!content || content === '---' || content === '...') continue;
    tokens.push({ indent, text: content });
  }
  return tokens;
}

/** 拆分块级 YAML 键值（冒号后必须有空白或行尾，避免把 URL/标量里的冒号当分隔符）。 */
function splitYamlKeyValue(text: string): { key: string; value: string } | null {
  let quote: '"' | "'" | null = null;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (quote) {
      if (quote === "'" && ch === "'" && text[i + 1] === "'") {
        i++;
        continue;
      }
      if (ch === quote) {
        if (quote === '"' && text[i - 1] === '\\') continue;
        quote = null;
      }
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      continue;
    }
    if (ch === ':' && (i === text.length - 1 || /\s/.test(text[i + 1]))) {
      const rawKey = text.slice(0, i).trim();
      if (!rawKey) return null;
      const key = isQuotedYamlScalar(rawKey) ? unquoteYamlScalar(rawKey) : rawKey;
      return { key, value: text.slice(i + 1).trim() };
    }
  }
  return null;
}

interface YamlBlockParseResult {
  value: unknown;
  next: number;
}

function parseYamlBlock(
  tokens: YamlLineToken[],
  idx: number,
  indent: number
): YamlBlockParseResult {
  const first = tokens[idx];
  if (first && (first.text === '-' || first.text.startsWith('- '))) {
    return parseYamlSequence(tokens, idx, indent);
  }
  return parseYamlMapping(tokens, idx, indent);
}

function parseYamlMapEntryValue(
  rawValue: string,
  tokens: YamlLineToken[],
  idx: number,
  keyIndent: number
): YamlBlockParseResult {
  if (rawValue === '') {
    if (idx < tokens.length) {
      const nextTok = tokens[idx];
      if (nextTok.indent > keyIndent) {
        return parseYamlBlock(tokens, idx, nextTok.indent);
      }
      if (
        nextTok.indent === keyIndent &&
        (nextTok.text === '-' || nextTok.text.startsWith('- '))
      ) {
        // YAML 允许映射键下的序列与键同缩进（indentless sequence）
        return parseYamlSequence(tokens, idx, keyIndent);
      }
    }
    return { value: null, next: idx };
  }
  return { value: parseInlineYamlValue(rawValue), next: idx };
}

function parseYamlMapping(
  tokens: YamlLineToken[],
  startIdx: number,
  indent: number
): YamlBlockParseResult {
  const map: Record<string, unknown> = {};
  let idx = startIdx;
  while (idx < tokens.length) {
    const tok = tokens[idx];
    if (tok.indent < indent) break;
    if (tok.indent > indent) {
      idx++;
      continue;
    }
    if (tok.text === '-' || tok.text.startsWith('- ')) break;
    const entry = splitYamlKeyValue(tok.text);
    if (!entry) {
      idx++;
      continue;
    }
    idx++;
    const parsed = parseYamlMapEntryValue(entry.value, tokens, idx, indent);
    map[entry.key] = parsed.value;
    idx = parsed.next;
  }
  return { value: map, next: idx };
}

function parseYamlSequence(
  tokens: YamlLineToken[],
  startIdx: number,
  indent: number
): YamlBlockParseResult {
  const items: unknown[] = [];
  let idx = startIdx;
  while (idx < tokens.length) {
    const tok = tokens[idx];
    if (tok.indent < indent) break;
    if (tok.indent > indent) break;
    if (!(tok.text === '-' || tok.text.startsWith('- '))) break;
    const afterDash = tok.text.slice(1);
    if (!afterDash.trim()) {
      idx++;
      if (idx < tokens.length && tokens[idx].indent > indent) {
        const child = parseYamlBlock(tokens, idx, tokens[idx].indent);
        items.push(child.value);
        idx = child.next;
      } else {
        items.push(null);
      }
      continue;
    }
    const leadingSpaces = afterDash.match(/^[ \t]*/)?.[0].length ?? 0;
    const itemIndent = indent + 1 + leadingSpaces;
    const itemText = afterDash.trim();
    if (itemText.startsWith('{') || itemText.startsWith('[')) {
      items.push(parseInlineYamlValue(itemText));
      idx++;
      continue;
    }
    const firstEntry = splitYamlKeyValue(itemText);
    if (firstEntry) {
      const map: Record<string, unknown> = {};
      idx++;
      const firstVal = parseYamlMapEntryValue(firstEntry.value, tokens, idx, itemIndent);
      map[firstEntry.key] = firstVal.value;
      idx = firstVal.next;
      while (idx < tokens.length) {
        const nextTok = tokens[idx];
        if (nextTok.indent < itemIndent) break;
        if (nextTok.indent > itemIndent) {
          idx++;
          continue;
        }
        if (nextTok.text === '-' || nextTok.text.startsWith('- ')) break;
        const entry = splitYamlKeyValue(nextTok.text);
        if (!entry) {
          idx++;
          continue;
        }
        idx++;
        const parsed = parseYamlMapEntryValue(entry.value, tokens, idx, itemIndent);
        map[entry.key] = parsed.value;
        idx = parsed.next;
      }
      items.push(map);
      continue;
    }
    items.push(parseInlineYamlValue(itemText));
    idx++;
  }
  return { value: items, next: idx };
}

function clashObjectToVpnNode(
  rawObj: Record<string, unknown>,
  group: string
): K30VpnNode | null {
  const rawType = typeof rawObj.type === 'string' ? rawObj.type.trim() : '';
  const type = normalizeProtocol(rawType);
  const server = String(rawObj.server ?? '').trim();
  const port = Number(rawObj.port ?? 0);
  if (!type || !server || !Number.isFinite(port) || port <= 0) return null;
  const rawName =
    rawObj.name !== undefined && rawObj.name !== null ? String(rawObj.name).trim() : '';
  const name = rawName || `${server}:${port}`;
  // 合成 URI 仅包含协议/地址/备注，不携带 uuid/password 等凭据
  const syntheticUri = `${type}://${server}:${port}#${encodeURIComponent(name)}`;
  return {
    id: `vpn-${simpleHash(JSON.stringify(rawObj))}`,
    name,
    protocol: type,
    uri: syntheticUri,
    group: group.trim(),
    rawConfig: rawObj,
    server,
    port,
    isInfo: isInfoNode(name)
  };
}

export function parseClashYamlProxies(text: string, group = ''): K30VpnNode[] {
  const tokens = tokenizeYamlLines(text ?? '');
  if (tokens.length === 0) return [];

  let proxiesIdx = tokens.findIndex(
    (tok) => tok.indent === 0 && /^proxies\s*:/i.test(tok.text)
  );
  if (proxiesIdx === -1) {
    proxiesIdx = tokens.findIndex((tok) => /^proxies\s*:/i.test(tok.text));
  }
  if (proxiesIdx === -1) return [];

  const proxiesTok = tokens[proxiesIdx];
  const proxiesIndent = proxiesTok.indent;
  const inlineColon = proxiesTok.text.indexOf(':');
  const inlineRaw = inlineColon >= 0 ? proxiesTok.text.slice(inlineColon + 1).trim() : '';
  const rawItems: unknown[] = [];

  if (inlineRaw) {
    const inlineValue = parseInlineYamlValue(inlineRaw);
    if (Array.isArray(inlineValue)) rawItems.push(...inlineValue);
    else if (inlineValue && typeof inlineValue === 'object') rawItems.push(inlineValue);
  } else {
    // 只收集 proxies 段（直到下一个同/更浅缩进的顶层键），避免误吃 proxy-groups/rules 等段
    let endIdx = tokens.length;
    let idx = proxiesIdx + 1;
    while (idx < tokens.length) {
      const tok = tokens[idx];
      if (tok.indent > proxiesIndent) {
        idx++;
        continue;
      }
      if (
        tok.indent === proxiesIndent &&
        (tok.text === '-' || tok.text.startsWith('- '))
      ) {
        idx++;
        continue;
      }
      endIdx = idx;
      break;
    }
    if (proxiesIdx + 1 < endIdx) {
      const sectionTokens = tokens.slice(proxiesIdx + 1, endIdx);
      const firstIndent = sectionTokens[0].indent;
      const parsed = parseYamlBlock(sectionTokens, 0, firstIndent);
      if (Array.isArray(parsed.value)) rawItems.push(...parsed.value);
      else if (parsed.value && typeof parsed.value === 'object') rawItems.push(parsed.value);
    }
  }

  const out: K30VpnNode[] = [];
  for (const item of rawItems) {
    if (!item || typeof item !== 'object' || Array.isArray(item)) continue;
    const node = clashObjectToVpnNode(item as Record<string, unknown>, group);
    if (node) out.push(node);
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
