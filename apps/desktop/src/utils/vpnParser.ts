// 纯函数：解析购买的 VPN 节点 URI、Base64 订阅内容与简易 Clash YAML proxies 段

import { parseClashYamlProxies } from './vpnClashYaml';
import { parseUriLines, safeDecodeBase64 } from './vpnUriParser';
import type { K30VpnNode } from './vpnUriParser';

export { parseInlineYamlValue, parseClashYamlProxies } from './vpnClashYaml';
export type {
  K30VpnNode,
  K30VpnSubscription,
  SubscriptionFetchMeta,
  K30GlobalDefaultProxy,
  K30ProtocolWarning,
  K30ProtocolSupport
} from './vpnUriParser';
export {
  k30ProtocolWarning,
  getK30ProtocolSupport,
  isK30ProtocolUsable,
  isK30SupportedProtocol,
  safeDecodeLabel,
  isInfoNode,
  extractServerPort,
  maskVpnUri,
  parseSubscriptionUserinfo,
  extractTrafficSummaryFromNodes,
  formatCleanNodeSubtitle,
  deriveSubscriptionName,
  formatLatencyTone
} from './vpnUriParser';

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
