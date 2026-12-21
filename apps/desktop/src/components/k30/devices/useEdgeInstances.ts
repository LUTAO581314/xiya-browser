import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { api } from '../../../api';
import type { K30GlobalDefaultProxy, K30VpnNode } from '../../../utils/vpnParser';
import {
  BoundedProbeQueue,
  ProbeSequenceGuard,
  conflictsFromProbe,
  defaultBypassIpsForHost,
  enrichInstanceWithProxy,
  k30ProbeResultFromError,
  normalizeInstanceRow,
  normalizeProxyProbeResult,
  parseK30Error,
  probeKey,
  type K30HostConfig,
  type K30HostOverview,
  type K30InstanceAction,
  type K30InstanceView,
  type K30ProxyProbeResult
  ,
  type TeamRelayHostsResult
} from '../edgeUtils';
import {
  areEdgeHostListsEqual,
  areTeamRelayHostsEqual,
  mergeEdgeHostList,
  mergeEdgeThumbnails,
  runningEdgeInstances,
  selectEdgeActiveHostId,
  shouldAttemptAutoThumbnails,
  type EdgeLoadHostsOptions
} from '../edgeUiState';
import type { EdgeNotify, ScheduleProbeOptions } from './types';

const PROBE_CONCURRENCY = 2;

function probeCheckedAtValue(probe: K30ProxyProbeResult | null | undefined): number | null {
  const raw = probe?.checkedAt;
  return typeof raw === 'number' && Number.isFinite(raw) ? raw : null;
}

function conflictsSignature(conflicts: { kind: string; exitIp?: string | null; proxyId?: string | null; message: string }[]): string {
  return conflicts
    .map((c) => `${c.kind}|${c.exitIp ?? ''}|${c.proxyId ?? ''}|${c.message}`)
    .join('||');
}

function removeConflictSignatureIfUnused(
  notifiedByDb: Map<string, string>,
  notifiedSignatures: Set<string>,
  signature: string
): void {
  for (const value of notifiedByDb.values()) {
    if (value === signature) return;
  }
  notifiedSignatures.delete(signature);
}

function forgetConflictNotification(
  notifiedByDb: Map<string, string>,
  notifiedSignatures: Set<string>,
  dbId: string
): void {
  const previous = notifiedByDb.get(dbId);
  if (!previous) return;
  notifiedByDb.delete(dbId);
  removeConflictSignatureIfUnused(notifiedByDb, notifiedSignatures, previous);
}

