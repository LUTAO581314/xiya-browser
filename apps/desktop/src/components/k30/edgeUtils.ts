// K30 边缘实机 UI 类型定义与纯函数工具

export type K30ErrorCode =
  | 'INVALID_INPUT'
  | 'HOST_NOT_FOUND'
  | 'NETWORK'
  | 'HTTP_STATUS'
  | 'API_BUSINESS_ERROR'
  | 'LEGACY_PROXY_CONFLICT'
  | 'INVALID_RESPONSE'
  | 'STORAGE';

export interface ParsedK30Error {
  code: K30ErrorCode | 'UNKNOWN';
  message: string;
  httpStatus?: number;
  apiCode?: number;
}

export interface K30HostConfig {
  id: string;
  name: string;
  baseUrl: string;
  note: string;
  isDefault: boolean;
}

export interface K30ProxyTransit {
  name?: string;
  proxyType: string;
  server: string;
  port: number;
  extra?: Record<string, unknown>;
}

export interface K30ProxyRequest {
  name?: string;
  proxyType?: string;
  server?: string;
  port?: number;
  proxyUrl?: string;
  extra?: Record<string, unknown>;
  transit?: K30ProxyTransit;
  bypassIpList?: string[];
  bypassDomainList?: string[];
  rules?: string[];
  udpDisabled?: boolean;
}

export type K30InstanceAction =
  | 'run'
  | 'stop'
  | 'reboot'
  | 'reset'
  | 'delete'
  | 'replace_devinfo';

export interface K30CreateInstanceInput {
  userName: string;
  imageRepository: string;
  adiId?: number;
  count: number;
  boolStart: boolean;
  boolMacvlan: boolean;
  country?: string;
  locale?: string;
  timezone?: string;
  resolution?: {
    width: number;
    height: number;
    dpi: number;
    fps: number;
  };
  userProp?: string;
}

export interface K30HostOverview {
  online: boolean;
  baseUrl: string;
  heartbeat?: Record<string, unknown> | null;
  systemInfo?: Record<string, unknown> | null;
  netInfo?: Record<string, unknown> | null;
  networkConfig?: Record<string, unknown> | null;
  storageStatus?: Record<string, unknown> | null;
  images: unknown[];
  adiList: unknown[];
  instances: Record<string, unknown>[];
  warnings: string[];
}

export interface K30StreamSessionInfo {
  sessionId: string;
  hostId: string;
  deviceId: string;
  ip: string;
  videoPort?: number;
  touchPort?: number;
  networkMode: string;
  upstreamHost: string;
  upstreamVideoPort?: number;
  upstreamTouchPort?: number;
  touchOnly: boolean;
}

export interface K30InstanceView {
  dbId: string;
  userName: string;
  status: string;
  adiName: string;
  aospVersion: string;
  networkMode: 'macvlan' | 'nat';
  ip: string;
  hostIp: string;
  tcpPort: number;
  tcpControlPort: number;
  tcpAudioPort: number;
  proxyLabel: string;
  proxyHealthy: boolean | null;
  hasTransit: boolean;
  adbPort: string;
  deviceType: string;
  image: string;
  createdAt: string;
  model: string;
  brand: string;
  proxyServer: string;
  proxyPort: number;
  proxyType: string;
  proxyRaw: Record<string, unknown> | null;
  raw: Record<string, unknown>;
}

const KNOWN_ERROR_CODES = new Set<K30ErrorCode>([
  'INVALID_INPUT',
  'HOST_NOT_FOUND',
  'NETWORK',
  'HTTP_STATUS',
  'API_BUSINESS_ERROR',
  'LEGACY_PROXY_CONFLICT',
  'INVALID_RESPONSE',
  'STORAGE'
]);

/** 解析 Rust IPC 返回的结构化 JSON 错误字符串。 */
export function parseK30Error(err: unknown): ParsedK30Error {
  const raw =
    typeof err === 'string'
      ? err
      : err instanceof Error
        ? err.message
        : String(err ?? '未知错误');

  const trimmed = raw.trim();
  if (trimmed.startsWith('{')) {
    try {
      const parsed = JSON.parse(trimmed) as Record<string, unknown>;
      const rawCode = typeof parsed.code === 'string' ? parsed.code : '';
      const code = KNOWN_ERROR_CODES.has(rawCode as K30ErrorCode)
        ? (rawCode as K30ErrorCode)
        : 'UNKNOWN';
      const message =
        typeof parsed.message === 'string' && parsed.message.trim()
          ? parsed.message.trim()
          : trimmed;
      return {
        code,
        message,
        httpStatus: typeof parsed.httpStatus === 'number' ? parsed.httpStatus : undefined,
        apiCode: typeof parsed.apiCode === 'number' ? parsed.apiCode : undefined
      };
    } catch {
      // 非 JSON 字符串则回退为原始文案
    }
  }

  return {
    code: 'UNKNOWN',
    message: trimmed || '未知错误'
  };
}

