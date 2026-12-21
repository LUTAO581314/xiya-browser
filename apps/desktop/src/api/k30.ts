import { invoke } from '@tauri-apps/api/core';
import { isTauriRuntime } from './shared';

// VMOS Edge K30 边缘实机管理接口

/** 可选拨测开关：支持直接传 boolean 或 `{ skipProbe: boolean }` 形式，未提供时由后端按默认自动拨测。 */
export type K30SkipProbeOption = boolean | { skipProbe?: boolean };

function resolveSkipProbeOption(option?: K30SkipProbeOption): boolean | undefined {
  if (typeof option === 'boolean') return option;
  if (option && typeof option === 'object' && typeof option.skipProbe === 'boolean') {
    return option.skipProbe;
  }
  return undefined;
}

export async function k30ListHosts(): Promise<import('../components/k30/edgeUtils').K30HostConfig[]> {
  if (!isTauriRuntime()) return [];
  return invoke('k30_list_hosts');
}

export async function k30ListRelayHosts(): Promise<
  import('../components/k30/edgeUtils').TeamRelayHostsResult
> {
  if (!isTauriRuntime()) {
    return {
      loggedIn: false,
      hosts: [],
      upgradeRequired: false,
      requiredVersion: '0.8.0',
      message: null
    };
  }
  return invoke('k30_list_relay_hosts');
}

export async function k30SaveHost(
  input: import('../components/k30/edgeUtils').K30HostConfig
): Promise<import('../components/k30/edgeUtils').K30HostConfig[]> {
  if (!isTauriRuntime()) throw new Error('管理 K30 宿主机需要在 Tauri 桌面端中执行');
  return invoke('k30_save_host', { input });
}

export async function k30DeleteHost(
  hostId: string
): Promise<import('../components/k30/edgeUtils').K30HostConfig[]> {
  if (!isTauriRuntime()) throw new Error('管理 K30 宿主机需要在 Tauri 桌面端中执行');
  return invoke('k30_delete_host', { hostId });
}

export async function k30HostOverview(
  hostId?: string | null
): Promise<import('../components/k30/edgeUtils').K30HostOverview> {
  if (!isTauriRuntime()) throw new Error('查询 K30 状态需要在 Tauri 桌面端中执行');
  return invoke('k30_host_overview', { hostId: hostId ?? null });
}

export async function k30ListImages(hostId?: string | null): Promise<unknown[]> {
  if (!isTauriRuntime()) return [];
  return invoke('k30_list_images', { hostId: hostId ?? null });
}

export async function k30ListAdi(hostId?: string | null): Promise<unknown[]> {
  if (!isTauriRuntime()) return [];
  return invoke('k30_list_adi', { hostId: hostId ?? null });
}

export async function k30ListInstances(hostId?: string | null): Promise<Record<string, unknown>[]> {
  if (!isTauriRuntime()) return [];
  return invoke('k30_list_instances', { hostId: hostId ?? null });
}

export async function k30CreateInstance(
  hostId: string | null | undefined,
  input: import('../components/k30/edgeUtils').K30CreateInstanceInput
): Promise<Record<string, unknown>> {
  if (!isTauriRuntime()) throw new Error('创建 K30 云机需要在 Tauri 桌面端中执行');
  return invoke('k30_create_instance', { hostId: hostId ?? null, input });
}

export async function k30CloneInstance(
  hostId: string | null | undefined,
  input: { dbId: string; userName: string; count: number; updateProp?: boolean }
): Promise<Record<string, unknown>> {
  if (!isTauriRuntime()) throw new Error('克隆 K30 云机需要在 Tauri 桌面端中执行');
  return invoke('k30_clone_instance', { hostId: hostId ?? null, input });
}

export async function k30InstanceAction(
  hostId: string | null | undefined,
  action: import('../components/k30/edgeUtils').K30InstanceAction,
  dbIds: string[]
): Promise<Record<string, unknown>> {
  if (!isTauriRuntime()) throw new Error('操作 K30 云机需要在 Tauri 桌面端中执行');
  return invoke('k30_instance_action', { hostId: hostId ?? null, action, dbIds });
}