export function useEdgeInstances(notify: EdgeNotify) {
  const [hosts, setHosts] = useState<K30HostConfig[]>([]);
  // 仅首次加载宿主机时展示加载占位；后台静默刷新不改变该状态
  const [initialLoadingHosts, setInitialLoadingHosts] = useState(true);
  const [relayHostsInfo, setRelayHostsInfo] = useState<TeamRelayHostsResult | null>(null);
  const [relayStatus, setRelayStatus] = useState<{
    enabled: boolean;
    connected: boolean;
    hostId: string;
  } | null>(null);
  const [activeHostId, setActiveHostId] = useState('');
  const [overview, setOverview] = useState<K30HostOverview | null>(null);
  const [instances, setInstances] = useState<K30InstanceView[]>([]);
  const [loadingOverview, setLoadingOverview] = useState(false);
  const [hostError, setHostError] = useState<string | null>(null);

  const [vpnNodes, setVpnNodes] = useState<K30VpnNode[]>([]);
  const [globalDefault, setGlobalDefault] = useState<K30GlobalDefaultProxy | null>(null);

  // Live thumbnails for grid view
  const [thumbnails, setThumbnails] = useState<Record<string, string>>({});
  const [loadingThumbs, setLoadingThumbs] = useState(false);

  // Menus & modals
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [busyProxyIds, setBusyProxyIds] = useState<string[]>([]);
  const [proxyProbes, setProxyProbes] = useState<Record<string, K30ProxyProbeResult>>({});
  const [probingIds, setProbingIds] = useState<string[]>([]);

  const [hostModalOpen, setHostModalOpen] = useState(false);
  const [editingHost, setEditingHost] = useState<K30HostConfig | null>(null);
  const [hostFormName, setHostFormName] = useState('');
  const [hostFormUrl, setHostFormUrl] = useState('http://192.168.1.106:18182');
  const [hostFormNote, setHostFormNote] = useState('');
  const [hostFormShare, setHostFormShare] = useState(false);
  const [savingHost, setSavingHost] = useState(false);

  const activeHost = useMemo(
    () => hosts.find((h) => h.id === activeHostId) ?? hosts[0] ?? null,
    [hosts, activeHostId]
  );
  const defaultBypassIps = useMemo(
    () => defaultBypassIpsForHost(activeHost?.baseUrl ?? ''),
    [activeHost?.baseUrl]
  );
  const activeHostKey = activeHost?.id ?? '';
  const activeHostIdRef = useRef<string>(activeHostKey);
  activeHostIdRef.current = activeHostKey;
  const notifyRef = useRef<EdgeNotify>(notify);
  notifyRef.current = notify;
  const initialLoadStartedRef = useRef(false);
  const loadHostsSeqRef = useRef(0);
  const overviewSeqRef = useRef(0);
  const instancesHostIdRef = useRef('');
  const thumbsAttemptedHostRef = useRef<string | null>(null);
  const thumbsRequestSeqRef = useRef(0);
  const notifiedConflictRef = useRef<Map<string, string>>(new Map());
  const notifiedConflictSignaturesRef = useRef<Set<string>>(new Set());
  const probeGuardRef = useRef<ProbeSequenceGuard | null>(null);
  if (!probeGuardRef.current) probeGuardRef.current = new ProbeSequenceGuard();
  const probeQueueRef = useRef<BoundedProbeQueue | null>(null);
  if (!probeQueueRef.current) probeQueueRef.current = new BoundedProbeQueue(PROBE_CONCURRENCY);

  const loadMeta = useCallback(async () => {
    try {
      const [vn, def, relay] = await Promise.all([
        api.k30ListVpnNodes().catch(() => [] as K30VpnNode[]),
        api.k30GetGlobalDefaultProxy().catch(() => null),
        api.getRelayStatus().catch(() => null)
      ]);
      setVpnNodes(vn);
      setGlobalDefault(def);
      setRelayStatus(
        relay
          ? {
              enabled: Boolean(relay.enabled),
              connected: Boolean(relay.connected),
              hostId: relay.hostId || ''
            }
          : null
      );
    } catch {
      // 忽略本地 VPN 读取错误
    }
  }, []);

  const loadHosts = useCallback(async (options: EdgeLoadHostsOptions = {}) => {
    const silent = options.silent === true;
    const seq = ++loadHostsSeqRef.current;
    if (!silent && !initialLoadStartedRef.current) {
      initialLoadStartedRef.current = true;
      setInitialLoadingHosts(true);
    }
    try {
      const [local, relay] = await Promise.all([
        api.k30ListHosts(),
        api.k30ListRelayHosts().catch((err: unknown): TeamRelayHostsResult => ({
          loggedIn: false,
          hosts: [],
          upgradeRequired: false,
          requiredVersion: '0.8.0',
          message: parseK30Error(err).message
        }))
      ]);
      if (seq !== loadHostsSeqRef.current) return;
      const list = mergeEdgeHostList(local, relay.hosts);
      setRelayHostsInfo((prev) => (areTeamRelayHostsEqual(prev, relay) ? prev : relay));
      // 内容未变化时保持原 hosts 数组引用，避免 activeHost 对象被替换导致下游抖动
      setHosts((prev) => (areEdgeHostListsEqual(prev, list) ? prev : list));
      setActiveHostId((prev) => selectEdgeActiveHostId(prev, list));
    } catch (err) {
      if (seq !== loadHostsSeqRef.current) return;
      notifyRef.current(`加载宿主机失败：${parseK30Error(err).message}`, 'error');
    } finally {
      if (!silent) setInitialLoadingHosts(false);
    }
  }, []);

  const loadOverview = useCallback(
    async (hostId: string) => {
      if (!hostId) {
        overviewSeqRef.current += 1;
        instancesHostIdRef.current = '';
        setOverview(null);
        setInstances([]);
        setLoadingOverview(false);
        return;
      }
      const seq = ++overviewSeqRef.current;
      setLoadingOverview(true);
      setHostError(null);
      try {
        const data = await api.k30HostOverview(hostId);
        if (seq !== overviewSeqRef.current) return;
        setOverview(data);
        const baseRows = (data.instances ?? []).map((raw) => normalizeInstanceRow(raw));
        // 并行读取每台实例的实时 cbs_proxy_get 状态
        const enriched = await Promise.all(
          baseRows.map(async (inst) => {
            try {
              const p = await api.k30ProxyGet(hostId, inst.dbId);
              return enrichInstanceWithProxy(inst, p);
            } catch {
              return inst;
            }
          })
        );
        if (seq !== overviewSeqRef.current) return;
        instancesHostIdRef.current = hostId;
        setInstances(enriched);
        setProxyProbes((prev) => {
          const next: Record<string, K30ProxyProbeResult> = {};
          for (const inst of enriched) {
            if (!inst.proxyLabel) continue;
            const existing = prev[inst.dbId];
            const latest = inst.latestProbe ?? null;
            if (existing) {
              const existingAt = probeCheckedAtValue(existing);
              const latestAt = probeCheckedAtValue(latest);
              next[inst.dbId] =
                latest && latestAt !== null && (existingAt === null || latestAt > existingAt)
                  ? latest
                  : existing;
            } else if (latest) {
              next[inst.dbId] = latest;
            }
          }
          return next;
        });
      } catch (err) {
        if (seq !== overviewSeqRef.current) return;
        instancesHostIdRef.current = hostId;
        setOverview(null);
        setInstances([]);
        setProxyProbes({});
        setHostError(parseK30Error(err).message);
      } finally {
        if (seq === overviewSeqRef.current) setLoadingOverview(false);
      }
    },
    []
  );

  useEffect(() => {
    void loadHosts();
    void loadMeta();
  }, [loadHosts, loadMeta]);

  useEffect(() => {
    if (activeHostId) {
      void loadOverview(activeHostId);
    }
  }, [activeHostId, loadOverview]);

  useEffect(() => {
    // 切换宿主机时清空拨测结果与排队任务，并使旧宿主机的在途拨测全部失效
    probeQueueRef.current?.clearPending();
    probeGuardRef.current?.setActiveHost(activeHostKey);
    notifiedConflictRef.current.clear();
    notifiedConflictSignaturesRef.current.clear();
    setProxyProbes({});
    setProbingIds([]);
    // 缩略图按宿主机维度重新尝试：清理旧宿主机画面缓存并重置自动尝试标记
    thumbsAttemptedHostRef.current = null;
    thumbsRequestSeqRef.current += 1;
    setThumbnails((prev) => (Object.keys(prev).length === 0 ? prev : {}));
    setLoadingThumbs(false);
  }, [activeHostKey]);

  useEffect(() => {
    return () => {
      probeQueueRef.current?.clearPending();
    };
  }, []);

  const fetchThumbnails = useCallback(
    async (list: K30InstanceView[], hostId: string) => {
      const running = runningEdgeInstances(list);
      if (running.length === 0) return;
      const seq = ++thumbsRequestSeqRef.current;
      setLoadingThumbs(true);
      const next: Record<string, string> = {};
      await Promise.all(
        running.map(async (inst) => {
          try {
            const resp = await api.k30Screenshot(hostId, inst.dbId);
            if (resp && typeof resp.dataUrl === 'string') {
              next[inst.dbId] = resp.dataUrl;
            }
          } catch {
            // 单台截屏失败不阻塞其他
          }
        })
      );
      if (seq !== thumbsRequestSeqRef.current || activeHostIdRef.current !== hostId) return;
      // 全部失败时 next 为空：保持原 thumbnails 引用，避免触发 grid effect 无限循环
      if (Object.keys(next).length > 0) {
        setThumbnails((prev) => mergeEdgeThumbnails(prev, next));
      }
      setLoadingThumbs(false);
    },
    []
  );

  /** 手动刷新缩略图（工具栏按钮）：始终执行，并重置自动尝试标记。 */
  const refreshThumbnails = useCallback(
    async (list: K30InstanceView[]) => {
      const hostId = activeHostIdRef.current;
      if (!hostId || instancesHostIdRef.current !== hostId) return;
      thumbsAttemptedHostRef.current = null;
      await fetchThumbnails(list, hostId);
    },
    [fetchThumbnails]
  );

  /** 宫格视图自动加载缩略图：每个宿主机（每次切换后/手动刷新后）最多自动尝试一次。 */
  const autoRefreshThumbnails = useCallback(
    async (list: K30InstanceView[]) => {
      const hostId = activeHostIdRef.current;
      if (!hostId || instancesHostIdRef.current !== hostId) return;
      if (
        !shouldAttemptAutoThumbnails(
          hostId,
          thumbsAttemptedHostRef.current,
          runningEdgeInstances(list).length
        )
      ) {
        return;
      }
      thumbsAttemptedHostRef.current = hostId;
      await fetchThumbnails(list, hostId);
    },
    [fetchThumbnails]
  );

  const handleAction = async (action: K30InstanceAction, dbIds: string[], label: string) => {
    if (!activeHost || dbIds.length === 0) return;
    setBusyKey(`${action}-${dbIds.join(',')}`);
    try {
      await api.k30InstanceAction(activeHost.id, action, dbIds);
      notify(`已提交「${label}」（${dbIds.length} 台）`, 'success');
      setTimeout(() => void loadOverview(activeHost.id), 1200);
    } catch (err) {
      notify(`${label}失败：${parseK30Error(err).message}`, 'error');
    } finally {
      setBusyKey(null);
    }
  };

  /** 清空指定云机当前显示的拨测结果（仅在调用方仍持有该 host 有效 token 时使用）。 */
  const clearProbeDisplay = useCallback((hostId: string, dbId: string) => {
    if (activeHostIdRef.current !== hostId) return;
    setProxyProbes((prev) => {
      if (!(dbId in prev)) return prev;
      const next = { ...prev };
      delete next[dbId];
      return next;
    });
    forgetConflictNotification(
      notifiedConflictRef.current,
      notifiedConflictSignaturesRef.current,
      dbId
    );
    setProbingIds((prev) => (prev.includes(dbId) ? prev.filter((id) => id !== dbId) : prev));
  }, []);

  const isProbeCurrent = useCallback((hostId: string, dbId: string, seq: number): boolean => {
    return (
      activeHostIdRef.current === hostId &&
      probeGuardRef.current?.isCurrent(hostId, dbId, seq) === true
    );
  }, []);

  /** 绑定/重绑开始时推进序号：使该云机此前所有在途拨测失效，并清除旧的“拨测中”占位。 */
  const beginBindProbe = useCallback((hostId: string, dbId: string): number => {
    const seq = probeGuardRef.current!.next(hostId, dbId);
    if (activeHostIdRef.current === hostId) {
      setProbingIds((prev) => (prev.includes(dbId) ? prev.filter((id) => id !== dbId) : prev));
    }
    return seq;
  }, []);

  /** 停止/清空代理：推进序号并重置该云机拨测状态。 */
  const resetProbe = useCallback(
    (hostId: string, dbId: string) => {
      probeGuardRef.current?.invalidate(hostId, dbId);
      clearProbeDisplay(hostId, dbId);
    },
    [clearProbeDisplay]
  );

  /** 通过页内共享有界队列（并发 2）发起真实出网拨测，并按 (hostId, dbId) 序号丢弃过期结果。 */
  const scheduleProbe = useCallback(
    (hostId: string, dbId: string, options: ScheduleProbeOptions = {}): void => {
      const { announce = false, force = false, label, seq: providedSeq } = options;
      if (!hostId || !dbId) {
        const invalid = k30ProbeResultFromError(
          JSON.stringify({ code: 'INVALID_INPUT', message: '宿主机或云机 ID 为空' })
        );
        if (dbId && activeHostIdRef.current === hostId) {
          setProxyProbes((prev) => ({ ...prev, [dbId]: invalid }));
        }
        if (announce) notifyRef.current('出网拨测失败：宿主机或云机 ID 为空', 'error');
        return;
      }
      const guard = probeGuardRef.current;
      const queue = probeQueueRef.current;
      if (!guard || !queue) return;
      // 显式拨测（未携带 bind token）先推进序号使旧在途结果失效；
      // 绑定后的自动拨测复用 bind 已推进的 seq，避免自我失效。
      const seq = providedSeq ?? guard.next(hostId, dbId);
      if (!isProbeCurrent(hostId, dbId, seq)) return;
      if (activeHostIdRef.current === hostId) {
        setProbingIds((prev) => (prev.includes(dbId) ? prev : [...prev, dbId]));
      }
      void queue
        .enqueue(
          probeKey(hostId, dbId),
          async () => {
            // 排队期间若被更新的绑定/停止/拨测或宿主切换作废，排到队首后直接跳过 RPC
            if (!isProbeCurrent(hostId, dbId, seq)) return;
            let result: K30ProxyProbeResult;
            let failureMessage: string | null = null;
            try {
              const raw = await api.k30ProxyProbeEgress(hostId, dbId);
              const parsed = normalizeProxyProbeResult(raw);
              if (!parsed) {
                failureMessage = 'k30_proxy_probe_egress 返回格式无法识别';
                result = k30ProbeResultFromError(
                  JSON.stringify({ code: 'INVALID_RESPONSE', message: failureMessage })
                );
              } else {
                result = parsed;
              }
            } catch (err) {
              const parsedErr = parseK30Error(err);
              failureMessage = parsedErr.message;
              result = k30ProbeResultFromError(err);
            }
            // 响应返回后再次校验：序号已推进或宿主已切换则丢弃，防止旧结果覆盖新状态
            if (!isProbeCurrent(hostId, dbId, seq)) return;
            setProxyProbes((prev) => ({ ...prev, [dbId]: result }));
            setProbingIds((prev) => prev.filter((id) => id !== dbId));
            const conflicts = conflictsFromProbe(result);
            if (conflicts.length > 0) {
              const signature = conflictsSignature(conflicts);
              const previous = notifiedConflictRef.current.get(dbId);
              if (previous && previous !== signature) {
                notifiedConflictRef.current.delete(dbId);
                removeConflictSignatureIfUnused(
                  notifiedConflictRef.current,
                  notifiedConflictSignaturesRef.current,
                  previous
                );
              }
              notifiedConflictRef.current.set(dbId, signature);
              if (!notifiedConflictSignaturesRef.current.has(signature)) {
                notifiedConflictSignaturesRef.current.add(signature);
                notifyRef.current(
                  `一机一 IP 告警${label ? `「${label}」` : ''}：${conflicts[0].message}${conflicts.length > 1 ? `（共 ${conflicts.length} 项）` : ''}`,
                  'error'
                );
              }
            } else {
              forgetConflictNotification(
                notifiedConflictRef.current,
                notifiedConflictSignaturesRef.current,
                dbId
              );
            }
            if (announce) {
              if (result.egressOk) {
                notifyRef.current(
                  `${label ? `「${label}」` : ''}出网已通${result.exitIp ? ` · ${result.exitIp}` : ''}`,
                  'success'
                );
              } else if (label) {
                if (failureMessage && result.error === 'INVALID_RESPONSE') {
                  notifyRef.current(`「${label}」出网拨测返回格式无法识别`, 'error');
                } else if (failureMessage) {
                  notifyRef.current(`「${label}」出网拨测失败：${failureMessage}`, 'error');
                } else {
                  notifyRef.current(`「${label}」出网不通 (${result.error || 'EGRESS_FAILED'})`, 'error');
                }
              } else {
                notifyRef.current(
                  `出网拨测失败：${failureMessage || result.error || 'EGRESS_FAILED'}`,
                  'error'
                );
              }
            }
          },
          { token: seq, force }
        )
        .catch((err: unknown) => {
          if (!isProbeCurrent(hostId, dbId, seq)) return;
          const failure = k30ProbeResultFromError(err);
          setProxyProbes((prev) => ({ ...prev, [dbId]: failure }));
          setProbingIds((prev) => prev.filter((id) => id !== dbId));
          if (announce) notifyRef.current(`出网拨测失败：${parseK30Error(err).message}`, 'error');
        });
    },
    [isProbeCurrent]
  );

  const openAddHost = () => {
    setEditingHost(null);
    setHostFormName('K30 边缘实机');
    setHostFormUrl('http://192.168.1.106:18182');
    setHostFormNote('');
    setHostFormShare(false);
    setHostModalOpen(true);
  };

  const openEditHost = (h: K30HostConfig) => {
    if (h.mode === 'team_relay') {
      notify('团队中继宿主机由对方管理，不能在本机编辑', 'info');
      return;
    }
    setEditingHost(h);
    setHostFormName(h.name);
    setHostFormUrl(h.baseUrl);
    setHostFormNote(h.note || '');
    setHostFormShare(Boolean(h.shareViaRelay));
    setHostModalOpen(true);
  };

  const handleSaveHost = async () => {
    if (editingHost?.mode === 'team_relay') {
      notify('团队中继宿主机不能在本机保存', 'error');
      return;
    }
    setSavingHost(true);
    try {
      await api.k30SaveHost({
        id: editingHost?.id ?? '',
        name: hostFormName.trim() || 'K30 边缘实机',
        baseUrl: hostFormUrl.trim(),
        note: hostFormNote.trim(),
        isDefault: editingHost?.isDefault ?? hosts.length === 0,
        shareViaRelay: hostFormShare
      });
      await loadHosts({ silent: true });
      setHostModalOpen(false);
      notify('宿主机配置已保存', 'success');
    } catch (err) {
      notify(`保存失败：${parseK30Error(err).message}`, 'error');
    } finally {
      setSavingHost(false);
    }
  };

  const handleDeleteHost = async () => {
    if (!activeHost) return;
    if (activeHost.mode === 'team_relay') {
      notify('团队中继宿主机由对方管理，不能在本机移除', 'info');
      return;
    }
    setBusyKey('delete-host');
    try {
      await api.k30DeleteHost(activeHost.id);
      setActiveHostId('');
      await loadHosts({ silent: true });
      notify('已移除宿主机', 'info');
    } catch (err) {
      notify(`移除失败：${parseK30Error(err).message}`, 'error');
    } finally {
      setBusyKey(null);
    }
  };

  const setHostRelayShare = async (host: K30HostConfig, share: boolean) => {
    if (host.mode === 'team_relay') return;
    setBusyKey(`share-${host.id}`);
    try {
      await api.k30SaveHost({
        id: host.id,
        name: host.name,
        baseUrl: host.baseUrl,
        note: host.note || '',
        isDefault: host.isDefault,
        shareViaRelay: share
      });
      await loadHosts({ silent: true });
      notify(share ? '已开启团队中继共享（依赖本机在线与反向中继）' : '已关闭团队中继共享', 'success');
    } catch (err) {
      notify(`更新共享开关失败：${parseK30Error(err).message}`, 'error');
    } finally {
      setBusyKey(null);
    }
  };

  return {
    hosts,
    initialLoadingHosts,
    // 兼容旧调用方：loadingHosts 仅代表初始加载态
    loadingHosts: initialLoadingHosts,
    relayHostsInfo,
    relayStatus,
    activeHostId,
    setActiveHostId,
    overview,
    instances,
    loadingOverview,
    hostError,
    vpnNodes,
    globalDefault,
    thumbnails,
    loadingThumbs,
    busyKey,
    busyProxyIds,
    setBusyProxyIds,
    proxyProbes,
    setProxyProbes,
    probingIds,
    setProbingIds,
    activeHost,
    defaultBypassIps,
    loadMeta,
    loadHosts,
    loadOverview,
    refreshThumbnails,
    autoRefreshThumbnails,
    handleAction,
    clearProbeDisplay,
    isProbeCurrent,
    beginBindProbe,
    resetProbe,
    scheduleProbe,
    hostModalOpen,
    setHostModalOpen,
    editingHost,
    hostFormName,
    setHostFormName,
    hostFormUrl,
    setHostFormUrl,
    hostFormNote,
    setHostFormNote,
    hostFormShare,
    setHostFormShare,
    savingHost,
    openAddHost,
    openEditHost,
    handleSaveHost,
    handleDeleteHost,
    setHostRelayShare
  };
}
