import { isInfoNode, type K30VpnNode, type K30VpnSubscription } from './vpnUriParser';

const STRUCTURED_LEGACY_PROTOCOLS = new Set(['vless', 'anytls', 'hysteria2', 'trojan']);

export function isLegacyVpnNode(node: K30VpnNode): boolean {
  if (node.isInfo || isInfoNode(node.name)) return false;
  const protocol = (node.protocol || '').trim().toLowerCase();
  return STRUCTURED_LEGACY_PROTOCOLS.has(protocol) && !node.rawConfig;
}

export function isManualVpnSubscription(sub: K30VpnSubscription): boolean {
  return !(sub.url || '').trim();
}

export function vpnSubscriptionSourceLabel(sub: K30VpnSubscription): string {
  return isManualVpnSubscription(sub) ? '本地手动粘贴导入（无远端订阅链接）' : '';
}

export interface VpnLegacyHint {
  legacyCount: number;
  refreshableLegacyCount: number;
  refreshableSubscriptions: K30VpnSubscription[];
  showWarning: boolean;
  message: string | null;
}

export function getVpnLegacyHint(
  nodes: K30VpnNode[],
  subscriptions: K30VpnSubscription[]
): VpnLegacyHint {
  const legacyNodes = nodes.filter(isLegacyVpnNode);
  const legacyCount = legacyNodes.length;
  const refreshableSubscriptions = subscriptions.filter(
    (sub) =>
      !isManualVpnSubscription(sub) &&
      legacyNodes.some((node) => node.subscriptionId === sub.id)
  );
  const refreshableIds = new Set(refreshableSubscriptions.map((sub) => sub.id));
  const refreshableLegacyCount = legacyNodes.filter(
    (node) => Boolean(node.subscriptionId && refreshableIds.has(node.subscriptionId))
  ).length;
  if (legacyCount === 0) {
    return {
      legacyCount,
      refreshableLegacyCount,
      refreshableSubscriptions,
      showWarning: false,
      message: null
    };
  }
  const note = '其中 anytls 在当前 K30 固件已确认不可用（仅保留节点数据）。';
  if (refreshableLegacyCount > 0) {
    const manualCount = legacyCount - refreshableLegacyCount;
    if (manualCount === 0) {
      return {
        legacyCount,
        refreshableLegacyCount,
        refreshableSubscriptions,
        showWarning: true,
        message: `检测到 ${legacyCount} 个旧版节点缺少完整结构化参数，刷新订阅后可一键补齐；${note}`
      };
    }
    const tail =
      `；其余 ${manualCount} 个节点不属于可刷新订阅，请重新粘贴完整节点或核对节点来源。`;
    return {
      legacyCount,
      refreshableLegacyCount,
      refreshableSubscriptions,
      showWarning: true,
      message: `检测到 ${legacyCount} 个旧版节点缺少完整结构化参数，其中 ${refreshableLegacyCount} 个可通过刷新订阅一键补齐${tail}${note}`
    };
  }
  return {
    legacyCount,
    refreshableLegacyCount,
    refreshableSubscriptions,
    showWarning: true,
    message: `检测到 ${legacyCount} 个旧版/手动节点缺少完整结构化参数；当前缺参节点不属于任何带远端订阅链接的订阅，请重新粘贴完整节点或核对来源。${note}`
  };
}