export async function k30AdbInfo(hostId: string | null | undefined, dbId: string): Promise<Record<string, unknown>> {
  if (!isTauriRuntime()) throw new Error('获取 ADB 信息需要在 Tauri 桌面端中执行');
  return invoke('k30_adb_info', { hostId: hostId ?? null, dbId });
}

export async function k30Screenshot(
  hostId: string | null | undefined,
  dbId: string
): Promise<Record<string, unknown>> {
  if (!isTauriRuntime()) throw new Error('获取 K30 截图需要在 Tauri 桌面端中执行');
  return invoke('k30_screenshot', { hostId: hostId ?? null, dbId });
}

export async function k30ProxyGet(hostId: string | null | undefined, dbId: string): Promise<Record<string, unknown>> {
  if (!isTauriRuntime()) throw new Error('查询 K30 代理需要在 Tauri 桌面端中执行');
  return invoke('k30_proxy_get', { hostId: hostId ?? null, dbId });
}

export async function k30ProxyProbeEgress(
  hostId: string | null | undefined,
  dbId: string
): Promise<import('../components/k30/edgeUtils').K30ProxyProbeResult> {
  if (!isTauriRuntime()) throw new Error('出网拨测需要在 Tauri 桌面端中执行');
  return invoke('k30_proxy_probe_egress', { hostId: hostId ?? null, dbId });
}

export async function k30ProxySet(
  hostId: string | null | undefined,
  dbId: string,
  request: import('../components/k30/edgeUtils').K30ProxyRequest,
  transitProxyId?: string | null,
  skipProbe?: K30SkipProbeOption
): Promise<Record<string, unknown>> {
  if (!isTauriRuntime()) throw new Error('设置 K30 代理需要在 Tauri 桌面端中执行');
  const resolvedSkipProbe = resolveSkipProbeOption(skipProbe);
  return invoke('k30_proxy_set', {
    hostId: hostId ?? null,
    dbId,
    request,
    transitProxyId: transitProxyId ?? null,
    ...(resolvedSkipProbe !== undefined ? { skipProbe: resolvedSkipProbe } : {})
  });
}

export async function k30ProxySetFromXiya(
  hostId: string | null | undefined,
  dbId: string,
  proxyId: string,
  transitProxyId?: string | null,
  bypassIpList?: string[],
  bypassDomainList?: string[],
  transitRequest?: import('../components/k30/edgeUtils').K30ProxyRequest | null,
  skipProbe?: K30SkipProbeOption
): Promise<Record<string, unknown>> {
  if (!isTauriRuntime()) throw new Error('从 Xiya 代理库绑定需要在 Tauri 桌面端中执行');
  const resolvedSkipProbe = resolveSkipProbeOption(skipProbe);
  return invoke('k30_proxy_set_from_xiya', {
    hostId: hostId ?? null,
    dbId,
    proxyId,
    transitProxyId: transitProxyId ?? null,
    transitRequest: transitRequest ?? null,
    bypassIpList: bypassIpList ?? [],
    bypassDomainList: bypassDomainList ?? [],
    ...(resolvedSkipProbe !== undefined ? { skipProbe: resolvedSkipProbe } : {})
  });
}

export async function k30ProxyStop(
  hostId: string | null | undefined,
  dbId: string,
  legacy = false
): Promise<Record<string, unknown>> {
  if (!isTauriRuntime()) throw new Error('停止 K30 代理需要在 Tauri 桌面端中执行');
  return invoke('k30_proxy_stop', { hostId: hostId ?? null, dbId, legacy });
}

export async function k30ProxySwitchFromLegacy(
  hostId: string | null | undefined,
  dbId: string,
  request: import('../components/k30/edgeUtils').K30ProxyRequest,
  skipProbe?: K30SkipProbeOption
): Promise<Record<string, unknown>> {
  if (!isTauriRuntime()) throw new Error('切换 K30 代理引擎需要在 Tauri 桌面端中执行');
  const resolvedSkipProbe = resolveSkipProbeOption(skipProbe);
  return invoke('k30_proxy_switch_from_legacy', {
    hostId: hostId ?? null,
    dbId,
    request,
    ...(resolvedSkipProbe !== undefined ? { skipProbe: resolvedSkipProbe } : {})
  });
}