/** 若对象带有非空对象 data 字段则解包，否则原样返回（或 null）。 */
export function unwrapEnvelope(val: unknown): Record<string, unknown> | null {
  if (val && typeof val === 'object') {
    const obj = val as Record<string, unknown>;
    const data = obj.data;
    if (data && typeof data === 'object' && !Array.isArray(data)) {
      return data as Record<string, unknown>;
    }
    return obj;
  }
  return null;
}

/** 从 baseUrl 中提取主机 IP/域名，如 http://192.168.1.106:18182 -> 192.168.1.106。 */
export function extractHostIp(baseUrl: string): string {
  const trimmed = (baseUrl || '').trim();
  if (!trimmed) return '';
  try {
    const withScheme = /^[a-z][a-z0-9+.-]*:\/\//i.test(trimmed) ? trimmed : `http://${trimmed}`;
    return new URL(withScheme).hostname;
  } catch {
    const stripped = trimmed.replace(/^[a-z][a-z0-9+.-]*:\/\//i, '');
    return stripped.split(/[/?#]/)[0].split(':')[0];
  }
}

function pickString(obj: Record<string, unknown>, keys: string[]): string {
  for (const key of keys) {
    const val = obj[key];
    if (typeof val === 'string' && val.trim()) {
      return val.trim();
    }
    if (typeof val === 'number' && Number.isFinite(val)) {
      return String(val);
    }
  }
  return '';
}

function pickNumber(obj: Record<string, unknown>, keys: string[]): number {
  for (const key of keys) {
    const val = obj[key];
    if (typeof val === 'number' && Number.isFinite(val)) return val;
    if (typeof val === 'string' && val.trim()) {
      const n = Number(val);
      if (Number.isFinite(n)) return n;
    }
  }
  return 0;
}

function pickBool(obj: Record<string, unknown>, keys: string[]): boolean {
  for (const key of keys) {
    const val = obj[key];
    if (typeof val === 'boolean') return val;
    if (val === 1 || val === '1' || val === 'true') return true;
  }
  return false;
}

function asRecord(val: unknown): Record<string, unknown> | null {
  return val && typeof val === 'object' && !Array.isArray(val)
    ? (val as Record<string, unknown>)
    : null;
}

/** 将 K30 不同接口返回的实例对象归一化为前端展示行。 */
export function normalizeInstanceRow(raw: Record<string, unknown>): K30InstanceView {
  const dbId = pickString(raw, ['db_id', 'dbId', 'id', 'container_id', 'name']);
  const userName = pickString(raw, ['user_name', 'userName', 'name', 'db_id']) || dbId || '未命名';
  const status = (pickString(raw, ['status', 'state', 'container_status']) || 'unknown').toLowerCase();
  const adiName =
    pickString(raw, ['model_name', 'model', 'adiName', 'adi_name', 'brand']) || '-';
  const aospVersion = pickString(raw, ['aosp_version', 'aospVersion', 'android_version']) || '-';
  const isMacvlan =
    pickString(raw, ['network_mode', 'networkMode']).toLowerCase() === 'macvlan' ||
    pickBool(raw, ['is_macvlan', 'isMacvlan', 'bool_macvlan', 'boolMacvlan', 'macvlan']);
  const ip = pickString(raw, ['macvlan_ip', 'macvlanIp', 'container_ip', 'ip']) || '-';
  const hostIp = pickString(raw, ['host_ip', 'hostIp']);
  const tcpPort = isMacvlan ? 9999 : pickNumber(raw, ['tcp_port', 'tcpPort']);
  const tcpControlPort = isMacvlan ? 9997 : pickNumber(raw, ['tcp_control_port', 'tcpControlPort']);
  const tcpAudioPort = pickNumber(raw, ['tcp_audio_port', 'tcpAudioPort']);

  const proxyObj = asRecord(raw.proxy_config) ?? asRecord(raw.proxyConfig);

  const proxyLabel =
    pickString(raw, ['proxy_name', 'proxyName', 'proxy_label', 'proxy_ip']) ||
    (proxyObj ? pickString(proxyObj, ['name', 'ip', 'server', 'country']) : '');

  const hasTransit = Boolean(
    pickBool(raw, ['has_transit', 'hasTransit']) || (proxyObj && proxyObj.transit)
  );

  const proxyServer = proxyObj ? pickString(proxyObj, ['server', 'host', 'address']) : '';
  const proxyPort = proxyObj ? pickNumber(proxyObj, ['port']) : 0;
  const proxyType = proxyObj ? pickString(proxyObj, ['proxyType', 'proxy_type', 'type']) : '';

  return {
    dbId,
    userName,
    status,
    adiName,
    aospVersion,
    networkMode: isMacvlan ? 'macvlan' : 'nat',
    ip,
    hostIp,
    tcpPort,
    tcpControlPort,
    tcpAudioPort,
    proxyLabel,
    proxyHealthy: null,
    hasTransit,
    adbPort: pickString(raw, ['adb', 'adb_port', 'adbPort']),
    deviceType: pickString(raw, ['device_type', 'deviceType']),
    image: pickString(raw, ['image']),
    createdAt: pickString(raw, ['created', 'created_at', 'createdAt']),
    model: pickString(raw, ['model']),
    brand: pickString(raw, ['brand']),
    proxyServer,
    proxyPort,
    proxyType,
    proxyRaw: proxyObj,
    raw
  };
}

/** 结合 cbs_proxy_get 实时响应，补全实例的代理信息（兼容 K30 真实 data.proxy_config 结构）。 */
export function enrichInstanceWithProxy(
  inst: K30InstanceView,
  proxyResp: unknown
): K30InstanceView {
  const outer = asRecord(proxyResp);
  const data = outer ? unwrapEnvelope(outer) : null;
  if (!data) {
    return { ...inst, proxyLabel: '' };
  }

  const proxyCfg = asRecord(data.proxy_config) ?? asRecord(data.proxyConfig);
  const spec = asRecord(data.spec) ?? null;
  const activeObj = proxyCfg ?? spec;

  // 若 K30 明确返回 proxy_config: null 且无 spec，则表示未绑定代理（避免误将 data.name === db_id 当作代理名）
  if (!activeObj && ('proxy_config' in data || 'proxyConfig' in data)) {
    return {
      ...inst,
      proxyLabel: '',
      proxyHealthy: null,
      proxyServer: '',
      proxyPort: 0,
      proxyType: '',
      proxyRaw: null,
      hasTransit: false
    };
  }

  const healthyRaw = data.healthy ?? activeObj?.healthy;
  const proxyHealthy: boolean | null =
    typeof healthyRaw === 'boolean'
      ? healthyRaw
      : healthyRaw === 1 || healthyRaw === 'true'
        ? true
        : healthyRaw === 0 || healthyRaw === 'false'
          ? false
          : null;

  const src = activeObj ?? data;
  const enabledVal = src.enabled ?? src.enable;
  const explicitlyDisabled =
    enabledVal === false ||
    enabledVal === 0 ||
    enabledVal === '0' ||
    enabledVal === 'false';

  const nodesArr = Array.isArray(src.nodes) ? src.nodes : [];
  const firstNode = nodesArr.length > 0 ? asRecord(nodesArr[0]) : null;
  const transit = asRecord(src.transit) ?? asRecord(data.transit) ?? null;

  const rawName =
    pickString(src, ['name', 'label']) ||
    (firstNode ? pickString(firstNode, ['name', 'label']) : '');
  const name = rawName && rawName !== inst.dbId ? rawName : '';

  const proxyType =
    pickString(src, ['proxyType', 'proxy_type', 'proxyName', 'type']) ||
    (firstNode ? pickString(firstNode, ['proxyType', 'proxy_type', 'proxyName', 'type']) : '');
  const server =
    pickString(src, ['ip', 'server', 'host']) ||
    (firstNode ? pickString(firstNode, ['ip', 'server', 'host']) : '') ||
    (transit ? pickString(transit, ['ip', 'server', 'host']) : '');
  const port =
    pickNumber(src, ['port']) ||
    (firstNode ? pickNumber(firstNode, ['port']) : 0) ||
    (transit ? pickNumber(transit, ['port']) : 0);
  const proxyUrl =
    pickString(src, ['proxyUrl', 'proxy_url', 'uri']) ||
    (firstNode ? pickString(firstNode, ['proxyUrl', 'proxy_url', 'uri']) : '');

  if (explicitlyDisabled || !(name || server || proxyUrl)) {
    return {
      ...inst,
      proxyLabel: '',
      proxyHealthy: null,
      proxyServer: '',
      proxyPort: 0,
      proxyType: '',
      proxyRaw: null,
      hasTransit: false
    };
  }

  const proxyLabel = name || (server && port ? `${server}:${port}` : '') || proxyUrl;

  return {
    ...inst,
    proxyLabel,
    proxyHealthy,
    proxyServer: server,
    proxyPort: port,
    proxyType,
    proxyRaw: src,
    hasTransit: Boolean(transit || nodesArr.length > 1 || inst.hasTransit)
  };
}

/** 将实例行与代理 / VPN 节点列表进行匹配，得到关联目标。 */
export function matchInstanceToNode(
  inst: K30InstanceView,
  proxies: { id: string; label: string; host: string; port: number }[],
  vpnNodes: { id: string; name: string; server?: string; port?: number; isInfo?: boolean }[]
): { source: 'proxy' | 'vpn'; id: string; label: string } | null {
  const label = (inst.proxyLabel || '').trim();
  const server = (inst.proxyServer || '').trim();
  const port = inst.proxyPort || 0;

  const serverPortKey = (host: string, p: number) =>
    host && p ? `${host.toLowerCase()}:${p}` : '';

  const instKey = serverPortKey(server, port);

  if (label) {
    for (const p of proxies) {
      if (p.label && p.label.trim() === label) {
        return { source: 'proxy', id: p.id, label: p.label };
      }
    }
    for (const n of vpnNodes) {
      if (n.isInfo) continue;
      if (n.name && n.name.trim() === label) {
        return { source: 'vpn', id: n.id, label: n.name };
      }
    }
  }

  if (instKey) {
    for (const p of proxies) {
      if (serverPortKey(p.host, p.port) === instKey) {
        return { source: 'proxy', id: p.id, label: p.label };
      }
    }
    for (const n of vpnNodes) {
      if (n.isInfo) continue;
      if (n.server && n.port && serverPortKey(n.server, n.port) === instKey) {
        return { source: 'vpn', id: n.id, label: n.name };
      }
    }
  }

  return null;
}

function buildTransit(node?: {
  label: string;
  protocol: string;
  host: string;
  port: number;
  username?: string;
  password?: string;
} | null): K30ProxyTransit | undefined {
  if (!node) return undefined;
  const proxyType = normalizeProxyType(node.protocol);
  const extra: Record<string, unknown> = {};
  if (node.username) extra.username = node.username;
  if (node.password) extra.password = node.password;
  return {
    name: node.label,
    proxyType,
    server: node.host,
    port: node.port,
    ...(Object.keys(extra).length ? { extra } : {})
  };
}

function normalizeProxyType(raw: string): string {
  const p = (raw || '').toLowerCase().trim();
  if (p === 'socks5' || p === 'socks' || p === 'socks5h') return 'socks5';
  if (p === 'http' || p === 'https') return 'http';
  return p || 'socks5';
}

function normalizeK30ProxyType(raw: string): string {
  const p = (raw || '').toLowerCase().trim();
  if (p === 'ss' || p === 'shadowsocks') return 'ss';
  if (p === 'hy2' || p === 'hysteria2') return 'hysteria2';
  if (p === 'socks5' || p === 'socks' || p === 'socks5h') return 'socks5';
  if (p === 'http' || p === 'https') return 'http';
  return p;
}

/** 将常见 URI（anytls / hysteria2 / hy2 / trojan / vless）解析为 K30 结构化 proxy 对象，绕过 K30 旧版 proxyUrl 解析器限制。 */
function parseStructuredFromUri(uri: string, fallbackName: string): K30ProxyRequest | null {
  const trimmed = (uri || '').trim();
  if (!trimmed) return null;
  let url: URL;
  try {
    url = new URL(trimmed);
  } catch {
    return null;
  }
  const scheme = url.protocol.replace(/:$/, '').toLowerCase();
  const proxyType = normalizeK30ProxyType(scheme);
  const server = url.hostname.replace(/^\[|\]$/g, '').trim();
  const port = Number(url.port || (scheme === 'https' ? 443 : 0));
  if (!server || !port) return null;

  const user = decodeURIComponent(url.username || '');
  const pass = decodeURIComponent(url.password || '');
  const q = url.searchParams;
  const extra: Record<string, unknown> = {};

  const sni = q.get('sni') || q.get('peer') || q.get('servername');
  const insecure = q.get('insecure') || q.get('allowInsecure');
  const alpn = q.get('alpn');
  const fp = q.get('fp');

  if (proxyType === 'anytls' || proxyType === 'hysteria2' || proxyType === 'trojan') {
    const secret = pass ? `${user}:${pass}` : user;
    if (secret) extra.password = secret;
    if (sni) extra.sni = sni;
    if (insecure === '1' || insecure === 'true') extra['skip-cert-verify'] = true;
    if (alpn) extra.alpn = alpn.split(',').map((s) => s.trim()).filter(Boolean);
    if (fp) extra['client-fingerprint'] = fp;
    if (proxyType === 'hysteria2') {
      const obfs = q.get('obfs');
      const obfsPwd = q.get('obfs-password');
      if (obfs) extra.obfs = obfs;
      if (obfsPwd) extra['obfs-password'] = obfsPwd;
    }
    return { name: fallbackName, proxyType, server, port, extra };
  }

  if (proxyType === 'vless') {
    if (!user) return null;
    extra.uuid = user;
    const net = q.get('type') || q.get('network');
    const sec = q.get('security');
    const flow = q.get('flow');
    const pbk = q.get('pbk');
    const sid = q.get('sid');
    const path = q.get('path');
    const host = q.get('host');
    if (net) extra.network = net;
    if (sec === 'tls' || sec === 'reality') extra.tls = true;
    if (sni) extra.servername = sni;
    if (flow) extra.flow = flow;
    if (fp) extra['client-fingerprint'] = fp;
    if (pbk) {
      extra['reality-opts'] = { 'public-key': pbk, ...(sid ? { 'short-id': sid } : {}) };
    }
    if (net === 'ws' && (path || host)) {
      extra['ws-opts'] = {
        ...(path ? { path } : {}),
        ...(host ? { headers: { Host: host } } : {})
      };
    }
    return { name: fallbackName, proxyType, server, port, extra };
  }

  return null;
}

/** 从 VPN 节点构造 K30 cbs_proxy_set 请求（优先结构化字段，完整支持 ss/vmess/vless/trojan/hysteria2/anytls/socks5/http）。 */
export function buildK30ProxyRequestFromVpnNode(
  node: {
    name: string;
    protocol: string;
    uri: string;
    server?: string;
    port?: number;
    rawConfig?: Record<string, unknown> | null;
  },
  transit?: {
    label: string;
    protocol: string;
    host: string;
    port: number;
    username?: string;
    password?: string;
  } | null,
  bypassIpList?: string[]
): K30ProxyRequest {
  const rc = node.rawConfig && typeof node.rawConfig === 'object' ? node.rawConfig : null;
  let req: K30ProxyRequest | null = null;

  if (rc && (rc.server || node.server) && Number(rc.port ?? node.port ?? 0) > 0) {
    const proxyType = normalizeK30ProxyType(String(rc.type ?? node.protocol ?? ''));
    const server = String(rc.server ?? node.server ?? '').trim();
    const port = Number(rc.port ?? node.port ?? 0);
    const extra: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(rc)) {
      if (k === 'name' || k === 'type' || k === 'server' || k === 'port' || k === 'udp') continue;
      if (v !== undefined && v !== null && v !== '') {
        extra[k] = v;
      }
    }
    req = {
      name: node.name,
      proxyType,
      server,
      port,
      ...(Object.keys(extra).length > 0 ? { extra } : {})
    };
  } else {
    req = parseStructuredFromUri(node.uri, node.name) ?? {
      name: node.name,
      proxyUrl: node.uri
    };
  }

  const transitReq = buildTransit(transit);
  if (transitReq) req.transit = transitReq;
  if (bypassIpList && bypassIpList.length > 0) {
    req.bypassIpList = bypassIpList.filter(Boolean);
  }
  return req;
}

/** 从携芽代理构造 K30 代理创建请求（不在 name 内嵌凭据）。 */
export function buildK30ProxyRequestFromXiyaProxy(
  proxy: {
    label: string;
    protocol: string;
    host: string;
    port: number;
    username?: string;
    password?: string;
  },
  transit?: {
    label: string;
    protocol: string;
    host: string;
    port: number;
    username?: string;
    password?: string;
  } | null,
  bypassIpList?: string[]
): K30ProxyRequest {
  const proxyType = normalizeProxyType(proxy.protocol);
  const req: K30ProxyRequest = {
    name: proxy.label,
    proxyType,
    server: proxy.host,
    port: proxy.port
  };
  if (proxy.username || proxy.password) {
    req.extra = {
      ...(proxy.username ? { username: proxy.username } : {}),
      ...(proxy.password ? { password: proxy.password } : {})
    };
  }
  const transitReq = buildTransit(transit);
  if (transitReq) req.transit = transitReq;
  if (bypassIpList && bypassIpList.length > 0) {
    req.bypassIpList = bypassIpList.filter(Boolean);
  }
  return req;
}

/** 脱敏展示代理 URI，避免泄露密码/密钥。 */
export function redactProxyDisplay(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return '';
  const lower = trimmed.toLowerCase();
  if (lower.startsWith('vmess://') || lower.startsWith('ss://') || lower.startsWith('ssr://')) {
    const idx = trimmed.indexOf('://');
    return `${trimmed.slice(0, idx + 3)}***REDACTED***`;
  }
  return trimmed.replace(/(:\/\/[^:/@\s]+:)([^@\s]+)(@)/, '$1***$3');
}

/**
 * 生成 VMOS Edge 官方原生 Control API MCP SSE 端点 URL。
 * - Macvlan 模式：`http://{deviceIp}:18185/mcp/sse`
 * - Bridge/NAT 模式：`http://{hostBaseUrl}/android_api/v2/{dbId}/mcp/sse`
 */
export function buildVmosMcpSseUrl(
  hostBaseUrl: string,
  inst: Pick<K30InstanceView, 'dbId' | 'networkMode' | 'ip'>
): string {
  const cleanIp = (inst.ip || '').trim();
  if (inst.networkMode === 'macvlan' && cleanIp && cleanIp !== '-') {
    return `http://${cleanIp}:18185/mcp/sse`;
  }
  const base = (hostBaseUrl || '').trim().replace(/\/+$/, '');
  return `${base}/android_api/v2/${encodeURIComponent(inst.dbId)}/mcp/sse`;
}

/** 生成兼容 Cursor / Claude / Gemini / Antigravity 的官方 VMOS Control MCP JSON 配置片段。 */
export function buildVmosMcpConfigSnippet(
  hostBaseUrl: string,
  inst: Pick<K30InstanceView, 'dbId' | 'userName' | 'networkMode' | 'ip'>
): string {
  const url = buildVmosMcpSseUrl(hostBaseUrl, inst);
  const key = `vmos-edge-${(inst.userName || inst.dbId).toLowerCase().replace(/[^a-z0-9_-]+/g, '-')}`;
  return JSON.stringify(
    {
      mcpServers: {
        [key]: {
          type: 'sse',
          url
        }
      }
    },
    null,
    2
  );
}

/** 映射 K30 实例状态为标签文案与主题颜色变量。 */
export function statusTone(status: string): { label: string; colorVar: string; live: boolean } {
  switch (status.toLowerCase()) {
    case 'running':
      return { label: '运行中', colorVar: 'var(--success)', live: true };
    case 'stopped':
    case 'exited':
      return { label: '已停止', colorVar: 'var(--muted)', live: false };
    case 'creating':
    case 'starting':
    case 'rebooting':
    case 'rebuilding':
    case 'renewing':
      return { label: '处理中', colorVar: 'var(--warning)', live: true };
    case 'stopping':
    case 'deleting':
      return { label: '停止中', colorVar: 'var(--danger)', live: false };
    default:
      return { label: status || '未知', colorVar: 'var(--muted)', live: false };
  }
}

/** 格式化 MB 数值为易读容量字符串。 */
export function formatMb(mb: unknown): string {
  const num = typeof mb === 'number' ? mb : typeof mb === 'string' ? Number(mb) : NaN;
  if (!Number.isFinite(num) || num < 0) return '-';
  if (num >= 1024) {
    return `${(num / 1024).toFixed(1)} GB`;
  }
  return `${Math.round(num)} MB`;
}

/** 拆分逗号或换行分隔的 IP / 域名列表。 */
export function parseCommaLines(text: string): string[] {
  return text
    .split(/[\n,;]+/)
    .map((item) => item.trim())
    .filter(Boolean);
}