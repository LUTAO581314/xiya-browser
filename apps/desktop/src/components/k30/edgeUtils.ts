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

export interface K30InstanceView {
  dbId: string;
  userName: string;
  status: string;
  adiName: string;
  aospVersion: string;
  networkMode: 'macvlan' | 'nat';
  ip: string;
  proxyLabel: string;
  hasTransit: boolean;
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

function pickBool(obj: Record<string, unknown>, keys: string[]): boolean {
  for (const key of keys) {
    const val = obj[key];
    if (typeof val === 'boolean') return val;
    if (val === 1 || val === '1' || val === 'true') return true;
  }
  return false;
}

/** 将 K30 不同接口返回的实例对象归一化为前端展示行。 */
export function normalizeInstanceRow(raw: Record<string, unknown>): K30InstanceView {
  const dbId = pickString(raw, ['db_id', 'dbId', 'id', 'container_id', 'name']);
  const userName = pickString(raw, ['user_name', 'userName', 'name', 'db_id']) || dbId || '未命名';
  const status = (pickString(raw, ['status', 'state', 'container_status']) || 'unknown').toLowerCase();
  const adiName = pickString(raw, ['model_name', 'model', 'adiName', 'adi_name', 'brand']) || '-';
  const aospVersion = pickString(raw, ['aosp_version', 'aospVersion', 'android_version']) || '-';
  const isMacvlan = pickBool(raw, ['is_macvlan', 'isMacvlan', 'bool_macvlan', 'boolMacvlan', 'macvlan']);
  const ip = pickString(raw, ['macvlan_ip', 'macvlanIp', 'container_ip', 'ip']) || '-';

  const proxyObj =
    raw.proxy_config && typeof raw.proxy_config === 'object'
      ? (raw.proxy_config as Record<string, unknown>)
      : raw.proxyConfig && typeof raw.proxyConfig === 'object'
        ? (raw.proxyConfig as Record<string, unknown>)
        : null;

  const proxyLabel =
    pickString(raw, ['proxy_name', 'proxyName', 'proxy_label', 'proxy_ip']) ||
    (proxyObj ? pickString(proxyObj, ['name', 'ip', 'server', 'country']) : '');

  const hasTransit = Boolean(
    pickBool(raw, ['has_transit', 'hasTransit']) || (proxyObj && proxyObj.transit)
  );

  return {
    dbId,
    userName,
    status,
    adiName,
    aospVersion,
    networkMode: isMacvlan ? 'macvlan' : 'nat',
    ip,
    proxyLabel,
    hasTransit,
    raw
  };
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
