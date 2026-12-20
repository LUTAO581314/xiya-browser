// K30 边缘实机 UI 类型定义与纯函数工具

import type { K30VpnNode } from '../../utils/vpnUriParser';
import {
  detectK30ProxyConfigProblem,
  normalizeK30VpnNodeExtra,
  sanitizeK30Extra
} from './edgeProxyPayload';

export {
  detectK30ProxyConfigProblem,
  isK30EmptyValue,
  normalizeK30VpnNodeExtra,
  sanitizeK30Extra
} from './edgeProxyPayload';

export type K30ErrorCode =
  | 'INVALID_INPUT'
  | 'HOST_NOT_FOUND'
  | 'NETWORK'
  | 'HTTP_STATUS'
  | 'API_BUSINESS_ERROR'
  | 'LEGACY_PROXY_CONFLICT'
  | 'PROXY_CLEARED_REBIND_FAILED'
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
  type: string;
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
  udp?: boolean;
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
  hardwareCfg?: Record<string, unknown> | null;
  netInfo?: Record<string, unknown> | null;
  networkConfig?: Record<string, unknown> | null;
  storageStatus?: Record<string, unknown> | null;
  images: unknown[];
  adiList: unknown[];
  instances: Record<string, unknown>[];
  warnings: string[];
}

export interface K30ProxyProbeResult {
  controlPlaneHealthy: boolean;
  engineType: number;
  appliedRev: number;
  egressOk: boolean;
  exitIp?: string | null;
  latencyMs: number;
  error?: string | null;
  curlExitCode?: number | null;
  activeProtocol?: string | null;
  protocolWarning?: string | null;
  diagnostic?: string | null;
  exitCountry?: string | null;
  exitRegion?: string | null;
  exitCity?: string | null;
}

export type K30ProxyStatusState = 'egress_ok' | 'unprobed' | 'egress_failed';

export interface K30ProxyStatusView {
  state: K30ProxyStatusState;
  tone: 'success' | 'warning' | 'danger';
  label: string;
  warning: string | null;
  title: string;
}

export interface K30SwapStatus {
  percent: number | null;
  memPercent: number | null;
  totalMb: number | null;
  level: 'none' | 'warning' | 'danger';
  warning: string | null;
}

export interface K30StorageInfo {
  mode: string | null;
  mounted: boolean | null;
  root: string;
  extraTotalMb: number | null;
  extraUsedMb: number | null;
  notice: string | null;
  tone: 'muted' | 'warning' | 'success';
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
  proxyEngineType?: number | null;
  proxyAppliedRev?: number | null;
  raw: Record<string, unknown>;
}

