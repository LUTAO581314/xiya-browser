import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { AlertTriangle, Check, Loader2, Shield, Smartphone, X } from 'lucide-react';
import { api } from '../../api';
import type { EgressConflict, ProxyView } from '../../types';
import type { K30GlobalDefaultProxy, K30VpnNode } from '../../utils/vpnParser';
import {
  isK30ProtocolUsable,
  isK30SupportedProtocol,
  k30ProtocolWarning
} from '../../utils/vpnParser';
import {
  BoundedProbeQueue,
  ProbeSequenceGuard,
  type K30HostConfig,
  type K30InstanceView,
  buildK30ProxyRequestFromVpnNode,
  conflictsFromInstance,
  conflictsFromProbe,
  defaultBypassIpsForHost,
  extractEgressConflicts,
  normalizeInstanceRow,
  normalizeProxyProbeResult,
  parseCommaLines,
  parseK30Error,
  probeKey,
  statusTone
} from './edgeUtils';
import { useEscapeToClose } from '../../hooks/useEscapeToClose';

interface BindProxyToEdgeModalProps {
  open: boolean;
  proxy: ProxyView | null;
  vpnNode?: K30VpnNode | null;
  proxies: ProxyView[];
  vpnNodes?: K30VpnNode[];
  /** 可选的页内共享有界队列；缺省时使用本弹窗自己的并发 2 队列。 */
  probeQueue?: BoundedProbeQueue;
  onClose: () => void;
  onGlobalDefaultChange?: (next: K30GlobalDefaultProxy | null) => void;
  onNotify: (msg: string, tone?: 'info' | 'success' | 'error') => void;
}

