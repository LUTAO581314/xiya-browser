import type { EgressConflict, IpCheckResult, ProxyRelayView, ProxyView } from '../../types';

export const RELAY_K30_HINT =
  'Relay 代理仅用于浏览器环境；K30 请直接绑定 VPN 节点库中的 VLESS+Reality 节点';

export function relayIsDirectMode(mode?: string | null): boolean {
  return mode !== 'chain';
}

export function relayExitModeShortLabel(mode?: string | null): string {
  return relayIsDirectMode(mode) ? 'direct' : 'chain';
}

export function relayExitModeLongLabel(mode?: string | null): string {
  return relayIsDirectMode(mode)
    ? 'Relay direct（出口由 Relay 服务端决定）'
    : '链式落地（经 Relay 连接 SOCKS5/HTTP Exit）';
}

export function relayNodeSummary(
  name?: string | null,
  server?: string | null,
  port?: number | null
): string {
  const displayName = (name || '').trim() || 'Relay';
  const host = (server || '').trim();
  if (host && typeof port === 'number' && port > 0) return `${displayName}（${host}:${port}）`;
  if (host) return `${displayName}（${host}）`;
  return displayName;
}

export function relayPrimaryDisplayName(relay: ProxyRelayView): string {
  const name = (relay.primaryName || '').trim();
  if (name) return name;
  return (relay.primaryServer || '').trim() || 'Relay';
}

export function relaySummaryTooltip(relay: ProxyRelayView): string {
  const lines = [
    `主 Relay：${relayNodeSummary(relay.primaryName, relay.primaryServer, relay.primaryPort)}`,
    `出口模式：${relayExitModeLongLabel(relay.exitMode)}`
  ];
  if (relay.backupName || relay.backupServer || relay.hasBackupUri) {
    lines.push(
      `备用 Relay：${relayNodeSummary(relay.backupName, relay.backupServer, relay.backupPort)}${
        relay.hasBackupUri ? '' : '（未保存 URI）'
      }`
    );
  }
  if (!relay.hasPrimaryUri) lines.push('未检测到已保存的 Relay URI');
  return lines.join('\n');
}

export function geoConfidenceLabel(confidence?: string | null): string {
  switch (confidence) {
    case 'full':
      return '完整';
    case 'partial':
      return '部分';
    case 'conflict':
      return '冲突';
    case 'unknown':
      return '未知';
    default:
      return '未提供';
  }
}

export function formatConflictMessages(conflicts?: EgressConflict[] | null): string {
  if (!Array.isArray(conflicts) || conflicts.length === 0) return '';
  return conflicts.map((conflict) => conflict.message || conflict.kind || '出口冲突').join('；');
}

export function formatConflictTooltip(conflict: EgressConflict): string {
  const lines: string[] = [conflict.message || conflict.kind || '出口冲突'];
  if (Array.isArray(conflict.endpoints) && conflict.endpoints.length > 0) {
    lines.push(`端点：${conflict.endpoints.join('、')}`);
  }
  if (conflict.exitIp) lines.push(`出口 IP：${conflict.exitIp}`);
  return lines.join('\n');
}

export function isIpCheckResult(value: unknown): value is IpCheckResult {
  return Boolean(value) && typeof value === 'object' && typeof (value as { ok?: unknown }).ok === 'boolean';
}

export type ProxyTestNotice = { message: string; tone: 'info' | 'error' };

export function buildSingleProxyTestNotice(
  result: IpCheckResult,
  proxy?: Pick<ProxyView, 'label' | 'relay'> | null
): ProxyTestNotice | null {
  if (!result.ok) return null;
  const conflicts = Array.isArray(result.conflicts) ? result.conflicts : [];
  const viaRelay = Boolean(result.viaRelay);
  const partial = result.geoConfidence === 'partial';
  if (!viaRelay && !partial && conflicts.length === 0) return null;
  const relayName = (result.relayName || proxy?.relay?.primaryName || '').trim();
  const geo = result.country
    ? ` (${result.country}${result.timezone ? ` · ${result.timezone}` : ''})`
    : '';
  const parts = [`代理正常：${result.exitIp || '—'}${geo} · ${result.latencyMs}ms`];
  if (viaRelay) parts.push(`经 Relay${relayName ? `「${relayName}」` : ''}`);
  if (partial) {
    parts.push(
      `地理置信度有限${
        typeof result.sourcesCount === 'number' && result.sourcesCount > 0
          ? `（${result.sourcesCount} 个来源）`
          : ''
      }`
    );
  }
  if (conflicts.length > 0) {
    parts.push(`⚠ 出口冲突：${formatConflictMessages(conflicts) || `${conflicts.length} 项`}`);
  }
  return { message: parts.join(' · '), tone: conflicts.length > 0 ? 'error' : 'info' };
}

export function buildBatchProxyTestNotice(
  proxies: Array<Pick<ProxyView, 'label' | 'relay' | 'lastCheck'>>
): ProxyTestNotice | null {
  const okProxies = proxies.filter((proxy) => proxy.lastCheck?.ok);
  const relayOk = okProxies.filter((proxy) => proxy.lastCheck?.viaRelay);
  const partialOk = okProxies.filter((proxy) => proxy.lastCheck?.geoConfidence === 'partial');
  const conflictLines: string[] = [];
  for (const proxy of proxies) {
    const conflicts =
      proxy.lastCheck && Array.isArray(proxy.lastCheck.conflicts) ? proxy.lastCheck.conflicts : [];
    if (conflicts.length > 0) {
      conflictLines.push(
        `${proxy.label}：${formatConflictMessages(conflicts) || `${conflicts.length} 项`}`
      );
    }
  }
  if (relayOk.length === 0 && partialOk.length === 0 && conflictLines.length === 0) return null;
  const parts = [
    `测活完成，${okProxies.length} 条可用，${proxies.length - okProxies.length} 条未通过`
  ];
  if (relayOk.length > 0) {
    const names = Array.from(
      new Set(
        relayOk.map(
          (proxy) => (proxy.lastCheck?.relayName || proxy.relay?.primaryName || 'Relay').trim() || 'Relay'
        )
      )
    );
    parts.push(`${relayOk.length} 条经 Relay${names.length > 0 ? `（${names.join('、')}）` : ''}`);
  }
  if (partialOk.length > 0) parts.push(`${partialOk.length} 条地理置信度有限`);
  if (conflictLines.length > 0) parts.push(`⚠ 出口冲突：${conflictLines.join('；')}`);
  return { message: parts.join(' · '), tone: conflictLines.length > 0 ? 'error' : 'info' };
}
