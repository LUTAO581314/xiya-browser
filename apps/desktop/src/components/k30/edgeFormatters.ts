// K30 边缘实机 UI 展示格式化纯函数

import type { K30InstanceView } from './edgeProxyState';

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

/** 统一 K30 代理标签分隔符：`节点名 · exitIp · 延迟 · 状态`。 */
export const K30_PROXY_TAG_SEPARATOR = ' · ';

export interface K30ProxyTagInput {
  /** 节点名 / 代理显示名；为空时回退为「未绑定」。 */
  proxyLabel?: string | null;
  /** computeK30ProxyStatus 的结构化结果。 */
  status?: {
    state?: 'egress_ok' | 'unprobed' | 'egress_failed' | string | null;
    label?: string | null;
  } | null;
  /** 最近一次真实出网拨测结果；缺失字段用 `-` 占位。 */
  probe?: {
    egressOk?: boolean | null;
    exitIp?: string | null;
    latencyMs?: number | null;
  } | null;
  /** 配置异常（协议不支持 / 缺失字段）保留文案，优先于通用「出网不通」。 */
  fallbackLabel?: string | null;
}

/**
 * 生成统一的 K30 代理标签：`节点名 · exitIp · 延迟 · 状态`。
 * - 已通：`<label> · <exitIp 或 -> · <latencyMs>ms · 已通`（latencyMs 缺失或 <=0 时显示 `-`）
 * - 未拨测：`<label> · - · - · 未拨测`
 * - 失败：`<label> · - · - · 出网不通`（提供 fallbackLabel 时保留该文案）
 * - 节点名为空回退为「未绑定」；未知/空状态按未拨测展示
 */
export function formatK30ProxyTag(input: K30ProxyTagInput = {}): string {
  const label = (input.proxyLabel ?? '').trim() || '未绑定';
  const probe = input.probe ?? null;
  const fallbackLabel = (input.fallbackLabel ?? '').trim();
  const state = input.status?.state ?? null;
  const succeeded = state === 'egress_ok' || probe?.egressOk === true;
  if (succeeded) {
    const exitIp = (probe?.exitIp ?? '').trim() || '-';
    const latencyMs =
      typeof probe?.latencyMs === 'number' &&
      Number.isFinite(probe.latencyMs) &&
      probe.latencyMs > 0
        ? `${Math.round(probe.latencyMs)}ms`
        : '-';
    return [label, exitIp, latencyMs, '已通'].join(K30_PROXY_TAG_SEPARATOR);
  }
  if (state === 'egress_failed' || probe?.egressOk === false) {
    return [label, '-', '-', fallbackLabel || '出网不通'].join(K30_PROXY_TAG_SEPARATOR);
  }
  if (fallbackLabel) {
    return [label, '-', '-', fallbackLabel].join(K30_PROXY_TAG_SEPARATOR);
  }
  return [label, '-', '-', '未拨测'].join(K30_PROXY_TAG_SEPARATOR);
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