export function BindProxyToEdgeModal({
  open,
  proxy,
  vpnNode = null,
  proxies,
  vpnNodes = [],
  probeQueue: sharedProbeQueue,
  onClose,
  onGlobalDefaultChange,
  onNotify
}: BindProxyToEdgeModalProps) {
  const [hosts, setHosts] = useState<K30HostConfig[]>([]);
  const [hostId, setHostId] = useState('');
  const [instances, setInstances] = useState<K30InstanceView[]>([]);
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [transitRef, setTransitRef] = useState('');
  const [bypassIps, setBypassIps] = useState('');
  const [loading, setLoading] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [conflictIds, setConflictIds] = useState<string[]>([]);
  const [bindWarnings, setBindWarnings] = useState<EgressConflict[]>([]);
  const [setAsGlobal, setSetAsGlobal] = useState(false);
  useEscapeToClose(open, submitting, onClose);
  const probeGuardRef = useRef<ProbeSequenceGuard | null>(null);
  if (!probeGuardRef.current) probeGuardRef.current = new ProbeSequenceGuard();
  const localProbeQueueRef = useRef<BoundedProbeQueue | null>(null);
  if (!localProbeQueueRef.current) localProbeQueueRef.current = new BoundedProbeQueue(2);
  const probeQueue = sharedProbeQueue ?? localProbeQueueRef.current;

  useEffect(() => {
    const guard = probeGuardRef.current;
    if (!guard) return;
    guard.setActiveHost(open ? hostId : '');
  }, [open, hostId]);

  useEffect(() => {
    return () => {
      if (!sharedProbeQueue) localProbeQueueRef.current?.clearPending();
    };
  }, [sharedProbeQueue]);

  const loadInstances = useCallback(async (targetHostId: string) => {
    if (!targetHostId) {
      setInstances([]);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const list = await api.k30ListInstances(targetHostId);
      setInstances(list.map((raw) => normalizeInstanceRow(raw)));
      setSelectedIds([]);
      setConflictIds([]);
    } catch (err) {
      setInstances([]);
      setError(parseK30Error(err).message);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!open || (!proxy && !vpnNode)) return;
    setTransitRef('');
    setSelectedIds([]);
    setConflictIds([]);
    setBindWarnings([]);
    setError(null);
    setSetAsGlobal(false);
    setBypassIps('');
    let cancelled = false;
    (async () => {
      setLoading(true);
      try {
        const hostList = await api.k30ListHosts();
        if (cancelled) return;
        setHosts(hostList);
        const picked = hostList.find((h) => h.isDefault)?.id ?? hostList[0]?.id ?? '';
        setHostId(picked);
        const pickedHost = hostList.find((h) => h.id === picked);
        setBypassIps(defaultBypassIpsForHost(pickedHost?.baseUrl ?? '').join(', '));
        if (picked) {
          await loadInstances(picked);
        } else {
          setInstances([]);
          setLoading(false);
        }
      } catch (err) {
        if (!cancelled) {
          setError(parseK30Error(err).message);
          setLoading(false);
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [open, proxy, vpnNode, loadInstances]);

  const proxyTransitOptions = useMemo(
    () => proxies.filter((p) => p.id !== proxy?.id),
    [proxies, proxy?.id]
  );

  const vpnTransitOptions = useMemo(
    () =>
      vpnNodes.filter(
        (n) =>
          !n.isInfo &&
          n.id !== vpnNode?.id &&
          isK30ProtocolUsable(n.protocol) &&
          Boolean(n.uri || n.server || n.rawConfig)
      ),
    [vpnNodes, vpnNode?.id]
  );

  const selectedTransit = useMemo(() => {
    if (!transitRef) return null;
    const sep = transitRef.indexOf(':');
    if (sep <= 0) return null;
    const kind = transitRef.slice(0, sep);
    const id = transitRef.slice(sep + 1);
    if (kind === 'vpn') {
      const node = vpnTransitOptions.find((n) => n.id === id);
      return node
        ? { kind: 'vpn' as const, id: node.id, label: node.name, protocol: node.protocol, node }
        : null;
    }
    if (kind === 'proxy') {
      const item = proxyTransitOptions.find((x) => x.id === id);
      return item
        ? { kind: 'proxy' as const, id: item.id, label: item.label, protocol: item.proxyType, proxy: item }
        : null;
    }
    return null;
  }, [transitRef, vpnTransitOptions, proxyTransitOptions]);

  // 绑定前一机一 IP 预检：基于已加载实例的 proxyLabel / 代理身份 / latestProbe.exitIp
  const bindConflictPreview = useMemo(() => {
    const messages: string[] = [];
    if (!proxy && !vpnNode) return messages;
    const targetLabel = (proxy ? proxy.label : vpnNode ? vpnNode.name : '').trim();
    const targetHost = (proxy ? proxy.host : vpnNode?.server ?? '').trim().toLowerCase();
    const targetPort = proxy ? proxy.port || 0 : vpnNode?.port || 0;
    const selectedSet = new Set(selectedIds);
    const matchesTarget = (inst: K30InstanceView): boolean => {
      const label = (inst.proxyLabel || '').trim();
      if (label && targetLabel && label === targetLabel) return true;
      const server = (inst.proxyServer || '').trim().toLowerCase();
      const port = inst.proxyPort || 0;
      return Boolean(
        server && targetHost && port && targetPort && server === targetHost && port === targetPort
      );
    };
    const boundToTarget = instances.filter(matchesTarget);
    const othersOnTarget = boundToTarget.filter((inst) => !selectedSet.has(inst.dbId));
    const selectedInstances = instances.filter((inst) => selectedSet.has(inst.dbId));

    if (selectedIds.length > 1) {
      messages.push(
        `所选 ${selectedIds.length} 台云手机将共用同一出口节点「${targetLabel || '未命名'}」，可能共享出口 IP，建议一机一节点。`
      );
    }
    if (othersOnTarget.length > 0) {
      messages.push(
        `出口节点「${targetLabel || '未命名'}」已被其他 ${othersOnTarget.length} 台云手机占用（${othersOnTarget
          .map((inst) => inst.userName || inst.dbId)
          .join('、')}），继续绑定将共享出口 IP。`
      );
    }
    const lastCheckExitIp =
      proxy?.lastCheck?.ok === true ? (proxy.lastCheck.exitIp ?? '').trim() : '';
    const probeExitIp = (inst: K30InstanceView): string =>
      inst.latestProbe?.egressOk === true ? (inst.latestProbe.exitIp ?? '').trim() : '';
    const candidateExitIps = new Set<string>();
    if (lastCheckExitIp) candidateExitIps.add(lastCheckExitIp);
    for (const inst of boundToTarget) {
      const ip = probeExitIp(inst);
      if (ip) candidateExitIps.add(ip);
    }
    if (candidateExitIps.size > 0) {
      for (const ip of candidateExitIps) {
        const sharers = instances.filter((inst) => {
          if (selectedSet.has(inst.dbId)) return false;
          return probeExitIp(inst) === ip;
        });
        if (sharers.length > 0) {
          messages.push(
            `出口 IP ${ip} 已被其他云手机占用（${sharers
              .map((inst) => inst.userName || inst.dbId)
              .join('、')}），继续绑定可能共享出口 IP。`
          );
        }
      }
    }
    if (selectedInstances.length > 1) {
      const exitIpOwners = new Map<string, string[]>();
      for (const inst of selectedInstances) {
        const ip = probeExitIp(inst);
        if (!ip) continue;
        const list = exitIpOwners.get(ip) ?? [];
        list.push(inst.userName || inst.dbId);
        exitIpOwners.set(ip, list);
      }
      for (const [ip, owners] of exitIpOwners) {
        if (owners.length > 1) {
          messages.push(
            `所选云手机中存在相同出口 IP ${ip}（${owners.join('、')}），绑定后将共享出口 IP。`
          );
        }
      }
    }
    const knownMessages = new Set(messages);
    for (const inst of instances) {
      if (!selectedSet.has(inst.dbId) && !matchesTarget(inst)) continue;
      for (const conflict of conflictsFromInstance(inst)) {
        const text = (conflict.message || '').trim();
        if (text && !knownMessages.has(text)) {
          knownMessages.add(text);
          messages.push(text);
        }
      }
    }
    return messages;
  }, [proxy, vpnNode, instances, selectedIds]);

  if (!open || (!proxy && !vpnNode)) return null;
  const activeLabel = proxy ? proxy.label : vpnNode ? vpnNode.name : '';
  const activeType = proxy ? proxy.proxyType : vpnNode ? vpnNode.protocol : '';
  const k30Compat = isK30SupportedProtocol(activeType);
  const protocolWarning = k30ProtocolWarning(activeType);
  const protocolBlocked = protocolWarning?.level === 'unsupported';
  const conflictNotices: string[] = [];
  for (const msg of bindConflictPreview) {
    const trimmed = msg.trim();
    if (trimmed && !conflictNotices.includes(trimmed)) conflictNotices.push(trimmed);
  }
  for (const conflict of bindWarnings) {
    const trimmed = (conflict.message || '').trim();
    if (trimmed && !conflictNotices.includes(trimmed)) conflictNotices.push(trimmed);
  }

  const triggerEgressProbe = (
    targetHostId: string,
    dbId: string,
    label: string,
    seq?: number
  ) => {
    const guard = probeGuardRef.current;
    if (!guard) return;
    const token = seq ?? guard.next(targetHostId, dbId);
    if (!guard.isCurrent(targetHostId, dbId, token)) return;
    // 绑定 invoke 已 resolve（Rust 侧会先 stop legacy/cbs 再 set），随后触发真实出网拨测
    void probeQueue.enqueue(
      probeKey(targetHostId, dbId),
      async () => {
        if (!guard.isCurrent(targetHostId, dbId, token)) return;
        try {
          const raw = await api.k30ProxyProbeEgress(targetHostId, dbId);
          if (!guard.isCurrent(targetHostId, dbId, token)) return;
          const result = normalizeProxyProbeResult(raw);
          if (!result) {
            onNotify(`「${label}」出网拨测返回格式无法识别`, 'error');
            return;
          }
          const conflicts = conflictsFromProbe(result);
          if (conflicts.length > 0) {
            onNotify(
              `一机一 IP 告警「${label}」：${conflicts[0].message}${conflicts.length > 1 ? `（共 ${conflicts.length} 项）` : ''}`,
              'error'
            );
          }
          if (!result.egressOk) {
            onNotify(`「${label}」出网不通 (${result.error || 'EGRESS_FAILED'})`, 'error');
          }
        } catch (err) {
          if (!guard.isCurrent(targetHostId, dbId, token)) return;
          onNotify(`「${label}」出网拨测失败：${parseK30Error(err).message}`, 'error');
        }
      },
      { token }
    );
  };

  const toggleId = (dbId: string) => {
    setSelectedIds((prev) =>
      prev.includes(dbId) ? prev.filter((id) => id !== dbId) : [...prev, dbId]
    );
  };

  const toggleAll = () => {
    if (selectedIds.length === instances.length) {
      setSelectedIds([]);
    } else {
      setSelectedIds(instances.map((i) => i.dbId));
    }
  };

  const applyBind = async (targetIds: string[], switchLegacyFirst = false) => {
    if (!hostId || targetIds.length === 0 || protocolBlocked) return;
    setSubmitting(true);
    setError(null);
    const bypassIpList = parseCommaLines(bypassIps);
    const proxyTransitId = selectedTransit?.kind === 'proxy' ? selectedTransit.id : null;
    const vpnTransitRequest =
      selectedTransit?.kind === 'vpn'
        ? buildK30ProxyRequestFromVpnNode(selectedTransit.node, null)
        : null;
    let okCount = 0;
    const bound: Array<{ dbId: string; seq: number }> = [];
    const newConflicts: string[] = [];
    const failed: string[] = [];
    const returnedConflicts: EgressConflict[] = [];
    const conflictKeys = new Set<string>();
    const guard = probeGuardRef.current!;
    guard.setActiveHost(hostId);

    for (const dbId of targetIds) {
      const bindSeq = guard.next(hostId, dbId);
      try {
        if (switchLegacyFirst) {
          await api.k30ProxyStop(hostId, dbId, true);
        }
        let response: Record<string, unknown> | null = null;
        if (vpnNode) {
          response = await api.k30ProxySet(
            hostId,
            dbId,
            buildK30ProxyRequestFromVpnNode(
              vpnNode,
              selectedTransit?.kind === 'vpn' ? selectedTransit.node : null,
              bypassIpList
            ),
            proxyTransitId,
            { skipProbe: true }
          );
        } else if (proxy) {
          response = await api.k30ProxySetFromXiya(
            hostId,
            dbId,
            proxy.id,
            proxyTransitId,
            bypassIpList,
            [],
            vpnTransitRequest,
            { skipProbe: true }
          );
        }
        for (const conflict of extractEgressConflicts(response)) {
          const key = [
            conflict.kind,
            conflict.severity,
            conflict.exitIp ?? '',
            conflict.proxyId ?? '',
            conflict.message,
            (conflict.endpoints ?? []).join(',')
          ].join('|');
          if (conflictKeys.has(key)) continue;
          conflictKeys.add(key);
          returnedConflicts.push(conflict);
        }
        okCount++;
        bound.push({ dbId, seq: bindSeq });
      } catch (err) {
        const parsed = parseK30Error(err);
        if (parsed.code === 'LEGACY_PROXY_CONFLICT') {
          newConflicts.push(dbId);
        } else {
          failed.push(`${dbId}: ${parsed.message}`);
        }
      }
    }

    setSubmitting(false);
    setConflictIds(newConflicts);
    setBindWarnings(returnedConflicts);

    if (okCount > 0) {
      const globalDefaultEligible =
        !(selectedTransit?.kind === 'vpn' || (Boolean(vpnNode) && Boolean(selectedTransit)));
      if (setAsGlobal && globalDefaultEligible) {
        try {
          const def = await api.k30SetGlobalDefaultProxy({
            source: proxy ? 'proxy' : 'vpn',
            id: proxy ? proxy.id : vpnNode!.id,
            label: activeLabel,
            transitProxyId: proxy ? proxyTransitId : null
          });
          onGlobalDefaultChange?.(def);
        } catch {
          // 忽略默认设置失败，主绑定已成功
        }
      }
      onNotify(`已将节点「${activeLabel}」绑定至 ${okCount} 台云手机`, 'success');
      if (returnedConflicts.length > 0) {
        onNotify(
          `一机一 IP 告警：${returnedConflicts[0].message}${returnedConflicts.length > 1 ? `（共 ${returnedConflicts.length} 项）` : ''}`,
          'error'
        );
      }
      for (const item of bound) triggerEgressProbe(hostId, item.dbId, activeLabel, item.seq);
      void loadInstances(hostId);
    }
    if (newConflicts.length > 0) {
      setError(`以下 ${newConflicts.length} 台云手机正在使用旧版代理，可点击下方按钮一键切换。`);
    } else if (failed.length > 0) {
      setError(failed.join('；'));
    } else if (okCount === targetIds.length && returnedConflicts.length === 0) {
      onClose();
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4">
      <div className="xiya-card-elevated xiya-modal-enter w-full max-w-lg p-5 space-y-4">
        <div className="flex items-start justify-between gap-2">
          <div>
            <h3 className="text-sm font-semibold text-[var(--text)] flex items-center gap-1.5">
              <Smartphone className="w-4 h-4 text-[var(--accent)]" />
              绑定代理到云手机
            </h3>
            <p className="text-[11px] text-[var(--muted)] mt-0.5">
              当前出口节点：<span className="font-medium text-[var(--text-secondary)]">{activeLabel}</span>
              （{activeType.toUpperCase()}）· K30 代理（FFI / TProxy）· Fail-close
            </p>
          </div>
          <button type="button" className="xiya-btn xiya-btn-ghost p-1" onClick={onClose}>
            <X className="w-4 h-4" />
          </button>
        </div>

        {!k30Compat && (
          <div className="rounded-lg border border-[var(--danger)]/40 bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)] flex items-start gap-2">
            <AlertTriangle className="w-4 h-4 shrink-0 mt-0.5" />
            <span>
              K30 CBS 不支持 <b>{activeType.toUpperCase()}</b>，绑定将会被宿主机拒绝；请选择
              shadowsocks / vmess / vless / hysteria2 / socks5 / http。
            </span>
          </div>
        )}
        {k30Compat && protocolWarning && (
          <div
            className={`rounded-lg border px-3 py-2 text-xs flex items-start gap-2 ${
              protocolBlocked
                ? 'border-[var(--danger)]/40 bg-[var(--danger-soft)] text-[var(--danger)]'
                : 'border-[var(--warning)]/40 bg-[var(--warning-soft)] text-[var(--warning)]'
            }`}
          >
            <AlertTriangle className="w-4 h-4 shrink-0 mt-0.5" />
            <span>
              {protocolBlocked ? '已确认不可用：' : '实验性协议：'}
              {protocolWarning.message}
              {protocolBlocked ? '（绑定按钮已禁用；节点数据仍保留在节点库）' : ''}
            </span>
          </div>
        )}

        {conflictNotices.length > 0 && (
          <div
            role="alert"
            className="rounded-lg border border-[var(--warning)]/50 bg-[var(--warning-soft)] px-3 py-2 text-xs text-[var(--warning)] space-y-1"
          >
            <div className="flex items-start gap-2 font-medium">
              <AlertTriangle className="w-4 h-4 shrink-0 mt-0.5" />
              <span>一机一 IP 告警：</span>
            </div>
            <ul className="list-disc pl-8 space-y-0.5">
              {conflictNotices.map((msg, idx) => (
                <li key={`${idx}-${msg}`}>{msg}</li>
              ))}
            </ul>
          </div>
        )}

        {hosts.length === 0 && !loading ? (
          <div className="xiya-subtle rounded-lg p-4 text-xs text-[var(--text-secondary)] space-y-1.5">
            <div className="font-medium text-[var(--text)]">尚未配置云手机宿主机</div>
            <p className="text-[var(--muted)]">请先前往左侧栏「云手机」添加 K30 边缘服务器，再从此处一键批量绑代理。</p>
          </div>
        ) : (
          <div className="space-y-3 text-xs">
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
              <label className="block space-y-1">
                <span className="text-[var(--text-secondary)]">目标宿主机</span>
                <select
                  value={hostId}
                  onChange={(e) => {
                    const next = e.target.value;
                    setHostId(next);
                    setBindWarnings([]);
                    const nextHost = hosts.find((h) => h.id === next);
                    setBypassIps(defaultBypassIpsForHost(nextHost?.baseUrl ?? '').join(', '));
                    void loadInstances(next);
                  }}
                  className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 text-[var(--text)]"
                >
                  {hosts.map((h) => (
                    <option key={h.id} value={h.id}>
                      {h.name}
                    </option>
                  ))}
                </select>
              </label>

              <label className="block space-y-1">
                <span className="text-[var(--text-secondary)]">中转节点（可选 transit）</span>
                <select
                  value={transitRef}
                  onChange={(e) => setTransitRef(e.target.value)}
                  className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 text-[var(--text)]"
                >
                  <option value="">无（单跳直连出口）</option>
                  {vpnTransitOptions.length > 0 && (
                    <optgroup label="VPN 订阅高速节点（已过滤不兼容协议）">
                      {vpnTransitOptions.map((n) => (
                        <option key={'vpn:' + n.id} value={'vpn:' + n.id}>
                          {n.name} ({String(n.protocol).toUpperCase()})
                        </option>
                      ))}
                    </optgroup>
                  )}
                  {proxyTransitOptions.length > 0 && (
                    <optgroup label="Xiya 代理库">
                      {proxyTransitOptions.map((item) => (
                        <option key={'proxy:' + item.id} value={'proxy:' + item.id}>
                          {item.label} ({item.proxyType.toUpperCase()})
                        </option>
                      ))}
                    </optgroup>
                  )}
                </select>
              </label>
            </div>

            {selectedTransit && (
              <div className="xiya-subtle rounded-lg px-3 py-1.5 text-[11px] font-mono text-[var(--text-secondary)] flex items-center gap-1.5 flex-wrap">
                <Shield className="w-3.5 h-3.5 text-[var(--accent)] shrink-0" />
                <span>云手机</span>
                <span>→</span>
                <span className="text-[var(--accent)]">
                  {selectedTransit.label} ({selectedTransit.protocol.toUpperCase()})
                </span>
                <span>→</span>
                <span className="text-[var(--text)]">
                  {activeLabel} ({activeType.toUpperCase()})
                </span>
                <span>→</span>
                <span>互联网</span>
              </div>
            )}

            <label className="block space-y-1">
              <span className="text-[var(--text-secondary)]">直连白名单 IP / CIDR（逗号分隔）</span>
              <input
                type="text"
                value={bypassIps}
                onChange={(e) => setBypassIps(e.target.value)}
                placeholder="例如 198.51.100.0/24（按宿主机网段自动填入）"
                className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 font-mono text-[var(--text)]"
              />
            </label>

            <div className="space-y-1.5">
              <div className="flex items-center justify-between">
                <span className="text-[var(--text-secondary)]">
                  选择云手机（已选 {selectedIds.length} / {instances.length}）
                </span>
                {instances.length > 0 && (
                  <button
                    type="button"
                    className="text-[11px] text-[var(--accent)] hover:underline cursor-pointer"
                    onClick={toggleAll}
                  >
                    {selectedIds.length === instances.length ? '取消全选' : '全选'}
                  </button>
                )}
              </div>

              <div className="max-h-52 overflow-y-auto rounded-lg border border-[var(--border)] divide-y divide-[var(--border)] bg-[var(--bg-surface)]">
                {loading ? (
                  <div className="p-4 flex items-center justify-center gap-2 text-[var(--muted)]">
                    <Loader2 className="w-4 h-4 animate-spin" />
                    加载云手机列表中…
                  </div>
                ) : instances.length === 0 ? (
                  <div className="p-4 text-center text-[var(--muted)]">该宿主机暂无云手机实例</div>
                ) : (
                  instances.map((inst) => {
                    const checked = selectedIds.includes(inst.dbId);
                    const tone = statusTone(inst.status);
                    return (
                      <button
                        key={inst.dbId}
                        type="button"
                        onClick={() => toggleId(inst.dbId)}
                        className="w-full px-3 py-2 flex items-center justify-between gap-2 text-left hover:bg-[var(--bg-hover)] transition cursor-pointer"
                      >
                        <div className="flex items-center gap-2 min-w-0">
                          <span
                            className={`w-4 h-4 rounded border flex items-center justify-center shrink-0 ${
                              checked
                                ? 'bg-[var(--accent)] border-[var(--accent)] text-white'
                                : 'border-[var(--border)]'
                            }`}
                          >
                            {checked && <Check className="w-3 h-3" />}
                          </span>
                          <div className="min-w-0">
                            <div className="font-medium text-[var(--text)] truncate">{inst.userName}</div>
                            <div className="text-[10px] font-mono text-[var(--muted)] truncate">
                              {inst.dbId}
                              {inst.proxyLabel ? ` · 当前: ${inst.proxyLabel}` : ' · 未绑代理'}
                            </div>
                          </div>
                        </div>
                        <span className="xiya-badge text-[10px] shrink-0" style={{ color: tone.colorVar }}>
                          {tone.label}
                        </span>
                      </button>
                    );
                  })
                )}
              </div>
            </div>
            <label className="flex items-center gap-2 text-[11px] text-[var(--text-secondary)] cursor-pointer select-none">
              <input
                type="checkbox"
                checked={setAsGlobal}
                onChange={(e) => setSetAsGlobal(e.target.checked)}
                disabled={selectedTransit?.kind === 'vpn' || (Boolean(vpnNode) && Boolean(selectedTransit))}
                className="rounded border-[var(--border)]"
              />
              同时将「{activeLabel}」设为云手机全局默认节点
              {(selectedTransit?.kind === 'vpn' || (Boolean(vpnNode) && Boolean(selectedTransit))) && (
                <span className="text-[var(--muted)]">（VPN 中转暂不支持保存为全局默认）</span>
              )}
            </label>
          </div>
        )}

        {error && (
          <div className="rounded-lg border border-[var(--warning)]/40 bg-[var(--warning-soft)] px-3 py-2 text-xs text-[var(--warning)] space-y-2">
            <div className="flex items-start gap-2">
              <AlertTriangle className="w-4 h-4 shrink-0 mt-0.5" />
              <span>{error}</span>
            </div>
            {conflictIds.length > 0 && (
              <button
                type="button"
                className="xiya-btn xiya-btn-secondary text-xs"
                disabled={submitting || protocolBlocked}
                onClick={() => void applyBind(conflictIds, true)}
              >
                一键清理旧版代理并切换（{conflictIds.length} 台）
              </button>
            )}
          </div>
        )}

        <div className="flex items-center justify-end gap-2 pt-1">
          <button type="button" className="xiya-btn xiya-btn-secondary" onClick={onClose}>
            取消
          </button>
          <button
            type="button"
            className="xiya-btn xiya-btn-primary"
            disabled={submitting || selectedIds.length === 0 || !hostId || !k30Compat || protocolBlocked}
            onClick={() => void applyBind(selectedIds, false)}
          >
            {submitting ? '绑定中…' : `绑定到所选云手机（${selectedIds.length}）`}
          </button>
        </div>
      </div>
    </div>
  );
}
