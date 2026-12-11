export type ProxyProtocol = 'socks5' | 'http';

export type ProxyFormatMode =
  | 'auto'
  | 'host:port:user:pass'
  | 'scheme://user:pass@host:port'
  | 'user:pass@host:port'
  | 'host:port@user:pass'
  | 'host:port';

export interface ParsedProxyLine {
  lineNumber: number;
  raw: string;
  ok: boolean;
  error?: string;
  proxyType?: ProxyProtocol;
  host?: string;
  port?: number;
  username?: string;
  password?: string;
  remark?: string;
  detectedFormat?: string;
  expectedCountry?: string;
}

export interface ParseProxyOptions {
  format?: ProxyFormatMode;
  defaultProtocol?: ProxyProtocol;
  lineNumber?: number;
}

export const PROXY_FORMAT_OPTIONS: Array<{ value: ProxyFormatMode; label: string }> = [
  { value: 'auto', label: '自动识别（支持全部格式）' },
  { value: 'host:port:user:pass', label: 'hostname:port:username:password' },
  { value: 'scheme://user:pass@host:port', label: 'socks5://username:password@hostname:port' },
  { value: 'user:pass@host:port', label: 'username:password@hostname:port' },
  { value: 'host:port@user:pass', label: 'hostname:port@username:password' },
  { value: 'host:port', label: 'hostname:port' }
];

function isValidPort(raw: string): boolean {
  if (!/^\d{1,5}$/.test(raw)) return false;
  const num = Number(raw);
  return Number.isInteger(num) && num >= 1 && num <= 65535;
}

function isLikelyHost(host: string): boolean {
  const h = host.trim();
  if (!h || /\s/.test(h)) return false;
  if (/^\d{1,3}(\.\d{1,3}){3}$/.test(h)) {
    return h.split('.').every((oct) => {
      const n = Number(oct);
      return n >= 0 && n <= 255;
    });
  }
  if (/^\[[0-9a-fA-F:]+\]$/.test(h)) return true;
  if (h.toLowerCase() === 'localhost') return true;
  if (/^[a-zA-Z0-9-]+(\.[a-zA-Z0-9-]+)+$/.test(h)) return true;
  return false;
}

function parseHostPort(seg: string): { host: string; port: number } | null {
  const trimmed = seg.trim().replace(/\/+$/, '');
  if (!trimmed || /\s/.test(trimmed)) return null;

  if (trimmed.startsWith('[')) {
    const closeIdx = trimmed.indexOf(']');
    if (closeIdx <= 1) return null;
    const host = trimmed.slice(0, closeIdx + 1);
    const rest = trimmed.slice(closeIdx + 1);
    if (!rest.startsWith(':')) return null;
    const portStr = rest.slice(1);
    if (!isValidPort(portStr)) return null;
    return { host, port: Number(portStr) };
  }

  const colonIdx = trimmed.indexOf(':');
  if (colonIdx <= 0) return null;
  // Reject multiple colons on non-bracketed host:port
  if (trimmed.indexOf(':', colonIdx + 1) !== -1) return null;
  const host = trimmed.slice(0, colonIdx).trim();
  const portStr = trimmed.slice(colonIdx + 1).trim();
  if (!host || /\s/.test(host) || !isValidPort(portStr)) return null;
  return { host, port: Number(portStr) };
}

function safeDecode(value: string): string {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
}

function splitUserPass(cred: string, decodeUri: boolean): { username: string; password: string } | null {
  if (!cred) return { username: '', password: '' };
  const idx = cred.indexOf(':');
  if (idx === -1) {
    const u = decodeUri ? safeDecode(cred) : cred;
    return { username: u.trim(), password: '' };
  }
  const uRaw = cred.slice(0, idx);
  const pRaw = cred.slice(idx + 1);
  return {
    username: (decodeUri ? safeDecode(uRaw) : uRaw).trim(),
    password: decodeUri ? safeDecode(pRaw) : pRaw
  };
}

