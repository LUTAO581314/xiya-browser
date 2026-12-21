// K30 边缘实机 UI 类型定义与纯函数工具

import type { K30VpnNode } from '../../utils/vpnUriParser';
import type { EgressConflict, GeoWarning } from '../../types';
import { readK30ExitGeo } from './edgeHostMetrics';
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
  | 'STORAGE'
  | 'TEAM_RELAY_UPGRADE_REQUIRED'
  | 'REMOTE_ROLE_FORBIDDEN'
  | 'REMOTE_ADMIN_REQUIRED'
  | 'EDGE_RELAY_UNSUPPORTED'
  | 'EDGE_LOCK_CONFLICT';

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
  shareViaRelay?: boolean;
  mode?: 'direct' | 'team_relay' | string;
  ownerUsername?: string;
  supportsOrderedStream?: boolean;
  relayHostId?: string;
  edgeHostId?: string;
}

export interface TeamRelayHostsResult {
  loggedIn: boolean;
  hosts: K30HostConfig[];
  upgradeRequired: boolean;
  serverVersion?: string | null;
  requiredVersion: string;
  message?: string | null;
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

export interface K30ProbeControlPlane {
  healthy?: boolean;
  engineType?: number | null;
  appliedRev?: number | null;
  hasActiveProxy?: boolean | null;
}

export interface K30ProxyProbeResult {
  controlPlaneHealthy: boolean;
  engineType: number;
  appliedRev: number;
  egressOk: boolean;
  exitIp?: string | null;
  egressIp?: string | null;
  latencyMs: number;
  error?: string | null;
  errorCode?: string | null;
  status?: string | null;
  curlExitCode?: number | null;
  activeProtocol?: string | null;
  protocolWarning?: string | null;
  diagnostic?: string | null;
  exitCountry?: string | null;
  exitRegion?: string | null;
  exitCity?: string | null;
  controlPlane?: K30ProbeControlPlane | null;
  checkedAt?: number | null;
  persisted?: boolean;
  conflicts?: EgressConflict[];
  egressConflicts?: EgressConflict[];
  warnings?: EgressConflict[];
  hostKey?: string;
  dbId?: string;
  bindingFingerprint?: string;
}

export type K30ProxyStatusState = 'egress_ok' | 'unprobed' | 'egress_failed';

export interface K30ProxyStatusView {
  state: K30ProxyStatusState;
  tone: 'success' | 'warning' | 'danger';
  label: string;
  warning: string | null;
  title: string;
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
  relayMode?: boolean;
  readOnly?: boolean;
  readOnlyReason?: string | null;
  lockHolder?: string | null;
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
  latestProbe?: K30ProxyProbeResult | null;
  egressConflicts?: EgressConflict[];
  country?: string;
  locale?: string;
  timezone?: string;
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
  'STORAGE',
  'TEAM_RELAY_UPGRADE_REQUIRED',
  'REMOTE_ROLE_FORBIDDEN',
  'REMOTE_ADMIN_REQUIRED',
  'EDGE_RELAY_UNSUPPORTED',
  'EDGE_LOCK_CONFLICT'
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

function sanitizeEgressConflict(raw: unknown): EgressConflict | null {
  const obj = asRecord(raw);
  if (!obj) return null;
  const kind = pickString(obj, ['kind']);
  const message = pickString(obj, ['message']);
  if (!kind && !message) return null;
  const severity = pickString(obj, ['severity']) || 'warning';
  const endpoints: string[] = [];
  if (Array.isArray(obj.endpoints)) {
    for (const item of obj.endpoints) {
      if (typeof item !== 'string') continue;
      const trimmed = item.trim();
      if (trimmed && !endpoints.includes(trimmed)) endpoints.push(trimmed);
    }
  }
  const exitIpRaw = obj.exitIp ?? obj.exit_ip;
  const exitIp = typeof exitIpRaw === 'string' && exitIpRaw.trim() ? exitIpRaw.trim() : null;
  const proxyIdRaw = obj.proxyId ?? obj.proxy_id;
  const proxyId = typeof proxyIdRaw === 'string' && proxyIdRaw.trim() ? proxyIdRaw.trim() : null;
  return { kind, severity, message, endpoints, exitIp, proxyId };
}

/** 清洗结构化 EgressConflict 数组（兼容 snake_case 与缺失字段）。 */
export function sanitizeEgressConflicts(raw: unknown): EgressConflict[] {
  if (!Array.isArray(raw)) return [];
  const out: EgressConflict[] = [];
  for (const item of raw) {
    const conflict = sanitizeEgressConflict(item);
    if (conflict) out.push(conflict);
  }
  return out;
}

function egressConflictKey(conflict: EgressConflict): string {
  return [
    conflict.kind,
    conflict.severity,
    conflict.exitIp ?? '',
    conflict.proxyId ?? '',
    conflict.message,
    (conflict.endpoints ?? []).join(',')
  ].join('|');
}

function dedupeEgressConflicts(list: EgressConflict[]): EgressConflict[] {
  const seen = new Set<string>();
  const out: EgressConflict[] = [];
  for (const conflict of list) {
    const key = egressConflictKey(conflict);
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(conflict);
  }
  return out;
}

/**
 * 从绑定 / 拨测 / 代理查询响应中提取冲突列表（兼容顶层与 {code,data} 信封、
 * conflicts / egressConflicts / warnings 多种字段名），并去重。
 */
export function extractEgressConflicts(raw: unknown): EgressConflict[] {
  const obj = asRecord(raw);
  if (!obj) return [];
  const data = asRecord(obj.data);
  const sources: unknown[] = [
    obj.conflicts,
    obj.egressConflicts,
    obj.egress_conflicts,
    obj.warnings,
    data?.conflicts,
    data?.egressConflicts,
    data?.egress_conflicts,
    data?.warnings
  ];
  const merged: EgressConflict[] = [];
  for (const source of sources) merged.push(...sanitizeEgressConflicts(source));
  return dedupeEgressConflicts(merged);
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
  const latestProbe = normalizeProxyProbeResult(raw.latestProbe);
  const egressConflicts = extractEgressConflicts({
    egressConflicts: raw.egressConflicts ?? raw.egress_conflicts,
    conflicts: latestProbe?.conflicts
  });
  const country =
    pickString(raw, ['country', 'countryCode', 'country_code', 'Country']) || undefined;
  const locale =
    pickString(raw, ['locale', 'Locale', 'language', 'lang']) || undefined;
  const timezone =
    pickString(raw, ['timezone', 'timeZone', 'time_zone', 'tz', 'Timezone']) || undefined;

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
    latestProbe,
    egressConflicts,
    country,
    locale,
    timezone,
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

/**
 * 归一化 k30_proxy_probe_egress 返回值（期望 camelCase，兼容 snake_case 与 {code, data} 信封）。
 * 无法识别 egressOk 时返回 null，由调用方按结构化错误处理。
 */
export function normalizeProxyProbeResult(raw: unknown): K30ProxyProbeResult | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const outerObj = raw as Record<string, unknown>;
  let obj = outerObj;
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
  const controlPlaneRaw = asRecord(obj.controlPlane ?? obj.control_plane);
  const controlPlaneHealthy =
    pickLooseBoolean(
      obj.controlPlaneHealthy ??
        obj.control_plane_healthy ??
        controlPlaneRaw?.healthy ??
        obj.healthy
    ) === true;
  const exitRaw = obj.exitIp ?? obj.exit_ip ?? obj.egressIp ?? obj.egress_ip;
  const exitIp =
    typeof exitRaw === 'string' && exitRaw.trim() ? exitRaw.trim() : null;
  const egressIpRaw = obj.egressIp ?? obj.egress_ip ?? exitRaw;
  const egressIp =
    typeof egressIpRaw === 'string' && egressIpRaw.trim() ? egressIpRaw.trim() : null;
  const errorCodeRaw = obj.errorCode ?? obj.error_code;
  const errorCode =
    typeof errorCodeRaw === 'string' && errorCodeRaw.trim()
      ? errorCodeRaw.trim()
      : typeof errorCodeRaw === 'number' && Number.isFinite(errorCodeRaw)
        ? String(errorCodeRaw)
        : null;
  const errorRaw = obj.error ?? errorCodeRaw;
  const error =
    typeof errorRaw === 'string' && errorRaw.trim()
      ? errorRaw.trim()
      : errorRaw === null || errorRaw === undefined
        ? null
        : String(errorRaw);
  const statusRaw = obj.status;
  const status = typeof statusRaw === 'string' && statusRaw.trim() ? statusRaw.trim() : null;
  const protocolRaw = obj.activeProtocol ?? obj.active_protocol;
  const protocolWarningRaw = obj.protocolWarning ?? obj.protocol_warning;
  const diagnosticRaw = obj.diagnostic;
  const exitGeo = readK30ExitGeo(obj);
  const checkedAt = parseOptionalNumber(obj.checkedAt ?? obj.checked_at);
  const persistedRaw = pickLooseBoolean(obj.persisted);
  const persisted = persistedRaw === null ? undefined : persistedRaw;
  const collectConflicts = (keys: string[]): EgressConflict[] => {
    const merged: EgressConflict[] = [];
    const sources = outerObj === obj ? [obj] : [obj, outerObj];
    for (const source of sources) {
      for (const key of keys) merged.push(...sanitizeEgressConflicts(source[key]));
    }
    return dedupeEgressConflicts(merged);
  };
  const conflicts = collectConflicts([
    'conflicts',
    'egressConflicts',
    'egress_conflicts',
    'warnings'
  ]);
  const egressConflicts = collectConflicts([
    'egressConflicts',
    'egress_conflicts',
    'conflicts',
    'warnings'
  ]);
  const warnings = collectConflicts(['warnings']);
  const controlPlane: K30ProbeControlPlane | null = controlPlaneRaw
    ? {
        healthy: pickLooseBoolean(controlPlaneRaw.healthy) === true,
        engineType: parseOptionalNumber(
          controlPlaneRaw.engineType ?? controlPlaneRaw.engine_type
        ),
        appliedRev: parseOptionalNumber(
          controlPlaneRaw.appliedRev ?? controlPlaneRaw.applied_rev
        ),
        hasActiveProxy:
          pickLooseBoolean(
            controlPlaneRaw.hasActiveProxy ?? controlPlaneRaw.has_active_proxy
          )
      }
    : null;
  return {
    controlPlaneHealthy,
    engineType: parseOptionalNumber(obj.engineType ?? obj.engine_type) ?? -1,
    appliedRev: parseOptionalNumber(obj.appliedRev ?? obj.applied_rev) ?? -1,
    egressOk,
    exitIp,
    egressIp,
    latencyMs: parseOptionalNumber(obj.latencyMs ?? obj.latency_ms) ?? 0,
    error,
    errorCode,
    status,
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
    exitCountry: exitGeo.exitCountry,
    exitRegion: exitGeo.exitRegion,
    exitCity: exitGeo.exitCity,
    controlPlane,
    checkedAt,
    ...(persisted !== undefined ? { persisted } : {}),
    conflicts,
    egressConflicts,
    warnings,
    ...(typeof obj.hostKey === 'string' ? { hostKey: obj.hostKey } : {}),
    ...(typeof obj.dbId === 'string' ? { dbId: obj.dbId } : {}),
    ...(typeof obj.bindingFingerprint === 'string'
      ? { bindingFingerprint: obj.bindingFingerprint }
      : {})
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

/** 从拨测结果中提取去重后的结构化冲突（conflicts / egressConflicts / warnings）。 */
export function conflictsFromProbe(
  probe: K30ProxyProbeResult | null | undefined
): EgressConflict[] {
  if (!probe) return [];
  const merged: EgressConflict[] = [];
  for (const list of [probe.conflicts, probe.egressConflicts, probe.warnings]) {
    merged.push(...sanitizeEgressConflicts(list));
  }
  return dedupeEgressConflicts(merged);
}

/** 从实例行（含持久化 latestProbe）中提取去重后的结构化冲突。 */
export function conflictsFromInstance(
  inst: K30InstanceView | null | undefined
): EgressConflict[] {
  if (!inst) return [];
  return dedupeEgressConflicts([
    ...sanitizeEgressConflicts(inst.egressConflicts),
    ...conflictsFromProbe(inst.latestProbe)
  ]);
}

export interface K30GeoInstanceInfo {
  country?: string | null;
  locale?: string | null;
  timezone?: string | null;
}

interface K30GeoExpectation {
  /** 精确匹配的 IANA 时区名。 */
  timezones?: string[];
  /** 多时区国家使用的前缀（例如 US 的 America/）。 */
  timezonePrefixes?: string[];
  /** 期望的语言主标签（ISO 639-1 小写）。 */
  locales: string[];
  timezoneHint: string;
  localeHint: string;
}

const K30_GEO_EXPECTATIONS: Record<string, K30GeoExpectation> = {
  VN: {
    timezones: ['Asia/Ho_Chi_Minh'],
    locales: ['vi'],
    timezoneHint: 'Asia/Ho_Chi_Minh',
    localeHint: 'vi'
  },
  HK: {
    timezones: ['Asia/Hong_Kong'],
    locales: ['zh'],
    timezoneHint: 'Asia/Hong_Kong',
    localeHint: 'zh'
  },
  TH: {
    timezones: ['Asia/Bangkok'],
    locales: ['th'],
    timezoneHint: 'Asia/Bangkok',
    localeHint: 'th'
  },
  IN: {
    timezones: ['Asia/Kolkata'],
    locales: ['hi', 'en'],
    timezoneHint: 'Asia/Kolkata',
    localeHint: 'hi/en'
  },
  SG: {
    timezones: ['Asia/Singapore'],
    locales: ['en', 'zh'],
    timezoneHint: 'Asia/Singapore',
    localeHint: 'en/zh'
  },
  US: {
    timezonePrefixes: ['America/'],
    timezones: ['Pacific/Honolulu'],
    locales: ['en'],
    timezoneHint: 'America/*',
    localeHint: 'en'
  },
  JP: {
    timezones: ['Asia/Tokyo'],
    locales: ['ja'],
    timezoneHint: 'Asia/Tokyo',
    localeHint: 'ja'
  },
  KR: {
    timezones: ['Asia/Seoul'],
    locales: ['ko'],
    timezoneHint: 'Asia/Seoul',
    localeHint: 'ko'
  },
  GB: {
    timezones: ['Europe/London'],
    locales: ['en'],
    timezoneHint: 'Europe/London',
    localeHint: 'en'
  },
  DE: {
    timezones: ['Europe/Berlin'],
    locales: ['de'],
    timezoneHint: 'Europe/Berlin',
    localeHint: 'de'
  },
  FR: {
    timezones: ['Europe/Paris'],
    locales: ['fr'],
    timezoneHint: 'Europe/Paris',
    localeHint: 'fr'
  },
  TW: {
    timezones: ['Asia/Taipei'],
    locales: ['zh'],
    timezoneHint: 'Asia/Taipei',
    localeHint: 'zh'
  },
  MY: {
    timezones: ['Asia/Kuala_Lumpur'],
    locales: ['ms', 'en', 'zh'],
    timezoneHint: 'Asia/Kuala_Lumpur',
    localeHint: 'ms/en/zh'
  },
  ID: {
    timezones: ['Asia/Jakarta'],
    locales: ['id'],
    timezoneHint: 'Asia/Jakarta',
    localeHint: 'id'
  },
  PH: {
    timezones: ['Asia/Manila'],
    locales: ['en', 'tl', 'fil'],
    timezoneHint: 'Asia/Manila',
    localeHint: 'en/tl/fil'
  },
  IT: {
    timezones: ['Europe/Rome'],
    locales: ['it'],
    timezoneHint: 'Europe/Rome',
    localeHint: 'it'
  },
  ES: {
    timezones: ['Europe/Madrid'],
    locales: ['es'],
    timezoneHint: 'Europe/Madrid',
    localeHint: 'es'
  },
  NL: {
    timezones: ['Europe/Amsterdam'],
    locales: ['nl'],
    timezoneHint: 'Europe/Amsterdam',
    localeHint: 'nl'
  },
  AE: {
    timezones: ['Asia/Dubai'],
    locales: ['ar', 'en'],
    timezoneHint: 'Asia/Dubai',
    localeHint: 'ar/en'
  },
  TR: {
    timezones: ['Europe/Istanbul'],
    locales: ['tr'],
    timezoneHint: 'Europe/Istanbul',
    localeHint: 'tr'
  },
  BR: {
    timezonePrefixes: ['America/'],
    locales: ['pt'],
    timezoneHint: 'America/*',
    localeHint: 'pt'
  },
  CA: {
    timezonePrefixes: ['America/'],
    locales: ['en', 'fr'],
    timezoneHint: 'America/*',
    localeHint: 'en/fr'
  },
  AU: {
    timezonePrefixes: ['Australia/'],
    locales: ['en'],
    timezoneHint: 'Australia/*',
    localeHint: 'en'
  },
  RU: {
    timezones: [
      'Europe/Moscow',
      'Europe/Kaliningrad',
      'Europe/Samara',
      'Asia/Yekaterinburg',
      'Asia/Omsk',
      'Asia/Novosibirsk',
      'Asia/Krasnoyarsk',
      'Asia/Irkutsk',
      'Asia/Yakutsk',
      'Asia/Vladivostok',
      'Asia/Magadan',
      'Asia/Sakhalin',
      'Asia/Kamchatka',
      'Asia/Anadyr'
    ],
    locales: ['ru'],
    timezoneHint: 'Europe/Moscow / Asia/*',
    localeHint: 'ru'
  }
};

function normalizeGeoCountryCode(raw: string | null | undefined): string {
  const code = (raw || '').trim().toUpperCase();
  if (code === 'UK') return 'GB';
  return code;
}

function timezoneMatchesExpectation(timezone: string, expectation: K30GeoExpectation): boolean {
  const tz = timezone.trim().toLowerCase();
  if (expectation.timezones?.some((item) => item.toLowerCase() === tz)) return true;
  if (expectation.timezonePrefixes?.some((prefix) => tz.startsWith(prefix.toLowerCase()))) {
    return true;
  }
  return false;
}

/**
 * 云端出口归属国家与云机配置（country / timezone / locale）的一致性提醒。
 * 仅在真实出网拨测通过且探针带 exitCountry 时检查；只产生提示，不自动修改云机配置。
 */
export function computeK30GeoWarnings(
  probe: K30ProxyProbeResult | null | undefined,
  instance: K30GeoInstanceInfo | null | undefined
): GeoWarning[] {
  const warnings: GeoWarning[] = [];
  if (!probe || probe.egressOk !== true || !instance) return warnings;
  const exitCountry = normalizeGeoCountryCode(probe.exitCountry);
  if (!/^[A-Z]{2}$/.test(exitCountry)) return warnings;

  const instCountry = normalizeGeoCountryCode(instance.country);
  if (/^[A-Z]{2}$/.test(instCountry) && instCountry !== exitCountry) {
    warnings.push({
      code: 'GEO_COUNTRY_MISMATCH',
      message: `出口国家 ${exitCountry} 与云机配置国家 ${instCountry} 不一致，请手动确认并对齐云机地区或更换出口节点（不会自动修改）`
    });
  }

  const expectation = K30_GEO_EXPECTATIONS[exitCountry];
  if (!expectation) return warnings;

  const timezone = typeof instance.timezone === 'string' ? instance.timezone.trim() : '';
  if (timezone && !timezoneMatchesExpectation(timezone, expectation)) {
    warnings.push({
      code: 'GEO_TIMEZONE_MISMATCH',
      message: `出口国家 ${exitCountry} 与云机时区 ${timezone} 不一致（建议 ${expectation.timezoneHint}），请手动确认并对齐时区（不会自动修改）`
    });
  }

  const locale = typeof instance.locale === 'string' ? instance.locale.trim() : '';
  const primaryLocale = locale.split(/[-_]/)[0]?.trim().toLowerCase() ?? '';
  if (primaryLocale && !expectation.locales.includes(primaryLocale)) {
    warnings.push({
      code: 'GEO_LOCALE_MISMATCH',
      message: `出口国家 ${exitCountry} 与云机语言 ${locale} 不一致（建议 ${expectation.locales.join('/')}），请手动确认并对齐语言（不会自动修改）`
    });
  }
  return warnings;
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
