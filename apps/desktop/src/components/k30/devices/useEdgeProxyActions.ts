import type { Dispatch, SetStateAction } from 'react';
import { api } from '../../../api';
import type { EgressConflict, ProxyView } from '../../../types';
import {
  isInfoNode,
  isK30SupportedProtocol,
  k30ProtocolWarning,
  type K30GlobalDefaultProxy,
  type K30VpnNode
} from '../../../utils/vpnParser';
import {
  buildK30ProxyRequestFromVpnNode,
  extractEgressConflicts,
  k30ProbeResultFromError,
  parseK30Error,
  type K30HostConfig,
  type K30InstanceView,
  type K30ProxyProbeResult
} from '../edgeUtils';
import type { EdgeNotify, ScheduleProbeOptions } from './types';

function conflictKey(conflict: EgressConflict): string {
  return [
    conflict.kind,
    conflict.severity,
    conflict.exitIp ?? '',
    conflict.proxyId ?? '',
    conflict.message,
    (conflict.endpoints ?? []).join(',')
  ].join('|');
}

function appendUniqueConflicts(target: EgressConflict[], incoming: EgressConflict[]): void {
  const seen = new Set(target.map(conflictKey));
  for (const conflict of incoming) {
    const key = conflictKey(conflict);
    if (seen.has(key)) continue;
    seen.add(key);
    target.push(conflict);
  }
}

function conflictNotice(label: string, conflicts: EgressConflict[]): string {
  const first = conflicts[0];
  return `一机一 IP 告警${label ? `「${label}」` : ''}：${first?.message || '检测到出口/代理复用冲突'}${conflicts.length > 1 ? `（共 ${conflicts.length} 项）` : ''}`;
}

interface UseEdgeProxyActionsOptions {
  proxies: ProxyView[];
  vpnNodes: K30VpnNode[];
  globalDefault: K30GlobalDefaultProxy | null;
  activeHost: K30HostConfig | null;
  defaultBypassIps: string[];
  loadOverview: (hostId: string) => Promise<void>;
  scheduleProbe: (hostId: string, dbId: string, options?: ScheduleProbeOptions) => void;
  beginBindProbe: (hostId: string, dbId: string) => number;
  isProbeCurrent: (hostId: string, dbId: string, seq: number) => boolean;
  clearProbeDisplay: (hostId: string, dbId: string) => void;
  resetProbe: (hostId: string, dbId: string) => void;
  setBusyProxyIds: Dispatch<SetStateAction<string[]>>;
  setProxyProbes: Dispatch<SetStateAction<Record<string, K30ProxyProbeResult>>>;
  setProbingIds: Dispatch<SetStateAction<string[]>>;
  setConfirmStopProxyIds: Dispatch<SetStateAction<string[] | null>>;
  setAssignAllOpen: Dispatch<SetStateAction<boolean>>;
  assignMode: 'single' | 'roundRobin';
  notify: EdgeNotify;
}