function extractScheme(input: string, defaultProtocol: ProxyProtocol): {
  protocol: ProxyProtocol;
  hasScheme: boolean;
  schemeLabel: string;
  rest: string;
} {
  const match = input.match(/^(socks5h?|socks4|https?):\/\/(.*)$/i);
  if (!match) {
    return {
      protocol: defaultProtocol,
      hasScheme: false,
      schemeLabel: '',
      rest: input
    };
  }
  const rawScheme = match[1].toLowerCase();
  const protocol: ProxyProtocol = rawScheme.startsWith('http') ? 'http' : 'socks5';
  return {
    protocol,
    hasScheme: true,
    schemeLabel: rawScheme,
    rest: match[2]
  };
}

function splitTrailingRemark(line: string, hasScheme: boolean): { body: string; remark: string } {
  const wsHashMatch = line.match(/^(.*?)\s+#(.+)$/);
  if (wsHashMatch) {
    return { body: wsHashMatch[1].trim(), remark: wsHashMatch[2].trim() };
  }
  if (hasScheme) {
    const hashIdx = line.indexOf('#');
    if (hashIdx > 0) {
      return { body: line.slice(0, hashIdx).trim(), remark: line.slice(hashIdx + 1).trim() };
    }
  }
  return { body: line.trim(), remark: '' };
}

function splitColonsWithIpv6(text: string): string[] {
  const tokens: string[] = [];
  let current = '';
  let inBracket = false;
  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i];
    if (ch === '[') inBracket = true;
    else if (ch === ']') inBracket = false;

    if (ch === ':' && !inBracket) {
      tokens.push(current);
      current = '';
    } else {
      current += ch;
    }
  }
  tokens.push(current);
  return tokens;
}

function stripTrailingUrlPath(seg: string): string {
  // Trim trailing slash/path from host:port/path if present
  const slashIdx = seg.indexOf('/');
  if (slashIdx === -1) return seg;
  return seg.slice(0, slashIdx);
}

function buildSuccess(
  lineNumber: number,
  raw: string,
  proxyType: ProxyProtocol,
  host: string,
  port: number,
  username: string,
  password: string,
  remark: string,
  detectedFormat: string
): ParsedProxyLine {
  return {
    lineNumber,
    raw,
    ok: true,
    proxyType,
    host,
    port,
    username,
    password,
    remark,
    detectedFormat
  };
}

function buildError(lineNumber: number, raw: string, error: string): ParsedProxyLine {
  return {
    lineNumber,
    raw,
    ok: false,
    error
  };
}

