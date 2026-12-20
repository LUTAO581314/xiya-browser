// K30 边缘实机 UI 状态纯函数（与 React 解耦，便于独立单测）

import type { K30HostConfig, K30InstanceView, TeamRelayHostsResult } from './edgeUtils';

export interface EdgeLoadHostsOptions {
  /** 后台静默刷新：不切换初始加载态，避免空状态卡片与主列表之间闪烁 */
  silent?: boolean;
}

/** 合并本机直连宿主机与团队中继共享宿主机（本机缺省 mode 归一为 direct）。 */
export function mergeEdgeHostList(
  localHosts: readonly K30HostConfig[],
  relayHosts: readonly K30HostConfig[]
): K30HostConfig[] {
  return [
    ...localHosts.map((host) => ({ ...host, mode: host.mode ?? 'direct' })),
    ...relayHosts
  ];
}

function hostSignatureFields(host: K30HostConfig): unknown[] {
  return [
    host.id,
    host.name,
    host.baseUrl,
    host.note ?? '',
    Boolean(host.isDefault),
    Boolean(host.shareViaRelay),
    host.mode ?? 'direct',
    host.ownerUsername ?? null,
    // 注意：undefined 与 false 语义不同（undefined 不显示“需升级”告警），不能归一为布尔
    host.supportsOrderedStream ?? null,
    host.relayHostId ?? null,
    host.edgeHostId ?? null
  ];
}

/** 生成单台宿主机配置的稳定内容签名（包含影响 UI/行为的所有字段）。 */
export function edgeHostSignature(host: K30HostConfig): string {
  return JSON.stringify(hostSignatureFields(host));
}

/** 判断两台宿主机配置在语义上是否等价。 */
export function areEdgeHostConfigsEqual(a: K30HostConfig, b: K30HostConfig): boolean {
  if (a === b) return true;
  return edgeHostSignature(a) === edgeHostSignature(b);
}

/** 判断宿主机列表内容（含顺序）是否等价，用于跳过无意义的状态替换。 */
export function areEdgeHostListsEqual(
  a: readonly K30HostConfig[],
  b: readonly K30HostConfig[]
): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (!areEdgeHostConfigsEqual(a[i], b[i])) return false;
  }
  return true;
}

/** 判断团队中继宿主机信息是否等价（含登录/升级状态与共享宿主机列表）。 */
export function areTeamRelayHostsEqual(
  a: TeamRelayHostsResult | null,
  b: TeamRelayHostsResult | null
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.loggedIn === b.loggedIn &&
    a.upgradeRequired === b.upgradeRequired &&
    (a.serverVersion ?? null) === (b.serverVersion ?? null) &&
    a.requiredVersion === b.requiredVersion &&
    (a.message ?? null) === (b.message ?? null) &&
    areEdgeHostListsEqual(a.hosts, b.hosts)
  );
}

/** 在宿主机列表变化时选择当前活动宿主机 ID（优先保留原选择，其次本机默认、本机首个、列表首个）。 */
export function selectEdgeActiveHostId(
  prevActiveHostId: string,
  hosts: readonly K30HostConfig[]
): string {
  if (prevActiveHostId && hosts.some((h) => h.id === prevActiveHostId)) {
    return prevActiveHostId;
  }
  return (
    hosts.find((h) => h.mode !== 'team_relay' && h.isDefault)?.id ??
    hosts.find((h) => h.mode !== 'team_relay')?.id ??
    hosts[0]?.id ??
    ''
  );
}

/**
 * 合并缩略图缓存：`next` 为空或所有值与 `prev` 相同、`prev` 没有新增内容时返回原对象，
 * 避免每次截屏失败都创建一个新 `{}` 触发依赖 effect 死循环。
 */
export function mergeEdgeThumbnails(
  prev: Record<string, string>,
  next: Record<string, string>
): Record<string, string> {
  const entries = Object.entries(next);
  if (entries.length === 0) return prev;
  let changed = false;
  const merged: Record<string, string> = { ...prev };
  for (const [dbId, dataUrl] of entries) {
    if (merged[dbId] !== dataUrl) {
      merged[dbId] = dataUrl;
      changed = true;
    }
  }
  return changed ? merged : prev;
}

/** 过滤出当前处于运行中的实例（只有运行中的实例才需要截屏缩略图）。 */
export function runningEdgeInstances(list: readonly K30InstanceView[]): K30InstanceView[] {
  return list.filter((inst) => inst.status === 'running');
}

/**
 * 宫格自动截屏只对每个活动宿主机尝试一次；截屏全部失败后保持
 * attemptedHostId 不变，直到切换宿主机或用户手动刷新。
 */
export function shouldAttemptAutoThumbnails(
  hostId: string,
  attemptedHostId: string | null,
  runningCount: number
): boolean {
  return Boolean(hostId) && attemptedHostId !== hostId && runningCount > 0;
}
