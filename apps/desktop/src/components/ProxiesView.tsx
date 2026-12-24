import { useEffect, useMemo, useRef, useState } from 'react';
import { api } from '../api';
import { BindProxyToEdgeModal } from './k30/BindProxyToEdgeModal';
import { VpnNodesPanel } from './k30/VpnNodesPanel';
import { VpnSubscribeModal } from './k30/VpnSubscribeModal';
import {
  BoundedProbeQueue,
  ProbeSequenceGuard,
  buildK30ProxyRequestFromVpnNode,
  defaultBypassIpsForHost,
  enrichInstanceWithProxy,
  matchInstanceToNode,
  normalizeInstanceRow,
  normalizeProxyProbeResult,
  parseK30Error,
  probeKey,
  type K30InstanceView
} from './k30/edgeUtils';
import {
  extractTrafficSummaryFromNodes,
  getK30ProtocolSupport,
  isInfoNode,
  parseSubscriptionUserinfo,
  parseVpnInput,
  type K30GlobalDefaultProxy,
  type K30VpnNode,
  type K30VpnSubscription
} from '../utils/vpnParser';
import type { CreateProxyInput, Profile, ProxyView, TeamStatus } from '../types';
import { inferProxyCountry, normalizeCountryCode } from '../utils/proxyParser';
import { formatReadableError } from '../utils/readableError';
import {
  allowedShareGroups,
  canUploadOwnStatus,
  isTeamAdmin,
  teamShareBlockedReason
} from '../utils/teamPermissions';
import { ProxyFilterBar, type ProxyStatusFilter } from './proxies/ProxyFilterBar';
import { ProxyForm } from './proxies/ProxyForm';
import { ProxyImportPanel } from './proxies/ProxyImportPanel';
import { ProxyKpiStrip } from './proxies/ProxyKpiStrip';
import { ProxyRow } from './proxies/ProxyRow';
import { ProxyToolbar } from './proxies/ProxyToolbar';
import {
  RELAY_K30_HINT,
  buildBatchProxyTestNotice,
  buildSingleProxyTestNotice,
  isIpCheckResult
} from './proxies/relayUi';

interface Props {
  proxies: ProxyView[];
  teamResourceCreators: ReadonlyMap<string, string>;
  profiles: Profile[];
  groups?: string[];
  teamStatus?: TeamStatus | null;
  onShareProxy?: (proxyId: string, group: string) => Promise<void>;
  onSaveProxy: (input: CreateProxyInput, id?: string) => Promise<boolean>;
  onImportProxies: (inputs: CreateProxyInput[], autoTest?: boolean) => Promise<void>;
  onDeleteProxy: (id: string) => Promise<void>;
  onTestProxy: (id: string) => Promise<unknown>;
  onTestAll: () => Promise<void>;
  testingAll: boolean;
  onNotify?: (msg: string, tone?: 'info' | 'success' | 'error') => void;
}