export function parseProxyLine(rawLine: string, options: ParseProxyOptions = {}): ParsedProxyLine {
  const { format = 'auto', defaultProtocol = 'socks5', lineNumber = 1 } = options;
  const trimmed = rawLine.trim();
  if (!trimmed) {
    return buildError(lineNumber, rawLine, '空行');
  }

  const schemeInfo = extractScheme(trimmed, defaultProtocol);
  const { body: bodyWithPath, remark } = splitTrailingRemark(schemeInfo.rest, schemeInfo.hasScheme);
  const body = schemeInfo.hasScheme && !bodyWithPath.includes('@') ? stripTrailingUrlPath(bodyWithPath) : bodyWithPath;

  const fail = (msg: string) => buildError(lineNumber, rawLine, msg);
  const ok = (
    host: string,
    port: number,
    username: string,
    password: string,
    detectedFormat: string
  ) =>
    buildSuccess(
      lineNumber,
      rawLine,
      schemeInfo.protocol,
      host,
      port,
      username,
      password,
      remark,
      detectedFormat
    );

  // Explicit format modes
  if (format === 'host:port') {
    const hp = parseHostPort(stripTrailingUrlPath(body));
    if (!hp) return fail('不符合 hostname:port 格式');
    return ok(hp.host, hp.port, '', '', 'hostname:port');
  }

  if (format === 'host:port:user:pass') {
    const parts = splitColonsWithIpv6(body);
    if (parts.length < 4 || !isValidPort(parts[1])) {
      return fail('不符合 hostname:port:username:password 格式');
    }
    const host = parts[0].trim();
    if (!host || /\s/.test(host)) return fail('主机名无效');
    const port = Number(parts[1]);
    const username = parts[2].trim();
    const password = parts.slice(3).join(':');
    return ok(host, port, username, password, 'hostname:port:username:password');
  }

  if (format === 'scheme://user:pass@host:port' || format === 'user:pass@host:port') {
    const lastAt = body.lastIndexOf('@');
    if (lastAt === -1) {
      if (format === 'scheme://user:pass@host:port' && schemeInfo.hasScheme) {
        const hp = parseHostPort(stripTrailingUrlPath(body));
        if (hp) {
          return ok(hp.host, hp.port, '', '', `${schemeInfo.schemeLabel}://hostname:port`);
        }
      }
      return fail(`缺少 @ 分隔符，不符合 ${format} 格式`);
    }
    const credPart = body.slice(0, lastAt);
    const hostPart = stripTrailingUrlPath(body.slice(lastAt + 1));
    const hp = parseHostPort(hostPart);
    if (!hp) return fail('主机或端口无效');
    const creds = splitUserPass(credPart, schemeInfo.hasScheme || credPart.includes('%'));
    if (!creds) return fail('账密格式无效');
    const label = schemeInfo.hasScheme
      ? `${schemeInfo.schemeLabel}://username:password@hostname:port`
      : 'username:password@hostname:port';
    return ok(hp.host, hp.port, creds.username, creds.password, label);
  }

  if (format === 'host:port@user:pass') {
    const firstAt = body.indexOf('@');
    if (firstAt === -1) return fail('缺少 @ 分隔符，不符合 hostname:port@username:password 格式');
    const hostPart = stripTrailingUrlPath(body.slice(0, firstAt));
    const credPart = body.slice(firstAt + 1);
    const hp = parseHostPort(hostPart);
    if (!hp) return fail('主机或端口无效');
    const creds = splitUserPass(credPart, credPart.includes('%'));
    if (!creds) return fail('账密格式无效');
    return ok(hp.host, hp.port, creds.username, creds.password, 'hostname:port@username:password');
  }

  // Auto-detection mode
  if (body.includes('@')) {
    const lastAt = body.lastIndexOf('@');
    const firstAt = body.indexOf('@');

    // Candidate A: user:pass@host:port (split at last @)
    const candAHostStr = stripTrailingUrlPath(body.slice(lastAt + 1));
    const candAHp = parseHostPort(candAHostStr);
    const candACreds = splitUserPass(body.slice(0, lastAt), schemeInfo.hasScheme || body.slice(0, lastAt).includes('%'));

    // Candidate B: host:port@user:pass (split at first @)
    const candBHostStr = stripTrailingUrlPath(body.slice(0, firstAt));
    const candBHp = parseHostPort(candBHostStr);
    const candBCreds = splitUserPass(body.slice(firstAt + 1), body.slice(firstAt + 1).includes('%'));

    if (candAHp && candACreds && candBHp && candBCreds) {
      const aLikely = isLikelyHost(candAHp.host);
      const bLikely = isLikelyHost(candBHp.host);

      if (bLikely && !aLikely && !schemeInfo.hasScheme) {
        return ok(
          candBHp.host,
          candBHp.port,
          candBCreds.username,
          candBCreds.password,
          'hostname:port@username:password'
        );
      }
      if (aLikely && !bLikely) {
        const label = schemeInfo.hasScheme
          ? `${schemeInfo.schemeLabel}://username:password@hostname:port`
          : 'username:password@hostname:port';
        return ok(candAHp.host, candAHp.port, candACreds.username, candACreds.password, label);
      }
      // Tied or scheme present: prefer standard URI order if scheme present, otherwise check host dot/IPv4
      if (!schemeInfo.hasScheme && bLikely && !candAHp.host.includes('.') && candBHp.host.includes('.')) {
        return ok(
          candBHp.host,
          candBHp.port,
          candBCreds.username,
          candBCreds.password,
          'hostname:port@username:password'
        );
      }
      const label = schemeInfo.hasScheme
        ? `${schemeInfo.schemeLabel}://username:password@hostname:port`
        : 'username:password@hostname:port';
      return ok(candAHp.host, candAHp.port, candACreds.username, candACreds.password, label);
    }

    if (candAHp && candACreds) {
      const label = schemeInfo.hasScheme
        ? `${schemeInfo.schemeLabel}://username:password@hostname:port`
        : 'username:password@hostname:port';
      return ok(candAHp.host, candAHp.port, candACreds.username, candACreds.password, label);
    }

    if (candBHp && candBCreds) {
      return ok(
        candBHp.host,
        candBHp.port,
        candBCreds.username,
        candBCreds.password,
        'hostname:port@username:password'
      );
    }

    return fail('无法识别带 @ 的代理主机与端口');
  }

  // Whitespace / tab separated tokens: host port [user [pass]]
  const wsTokens = body.split(/\s+/).filter(Boolean);
  if (wsTokens.length >= 2 && wsTokens.length <= 4 && isValidPort(wsTokens[1])) {
    const host = wsTokens[0].trim();
    const port = Number(wsTokens[1]);
    const username = wsTokens[2] ? wsTokens[2].trim() : '';
    const password = wsTokens[3] ?? '';
    return ok(host, port, username, password, '空格/Tab分隔');
  }

  // Colon separated formats
  const colonParts = splitColonsWithIpv6(body);
  if (colonParts.length === 2) {
    const hp = parseHostPort(body);
    if (hp) {
      const label = schemeInfo.hasScheme ? `${schemeInfo.schemeLabel}://hostname:port` : 'hostname:port';
      return ok(hp.host, hp.port, '', '', label);
    }
  } else if (colonParts.length >= 4) {
    if (isValidPort(colonParts[1]) && colonParts[0].trim() && !/\s/.test(colonParts[0])) {
      const host = colonParts[0].trim();
      const port = Number(colonParts[1]);
      const username = colonParts[2].trim();
      const password = colonParts.slice(3).join(':');
      return ok(host, port, username, password, 'hostname:port:username:password');
    }
    const lastIdx = colonParts.length - 1;
    if (isValidPort(colonParts[lastIdx]) && isLikelyHost(colonParts[lastIdx - 1])) {
      const host = colonParts[lastIdx - 1].trim();
      const port = Number(colonParts[lastIdx]);
      const username = colonParts[0].trim();
      const password = colonParts.slice(1, lastIdx - 1).join(':');
      return ok(host, port, username, password, 'username:password:hostname:port');
    }
  } else if (colonParts.length === 3) {
    if (isValidPort(colonParts[1]) && colonParts[0].trim() && !/\s/.test(colonParts[0])) {
      return ok(
        colonParts[0].trim(),
        Number(colonParts[1]),
        colonParts[2].trim(),
        '',
        'hostname:port:username'
      );
    }
  }

  return fail('无法识别代理格式，请检查主机、端口或切换上方解析格式');
}