export async function k30ControlForward(
  hostId: string | null | undefined,
  dbId: string,
  method: string,
  apiPath: string,
  body?: Record<string, unknown> | null
): Promise<Record<string, unknown>> {
  if (!isTauriRuntime()) throw new Error('调用 K30 Control API 需要在 Tauri 桌面端中执行');
  return invoke('k30_control_forward', {
    hostId: hostId ?? null,
    dbId,
    method,
    apiPath,
    body: body ?? null
  });
}

export async function k30FetchSubscription(url: string, proxyId?: string): Promise<string> {
  if (!isTauriRuntime()) throw new Error('拉取 VPN 订阅需要在 Tauri 桌面端中执行');
  return invoke<string>('k30_fetch_subscription', { url, proxyId: proxyId ?? null });
}

export async function k30FetchSubscriptionMeta(
  url: string,
  proxyId?: string
): Promise<import('../utils/vpnParser').SubscriptionFetchMeta> {
  if (!isTauriRuntime()) throw new Error('拉取 VPN 订阅需要在 Tauri 桌面端中执行');
  return invoke('k30_fetch_subscription_meta', { url, proxyId: proxyId ?? null });
}

export async function k30ListVpnNodes(): Promise<import('../utils/vpnParser').K30VpnNode[]> {
  if (!isTauriRuntime()) return [];
  return invoke('k30_list_vpn_nodes');
}

export async function k30SaveVpnNodes(
  nodes: import('../utils/vpnParser').K30VpnNode[]
): Promise<import('../utils/vpnParser').K30VpnNode[]> {
  if (!isTauriRuntime()) throw new Error('保存 VPN 节点需要在 Tauri 桌面端中执行');
  return invoke('k30_save_vpn_nodes', { nodes });
}

export async function k30DeleteVpnNode(
  nodeId: string
): Promise<import('../utils/vpnParser').K30VpnNode[]> {
  if (!isTauriRuntime()) throw new Error('删除 VPN 节点需要在 Tauri 桌面端中执行');
  return invoke('k30_delete_vpn_node', { nodeId });
}

export async function k30ListVpnSubscriptions(): Promise<import('../utils/vpnParser').K30VpnSubscription[]> {
  if (!isTauriRuntime()) return [];
  return invoke('k30_list_vpn_subscriptions');
}

export async function k30SaveVpnSubscription(
  subscription: import('../utils/vpnParser').K30VpnSubscription,
  nodes: import('../utils/vpnParser').K30VpnNode[]
): Promise<{
  subscriptions: import('../utils/vpnParser').K30VpnSubscription[];
  nodes: import('../utils/vpnParser').K30VpnNode[];
}> {
  if (!isTauriRuntime()) throw new Error('保存 VPN 订阅需要在 Tauri 桌面端中执行');
  return invoke('k30_save_vpn_subscription', { subscription, nodes });
}

export async function k30DeleteVpnSubscription(subscriptionId: string): Promise<{
  subscriptions: import('../utils/vpnParser').K30VpnSubscription[];
  nodes: import('../utils/vpnParser').K30VpnNode[];
}> {
  if (!isTauriRuntime()) throw new Error('删除 VPN 订阅需要在 Tauri 桌面端中执行');
  return invoke('k30_delete_vpn_subscription', { subscriptionId });
}

export async function k30TestVpnNodes(
  nodeIds?: string[]
): Promise<import('../utils/vpnParser').K30VpnNode[]> {
  if (!isTauriRuntime()) throw new Error('节点测速需要在 Tauri 桌面端中执行');
  return invoke('k30_test_vpn_nodes', { nodeIds: nodeIds ?? null });
}