export function useEdgeProxyActions({
  proxies,
  vpnNodes,
  globalDefault,
  activeHost,
  defaultBypassIps,
  loadOverview,
  scheduleProbe,
  beginBindProbe,
  isProbeCurrent,
  clearProbeDisplay,
  resetProbe,
  setBusyProxyIds,
  setProxyProbes,
  setProbingIds,
  setConfirmStopProxyIds,
  setAssignAllOpen,
  assignMode,
  notify
}: UseEdgeProxyActionsOptions) {
  const bindProxyToPhone = async (dbId: string, proxy: ProxyView) => {
    if (!activeHost) return;
    const hostId = activeHost.id;
    const bypass = defaultBypassIps;
    const bindSeq = beginBindProbe(hostId, dbId);
    setBusyProxyIds((prev) => [...prev, dbId]);
    try {
      const response = await api.k30ProxySetFromXiya(
        hostId,
        dbId,
        proxy.id,
        null,
        bypass,
        [],
        null,
        { skipProbe: true }
      );
      const conflicts = extractEgressConflicts(response);
      if (isProbeCurrent(hostId, dbId, bindSeq)) clearProbeDisplay(hostId, dbId);
      notify(`已绑定「${proxy.label}」，正在拨测出网…`, 'success');
      if (conflicts.length > 0) notify(conflictNotice(proxy.label, conflicts), 'error');
      await loadOverview(hostId);
      scheduleProbe(hostId, dbId, { seq: bindSeq, label: proxy.label });
    } catch (err) {
      const parsed = parseK30Error(err);
      if (parsed.code === 'LEGACY_PROXY_CONFLICT') {
        notify('检测到旧版代理占用（409 legacy proxy in use），请打开「更多/绑代理」确认清理旧版代理后再切换', 'error');
      } else if (parsed.code === 'PROXY_CLEARED_REBIND_FAILED') {
        if (isProbeCurrent(hostId, dbId, bindSeq)) {
          setProxyProbes((prev) => ({
            ...prev,
            [dbId]: k30ProbeResultFromError(
              JSON.stringify({ code: parsed.code, message: parsed.message })
            )
          }));
          setProbingIds((prev) => prev.filter((id) => id !== dbId));
        }
        notify(`严重：${parsed.message}`, 'error');
        await loadOverview(hostId);
      } else {
        notify(`绑定失败：${parsed.message}`, 'error');
      }
    } finally {
      setBusyProxyIds((prev) => prev.filter((id) => id !== dbId));
    }
  };

  const bindVpnToPhone = async (dbId: string, node: K30VpnNode) => {
    if (!activeHost) return;
    if (!isK30SupportedProtocol(node.protocol)) {
      notify(
        `K30 CBS 暂不支持 ${node.protocol.toUpperCase()}，请选择 shadowsocks/vmess/vless/hysteria2/socks5/http`,
        'error'
      );
      return;
    }
    const protocolWarning = k30ProtocolWarning(node.protocol);
    if (protocolWarning?.level === 'unsupported') {
      notify(protocolWarning.message, 'error');
      return;
    }
    if (protocolWarning) {
      notify(protocolWarning.message, 'info');
    }
    const hostId = activeHost.id;
    const bypass = defaultBypassIps;
    const bindSeq = beginBindProbe(hostId, dbId);
    setBusyProxyIds((prev) => [...prev, dbId]);
    try {
      const response = await api.k30ProxySet(
        hostId,
        dbId,
        buildK30ProxyRequestFromVpnNode(node, null, bypass),
        null,
        { skipProbe: true }
      );
      const conflicts = extractEgressConflicts(response);
      if (isProbeCurrent(hostId, dbId, bindSeq)) clearProbeDisplay(hostId, dbId);
      notify(`已绑定「${node.name}」，正在拨测出网…`, 'success');
      if (conflicts.length > 0) notify(conflictNotice(node.name, conflicts), 'error');
      await loadOverview(hostId);
      scheduleProbe(hostId, dbId, { seq: bindSeq, label: node.name });
    } catch (err) {
      notify(`绑定失败：${parseK30Error(err).message}`, 'error');
    } finally {
      setBusyProxyIds((prev) => prev.filter((id) => id !== dbId));
    }
  };

  const handleStopProxyConfirmed = async (dbIds: string[]) => {
    if (!activeHost || dbIds.length === 0) return;
    setConfirmStopProxyIds(null);
    const hostId = activeHost.id;
    let ok = 0;
    for (const dbId of dbIds) {
      resetProbe(hostId, dbId);
      try {
        await api.k30ProxyStop(hostId, dbId, false);
        ok++;
      } catch (err) {
        notify(`${dbId} 停止代理失败：${parseK30Error(err).message}`, 'error');
      }
    }
    if (ok > 0) notify(`已停止 ${ok} 台云手机的代理（恢复宿主机直连）`, 'info');
    await loadOverview(hostId);
  };

  const handleApplyGlobal = async (targetIds: string[]) => {
    if (!activeHost || !globalDefault || targetIds.length === 0) return;
    const hostId = activeHost.id;
    const bypass = defaultBypassIps;
    let ok = 0;
    let fail = 0;
    const bound: Array<{ dbId: string; seq: number }> = [];
    const conflicts: EgressConflict[] = [];
    for (const dbId of targetIds) {
      const bindSeq = beginBindProbe(hostId, dbId);
      try {
        if (globalDefault.source === 'vpn') {
          const v = vpnNodes.find((n) => n.id === globalDefault.id);
          if (!v) throw new Error('全局 VPN 节点已不存在');
          if (!isK30SupportedProtocol(v.protocol)) {
            throw new Error(`K30 不支持 ${v.protocol.toUpperCase()} 协议`);
          }
          const protocolWarning = k30ProtocolWarning(v.protocol);
          if (protocolWarning?.level === 'unsupported') {
            throw new Error(protocolWarning.message);
          }
          const response = await api.k30ProxySet(
            hostId,
            dbId,
            buildK30ProxyRequestFromVpnNode(v, null, bypass),
            null,
            { skipProbe: true }
          );
          appendUniqueConflicts(conflicts, extractEgressConflicts(response));
        } else {
          const p = proxies.find((x) => x.id === globalDefault.id);
          if (!p) throw new Error('全局代理节点已不存在');
          const response = await api.k30ProxySetFromXiya(
            hostId,
            dbId,
            p.id,
            globalDefault.transitProxyId || null,
            bypass,
            [],
            null,
            { skipProbe: true }
          );
          appendUniqueConflicts(conflicts, extractEgressConflicts(response));
        }
        ok++;
        bound.push({ dbId, seq: bindSeq });
        if (isProbeCurrent(hostId, dbId, bindSeq)) clearProbeDisplay(hostId, dbId);
      } catch {
        fail++;
      }
    }
    notify(
      `全局节点「${globalDefault.label}」应用完成：成功 ${ok} 台${fail > 0 ? `，失败 ${fail} 台` : ''}`,
      fail > 0 ? 'error' : 'success'
    );
    if (conflicts.length > 0) notify(conflictNotice(globalDefault.label, conflicts), 'error');
    await loadOverview(hostId);
    for (const item of bound) scheduleProbe(hostId, item.dbId, { seq: item.seq });
  };

  const handleRoundRobinAssign = async (targets: K30InstanceView[]) => {
    if (!activeHost || targets.length === 0) return;
    const hostId = activeHost.id;
    const bypass = defaultBypassIps;
    const compatPool: Array<{ kind: 'proxy'; p: ProxyView } | { kind: 'vpn'; v: K30VpnNode }> = [
      ...proxies.map((p) => ({ kind: 'proxy' as const, p })),
      ...vpnNodes
        .filter(
          (v) =>
            !(v.isInfo || isInfoNode(v.name)) &&
            isK30SupportedProtocol(v.protocol) &&
            k30ProtocolWarning(v.protocol) === undefined
        )
        .sort((a, b) => (a.latencyMs ?? 999999) - (b.latencyMs ?? 999999))
        .map((v) => ({ kind: 'vpn' as const, v }))
    ];
    if (compatPool.length === 0) {
      notify(
        '没有可用于分配的 K30 兼容代理或 VPN 节点（anytls / trojan 已确认不可用，均自动跳过）',
        'error'
      );
      return;
    }
    setAssignAllOpen(false);
    let ok = 0;
    let fail = 0;
    const bound: Array<{ dbId: string; seq: number }> = [];
    const conflicts: EgressConflict[] = [];
    for (let i = 0; i < targets.length; i++) {
      const inst = targets[i];
      const item = assignMode === 'single' ? compatPool[0] : compatPool[i % compatPool.length];
      const bindSeq = beginBindProbe(hostId, inst.dbId);
      try {
        if (item.kind === 'proxy') {
          const response = await api.k30ProxySetFromXiya(
            hostId,
            inst.dbId,
            item.p.id,
            null,
            bypass,
            [],
            null,
            { skipProbe: true }
          );
          appendUniqueConflicts(conflicts, extractEgressConflicts(response));
        } else {
          const response = await api.k30ProxySet(
            hostId,
            inst.dbId,
            buildK30ProxyRequestFromVpnNode(item.v, null, bypass),
            null,
            { skipProbe: true }
          );
          appendUniqueConflicts(conflicts, extractEgressConflicts(response));
        }
        ok++;
        bound.push({ dbId: inst.dbId, seq: bindSeq });
        if (isProbeCurrent(hostId, inst.dbId, bindSeq)) clearProbeDisplay(hostId, inst.dbId);
      } catch {
        fail++;
      }
    }
    notify(
      `批量分配完成：成功 ${ok} 台${fail > 0 ? `，失败 ${fail} 台` : ''}`,
      fail > 0 ? 'error' : 'success'
    );
    if (conflicts.length > 0) notify(conflictNotice('', conflicts), 'error');
    await loadOverview(hostId);
    for (const item of bound) scheduleProbe(hostId, item.dbId, { seq: item.seq });
  };

  return {
    bindProxyToPhone,
    bindVpnToPhone,
    handleStopProxyConfirmed,
    handleApplyGlobal,
    handleRoundRobinAssign
  };
}