export function parseProxyBatch(
  text: string,
  options: Omit<ParseProxyOptions, 'lineNumber'> = {}
): ParsedProxyLine[] {
  const lines = text.split(/\r?\n/);
  const results: ParsedProxyLine[] = [];
  lines.forEach((line, idx) => {
    const trimmed = line.trim();
    if (!trimmed) return;
    if (trimmed.startsWith('#') || trimmed.startsWith('//')) return;
    results.push(parseProxyLine(line, { ...options, lineNumber: idx + 1 }));
  });
  return results;
}

const SAFE_ISO_COUNTRY_CODES = new Set([
  'AE', 'AR', 'AU', 'BD', 'BG', 'BR', 'CA', 'CH', 'CL', 'CN',
  'CZ', 'DE', 'DK', 'EG', 'ES', 'FI', 'FR', 'GB', 'GR', 'HK',
  'HU', 'IE', 'IL', 'JP', 'KE', 'KH', 'KR', 'KZ', 'LA', 'LT',
  'LU', 'LV', 'MA', 'MM', 'MO', 'MX', 'NG', 'NL', 'NZ', 'PE',
  'PH', 'PK', 'PL', 'PT', 'RO', 'RS', 'RU', 'SA', 'SE', 'SG',
  'SK', 'TH', 'TR', 'TW', 'UA', 'VN', 'ZA'
]);

const AMBIGUOUS_ISO_COUNTRY_CODES = new Set([
  'AM', 'AS', 'AT', 'BE', 'BY', 'DO', 'ID', 'IN', 'IS', 'IT',
  'ME', 'MY', 'NO', 'SO', 'TO', 'US'
]);

const ALL_COMMON_ISO_COUNTRY_CODES = new Set([
  ...SAFE_ISO_COUNTRY_CODES,
  ...AMBIGUOUS_ISO_COUNTRY_CODES
]);