const KNOWN_ERROR_CODES = new Set<K30ErrorCode>([
  'INVALID_INPUT',
  'HOST_NOT_FOUND',
  'NETWORK',
  'HTTP_STATUS',
  'API_BUSINESS_ERROR',
  'LEGACY_PROXY_CONFLICT',
  'PROXY_CLEARED_REBIND_FAILED',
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

function parseOptionalNumber(value: unknown): number | null {
  if (typeof value === 'number' && Number.isFinite(value)) return value;
  if (typeof value === 'string' && value.trim()) {
    const n = Number(value.trim().replace(/%$/, ''));
    if (Number.isFinite(n)) return n;
  }
  return null;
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
    proxyEngineType: parseOptionalNumber(
      raw.engineType ?? raw.engine_type ?? proxyObj?.engineType ?? proxyObj?.engine_type
    ),
    proxyAppliedRev: parseOptionalNumber(
      raw.appliedRev ?? raw.applied_rev ?? proxyObj?.appliedRev ?? proxyObj?.applied_rev
    ),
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
    return { ...inst, proxyLabel: '', proxyEngineType: null, proxyAppliedRev: null };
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
      proxyEngineType: null,
      proxyAppliedRev: null,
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
      proxyEngineType: null,
      proxyAppliedRev: null,
      hasTransit: false
    };
  }

  const proxyLabel = name || (server && port ? `${server}:${port}` : '') || proxyUrl;
  const engineTypeVal = parseOptionalNumber(
    data.engineType ?? data.engine_type ?? activeObj?.engineType ?? activeObj?.engine_type
  );
  const appliedRevVal = parseOptionalNumber(
    data.appliedRev ?? data.applied_rev ?? activeObj?.appliedRev ?? activeObj?.applied_rev
  );

  return {
    ...inst,
    proxyLabel,
    proxyHealthy,
    proxyServer: server,
    proxyPort: port,
    proxyType,
    proxyRaw: src,
    proxyEngineType: engineTypeVal,
    proxyAppliedRev: appliedRevVal,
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

const K30_NULLISH_STRINGS = new Set(['null', 'undefined', 'none', '~']);

/**
 * 校验 K30 sni/servername：合法返回 undefined，异常返回错误说明。
 * 拒绝空值、占位串（null/undefined/None）、空白/控制字符、localhost 及 *.localhost、
 * 通配符、首尾点、URL 片段、IP 字面量；非法值由调用方直接省略，避免下发异常 SNI。
 */
export function validateK30Sni(raw: unknown): string | undefined {
  if (typeof raw !== 'string') return 'SNI 必须是字符串';
  const trimmed = raw.trim();
  if (!trimmed) return 'SNI 为空';
  const lower = trimmed.toLowerCase();
  if (K30_NULLISH_STRINGS.has(lower)) return 'SNI 为占位空值';
  if (/[\s\u0000-\u001f\u007f]/.test(trimmed)) return 'SNI 包含空白或控制字符';
  if (lower === 'localhost' || lower.endsWith('.localhost')) return 'SNI 不能指向 localhost';
  if (lower.startsWith('*.')) return 'SNI 不能使用通配符';
  if (lower.startsWith('.') || lower.endsWith('.')) return 'SNI 不能以点开头或结尾';
  if (lower.includes('://') || lower.includes('/')) return 'SNI 不能包含路径或协议';
  if (/^\d{1,3}(?:\.\d{1,3}){3}$/.test(trimmed) || trimmed.includes(':')) {
    return 'SNI 不能是 IP 地址';
  }
  return undefined;
}

function stripInvalidK30SniFields(extra: Record<string, unknown>): Record<string, unknown> {
  for (const key of ['sni', 'servername']) {
    if (!(key in extra)) continue;
    const value = extra[key];
    if (typeof value === 'string' && validateK30Sni(value) === undefined) {
      extra[key] = value.trim();
    } else {
      delete extra[key];
    }
  }
  return extra;
}

function parseK30UdpFlag(value: unknown): boolean | undefined {
  if (typeof value === 'boolean') return value;
  if (typeof value === 'number') {
    if (value === 1) return true;
    if (value === 0) return false;
    return undefined;
  }
  if (typeof value === 'string') {
    const lower = value.trim().toLowerCase();
    if (lower === 'true' || lower === '1') return true;
    if (lower === 'false' || lower === '0') return false;
  }
  return undefined;
}

export interface K30XiyaTransitSource {
  label: string;
  protocol: string;
  host: string;
  port: number;
  username?: string;
  password?: string;
}

export type K30TransitInput =
  | K30ProxyTransit
  | K30XiyaTransitSource
  | K30VpnNode
  | { name: string; protocol: string; uri?: string; server?: string; port?: number; rawConfig?: Record<string, unknown> | null };

function isPrebuiltTransit(value: unknown): value is K30ProxyTransit {
  if (!value || typeof value !== 'object') return false;
  const v = value as Record<string, unknown>;
  return (
    typeof v.type === 'string' &&
    typeof v.server === 'string' &&
    typeof v.port === 'number' &&
    !('protocol' in v)
  );
}

function isXiyaTransitSource(value: unknown): value is K30XiyaTransitSource {
  if (!value || typeof value !== 'object') return false;
  return 'label' in value && 'host' in value && 'protocol' in value;
}

function buildSocksHttpAuthExtra(
  proxyType: string,
  username?: string | null,
  password?: string | null
): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  const user = (username || '').trim();
  if (proxyType === 'socks5' || proxyType === 'http') {
    if (user) {
      out.username = user;
      out.account = user;
      if (password) out.password = password;
    } else {
      out.account = '';
    }
    return out;
  }
  if (user) out.username = user;
  if (password) out.password = password;
  return out;
}

export function buildTransit(node?: K30TransitInput | null): K30ProxyTransit | undefined {
  if (!node) return undefined;
  if (isPrebuiltTransit(node)) {
    const extra = node.extra ? sanitizeK30Extra(node.extra) : undefined;
    return {
      ...node,
      ...(extra && Object.keys(extra).length > 0 ? { extra } : { extra: undefined })
    };
  }
  if (!isXiyaTransitSource(node)) {
    const request = buildK30ProxyRequestFromVpnNode(
      { ...node, uri: node.uri ?? '' },
      null
    );
    if (!request.proxyType || !request.server || !request.port) return undefined;
    return {
      name: node.name,
      type: request.proxyType,
      server: request.server,
      port: request.port,
      ...(request.extra && Object.keys(request.extra).length > 0 ? { extra: request.extra } : {})
    };
  }
  const proxyType = normalizeProxyType(node.protocol);
  const extra = sanitizeK30Extra(
    buildSocksHttpAuthExtra(proxyType, node.username, node.password)
  );
  if ((proxyType === 'socks5' || proxyType === 'http') && !(node.username || '').trim()) {
    extra.account = '';
  }
  return {
    name: node.label,
    type: proxyType,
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

  const sni = (q.get('sni') || q.get('peer') || q.get('servername') || '').trim();
  const insecure = (q.get('insecure') || q.get('allowInsecure') || '').trim().toLowerCase();
  const alpn = q.get('alpn');
  const fp = (q.get('fp') || '').trim();
  const sniOk = sni.length > 0 && validateK30Sni(sni) === undefined;
  const insecureOk = insecure === '1' || insecure === 'true';
  const parseAlpnList = (raw: string | null): string[] =>
    (raw || '')
      .split(',')
      .map((item) => item.trim())
      .filter((item) => item.length > 0);

  if (proxyType === 'socks5' || proxyType === 'http') {
    const cleaned: Record<string, unknown> = {};
    const cleanUser = user.trim();
    if (cleanUser) {
      cleaned.username = cleanUser;
      cleaned.account = cleanUser;
      if (pass) cleaned.password = pass;
    } else {
      cleaned.account = '';
    }
    if (scheme === 'https') cleaned.tls = true;
    return {
      name: fallbackName,
      proxyType,
      server,
      port,
      extra: cleaned
    };
  }

  if (proxyType === 'anytls' || proxyType === 'hysteria2' || proxyType === 'trojan') {
    const secret = pass ? `${user}:${pass}` : user;
    if (secret) extra.password = secret;
    if (sniOk) extra.sni = sni;
    if (insecureOk) extra['skip-cert-verify'] = true;
    if (alpn) {
      const alpnList = parseAlpnList(alpn);
      if (alpnList.length > 0) extra.alpn = alpnList;
    }
    if (fp) extra['client-fingerprint'] = fp;
    if (proxyType === 'hysteria2') {
      const obfs = q.get('obfs');
      const obfsPwd = q.get('obfs-password');
      if (obfs) extra.obfs = obfs;
      if (obfsPwd) extra['obfs-password'] = obfsPwd;
    }
    const cleaned = stripInvalidK30SniFields(sanitizeK30Extra(extra));
    return {
      name: fallbackName,
      proxyType,
      server,
      port,
      ...(Object.keys(cleaned).length > 0 ? { extra: cleaned } : {})
    };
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
    if (sniOk) extra.servername = sni;
    if (flow) extra.flow = flow;
    if (insecureOk) extra['skip-cert-verify'] = true;
    if (alpn) {
      const alpnList = parseAlpnList(alpn);
      if (alpnList.length > 0) extra.alpn = alpnList;
    }
    if (fp) extra['client-fingerprint'] = fp;
    if (pbk) {
      extra['reality-opts'] = { 'public-key': pbk, ...(sid ? { 'short-id': sid } : {}) };
    }
    const grpcService = q.get('serviceName') || q.get('grpc-service-name');
    if (net === 'grpc' && grpcService) {
      extra['grpc-opts'] = { 'grpc-service-name': grpcService };
    }
    if (net === 'ws' && (path || host)) {
      extra['ws-opts'] = {
        ...(path ? { path } : {}),
        ...(host ? { headers: { Host: host } } : {})
      };
    }
    const cleaned = stripInvalidK30SniFields(sanitizeK30Extra(extra));
    return {
      name: fallbackName,
      proxyType,
      server,
      port,
      ...(Object.keys(cleaned).length > 0 ? { extra: cleaned } : {})
    };
  }

  return null;
}

/** 从 VPN 节点构造 K30 cbs_proxy_set 请求（优先结构化字段；协议可用性以 vpnParser.k30ProtocolWarning 为准）。 */
export function buildK30ProxyRequestFromVpnNode(
  node: {
    name: string;
    protocol: string;
    uri: string;
    server?: string;
    port?: number;
    rawConfig?: Record<string, unknown> | null;
  },
  transit?: K30TransitInput | null,
  bypassIpList?: string[]
): K30ProxyRequest {
  const rc = node.rawConfig && typeof node.rawConfig === 'object' ? node.rawConfig : null;
  let req: K30ProxyRequest | null = null;

  if (rc && (rc.server || node.server) && Number(rc.port ?? node.port ?? 0) > 0) {
    const proxyType = normalizeK30ProxyType(String(rc.type ?? node.protocol ?? ''));
    const server = String(rc.server ?? node.server ?? '').trim();
    const port = Number(rc.port ?? node.port ?? 0);
    const rawExtra = normalizeK30VpnNodeExtra(rc);
    for (const k of ['name', 'type', 'server', 'port', 'udp']) delete rawExtra[k];
    const extra = stripInvalidK30SniFields(sanitizeK30Extra(rawExtra));
    if (proxyType === 'socks5' || proxyType === 'http') {
      const user = typeof extra.username === 'string' ? extra.username.trim() : '';
      if (user) {
        extra.username = user;
        extra.account = user;
      } else {
        delete extra.username;
        delete extra.password;
        extra.account = '';
      }
    }
    const udp = parseK30UdpFlag(rc.udp);
    req = {
      name: node.name,
      proxyType,
      server,
      port,
      ...(Object.keys(extra).length > 0 ? { extra } : {}),
      ...(udp !== undefined ? { udp } : {})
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
  transit?: K30TransitInput | null,
  bypassIpList?: string[]
): K30ProxyRequest {
  const proxyType = normalizeProxyType(proxy.protocol);
  const req: K30ProxyRequest = {
    name: proxy.label,
    proxyType,
    server: proxy.host,
    port: proxy.port
  };
  const extra = sanitizeK30Extra(
    buildSocksHttpAuthExtra(proxyType, proxy.username, proxy.password)
  );
  if ((proxyType === 'socks5' || proxyType === 'http') && !(proxy.username || '').trim()) {
    extra.account = '';
  }
  if (Object.keys(extra).length > 0) req.extra = extra;
  const transitReq = buildTransit(transit);
  if (transitReq) req.transit = transitReq;
  if (bypassIpList && bypassIpList.length > 0) {
    req.bypassIpList = bypassIpList.filter(Boolean);
  }
  return req;
}

function pickLooseBoolean(value: unknown): boolean | null {
  if (typeof value === 'boolean') return value;
  if (typeof value === 'number') {
    if (value === 1) return true;
    if (value === 0) return false;
  }
  if (typeof value === 'string') {
    const lower = value.trim().toLowerCase();
    if (lower === 'true' || lower === '1') return true;
    if (lower === 'false' || lower === '0') return false;
  }
  return null;
}

/** 生成拨测队列/序号表的复合 key，避免 hostId 与 dbId 拼接歧义。 */
export function probeKey(hostId: string, dbId: string): string {
  return `${hostId}\u0000${dbId}`;
}

/**
 * 拨测序号守卫：按 (hostId, dbId) 单调递增分配 token，并记录当前活动宿主机。
 * - 每次绑定/重绑/停止/显式拨测调用 next()/invalidate() 生成新 token，旧 token 立即失效；
 * - 切换宿主机时清空 token 表，即使之后切回旧宿主机，旧请求也无法重新命中；
 * - isCurrent 同时校验宿主机仍为当前活动宿主机且 token 未被更新。
 */
export class ProbeSequenceGuard {
  private activeHostId = '';
  private seqCounter = 0;
  private readonly latest = new Map<string, number>();

  setActiveHost(hostId: string): void {
    if (this.activeHostId === hostId) return;
    this.activeHostId = hostId;
    this.latest.clear();
  }

  getActiveHostId(): string {
    return this.activeHostId;
  }

  /** 推进 (hostId, dbId) 的序号并返回新 token，旧 token 立即失效。 */
  next(hostId: string, dbId: string): number {
    const seq = ++this.seqCounter;
    this.latest.set(probeKey(hostId, dbId), seq);
    return seq;
  }

  /** 仅使旧 token 失效（清空/停止代理等）。 */
  invalidate(hostId: string, dbId: string): number {
    return this.next(hostId, dbId);
  }

  isCurrent(hostId: string, dbId: string, seq: number): boolean {
    if (!hostId || !dbId || !Number.isFinite(seq)) return false;
    if (this.activeHostId !== hostId) return false;
    return this.latest.get(probeKey(hostId, dbId)) === seq;
  }
}

interface ProbeQueueEntry {
  key: string;
  token: string | number | null;
  run: () => Promise<void>;
  resolve: () => void;
  reject: (err: unknown) => void;
  promise: Promise<void>;
  cancelled: boolean;
}

export interface ProbeQueueEnqueueOptions {
  /** 相同 key+token 的重复入队是否可复用已有任务；force=true 时总是排新任务（显式点击）。 */
  force?: boolean;
  /** 任务标识（通常为拨测序号）；相同 key 下新 token 会取消尚未执行的旧排队任务。 */
  token?: string | number | null;
}

/**
 * K30 拨测有界并发队列：
 * - 最大并发数默认 2，避免批量绑定后同时向 K30 宿主机发起大量 shell/curl；
 * - 不同 key 的排队任务按 FIFO 启动，同一 key 不会同时执行两个任务；
 * - 同一 key 出现更新的 token 时取消旧排队任务，正在运行的旧任务仍会结束但由序号守卫丢弃结果；
 * - 相同 key + token 的重复入队会复用已有任务（除非 force=true）。
 */
export class BoundedProbeQueue {
  private readonly maxConcurrency: number;
  private running = 0;
  private readonly pending: ProbeQueueEntry[] = [];
  private readonly pendingByKey = new Map<string, ProbeQueueEntry>();
  private readonly runningByKey = new Map<string, ProbeQueueEntry>();

  constructor(maxConcurrency = 2) {
    this.maxConcurrency = Math.max(1, Math.floor(maxConcurrency));
  }

  get runningCount(): number {
    return this.running;
  }

  get pendingCount(): number {
    return this.pending.length;
  }

  hasPendingOrRunning(key: string): boolean {
    return this.pendingByKey.has(key) || this.runningByKey.has(key);
  }

  enqueue(
    key: string,
    run: () => Promise<void>,
    options: ProbeQueueEnqueueOptions = {}
  ): Promise<void> {
    const token = options.token ?? null;
    const force = options.force === true;
    const pendingEntry = this.pendingByKey.get(key);
    if (pendingEntry) {
      if (!force && pendingEntry.token === token) return pendingEntry.promise;
      this.cancelEntry(pendingEntry);
    }
    const runningEntry = this.runningByKey.get(key);
    if (runningEntry && !force && runningEntry.token === token) {
      return runningEntry.promise;
    }
    let resolveFn!: () => void;
    let rejectFn!: (err: unknown) => void;
    const promise = new Promise<void>((resolve, reject) => {
      resolveFn = resolve;
      rejectFn = reject;
    });
    const entry: ProbeQueueEntry = {
      key,
      token,
      run,
      resolve: resolveFn,
      reject: rejectFn,
      promise,
      cancelled: false
    };
    this.pending.push(entry);
    this.pendingByKey.set(key, entry);
    this.pump();
    return promise;
  }

  /** 取消所有尚未执行的任务（切换宿主机/卸载时调用）；正在运行的任务不中断。 */
  clearPending(): void {
    const entries = [...this.pending];
    this.pending.length = 0;
    this.pendingByKey.clear();
    for (const entry of entries) {
      if (entry.cancelled) continue;
      entry.cancelled = true;
      entry.resolve();
    }
  }

  private cancelEntry(entry: ProbeQueueEntry): void {
    if (entry.cancelled) return;
    entry.cancelled = true;
    const index = this.pending.indexOf(entry);
    if (index >= 0) this.pending.splice(index, 1);
    if (this.pendingByKey.get(entry.key) === entry) this.pendingByKey.delete(entry.key);
    entry.resolve();
  }

  private pump(): void {
    while (this.running < this.maxConcurrency) {
      const index = this.pending.findIndex((entry) => !this.runningByKey.has(entry.key));
      if (index < 0) return;
      const [entry] = this.pending.splice(index, 1);
      if (this.pendingByKey.get(entry.key) === entry) this.pendingByKey.delete(entry.key);
      if (entry.cancelled) continue;
      this.running++;
      this.runningByKey.set(entry.key, entry);
      void this.execute(entry);
    }
  }

  private async execute(entry: ProbeQueueEntry): Promise<void> {
    try {
      await entry.run();
      entry.resolve();
    } catch (err) {
      entry.reject(err);
    } finally {
      this.running--;
      if (this.runningByKey.get(entry.key) === entry) this.runningByKey.delete(entry.key);
      this.pump();
    }
  }
}

/**
 * 归一化 k30_proxy_probe_egress 返回值（期望 camelCase，兼容 snake_case 与 {code, data} 信封）。
 * 无法识别 egressOk 时返回 null，由调用方按结构化错误处理。
 */
export function normalizeProxyProbeResult(raw: unknown): K30ProxyProbeResult | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  let obj = raw as Record<string, unknown>;
  if (
    !('egressOk' in obj) &&
    !('egress_ok' in obj) &&
    obj.data &&
    typeof obj.data === 'object' &&
    !Array.isArray(obj.data)
  ) {
    obj = obj.data as Record<string, unknown>;
  }
  const egressOk = pickLooseBoolean(obj.egressOk ?? obj.egress_ok);
  if (egressOk === null) return null;
  const controlPlaneHealthy =
    pickLooseBoolean(
      obj.controlPlaneHealthy ?? obj.control_plane_healthy ?? obj.healthy
    ) === true;
  const exitRaw = obj.exitIp ?? obj.exit_ip;
  const exitIp =
    typeof exitRaw === 'string' && exitRaw.trim() ? exitRaw.trim() : null;
  const errorRaw = obj.error ?? obj.errorCode ?? obj.error_code;
  const error =
    typeof errorRaw === 'string' && errorRaw.trim()
      ? errorRaw.trim()
      : errorRaw === null || errorRaw === undefined
        ? null
        : String(errorRaw);
  const protocolRaw = obj.activeProtocol ?? obj.active_protocol;
  const protocolWarningRaw = obj.protocolWarning ?? obj.protocol_warning;
  const diagnosticRaw = obj.diagnostic;
  const exitCountry = pickString(obj, ['exitCountry', 'exit_country']) || null;
  const exitRegion = pickString(obj, ['exitRegion', 'exit_region']) || null;
  const exitCity = pickString(obj, ['exitCity', 'exit_city']) || null;
  return {
    controlPlaneHealthy,
    engineType: parseOptionalNumber(obj.engineType ?? obj.engine_type) ?? -1,
    appliedRev: parseOptionalNumber(obj.appliedRev ?? obj.applied_rev) ?? -1,
    egressOk,
    exitIp,
    latencyMs: parseOptionalNumber(obj.latencyMs ?? obj.latency_ms) ?? 0,
    error,
    curlExitCode:
      parseOptionalNumber(obj.curlExitCode ?? obj.curl_exit_code) ?? null,
    activeProtocol:
      typeof protocolRaw === 'string' && protocolRaw.trim() ? protocolRaw.trim() : null,
    protocolWarning:
      typeof protocolWarningRaw === 'string' && protocolWarningRaw.trim()
        ? protocolWarningRaw.trim()
        : null,
    diagnostic:
      typeof diagnosticRaw === 'string' && diagnosticRaw.trim()
        ? diagnosticRaw.trim()
        : null,
    exitCountry,
    exitRegion,
    exitCity
  };
}

/** 将 invoke / 结构化错误转换为出网拨测失败结果（保留错误码用于 UI 展示）。 */
export function k30ProbeResultFromError(err: unknown): K30ProxyProbeResult {
  const parsed = parseK30Error(err);
  const code =
    parsed.code !== 'UNKNOWN'
      ? parsed.code
      : parsed.apiCode !== undefined
        ? `API_${parsed.apiCode}`
        : (parsed.message || 'PROBE_FAILED').trim().slice(0, 48) || 'PROBE_FAILED';
  return {
    controlPlaneHealthy: false,
    engineType: -1,
    appliedRev: -1,
    egressOk: false,
    exitIp: null,
    latencyMs: 0,
    error: code,
    curlExitCode: null,
    activeProtocol: null,
    protocolWarning: null,
    diagnostic: null
  };
}

/**
 * 三态代理状态：
 * - 有拨测结果且 egressOk=true -> 绿：已通 · <exitIp>
 * - 无拨测结果 -> 黄：已下发(未拨测)
 * - 有拨测结果但 egressOk=false -> 红：出网不通 (<error code>)
 * firmware 上报 engineType=1 / appliedRev=0 只作为附加 warning，不再直接判红/判黄；
 * 即使 egressOk=true（绿色）仍可附带该小警告，但绿色标签优先。
 */
export function computeK30ProxyStatus(
  probe: K30ProxyProbeResult | null | undefined,
  meta?: {
    engineType?: number | null;
    appliedRev?: number | null;
    protocol?: string | null;
    proxyRaw?: Record<string, unknown> | null;
  }
): K30ProxyStatusView {
  const engineType =
    probe && probe.engineType >= 0 ? probe.engineType : (meta?.engineType ?? null);
  const appliedRev =
    probe && probe.appliedRev >= 0 ? probe.appliedRev : (meta?.appliedRev ?? null);
  const firmwareParts: string[] = [];
  if (engineType === 1) firmwareParts.push('engineType=1');
  if (appliedRev === 0) firmwareParts.push('appliedRev=0');
  const warning =
    firmwareParts.length > 0
      ? `legacy 引擎回读（${firmwareParts.join(' / ')}）`
      : null;

  if (probe && probe.egressOk === true) {
    const exitIp = typeof probe.exitIp === 'string' ? probe.exitIp.trim() : '';
    const country =
      typeof probe.exitCountry === 'string' ? probe.exitCountry.trim() : '';
    const latencyMs =
      Number.isFinite(probe.latencyMs) && probe.latencyMs > 0
        ? Math.round(probe.latencyMs)
        : null;
    const latencyText = latencyMs !== null ? ` · ${latencyMs}ms` : '';
    const labelParts = ['已通'];
    if (exitIp) labelParts.push(exitIp);
    if (country) labelParts.push(country);
    if (latencyMs !== null) labelParts.push(`${latencyMs}ms`);
    return {
      state: 'egress_ok',
      tone: 'success',
      label: labelParts.join(' · '),
      warning,
      title: `真实出网拨测通过${exitIp ? `，出口 IP ${exitIp}` : ''}${country ? `（${country}）` : ''}${latencyText}${warning ? `；${warning}（固件控制面口径，不影响出网结论）` : ''}`
    };
  }
  const configProblem = detectK30ProxyConfigProblem(
    meta?.proxyRaw,
    meta?.protocol ?? probe?.activeProtocol ?? undefined
  );
  if (configProblem) {
    return {
      state: 'egress_failed',
      tone: 'danger',
      label: configProblem.message,
      warning:
        configProblem.kind === 'unsupported_protocol'
          ? `协议 ${configProblem.protocol} 不在当前固件支持范围`
          : `缺失必要字段: ${configProblem.detail}`,
      title: `${configProblem.message}（${configProblem.kind === 'unsupported_protocol' ? configProblem.protocol : configProblem.detail}${probe?.error ? `；拨测: ${probe.error}` : ''}）`
    };
  }
  if (probe) {
    const code =
      typeof probe.error === 'string' && probe.error.trim()
        ? probe.error.trim()
        : 'EGRESS_FAILED';
    const latencyMs =
      Number.isFinite(probe.latencyMs) && probe.latencyMs > 0
        ? Math.round(probe.latencyMs)
        : null;
    return {
      state: 'egress_failed',
      tone: 'danger',
      label: `出网不通 (${code}${latencyMs !== null ? ` · ${latencyMs}ms` : ''})`,
      warning,
      title: `真实出网拨测失败：${code}${probe.diagnostic ? `（${probe.diagnostic}）` : ''}${warning ? `；${warning}` : ''}`
    };
  }
  return {
    state: 'unprobed',
    tone: 'warning',
    label: '已下发(未拨测)',
    warning,
    title: `cbs_proxy_set 已返回成功，但尚未执行真实出网拨测；cbs_proxy_get.healthy=true 不能证明外网已通${warning ? `；${warning}` : ''}`
  };
}

/** 兼容 systemInfo 直接对象 / {code,data} / 多层 data 信封，返回实际指标对象。 */
export function unwrapK30SystemInfo(raw: unknown): Record<string, unknown> | null {
  let current: unknown = raw;
  for (let depth = 0; depth < 4; depth++) {
    if (!current || typeof current !== 'object' || Array.isArray(current)) return null;
    const obj = current as Record<string, unknown>;
    const hasMetrics = [
      'swap_percent',
      'swap_total',
      'swapPercent',
      'swapTotal',
      'cpu',
      'mem_percent',
      'mem_total',
      'mmc_percent',
      'mmc_total',
      'kernel_version',
      'cbs_version'
    ].some((key) => key in obj);
    if (hasMetrics) return obj;
    const nested = obj.data;
    if (nested && typeof nested === 'object' && !Array.isArray(nested)) {
      current = nested;
      continue;
    }
    return obj;
  }
  return current && typeof current === 'object' && !Array.isArray(current)
    ? (current as Record<string, unknown>)
    : null;
}

function formatStorageCapacity(mb: number): string {
  if (mb >= 1024) return `${(mb / 1024).toFixed(1)} GB`;
  return `${Math.round(mb)} MB`;
}

function formatPercentValue(percent: number): string {
  return Number.isInteger(percent) ? String(percent) : percent.toFixed(1);
}

function readOptionalNumber(value: unknown): number | null {
  if (typeof value === 'number' && Number.isFinite(value)) return value;
  if (typeof value === 'string' && value.trim()) {
    const parsed = Number(value.trim());
    if (Number.isFinite(parsed)) return parsed;
  }
  return null;
}

/**
 * 读取 /v1/systeminfo 的 Swap / 内存水位并按压力分级：
 * - danger: mem_percent >= 90 或（mem_percent >= 85 且 swap_percent >= 95）
 * - warning: swap_percent >= 90 且 mem_percent < 85（K30 的 swap 是 zram 压缩盘，不建议盲目扩容）
 */
export function readK30SwapStatus(systemInfo: unknown): K30SwapStatus {
  const info = unwrapK30SystemInfo(systemInfo);
  const percent = parseOptionalNumber(info?.swap_percent ?? info?.swapPercent);
  const memPercent = parseOptionalNumber(info?.mem_percent ?? info?.memPercent);
  const totalMb = parseOptionalNumber(info?.swap_total ?? info?.swapTotal);
  let level: K30SwapStatus['level'] = 'none';
  let warning: string | null = null;
  if (
    memPercent !== null &&
    (memPercent >= 90 ||
      (memPercent >= 85 && percent !== null && percent >= 95))
  ) {
    level = 'danger';
    warning = `内存压力过高 (${formatPercentValue(memPercent)}%) 且 Swap 已满 · 建议立即停掉闲置云机避免卡顿或 OOM`;
  } else if (
    percent !== null &&
    percent >= 90 &&
    memPercent !== null &&
    memPercent < 85
  ) {
    level = 'warning';
    const size =
      totalMb !== null && totalMb > 0 ? ` (${formatStorageCapacity(totalMb)})` : '';
    warning = `Swap 已满${size} · 内存 ${formatPercentValue(memPercent)}%（若为 zram 且出现卡顿，建议优先停掉闲置云机；不建议盲目扩容 zram）`;
  }
  return { percent, memPercent, totalMb, level, warning };
}

/**
 * 解析主存储 / 扩展数据盘状态。
 * K30 CBS 1.1.9.3.1 的 `/v1/systeminfo` 把主盘 (/userdata) 报在 `mmc_*` 字段；
 * `/storage/status` 只有在挂载第二块独立扩展数据盘时才返回 ssd/new_ssd，
 * 仅主盘时为 trial（root=/userdata/cbs_lv）。扩展盘容量优先取 `/v1/get_hardware_cfg` 的 ssd_*。
 */
export function readK30StorageInfo(
  hardwareCfgRaw: unknown,
  storageRaw: unknown
): K30StorageInfo {
  const hardwareCfg = hardwareCfgRaw ? unwrapEnvelope(hardwareCfgRaw) : null;
  const storage = storageRaw ? unwrapEnvelope(storageRaw) : null;
  const mode =
    typeof storage?.mode === 'string' && storage.mode.trim()
      ? storage.mode.trim().toLowerCase()
      : null;
  const mounted = typeof storage?.mounted === 'boolean' ? storage.mounted : null;
  const root =
    typeof storage?.root === 'string' && storage.root.trim()
      ? storage.root.trim()
      : '/userdata/cbs_lv';
  const extraTotalMb = readOptionalNumber(hardwareCfg?.ssd_total);
  const extraUsedMb = readOptionalNumber(hardwareCfg?.ssd_use);
  const hasExtraDisk =
    (extraTotalMb !== null && extraTotalMb > 0) || mode === 'ssd';
  let notice: string | null = null;
  let tone: K30StorageInfo['tone'] = 'muted';
  if (mode === 'new_ssd') {
    const candidate = storage?.candidate as Record<string, unknown> | undefined;
    const model = typeof candidate?.model === 'string' ? candidate.model : '';
    const size = typeof candidate?.size === 'string' ? candidate.size : '';
    const descriptor = model || size ? `（${[model, size].filter(Boolean).join(' · ')}）` : '';
    notice = `检测到待挂载的额外扩展数据盘${descriptor}（CBS mode: new_ssd），请在 VMOS Edge 中确认挂载/导入后再使用。`;
    tone = 'warning';
  } else if (hasExtraDisk) {
    const usage =
      extraTotalMb !== null && extraTotalMb > 0
        ? `，总容量 ${formatStorageCapacity(extraTotalMb)}${
            extraUsedMb !== null ? `，已用 ${formatStorageCapacity(extraUsedMb)}` : ''
          }`
        : '';
    notice = `额外扩展数据盘已挂载（CBS mode: ${mode ?? 'ssd'}${usage}）。`;
    tone = 'success';
  } else if (mode === 'trial' || (mode === null && mounted === false)) {
    notice = `未挂载额外扩展数据盘（当前使用主盘 ${root}，CBS mode: ${mode ?? 'trial'}）。`;
  } else if (mode) {
    notice = `存储状态：CBS mode: ${mode}${
      mounted === false ? '（未挂载）' : mounted === true ? '（已挂载）' : ''
    }。`;
  }
  return { mode, mounted, root, extraTotalMb, extraUsedMb, notice, tone };
}