export async function k30GetGlobalDefaultProxy(): Promise<
  import('../utils/vpnParser').K30GlobalDefaultProxy | null
> {
  if (!isTauriRuntime()) return null;
  return invoke('k30_get_global_default_proxy');
}

export async function k30SetGlobalDefaultProxy(
  defaultProxy: import('../utils/vpnParser').K30GlobalDefaultProxy | null
): Promise<import('../utils/vpnParser').K30GlobalDefaultProxy | null> {
  if (!isTauriRuntime()) throw new Error('设置全局默认节点需要在 Tauri 桌面端中执行');
  return invoke('k30_set_global_default_proxy', { defaultProxy });
}

export async function k30ExecShell(hostId: string | undefined, dbId: string, cmd: string): Promise<unknown> {
  if (!isTauriRuntime()) throw new Error('执行命令需要在 Tauri 桌面端中执行');
  return invoke('k30_exec_shell', { hostId: hostId ?? null, dbId, cmd });
}

export async function k30RelayInput(
  hostId: string | undefined,
  dbId: string,
  input: Record<string, unknown>
): Promise<unknown> {
  if (!isTauriRuntime()) throw new Error('执行输入需要在 Tauri 桌面端中执行');
  return invoke('k30_relay_input', { hostId: hostId ?? null, dbId, input });
}

export async function k30GpsInject(
  hostId: string | undefined,
  dbId: string,
  payload: {
    latitude: number;
    longitude: number;
    altitude?: number;
    speed?: number;
    bearing?: number;
    horizontalAccuracyMeters?: number;
  }
): Promise<unknown> {
  if (!isTauriRuntime()) throw new Error('修改位置需要在 Tauri 桌面端中执行');
  return invoke('k30_gps_inject', { hostId: hostId ?? null, dbId, payload });
}

export async function k30InstallApkBatch(
  hostId: string | undefined,
  dbIds: string[],
  url: string
): Promise<unknown> {
  if (!isTauriRuntime()) throw new Error('批量安装 APK 需要在 Tauri 桌面端中执行');
  return invoke('k30_install_apk_batch', { hostId: hostId ?? null, dbIds, url });
}

export async function k30UploadFileBatch(
  hostId: string | undefined,
  dbIds: string[],
  url: string,
  path?: string
): Promise<unknown> {
  if (!isTauriRuntime()) throw new Error('批量上传文件需要在 Tauri 桌面端中执行');
  return invoke('k30_upload_file_batch', {
    hostId: hostId ?? null,
    dbIds,
    url,
    path: path ?? null
  });
}

export async function k30UpdateUserProp(
  hostId: string | undefined,
  dbIds: string[],
  userProp: Record<string, unknown> | string,
  isRestart?: boolean
): Promise<unknown> {
  if (!isTauriRuntime()) throw new Error('修改系统属性需要在 Tauri 桌面端中执行');
  return invoke('k30_update_user_prop', {
    hostId: hostId ?? null,
    dbIds,
    userProp,
    isRestart: Boolean(isRestart)
  });
}

export async function k30OpenStreamSession(
  hostId: string | null | undefined,
  dbId: string,
  touchOnly = false
): Promise<import('../components/k30/edgeUtils').K30StreamSessionInfo> {
  if (!isTauriRuntime()) throw new Error('建立 K30 实时投屏会话需要在 Tauri 桌面端中执行');
  return invoke('k30_open_stream_session', {
    hostId: hostId ?? null,
    dbId,
    touchOnly
  });
}

export async function k30CloseStreamSession(sessionId: string): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  return invoke('k30_close_stream_session', { sessionId });
}

export async function k30ListStreamSessions(): Promise<
  import('../components/k30/edgeUtils').K30StreamSessionInfo[]
> {
  if (!isTauriRuntime()) return [];
  return invoke('k30_list_stream_sessions');
}

export async function k30StreamRelayRtt(sessionId: string): Promise<number | null> {
  if (!isTauriRuntime()) return null;
  const value = await invoke<number | null>('k30_stream_relay_rtt', { sessionId });
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}