export function ProxiesView({
  proxies,
  teamResourceCreators,
  profiles,
  groups = [],
  teamStatus,
  onShareProxy,
  onSaveProxy,
  onImportProxies,
  onDeleteProxy,
  onTestProxy,
  onTestAll,
  testingAll,
  onNotify
}: Props) {
  const [showImport, setShowImport] = useState(false);
  const [showAdd, setShowAdd] = useState(false);
  const [editing, setEditing] = useState<ProxyView | null>(null);
  const [saving, setSaving] = useState(false);
  const [formVersion, setFormVersion] = useState(0);
  const [sharingProxyId, setSharingProxyId] = useState<string | null>(null);
  const [shareGroup, setShareGroup] = useState('');
  const [sharingBusy, setSharingBusy] = useState(false);
  const [bindingEdgeProxy, setBindingEdgeProxy] = useState<ProxyView | null>(null);
  const [bindingVpnNode, setBindingVpnNode] = useState<K30VpnNode | null>(null);
  const [vpnModalOpen, setVpnModalOpen] = useState(false);
  const [vpnNodes, setVpnNodes] = useState<K30VpnNode[]>([]);
  const [vpnSubs, setVpnSubs] = useState<K30VpnSubscription[]>([]);
  const [globalDefault, setGlobalDefault] = useState<K30GlobalDefaultProxy | null>(null);
  const [edgeHostId, setEdgeHostId] = useState<string>('');
  const [edgeHostBaseUrl, setEdgeHostBaseUrl] = useState<string>('');
  const [edgeInstances, setEdgeInstances] = useState<K30InstanceView[]>([]);
  const probeGuardRef = useRef<ProbeSequenceGuard | null>(null);
  if (!probeGuardRef.current) probeGuardRef.current = new ProbeSequenceGuard();
  const probeQueueRef = useRef<BoundedProbeQueue | null>(null);
  if (!probeQueueRef.current) probeQueueRef.current = new BoundedProbeQueue(5);
  const prevTestingAllRef = useRef(testingAll);

  const reloadEdgeBindings = async () => {
    try {
      const hosts = await api.k30ListHosts();
      const target = hosts.find((h) => h.isDefault) ?? hosts[0];
      if (!target) {
        probeQueueRef.current?.clearPending();
        probeGuardRef.current?.setActiveHost('');
        setEdgeHostId('');
        setEdgeHostBaseUrl('');
        setEdgeInstances([]);
        return;
      }
      const guard = probeGuardRef.current;
      if (guard && guard.getActiveHostId() !== target.id) {
        probeQueueRef.current?.clearPending();
        guard.setActiveHost(target.id);
      }
      setEdgeHostId(target.id);
      setEdgeHostBaseUrl(target.baseUrl || '');
      const rawList = await api.k30ListInstances(target.id);
      const base = rawList.map((r) => normalizeInstanceRow(r));
      const enriched = await Promise.all(
        base.map(async (inst) => {
          try {
            const p = await api.k30ProxyGet(target.id, inst.dbId);
            return enrichInstanceWithProxy(inst, p);
          } catch {
            return inst;
          }
        })
      );
      setEdgeInstances(enriched);
    } catch {
      // K30 未配置或离线时保持静默
    }
  };

  useEffect(() => {
    let cancelled = false;
    void Promise.all([
      api.k30ListVpnNodes().catch(() => [] as K30VpnNode[]),
      api.k30ListVpnSubscriptions().catch(() => [] as K30VpnSubscription[]),
      api.k30GetGlobalDefaultProxy().catch(() => null)
    ]).then(([nodesList, subsList, defProxy]) => {
      if (cancelled) return;
      setVpnNodes(nodesList);
      setVpnSubs(subsList);
      setGlobalDefault(defProxy);
    });
    void reloadEdgeBindings();
    return () => {
      cancelled = true;
      probeQueueRef.current?.clearPending();
    };
  }, []);

  useEffect(() => {
    const wasTesting = prevTestingAllRef.current;
    prevTestingAllRef.current = testingAll;
    if (!wasTesting || testingAll) return;
    const notice = buildBatchProxyTestNotice(proxies);
    if (notice && onNotify) onNotify(notice.message, notice.tone);
  }, [testingAll, proxies, onNotify]);

  const { boundPhonesByProxyId, boundPhonesByVpnId } = useMemo(() => {
    const byProxy: Record<string, string[]> = {};
    const byVpn: Record<string, string[]> = {};
    for (const inst of edgeInstances) {
      const m = matchInstanceToNode(inst, proxies, vpnNodes);
      if (!m) continue;
      if (m.source === 'proxy') {
        (byProxy[m.id] ??= []).push(inst.userName);
      } else {
        (byVpn[m.id] ??= []).push(inst.userName);
      }
    }
    return { boundPhonesByProxyId: byProxy, boundPhonesByVpnId: byVpn };
  }, [edgeInstances, proxies, vpnNodes]);

  const handleRefreshSubscription = async (sub: K30VpnSubscription) => {
    try {
      const meta = await api.k30FetchSubscriptionMeta(sub.url);
      const parsed = parseVpnInput(meta.content, sub.name).map((n) => ({
        ...n,
        subscriptionId: sub.id,
        subscriptionName: sub.name,
        group: sub.name,
        isInfo: Boolean(n.isInfo || isInfoNode(n.name))
      }));
      const realCount = parsed.filter((n) => !n.isInfo).length;
      const trafficInfo =
        parseSubscriptionUserinfo(meta.userinfo || '') || extractTrafficSummaryFromNodes(parsed);
      const res = await api.k30SaveVpnSubscription(
        {
          ...sub,
          nodeCount: realCount,
          trafficInfo: trafficInfo || sub.trafficInfo,
          updatedAt: Math.floor(Date.now() / 1000)
        },
        parsed
      );
      setVpnNodes(res.nodes);
      setVpnSubs(res.subscriptions);
      if (onNotify) onNotify(`已刷新订阅「${sub.name}」（${realCount} 个节点）`, 'success');
    } catch (err) {
    if (onNotify) onNotify(`刷新订阅失败：${formatReadableError(err)}`, 'error');
    }
  };

  const triggerEdgeEgressProbe = (
    hostId: string,
    dbId: string,
    label: string,
    seq?: number
  ): void => {
    const guard = probeGuardRef.current;
    const queue = probeQueueRef.current;
    if (!guard || !queue) return;
    const token = seq ?? guard.next(hostId, dbId);
    if (!guard.isCurrent(hostId, dbId, token)) return;
    void queue.enqueue(
      probeKey(hostId, dbId),
      async () => {
        if (!guard.isCurrent(hostId, dbId, token)) return;
        try {
          const raw = await api.k30ProxyProbeEgress(hostId, dbId);
          if (!guard.isCurrent(hostId, dbId, token)) return;
          const result = normalizeProxyProbeResult(raw);
          if (!result) {
            if (onNotify) onNotify(`「${label}」出网拨测返回格式无法识别`, 'error');
            return;
          }
          if (!result.egressOk) {
            if (onNotify) onNotify(`「${label}」出网不通 (${result.error || 'EGRESS_FAILED'})`, 'error');
          }
        } catch (err) {
          if (!guard.isCurrent(hostId, dbId, token)) return;
          if (onNotify) onNotify(`「${label}」出网拨测失败：${parseK30Error(err).message}`, 'error');
        }
      },
      { token }
    );
  };

  const handleApplyGlobalToAllPhones = async () => {
    if (!globalDefault || !edgeHostId || edgeInstances.length === 0) {
      if (onNotify) onNotify('请先确保已配置云手机宿主机与全局默认节点', 'info');
      return;
    }
    if (globalDefault.source === 'proxy') {
      const defaultProxy = proxies.find((x) => x.id === globalDefault.id);
      if (defaultProxy?.relay) {
        if (onNotify) onNotify(RELAY_K30_HINT, 'error');
        return;
      }
    }
    const hostId = edgeHostId;
    let hostBaseUrl = edgeHostBaseUrl;
    if (!hostBaseUrl) {
      try {
        const hosts = await api.k30ListHosts();
        hostBaseUrl = hosts.find((h) => h.id === hostId)?.baseUrl ?? '';
      } catch {
        hostBaseUrl = '';
      }
    }
    const bypassIpList = defaultBypassIpsForHost(hostBaseUrl);
    let ok = 0;
    let fail = 0;
    let lastError = '';
    const bound: Array<{ dbId: string; seq: number }> = [];
    const guard = probeGuardRef.current!;
    for (const inst of edgeInstances) {
      const bindSeq = guard.next(hostId, inst.dbId);
      try {
        if (globalDefault.source === 'vpn') {
          const v = vpnNodes.find((n) => n.id === globalDefault.id);
          if (!v) throw new Error('全局 VPN 节点已不存在');
          const support = getK30ProtocolSupport(v.protocol);
          if (!support.usable) {
            throw new Error(support.reason || `K30 不支持 ${v.protocol.toUpperCase()} 协议`);
          }
          await api.k30ProxySet(
            hostId,
            inst.dbId,
            buildK30ProxyRequestFromVpnNode(v, null, bypassIpList)
          );
        } else {
          const p = proxies.find((x) => x.id === globalDefault.id);
          if (!p) throw new Error('全局代理节点已不存在');
          await api.k30ProxySetFromXiya(
            hostId,
            inst.dbId,
            p.id,
            globalDefault.transitProxyId || null,
            bypassIpList,
            []
          );
        }
        ok++;
        bound.push({ dbId: inst.dbId, seq: bindSeq });
      } catch (err) {
        fail++;
        if (!lastError) lastError = parseK30Error(err).message;
      }
    }
    await reloadEdgeBindings();
    if (onNotify) {
      onNotify(
        `全局节点「${globalDefault.label}」应用完成：成功 ${ok} 台${fail > 0 ? `，失败 ${fail} 台${lastError ? `（${lastError}）` : ''}` : ''}`,
        fail > 0 ? 'error' : 'success'
      );
    }
    // 绑定成功后再拨测；拨测失败只提示，不影响绑定成功计数
    for (const item of bound) {
      triggerEdgeEgressProbe(hostId, item.dbId, globalDefault.label, item.seq);
    }
  };

  // Search & status filters
  const [search, setSearch] = useState('');
  const [statusFilter, setStatusFilter] = useState<ProxyStatusFilter>('all');

  const teamConnected = Boolean(teamStatus?.enabled && teamStatus.loggedIn);
  const teamAdmin = isTeamAdmin(teamStatus);
  const canUploadOwn = canUploadOwnStatus(teamStatus);
  const teamOperator = Boolean(teamConnected && teamStatus?.role === 'operator');
  const shareableGroups = allowedShareGroups(teamStatus, groups);
  const shareBlockedReason = teamShareBlockedReason(teamStatus);
  const ownsProxyResource = (proxyId: string): boolean => {
    if (teamAdmin) return true;
    if (!teamResourceCreators.has(proxyId)) return true;
    return Boolean(teamStatus?.userId) && teamResourceCreators.get(proxyId) === teamStatus?.userId;
  };
  const canShareProxy = (proxyId: string): boolean => {
    if (!teamConnected || !canUploadOwn || !onShareProxy) return false;
    return ownsProxyResource(proxyId);
  };

  const [testingId, setTestingId] = useState<string | null>(null);

  const boundCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const profile of profiles) {
      if (profile.proxyId) counts.set(profile.proxyId, (counts.get(profile.proxyId) ?? 0) + 1);
    }
    return counts;
  }, [profiles]);

  const kpis = useMemo(() => {
    let okCount = 0;
    let failedCount = 0;
    let untestedCount = 0;
    let latencySum = 0;
    const countries = new Set<string>();

    for (const px of proxies) {
      const countryCode =
        normalizeCountryCode(px.lastCheck?.country) ||
        normalizeCountryCode(px.expectedCountry) ||
        inferProxyCountry({ host: px.host, username: px.username, expectedCountry: px.expectedCountry });
      if (countryCode) countries.add(countryCode);

      if (!px.lastCheck) {
        untestedCount += 1;
      } else if (px.lastCheck.ok) {
        okCount += 1;
        latencySum += px.lastCheck.latencyMs;
      } else {
        failedCount += 1;
      }
    }
    return {
      total: proxies.length,
      okCount,
      failedCount,
      untestedCount,
      avgLatency: okCount > 0 ? Math.round(latencySum / okCount) : null,
      countryCount: countries.size
    };
  }, [proxies]);

  const filteredProxies = useMemo(() => {
    const q = search.trim().toLowerCase();
    return proxies.filter((px) => {
      if (statusFilter === 'ok' && !px.lastCheck?.ok) return false;
      if (statusFilter === 'failed' && (!px.lastCheck || px.lastCheck.ok)) return false;
      if (statusFilter === 'untested' && Boolean(px.lastCheck)) return false;
      if (!q) return true;
      return [
        px.label,
        px.host,
        `${px.host}:${px.port}`,
        px.proxyType,
        px.username,
        px.expectedCountry,
        px.lastCheck?.country ?? '',
        px.lastCheck?.exitIp ?? '',
        px.lastCheck?.relayName ?? '',
        px.relay?.primaryName ?? '',
        px.relay?.primaryServer ?? '',
        px.relay?.backupName ?? '',
        px.relay ? (px.relay.exitMode === 'relay' ? 'relay direct' : 'relay chain') : ''
      ].some((v) => v.toLowerCase().includes(q));
    });
  }, [proxies, search, statusFilter]);

  const toggleImportPanel = () => {
    if (saving) return;
    const next = !showImport;
    setShowImport(next);
    if (next) setShowAdd(false);
  };

  const openProxyForm = (proxy: ProxyView | null) => {
    if (saving) return;
    setEditing(proxy);
    setShowImport(false);
    setShowAdd(true);
    setFormVersion((v) => v + 1);
  };

  const handleTest = async (id: string) => {
    setTestingId(id);
    try {
      const result = await onTestProxy(id);
      if (isIpCheckResult(result) && onNotify) {
        const notice = buildSingleProxyTestNotice(
          result,
          proxies.find((px) => px.id === id)
        );
        if (notice) onNotify(notice.message, notice.tone);
      }
    } finally {
      setTestingId(null);
    }
  };
  const openSharePrompt = (px: ProxyView) => {
    if (sharingProxyId === px.id) {
      setSharingProxyId(null);
      return;
    }
    const boundGroup = profiles.find((p) => p.proxyId === px.id && p.group && p.group !== '*')?.group;
    const allowedBoundGroup = boundGroup && (teamAdmin || shareableGroups.includes(boundGroup));
    setShareGroup(allowedBoundGroup ? boundGroup : shareableGroups[0] || 'default');
    setSharingProxyId(px.id);
  };

  const confirmShareProxy = async (proxyId: string) => {
    if (!onShareProxy || sharingBusy) return;
    const targetGroup = teamAdmin
      ? (shareGroup.trim() || 'default')
      : (shareableGroups.includes(shareGroup) ? shareGroup : (shareableGroups[0] || 'default'));
    setSharingBusy(true);
    try {
      await onShareProxy(proxyId, targetGroup);
      setSharingProxyId(null);
    } finally {
      setSharingBusy(false);
    }
  };

  const handleSetGlobalDefault = (px: ProxyView) => {
    if (px.relay) {
      if (onNotify) onNotify(RELAY_K30_HINT, 'error');
      return;
    }
    void api
      .k30SetGlobalDefaultProxy({
        source: 'proxy',
        id: px.id,
        label: px.label,
        transitProxyId: null
      })
      .then((def) => {
        setGlobalDefault(def);
        if (onNotify) onNotify(`已将「${px.label}」设为云手机全局默认节点`, 'success');
      })
      .catch((err) => {
      if (onNotify) onNotify(`设置失败：${formatReadableError(err)}`, 'error');
      });
  };

  const handleBindEdge = (px: ProxyView) => {
    if (px.relay) {
      if (onNotify) onNotify(RELAY_K30_HINT, 'error');
      return;
    }
    setBindingEdgeProxy(px);
  };

  const filterTabs: { id: ProxyStatusFilter; label: string; count: number }[] = [
    { id: 'all', label: '全部', count: kpis.total },
    { id: 'ok', label: '可用', count: kpis.okCount },
    { id: 'failed', label: '失败', count: kpis.failedCount },
    { id: 'untested', label: '未测', count: kpis.untestedCount }
  ];

  return (
    <div className="space-y-3 text-xs">
      {/* Compact 5-Card KPI Summary Strip */}
      <ProxyKpiStrip
        kpis={kpis}
        vpnNodeCount={vpnNodes.filter((n) => !(n.isInfo || isInfoNode(n.name))).length}
        boundCloudCount={edgeInstances.filter((i) => Boolean(i.proxyLabel)).length}
      />

      {teamOperator && shareBlockedReason && (
        <div
          role="status"
          className="xiya-subtle px-3 py-2 border text-xs"
          style={{ background: 'var(--warning-soft)', borderColor: 'rgba(245, 158, 11, 0.35)' }}
        >
          {shareBlockedReason}
        </div>
      )}

      {/* Header Action Bar */}
      <ProxyToolbar
        proxiesCount={proxies.length}
        testingAll={testingAll}
        testingId={testingId}
        onTestAll={onTestAll}
        onOpenVpnImport={() => setVpnModalOpen(true)}
        onToggleImport={toggleImportPanel}
        onAddProxy={() => openProxyForm(null)}
      />

      <ProxyImportPanel
        open={showImport}
        proxies={proxies}
        onImportProxies={onImportProxies}
        onClose={() => setShowImport(false)}
      />

      {showAdd && (
        <ProxyForm
          key={formVersion}
          editing={editing}
          saving={saving}
          onSavingChange={setSaving}
          onSaveProxy={onSaveProxy}
          onClose={() => {
            setShowAdd(false);
            setEditing(null);
          }}
          onSaved={() => {
            setShowAdd(false);
            setEditing(null);
          }}
        />
      )}

      {/* Search & Status Filter Bar */}
      {proxies.length > 0 && (
        <ProxyFilterBar
          filterTabs={filterTabs}
          statusFilter={statusFilter}
          onStatusFilterChange={setStatusFilter}
          search={search}
          onSearchChange={setSearch}
        />
      )}

      {proxies.length === 0 ? (
        <div className="xiya-card p-8 text-center text-[var(--muted)]">
          暂无代理节点，点击右上角「一键导入」批量粘贴解析，或「手动添加」配置单条代理。
        </div>
      ) : filteredProxies.length === 0 ? (
        <div className="xiya-card p-8 text-center space-y-2.5">
          <div className="text-[var(--muted)]">没有匹配的代理节点</div>
          <button
            type="button"
            onClick={() => {
              setSearch('');
              setStatusFilter('all');
            }}
            className="xiya-btn xiya-btn-secondary px-3 py-1.5 cursor-pointer"
          >
            清除筛选
          </button>
        </div>
      ) : (
        <div className="xiya-card-elevated overflow-hidden">
          <div className="overflow-x-auto max-h-[calc(100vh-20rem)]">
            <table className="xiya-table w-full min-w-[740px] text-left border-collapse text-xs">
              <thead className="sticky top-0 bg-[var(--bg-elevated)]">
                <tr className="border-b border-[var(--border)] text-[var(--muted)]">
                  <th className="py-2.5 px-2.5 font-medium whitespace-nowrap">节点别名 / 地址</th>
                  <th className="py-2.5 px-2 font-medium whitespace-nowrap">协议</th>
                  <th className="py-2.5 px-2.5 font-medium whitespace-nowrap">国家 / 出口 IP</th>
                  <th className="py-2.5 px-2 font-medium whitespace-nowrap">测活延迟</th>
                  <th className="py-2.5 px-2 font-medium whitespace-nowrap">绑定环境 / 云手机</th>
                  <th className="py-2.5 px-2.5 font-medium whitespace-nowrap sticky right-0 z-[12] bg-[var(--bg-elevated)] border-l border-[var(--border)]/60" style={{ textAlign: 'right' }}>操作</th>
                </tr>
              </thead>
              <tbody>
                {filteredProxies.map((px) => (
                  <ProxyRow
                    key={px.id}
                    proxy={px}
                    boundCount={boundCounts.get(px.id) ?? 0}
                    boundPhones={boundPhonesByProxyId[px.id] ?? []}
                    teamResourceCreators={teamResourceCreators}
                    canShare={canShareProxy(px.id)}
                    shareDisabledReason={teamAdmin ? '' : shareBlockedReason}
                    allowCustomGroup={teamAdmin}
                    sharing={sharingProxyId === px.id}
                    shareGroup={shareGroup}
                    shareableGroups={shareableGroups}
                    sharingBusy={sharingBusy}
                    onShareGroupChange={setShareGroup}
                    onConfirmShare={(id) => {
                      void confirmShareProxy(id);
                    }}
                    onCancelShare={() => setSharingProxyId(null)}
                    onOpenSharePrompt={openSharePrompt}
                    isGlobalDefault={
                      !px.relay && globalDefault?.source === 'proxy' && globalDefault.id === px.id
                    }
                    onSetGlobalDefault={handleSetGlobalDefault}
                    onBindEdge={handleBindEdge}
                    onTest={handleTest}
                    testDisabled={testingAll || Boolean(testingId)}
                    testing={testingId === px.id}
                    editDisabled={saving}
                    onEdit={openProxyForm}
                    onDelete={onDeleteProxy}
                  />
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}
      <BindProxyToEdgeModal
        open={bindingEdgeProxy !== null || bindingVpnNode !== null}
        proxy={bindingEdgeProxy}
        vpnNode={bindingVpnNode}
        proxies={proxies.filter((p) => !p.relay)}
        vpnNodes={vpnNodes}
        probeQueue={probeQueueRef.current}
        onClose={() => {
          setBindingEdgeProxy(null);
          setBindingVpnNode(null);
          void reloadEdgeBindings();
        }}
        onGlobalDefaultChange={(def) => setGlobalDefault(def)}
        onNotify={(msg, tone) => {
          if (onNotify) onNotify(msg, tone);
        }}
      />
      <VpnSubscribeModal
        open={vpnModalOpen}
        onClose={() => setVpnModalOpen(false)}
        onSaved={(list, subs) => {
          setVpnNodes(list);
          setVpnSubs(subs);
        }}
        onNotify={(msg, tone) => {
          if (onNotify) onNotify(msg, tone);
        }}
      />
      <VpnNodesPanel
        nodes={vpnNodes}
        subscriptions={vpnSubs}
        globalDefault={globalDefault}
        boundPhonesByVpnId={boundPhonesByVpnId}
        onOpenImport={() => setVpnModalOpen(true)}
        onNodesChange={(nextNodes, nextSubs) => {
          setVpnNodes(nextNodes);
          if (nextSubs) setVpnSubs(nextSubs);
        }}
        onGlobalDefaultChange={(next) => setGlobalDefault(next)}
        onBindNodeToPhones={(node) => setBindingVpnNode(node)}
        onApplyGlobalToAllPhones={() => void handleApplyGlobalToAllPhones()}
        onRefreshSubscription={handleRefreshSubscription}
        onNotify={(msg, tone) => {
          if (onNotify) onNotify(msg, tone);
        }}
      />
    </div>
  );
}