const SAFE_LEADING_PREFIX_CODES = new Set([
  'AE', 'BR', 'DE', 'FR', 'GB', 'HK', 'JP', 'KR', 'MX', 'NL',
  'PH', 'PL', 'RU', 'SG', 'TH', 'TR', 'TW', 'VN', 'ZA'
]);

export function normalizeCountryCode(raw?: string | null): string | undefined {
  if (!raw) return undefined;
  const trimmed = raw.trim();
  if (!/^[A-Za-z]{2}$/.test(trimmed)) return undefined;
  return trimmed.toUpperCase();
}

export function prependCountryPrefix(label: string, country?: string | null): string {
  const trimmedLabel = label.trim();
  const cc = normalizeCountryCode(country);
  if (!cc) return trimmedLabel;
  if (!trimmedLabel) return cc;

  if (/^[A-Za-z]{2}$/.test(trimmedLabel) && trimmedLabel.toUpperCase() === cc) {
    return cc;
  }

  const prefixMatch = trimmedLabel.match(/^([A-Za-z]{2})\s+(.+)$/);
  if (prefixMatch) {
    const rawPrefix = prefixMatch[1];
    const existingCc = rawPrefix.toUpperCase();
    const rest = prefixMatch[2].trim();
    if (existingCc === cc) {
      return `${cc} ${rest}`;
    }
    if (/^[A-Z]{2}$/.test(rawPrefix) || /^(SOCKS5|HTTP)\s+/i.test(rest)) {
      return `${cc} ${rest}`;
    }
  }

  return `${cc} ${trimmedLabel}`;
}

function stripHostTld(host?: string): string {
  const trimmed = (host || '').trim();
  if (!trimmed) return '';
  if (/^\d{1,3}(\.\d{1,3}){3}$/.test(trimmed) || trimmed.startsWith('[')) {
    return '';
  }
  const parts = trimmed.split('.').filter(Boolean);
  if (parts.length >= 2) {
    return parts.slice(0, -1).join('.');
  }
  return trimmed;
}

function matchExplicitCountryTag(text: string): string | undefined {
  if (!text) return undefined;
  const re = /(?:^|[-_.])(?:country|region|geo|loc|cc|zone)[-_:=.]([a-z]{2})(?=$|[-_.:0-9])/gi;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text)) !== null) {
    const cc = m[1].toUpperCase();
    if (ALL_COMMON_ISO_COUNTRY_CODES.has(cc)) return cc;
  }
  return undefined;
}

function matchDelimitedCountryToken(text: string): string | undefined {
  if (!text) return undefined;
  const bothRe = /[-_.]([a-z]{2})(?=[-_.])/gi;
  let m: RegExpExecArray | null;
  while ((m = bothRe.exec(text)) !== null) {
    const cc = m[1].toUpperCase();
    if (SAFE_ISO_COUNTRY_CODES.has(cc) || cc === 'US') {
      return cc;
    }
  }

  const suffixRe = /[-_]([a-z]{2})$/i;
  const suffixMatch = text.match(suffixRe);
  if (suffixMatch) {
    const cc = suffixMatch[1].toUpperCase();
    if (SAFE_ISO_COUNTRY_CODES.has(cc)) {
      return cc;
    }
  }

  const leadingRe = /^([a-z]{2})[-_.]/i;
  const leadingMatch = text.match(leadingRe);
  if (leadingMatch) {
    const cc = leadingMatch[1].toUpperCase();
    if (SAFE_LEADING_PREFIX_CODES.has(cc)) {
      return cc;
    }
  }

  if (/^us(?:\.(?:proxy|node)|[-_](?:\d+|east|west|central|north|south|proxy|node|res|dc)(?=$|[-_.]))/i.test(text)) {
    return 'US';
  }

  return undefined;
}

export function inferProxyCountry(parsed: Partial<ParsedProxyLine>): string | undefined {
  const explicit = normalizeCountryCode(parsed.expectedCountry);
  if (explicit) return explicit;

  const username = (parsed.username || '').trim();
  const hostBody = stripHostTld(parsed.host);

  return (
    matchExplicitCountryTag(username) ||
    matchExplicitCountryTag(hostBody) ||
    matchDelimitedCountryToken(username) ||
    matchDelimitedCountryToken(hostBody)
  );
}
