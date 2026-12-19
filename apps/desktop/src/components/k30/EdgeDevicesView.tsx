import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  ArrowUpDown,
  ChevronDown,
  ClipboardCopy,
  Copy,
  HardDrive,
  LayoutGrid,
  List,
  Loader2,
  MapPin,
  MoreHorizontal,
  Package,
  Pencil,
  Play,
  Plus,
  Radio,
  RefreshCw,
  RotateCw,
  Search,
  Server,
  ShieldOff,
  Sliders,
  Smartphone,
  Square,
  Star,
  Terminal,
  Trash2,
  Upload
} from 'lucide-react';
import { api } from '../../api';
import type { ProxyView } from '../../types';
import {
  k30ProtocolWarning,
  isInfoNode,
  isK30SupportedProtocol,
  type K30GlobalDefaultProxy,
  type K30VpnNode
} from '../../utils/vpnParser';
import CreateEdgeInstanceModal from './CreateEdgeInstanceModal';
import { EdgeBatchOpsModal, type BatchOpMode } from './EdgeBatchOpsModal';
import { EdgeNodePicker } from './EdgeNodePicker';
import { EdgeStreamWorkbench } from './EdgeStreamWorkbench';
import EdgeProxyModal from './EdgeProxyModal';
import { HostKpiGrid, SwapWarningBanner } from './EdgeHostSummary';
import { ProxyEgressBadge } from './EdgeProxyStatusBar';
import {
  BoundedProbeQueue,
  ProbeSequenceGuard,
  buildK30ProxyRequestFromVpnNode,
  buildVmosMcpConfigSnippet,
  computeK30ProxyStatus,
  defaultBypassIpsForHost,
  enrichInstanceWithProxy,
  extractHostIp,
  k30ProbeResultFromError,
  matchInstanceToNode,
  normalizeInstanceRow,
  normalizeProxyProbeResult,
  parseK30Error,
  probeKey,
  readK30SwapStatus,
  statusTone,
  unwrapEnvelope,
  unwrapK30SystemInfo,
  type K30HostConfig,
  type K30HostOverview,
  type K30InstanceAction,
  type K30InstanceView,
  type K30ProxyProbeResult,
  type K30ProxyStatusView
} from './edgeUtils';

interface EdgeDevicesViewProps {
  proxies: ProxyView[];
  onNotify?: (msg: string, tone?: 'info' | 'success' | 'error') => void;
}

type SortKey = 'userName' | 'createdAt' | 'status';
const PROBE_CONCURRENCY = 2;

interface ScheduleProbeOptions {
  announce?: boolean;
  force?: boolean;
  label?: string;
  seq?: number;
}

export function EdgeDevicesView({ proxies, onNotify }: EdgeDevicesViewProps) {
  const notify = useCallback(
    (msg: string, tone: 'info' | 'success' | 'error' = 'info') => {
      onNotify?.(msg, tone);
    },
    [onNotify]
  );

  const [hosts, setHosts] = useState<K30HostConfig[]>([]);
  const [loadingHosts, setLoadingHosts] = useState(true);
  const [activeHostId, setActiveHostId] = useState('');
  const [overview, setOverview] = useState<K30HostOverview | null>(null);
  const [instances, setInstances] = useState<K30InstanceView[]>([]);
  const [loadingOverview, setLoadingOverview] = useState(false);
  const [hostError, setHostError] = useState<string | null>(null);

  const [vpnNodes, setVpnNodes] = useState<K30VpnNode[]>([]);
  const [globalDefault, setGlobalDefault] = useState<K30GlobalDefaultProxy | null>(null);

  // Filters & view
  const [search, setSearch] = useState('');
  const [statusFilter, setStatusFilter] = useState<'all' | 'running' | 'stopped'>('all');
  const [typeFilter, setTypeFilter] = useState<'all' | 'real' | 'virtual'>('all');
  const [proxyFilter, setProxyFilter] = useState<'all' | 'bound' | 'unbound'>('all');
  const [sortKey, setSortKey] = useState<SortKey>('userName');
  const [sortAsc, setSortAsc] = useState(true);
  const [viewMode, setViewMode] = useState<'table' | 'grid'>('table');
  const [selectedIds, setSelectedIds] = useState<string[]>([]);

  // Live thumbnails for grid view
  const [thumbnails, setThumbnails] = useState<Record<string, string>>({});
  const [loadingThumbs, setLoadingThumbs] = useState(false);

  // Menus & modals
  const [batchMenuOpen, setBatchMenuOpen] = useState(false);
  const batchMenuRef = useRef<HTMLDivElement>(null);
  const [rowMenuId, setRowMenuId] = useState<string | null>(null);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [busyProxyIds, setBusyProxyIds] = useState<string[]>([]);
  const [proxyProbes, setProxyProbes] = useState<Record<string, K30ProxyProbeResult>>({});
  const [probingIds, setProbingIds] = useState<string[]>([]);

  const [hostModalOpen, setHostModalOpen] = useState(false);
  const [editingHost, setEditingHost] = useState<K30HostConfig | null>(null);
  const [hostFormName, setHostFormName] = useState('');
  const [hostFormUrl, setHostFormUrl] = useState('http://192.168.1.106:18182');
  const [hostFormNote, setHostFormNote] = useState('');
  const [savingHost, setSavingHost] = useState(false);

  const [createModalOpen, setCreateModalOpen] = useState(false);
  const [proxyModalTarget, setProxyModalTarget] = useState<K30InstanceView | null>(null);
  const [workbenchOpen, setWorkbenchOpen] = useState(false);
  const [workbenchDbIds, setWorkbenchDbIds] = useState<string[]>([]);
  const [workbenchGroupControl, setWorkbenchGroupControl] = useState(false);
  const [batchOpMode, setBatchOpMode] = useState<BatchOpMode | null>(null);
  const [batchOpTargets, setBatchOpTargets] = useState<K30InstanceView[]>([]);
  const [confirmStopProxyIds, setConfirmStopProxyIds] = useState<string[] | null>(null);
  const [confirmDeleteIds, setConfirmDeleteIds] = useState<string[] | null>(null);
  const [assignAllOpen, setAssignAllOpen] = useState(false);
  const [assignMode, setAssignMode] = useState<'single' | 'roundRobin'>('roundRobin');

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
  const probeGuardRef = useRef<ProbeSequenceGuard | null>(null);
  if (!probeGuardRef.current) probeGuardRef.current = new ProbeSequenceGuard();
  const probeQueueRef = useRef<BoundedProbeQueue | null>(null);
  if (!probeQueueRef.current) probeQueueRef.current = new BoundedProbeQueue(PROBE_CONCURRENCY);

  const loadMeta = useCallback(async () => {
    try {
      const [vn, def] = await Promise.all([
        api.k30ListVpnNodes().catch(() => [] as K30VpnNode[]),
        api.k30GetGlobalDefaultProxy().catch(() => null)
      ]);
      setVpnNodes(vn);
      setGlobalDefault(def);
    } catch {
      // 忽略本地 VPN 读取错误
    }
  }, []);

  const loadHosts = useCallback(async () => {
    setLoadingHosts(true);
    try {
      const list = await api.k30ListHosts();
      setHosts(list);
      setActiveHostId((prev) => {
        if (prev && list.some((h) => h.id === prev)) return prev;
        return list.find((h) => h.isDefault)?.id ?? list[0]?.id ?? '';
      });
    } catch (err) {
      notify(`加载宿主机失败：${parseK30Error(err).message}`, 'error');
    } finally {
      setLoadingHosts(false);
    }
  }, [notify]);

  const loadOverview = useCallback(
    async (hostId: string) => {
      if (!hostId) {
        setOverview(null);
        setInstances([]);
        return;
      }
      setLoadingOverview(true);
      setHostError(null);
      try {
        const data = await api.k30HostOverview(hostId);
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
        setInstances(enriched);
        setProxyProbes((prev) => {
          const next: Record<string, K30ProxyProbeResult> = {};
          for (const inst of enriched) {
            if (inst.proxyLabel && prev[inst.dbId]) next[inst.dbId] = prev[inst.dbId];
          }
          return next;
        });
      } catch (err) {
        setOverview(null);
        setInstances([]);
        setProxyProbes({});
        setHostError(parseK30Error(err).message);
      } finally {
        setLoadingOverview(false);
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
    setProxyProbes({});
    setProbingIds([]);
  }, [activeHostKey]);

  useEffect(() => {
    return () => {
      probeQueueRef.current?.clearPending();
    };
  }, []);

  useEffect(() => {
    const onClickOutside = (e: MouseEvent) => {
      if (batchMenuRef.current && !batchMenuRef.current.contains(e.target as Node)) {
        setBatchMenuOpen(false);
      }
      if (!(e.target as HTMLElement)?.closest('[data-row-menu]')) {
        setRowMenuId(null);
      }
    };
    window.addEventListener('mousedown', onClickOutside);
    return () => window.removeEventListener('mousedown', onClickOutside);
  }, []);

  const refreshThumbnails = useCallback(
    async (list: K30InstanceView[]) => {
      if (!activeHost) return;
      const running = list.filter((i) => i.status === 'running');
      if (running.length === 0) return;
      setLoadingThumbs(true);
      const next: Record<string, string> = {};
      await Promise.all(
        running.map(async (inst) => {
          try {
            const resp = await api.k30Screenshot(activeHost.id, inst.dbId);
            if (resp && typeof resp.dataUrl === 'string') {
              next[inst.dbId] = resp.dataUrl;
            }
          } catch {
            // 单台截屏失败不阻塞其他
          }
        })
      );
      setThumbnails((prev) => ({ ...prev, ...next }));
      setLoadingThumbs(false);
    },
    [activeHost]
  );

  useEffect(() => {
    if (viewMode === 'grid' && instances.length > 0 && Object.keys(thumbnails).length === 0) {
      void refreshThumbnails(instances);
    }
  }, [viewMode, instances, thumbnails, refreshThumbnails]);

  const filteredInstances = useMemo(() => {
    const kw = search.trim().toLowerCase();
    const list = instances.filter((inst) => {
      if (statusFilter === 'running' && inst.status !== 'running') return false;
      if (statusFilter === 'stopped' && inst.status !== 'stopped' && inst.status !== 'exited') {
        return false;
      }
      if (typeFilter === 'real' && inst.deviceType !== 'real') return false;
      if (typeFilter === 'virtual' && inst.deviceType === 'real') return false;
      if (proxyFilter === 'bound' && !inst.proxyLabel) return false;
      if (proxyFilter === 'unbound' && inst.proxyLabel) return false;
      if (kw) {
        const hay = `${inst.userName} ${inst.dbId} ${inst.ip} ${inst.adbPort} ${inst.adiName} ${inst.proxyLabel}`.toLowerCase();
        if (!hay.includes(kw)) return false;
      }
      return true;
    });
    return [...list].sort((a, b) => {
      const av = (a[sortKey] ?? '').toLowerCase();
      const bv = (b[sortKey] ?? '').toLowerCase();
      return sortAsc ? av.localeCompare(bv) : bv.localeCompare(av);
    });
  }, [instances, search, statusFilter, typeFilter, proxyFilter, sortKey, sortAsc]);

  const selectedInstances = useMemo(
    () => instances.filter((i) => selectedIds.includes(i.dbId)),
    [instances, selectedIds]
  );

  const proxyStatusByDbId = useMemo(() => {
    const map: Record<string, K30ProxyStatusView> = {};
    for (const inst of instances) {
      if (!inst.proxyLabel) continue;
      map[inst.dbId] = computeK30ProxyStatus(proxyProbes[inst.dbId], {
        engineType: inst.proxyEngineType,
        appliedRev: inst.proxyAppliedRev
      });
    }
    return map;
  }, [instances, proxyProbes]);

  // 解包 { code, data } —— 修复此前 KPI 全显示 `-` 的 Bug
  const sysInfo = unwrapK30SystemInfo(overview?.systemInfo);
  const swapStatus = readK30SwapStatus(overview?.systemInfo);
  const hbData = unwrapEnvelope(overview?.heartbeat);
  const storageStatus = unwrapEnvelope(overview?.storageStatus);
  const hostIp = activeHost ? extractHostIp(activeHost.baseUrl) : '';

  const cbsVersion = String(sysInfo?.cbs_version ?? hbData?.version ?? '-');
  const kernelVersion = String(sysInfo?.kernel_version ?? '-');
  const imagesEmpty = overview !== null && overview.images.length === 0;
  const ssdUnmounted = storageStatus !== null && storageStatus.mounted === false;

  const toggleSort = (key: SortKey) => {
    if (sortKey === key) {
      setSortAsc((v) => !v);
    } else {
      setSortKey(key);
      setSortAsc(true);
    }
  };

  const toggleSelect = (dbId: string) => {
    setSelectedIds((prev) =>
      prev.includes(dbId) ? prev.filter((id) => id !== dbId) : [...prev, dbId]
    );
  };

  const selectAllVisible = () => {
    setSelectedIds(filteredInstances.map((i) => i.dbId));
  };

  const invertSelection = () => {
    const visible = filteredInstances.map((i) => i.dbId);
    setSelectedIds(visible.filter((id) => !selectedIds.includes(id)));
  };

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
        if (announce) notify('出网拨测失败：宿主机或云机 ID 为空', 'error');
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
            if (announce) {
              if (result.egressOk) {
                notify(
                  `${label ? `「${label}」` : ''}出网已通${result.exitIp ? ` · ${result.exitIp}` : ''}`,
                  'success'
                );
              } else if (label) {
                if (failureMessage && result.error === 'INVALID_RESPONSE') {
                  notify(`「${label}」出网拨测返回格式无法识别`, 'error');
                } else if (failureMessage) {
                  notify(`「${label}」出网拨测失败：${failureMessage}`, 'error');
                } else {
                  notify(`「${label}」出网不通 (${result.error || 'EGRESS_FAILED'})`, 'error');
                }
              } else {
                notify(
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
          if (announce) notify(`出网拨测失败：${parseK30Error(err).message}`, 'error');
        });
    },
    [isProbeCurrent, notify]
  );

  const bindProxyToPhone = async (dbId: string, proxy: ProxyView) => {
    if (!activeHost) return;
    const hostId = activeHost.id;
    const bypass = defaultBypassIps;
    const bindSeq = beginBindProbe(hostId, dbId);
    setBusyProxyIds((prev) => [...prev, dbId]);
    try {
      await api.k30ProxySetFromXiya(hostId, dbId, proxy.id, null, bypass, []);
      if (isProbeCurrent(hostId, dbId, bindSeq)) clearProbeDisplay(hostId, dbId);
      notify(`已绑定「${proxy.label}」，正在拨测出网…`, 'success');
      await loadOverview(hostId);
      scheduleProbe(hostId, dbId, { seq: bindSeq });
    } catch (err) {
      const parsed = parseK30Error(err);
      if (parsed.code === 'LEGACY_PROXY_CONFLICT') {
        notify('检测到旧版代理，请点击「更多/绑代理」一键切换', 'error');
      } else if (parsed.code === 'PROXY_CLEARED_REBIND_FAILED') {
        if (isProbeCurrent(hostId, dbId, bindSeq)) {
          setProxyProbes((prev) => ({
            ...prev,
            [dbId]: k30ProbeResultFromError(
              JSON.stringify({ code: parsed.code, message: parsed.message })
            ),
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
      await api.k30ProxySet(hostId, dbId, buildK30ProxyRequestFromVpnNode(node, null, bypass));
      if (isProbeCurrent(hostId, dbId, bindSeq)) clearProbeDisplay(hostId, dbId);
      notify(`已绑定「${node.name}」，正在拨测出网…`, 'success');
      await loadOverview(hostId);
      scheduleProbe(hostId, dbId, { seq: bindSeq });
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
          await api.k30ProxySet(hostId, dbId, buildK30ProxyRequestFromVpnNode(v, null, bypass));
        } else {
          const p = proxies.find((x) => x.id === globalDefault.id);
          if (!p) throw new Error('全局代理节点已不存在');
          await api.k30ProxySetFromXiya(
            hostId,
            dbId,
            p.id,
            globalDefault.transitProxyId || null,
            bypass,
            []
          );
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
        '没有可用于分配的 K30 兼容代理或 VPN 节点（anytls 已确认不可用、trojan 为实验性未验证，均自动跳过）',
        'error'
      );
      return;
    }
    setAssignAllOpen(false);
    let ok = 0;
    let fail = 0;
    const bound: Array<{ dbId: string; seq: number }> = [];
    for (let i = 0; i < targets.length; i++) {
      const inst = targets[i];
      const item = assignMode === 'single' ? compatPool[0] : compatPool[i % compatPool.length];
      const bindSeq = beginBindProbe(hostId, inst.dbId);
      try {
        if (item.kind === 'proxy') {
          await api.k30ProxySetFromXiya(hostId, inst.dbId, item.p.id, null, bypass, []);
        } else {
          await api.k30ProxySet(
            hostId,
            inst.dbId,
            buildK30ProxyRequestFromVpnNode(item.v, null, bypass)
          );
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
    await loadOverview(hostId);
    for (const item of bound) scheduleProbe(hostId, item.dbId, { seq: item.seq });
  };

  const copyText = async (text: string, label: string) => {
    try {
      await navigator.clipboard.writeText(text);
      notify(`已复制${label}`, 'success');
    } catch {
      notify('复制失败，请检查剪贴板权限', 'error');
    }
  };

  const openAddHost = () => {
    setEditingHost(null);
    setHostFormName('K30 边缘实机');
    setHostFormUrl('http://192.168.1.106:18182');
    setHostFormNote('');
    setHostModalOpen(true);
  };

  const openEditHost = (h: K30HostConfig) => {
    setEditingHost(h);
    setHostFormName(h.name);
    setHostFormUrl(h.baseUrl);
    setHostFormNote(h.note || '');
    setHostModalOpen(true);
  };

  const handleSaveHost = async () => {
    setSavingHost(true);
    try {
      const saved = await api.k30SaveHost({
        id: editingHost?.id ?? '',
        name: hostFormName.trim() || 'K30 边缘实机',
        baseUrl: hostFormUrl.trim(),
        note: hostFormNote.trim(),
        isDefault: editingHost?.isDefault ?? hosts.length === 0
      });
      setHosts(saved);
      setHostModalOpen(false);
      if (!activeHostId && saved[0]) setActiveHostId(saved[0].id);
      notify('宿主机配置已保存', 'success');
    } catch (err) {
      notify(`保存失败：${parseK30Error(err).message}`, 'error');
    } finally {
      setSavingHost(false);
    }
  };

  const handleDeleteHost = async () => {
    if (!activeHost) return;
    setBusyKey('delete-host');
    try {
      const next = await api.k30DeleteHost(activeHost.id);
      setHosts(next);
      setActiveHostId(next[0]?.id ?? '');
      notify('已移除宿主机', 'info');
    } catch (err) {
      notify(`移除失败：${parseK30Error(err).message}`, 'error');
    } finally {
      setBusyKey(null);
    }
  };

  const openBatchOp = (mode: BatchOpMode, targets: K30InstanceView[]) => {
    setBatchMenuOpen(false);
    setRowMenuId(null);
    if (targets.length === 0) {
      notify('请先勾选至少一台云手机', 'info');
      return;
    }
    setBatchOpTargets(targets);
    setBatchOpMode(mode);
  };

  if (!loadingHosts && hosts.length === 0) {
    return (
      <div className="py-12 flex items-center justify-center">
        <div className="xiya-card-elevated max-w-md w-full p-8 text-center space-y-4">
          <div className="mx-auto w-12 h-12 rounded-2xl flex items-center justify-center bg-[var(--bg-subtle)] text-[var(--accent)]">
            <Server className="w-6 h-6" />
          </div>
          <div className="space-y-1">
            <h2 className="text-base font-semibold text-[var(--text)]">接入第一台 VMOS Edge K30</h2>
            <p className="text-xs text-[var(--muted)]">
              配置局域网内 K30 边缘实机地址（如 http://192.168.1.106:18182），即可统一管理虚拟 Android 云手机与一机一 IP 透明代理。
            </p>
          </div>
          <button type="button" className="xiya-btn xiya-btn-primary cursor-pointer" onClick={openAddHost}>
            <Plus className="w-4 h-4" />
            添加宿主机
          </button>
        </div>
        {hostModalOpen && (
          <HostModal
            editing={editingHost}
            name={hostFormName}
            url={hostFormUrl}
            note={hostFormNote}
            saving={savingHost}
            onName={setHostFormName}
            onUrl={setHostFormUrl}
            onNote={setHostFormNote}
            onCancel={() => setHostModalOpen(false)}
            onSave={() => void handleSaveHost()}
          />
        )}
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-3 min-w-0">
      {/* 顶部宿主机与 KPI 栏 */}
      <div className="xiya-card-elevated p-3.5 space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            <Server className="w-4 h-4 text-[var(--accent)]" />
            <select
              value={activeHost?.id ?? ''}
              onChange={(e) => setActiveHostId(e.target.value)}
              className="rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 text-xs font-medium text-[var(--text)]"
            >
              {hosts.map((h) => (
                <option key={h.id} value={h.id}>
                  {h.name} ({h.baseUrl})
                </option>
              ))}
            </select>
            <span className="xiya-badge inline-flex items-center gap-1.5 text-[11px]">
              <span
                className={`xiya-status-dot ${overview?.online ? 'xiya-status-dot-live' : ''}`}
                style={{ background: overview?.online ? 'var(--success)' : 'var(--danger)' }}
              />
              {loadingOverview ? '探测中...' : overview?.online ? '在线' : '离线'}
            </span>
            {overview && (
              <span className="text-[11px] font-mono text-[var(--muted)]">
                CBS {cbsVersion} · Kernel {kernelVersion}
              </span>
            )}
          </div>
          <div className="flex items-center gap-1.5">
            <button type="button" className="xiya-btn xiya-btn-secondary text-xs cursor-pointer" onClick={openAddHost}>
              <Plus className="w-3.5 h-3.5" />
              添加宿主机
            </button>
            {activeHost && (
              <>
                <button
                  type="button"
                  className="xiya-btn xiya-btn-ghost p-1.5 cursor-pointer"
                  title="编辑宿主机"
                  onClick={() => openEditHost(activeHost)}
                >
                  <Pencil className="w-3.5 h-3.5" />
                </button>
                <button
                  type="button"
                  className="xiya-btn xiya-btn-ghost p-1.5 text-[var(--danger)] cursor-pointer"
                  title="移除宿主机"
                  disabled={busyKey === 'delete-host'}
                  onClick={() => void handleDeleteHost()}
                >
                  <Trash2 className="w-3.5 h-3.5" />
                </button>
              </>
            )}
          </div>
        </div>

        {/* KPI 条（已修复 systemInfo.data 解包，附资源水位条） */}
        <HostKpiGrid sysInfo={sysInfo} instances={instances} />

        <SwapWarningBanner warning={swapStatus.warning} totalMb={swapStatus.totalMb} />

        {/* 全局默认节点条 */}
        {globalDefault && (
          <div className="rounded-lg border border-[var(--accent)]/35 bg-[var(--accent)]/10 px-3 py-1.5 flex flex-wrap items-center justify-between gap-2 text-xs">
            <div className="flex items-center gap-1.5">
              <Star className="w-3.5 h-3.5 text-[var(--accent)] fill-[var(--accent)]" />
              <span className="text-[var(--muted)]">全局默认节点：</span>
              <span className="font-medium text-[var(--text)]">{globalDefault.label}</span>
            </div>
            <div className="flex items-center gap-1.5">
              {selectedIds.length > 0 && (
                <button
                  type="button"
                  className="xiya-btn xiya-btn-secondary py-1 px-2 text-[11px] cursor-pointer"
                  onClick={() => void handleApplyGlobal(selectedIds)}
                >
                  应用到已选（{selectedIds.length}）
                </button>
              )}
              <button
                type="button"
                className="xiya-btn xiya-btn-primary py-1 px-2 text-[11px] cursor-pointer"
                onClick={() => void handleApplyGlobal(instances.map((i) => i.dbId))}
              >
                应用到全部（{instances.length}）
              </button>
            </div>
          </div>
        )}

        {hostError && (
          <div className="rounded-lg border border-[var(--danger)]/40 bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)] flex items-center gap-2">
            <AlertTriangle className="w-4 h-4 shrink-0" />
            <span>连接 K30 失败：{hostError}</span>
          </div>
        )}
        {imagesEmpty && (
          <div className="rounded-lg border border-[var(--warning)]/40 bg-[var(--warning-soft)] px-3 py-2 text-xs text-[var(--warning)] flex items-center gap-2">
            <AlertTriangle className="w-4 h-4 shrink-0" />
            <span>尚未导入 Android 系统镜像，请先通过 VMOS Edge 或 /v1/import_image 导入后再创建云机。</span>
          </div>
        )}
        {ssdUnmounted && (
          <div className="rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-3 py-1.5 text-[11px] text-[var(--muted)] flex items-center gap-2">
            <HardDrive className="w-3.5 h-3.5 shrink-0" />
            <span>独立 SSD 未挂载，当前处于 trial 存储模式（{String(storageStatus?.root ?? '/userdata/cbs_lv')}）。</span>
          </div>
        )}
      </div>

      {/* VMOS 风格选择与批量操作栏 */}
      <div className="xiya-card-elevated px-3 py-2 flex flex-wrap items-center justify-between gap-2 text-xs">
        <div className="flex flex-wrap items-center gap-2">
          <button type="button" className="hover:text-[var(--accent)] cursor-pointer" onClick={selectAllVisible}>
            全选
          </button>
          <button type="button" className="hover:text-[var(--accent)] cursor-pointer" onClick={invertSelection}>
            反选
          </button>
          <span className="font-mono text-[var(--accent)] font-medium">{selectedIds.length} 已选</span>
          {selectedIds.length > 0 && (
            <button
              type="button"
              className="text-[var(--muted)] hover:text-[var(--text)] cursor-pointer"
              onClick={() => setSelectedIds([])}
            >
              取消选择
            </button>
          )}

          {/* 批量操作下拉菜单 */}
          <div className="relative" ref={batchMenuRef}>
            <button
              type="button"
              className="xiya-btn xiya-btn-secondary py-1 px-2.5 text-xs cursor-pointer"
              onClick={() => setBatchMenuOpen((v) => !v)}
            >
              <Sliders className="w-3.5 h-3.5" />
              批量操作
              <ChevronDown className="w-3.5 h-3.5" />
            </button>
            {batchMenuOpen && (
              <div className="absolute left-0 top-full mt-1.5 z-40 w-[440px] max-w-[90vw] rounded-xl border border-[var(--border)] bg-[var(--bg-elevated)] shadow-2xl p-3 space-y-2.5">
                <div className="flex items-center justify-between gap-2 text-[11px] text-[var(--muted)]">
                  <span>
                    作用于：{selectedIds.length > 0 ? `已选 ${selectedIds.length} 台云手机` : '当前未勾选云手机'}
                  </span>
                  {selectedIds.length === 0 && instances.some((i) => i.status === 'running') && (
                    <button
                      type="button"
                      className="text-[var(--accent)] hover:underline cursor-pointer font-medium"
                      onClick={() =>
                        setSelectedIds(
                          instances.filter((i) => i.status === 'running').map((i) => i.dbId)
                        )
                      }
                    >
                      一键全选运行中（{instances.filter((i) => i.status === 'running').length} 台）
                    </button>
                  )}
                </div>
                <MenuGroup title="生命周期">
                  <MenuBtn icon={<Play className="w-3.5 h-3.5" />} label="启动云机" onClick={() => { setBatchMenuOpen(false); void handleAction('run', selectedIds, '启动'); }} disabled={selectedIds.length === 0} />
                  <MenuBtn icon={<RotateCw className="w-3.5 h-3.5" />} label="重启云机" onClick={() => { setBatchMenuOpen(false); void handleAction('reboot', selectedIds, '重启'); }} disabled={selectedIds.length === 0} />
                  <MenuBtn icon={<Square className="w-3.5 h-3.5" />} label="关闭云机" onClick={() => { setBatchMenuOpen(false); void handleAction('stop', selectedIds, '关闭'); }} disabled={selectedIds.length === 0} />
                  <MenuBtn icon={<RefreshCw className="w-3.5 h-3.5" />} label="一键新机" onClick={() => { setBatchMenuOpen(false); void handleAction('replace_devinfo', selectedIds, '一键新机'); }} disabled={selectedIds.length === 0} />
                  <MenuBtn icon={<Copy className="w-3.5 h-3.5" />} label="克隆云机" onClick={() => openBatchOp('clone', selectedInstances.slice(0, 1))} disabled={selectedIds.length !== 1} />
                  <MenuBtn icon={<RotateCw className="w-3.5 h-3.5" />} label="重置云机" onClick={() => { setBatchMenuOpen(false); void handleAction('reset', selectedIds, '重置'); }} disabled={selectedIds.length === 0} />
                  <MenuBtn icon={<Trash2 className="w-3.5 h-3.5 text-[var(--danger)]" />} label="删除云机" danger onClick={() => { setBatchMenuOpen(false); if (selectedIds.length) setConfirmDeleteIds(selectedIds); }} disabled={selectedIds.length === 0} />
                </MenuGroup>
                <MenuGroup title="网络代理">
                  <MenuBtn icon={<Server className="w-3.5 h-3.5" />} label="一键分配节点" onClick={() => { setBatchMenuOpen(false); setAssignAllOpen(true); }} disabled={instances.length === 0} />
                  <MenuBtn icon={<Star className="w-3.5 h-3.5" />} label="应用全局默认" onClick={() => { setBatchMenuOpen(false); void handleApplyGlobal(selectedIds.length ? selectedIds : instances.map((i) => i.dbId)); }} disabled={!globalDefault} />
                  <MenuBtn icon={<ShieldOff className="w-3.5 h-3.5 text-[var(--danger)]" />} label="关闭代理(直连)" danger onClick={() => { setBatchMenuOpen(false); if (selectedIds.length) setConfirmStopProxyIds(selectedIds); }} disabled={selectedIds.length === 0} />
                </MenuGroup>
                <MenuGroup title="运维操控（真实 K30 API）">
                  <MenuBtn icon={<Terminal className="w-3.5 h-3.5" />} label="执行命令" onClick={() => openBatchOp('shell', selectedInstances)} disabled={selectedIds.length === 0} />
                  <MenuBtn icon={<Package className="w-3.5 h-3.5" />} label="批量安装 APK" onClick={() => openBatchOp('apk', selectedInstances)} disabled={selectedIds.length === 0} />
                  <MenuBtn icon={<Upload className="w-3.5 h-3.5" />} label="批量上传文件" onClick={() => openBatchOp('upload', selectedInstances)} disabled={selectedIds.length === 0} />
                  <MenuBtn icon={<MapPin className="w-3.5 h-3.5" />} label="修改位置 GPS" onClick={() => openBatchOp('gps', selectedInstances)} disabled={selectedIds.length === 0} />
                  <MenuBtn icon={<Sliders className="w-3.5 h-3.5" />} label="修改系统属性" onClick={() => openBatchOp('prop', selectedInstances)} disabled={selectedIds.length === 0} />
                  <MenuBtn
                    icon={<ClipboardCopy className="w-3.5 h-3.5" />}
                    label="复制信息"
                    onClick={() => {
                      setBatchMenuOpen(false);
                      const text = selectedInstances
                        .map((i) => `${i.userName}\t${i.dbId}\t${hostIp}:${i.adbPort}\t${i.proxyLabel || '未绑定'}`)
                        .join('\n');
                      void copyText(text, ` ${selectedInstances.length} 台云机信息`);
                    }}
                    disabled={selectedIds.length === 0}
                  />
                </MenuGroup>
              </div>
            )}
          </div>

          <button
            type="button"
            className="xiya-btn xiya-btn-secondary py-1 px-2.5 text-xs cursor-pointer"
            title="打开实时投屏工作台（支持 1~4 台并排）"
            onClick={() => {
              const running = instances.filter((i) => i.status === 'running').map((i) => i.dbId);
              const picked = selectedIds.length > 0 ? selectedIds : running.slice(0, 1);
              if (picked.length === 0) {
                notify('暂无运行中的云手机可投屏', 'info');
                return;
              }
              setWorkbenchDbIds(picked);
              setWorkbenchGroupControl(false);
              setWorkbenchOpen(true);
            }}
          >
            <Smartphone className="w-3.5 h-3.5" />
            实时投屏
          </button>

          <button
            type="button"
            className="xiya-btn xiya-btn-secondary py-1 px-2.5 text-xs cursor-pointer"
            title="主控 1 台，同步操作所有选中的运行中云手机"
            onClick={() => {
              const running = instances.filter((i) => i.status === 'running').map((i) => i.dbId);
              const picked = selectedIds.length >= 2 ? selectedIds : running;
              if (picked.length < 2) {
                notify('一键群控至少需要 2 台运行中的云手机', 'info');
                return;
              }
              setWorkbenchDbIds(picked);
              setWorkbenchGroupControl(true);
              setWorkbenchOpen(true);
            }}
          >
            <Radio className="w-3.5 h-3.5 text-[var(--accent)]" />
            一键群控
          </button>

          <div className="relative">
            <Search className="w-3.5 h-3.5 text-[var(--muted)] absolute left-2.5 top-1/2 -translate-y-1/2" />
            <input
              type="text"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="搜索云机名 / ID / ADB / 节点…"
              className="w-48 sm:w-56 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] pl-8 pr-2.5 py-1 text-xs text-[var(--text)]"
            />
          </div>
          <select
            value={typeFilter}
            onChange={(e) => setTypeFilter(e.target.value as 'all' | 'real' | 'virtual')}
            className="rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2 py-1 text-xs text-[var(--text)]"
          >
            <option value="all">全部类型</option>
            <option value="real">云真机</option>
            <option value="virtual">虚拟</option>
          </select>
          <select
            value={statusFilter}
            onChange={(e) => setStatusFilter(e.target.value as 'all' | 'running' | 'stopped')}
            className="rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2 py-1 text-xs text-[var(--text)]"
          >
            <option value="all">全部状态</option>
            <option value="running">运行中</option>
            <option value="stopped">已停止</option>
          </select>
          <select
            value={proxyFilter}
            onChange={(e) => setProxyFilter(e.target.value as 'all' | 'bound' | 'unbound')}
            className="rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2 py-1 text-xs text-[var(--text)]"
          >
            <option value="all">全部代理状态</option>
            <option value="bound">已绑代理</option>
            <option value="unbound">未绑代理</option>
          </select>
        </div>

        <div className="flex items-center gap-1.5">
          <div className="inline-flex rounded-lg border border-[var(--border)] overflow-hidden">
            <button
              type="button"
              className={`px-2 py-1 cursor-pointer ${viewMode === 'table' ? 'bg-[var(--accent)] text-white' : 'bg-[var(--bg-subtle)] text-[var(--muted)]'}`}
              title="列表视图"
              onClick={() => setViewMode('table')}
            >
              <List className="w-3.5 h-3.5" />
            </button>
            <button
              type="button"
              className={`px-2 py-1 cursor-pointer ${viewMode === 'grid' ? 'bg-[var(--accent)] text-white' : 'bg-[var(--bg-subtle)] text-[var(--muted)]'}`}
              title="实时缩略图宫格"
              onClick={() => setViewMode('grid')}
            >
              <LayoutGrid className="w-3.5 h-3.5" />
            </button>
          </div>
          {viewMode === 'grid' && (
            <button
              type="button"
              className="xiya-btn xiya-btn-secondary py-1 px-2 text-xs cursor-pointer"
              disabled={loadingThumbs}
              onClick={() => void refreshThumbnails(filteredInstances)}
            >
              {loadingThumbs ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <RefreshCw className="w-3.5 h-3.5" />}
              刷新画面
            </button>
          )}
          <button
            type="button"
            className="xiya-btn xiya-btn-secondary py-1 px-2 text-xs cursor-pointer"
            disabled={loadingOverview}
            onClick={() => {
              void loadMeta();
              if (activeHost) void loadOverview(activeHost.id);
            }}
          >
            <RefreshCw className={`w-3.5 h-3.5 ${loadingOverview ? 'animate-spin' : ''}`} />
          </button>
          <button
            type="button"
            className="xiya-btn xiya-btn-primary py-1 px-2.5 text-xs cursor-pointer"
            onClick={() => setCreateModalOpen(true)}
          >
            <Plus className="w-3.5 h-3.5" />
            创建云机
          </button>
        </div>
      </div>

      {/* 列表视图（对齐 VMOS 完整列 + 行内节点下拉选择） */}
      {viewMode === 'table' ? (
        <div className="xiya-card-elevated overflow-hidden">
          <div className="overflow-x-auto">
            <table className="xiya-table w-full text-left border-collapse text-xs">
              <thead>
                <tr className="border-b border-[var(--border)] bg-[var(--bg-elevated)] text-[var(--muted)]">
                  <th className="py-2.5 px-3 w-8">
                    <input
                      type="checkbox"
                      checked={
                        filteredInstances.length > 0 &&
                        filteredInstances.every((i) => selectedIds.includes(i.dbId))
                      }
                      onChange={(e) => (e.target.checked ? selectAllVisible() : setSelectedIds([]))}
                    />
                  </th>
                  <th className="py-2.5 px-2 font-medium cursor-pointer" onClick={() => toggleSort('userName')}>
                    云机名称 <ArrowUpDown className="w-3 h-3 inline ml-0.5 opacity-60" />
                  </th>
                  <th className="py-2.5 px-2 font-medium">云机ID</th>
                  <th className="py-2.5 px-2 font-medium">类型</th>
                  <th className="py-2.5 px-2 font-medium">ADB端口</th>
                  <th className="py-2.5 px-2 font-medium cursor-pointer" onClick={() => toggleSort('status')}>
                    状态
                  </th>
                  <th className="py-2.5 px-2 font-medium">机型 / Android</th>
                  <th className="py-2.5 px-2 font-medium min-w-[180px]">代理节点（点击快选）</th>
                  <th className="py-2.5 px-2 font-medium">镜像版本</th>
                  <th className="py-2.5 px-2 font-medium cursor-pointer" onClick={() => toggleSort('createdAt')}>
                    创建时间
                  </th>
                  <th className="py-2.5 px-3 font-medium text-right">操作</th>
                </tr>
              </thead>
              <tbody>
                {filteredInstances.length === 0 ? (
                  <tr>
                    <td colSpan={11} className="py-10 text-center text-[var(--muted)]">
                      {loadingOverview ? '加载云手机列表中…' : '暂无符合条件的云手机实例'}
                    </td>
                  </tr>
                ) : (
                  filteredInstances.map((inst) => {
                    const tone = statusTone(inst.status);
                    const matched = matchInstanceToNode(inst, proxies, vpnNodes);
                    const matchedKey = matched ? `${matched.source}:${matched.id}` : null;
                    const adbCmd = inst.adbPort ? `${hostIp}:${inst.adbPort}` : '-';

                    return (
                      <tr key={inst.dbId} className="border-b border-[var(--border)]/60 hover:bg-[var(--bg-subtle)]/40">
                        <td className="py-2 px-3">
                          <input
                            type="checkbox"
                            checked={selectedIds.includes(inst.dbId)}
                            onChange={() => toggleSelect(inst.dbId)}
                          />
                        </td>
                        <td className="py-2 px-2 font-semibold text-[var(--text)] whitespace-nowrap">
                          {inst.userName}
                        </td>
                        <td className="py-2 px-2 font-mono text-[11px] text-[var(--muted)] whitespace-nowrap">
                          {inst.dbId}
                        </td>
                        <td className="py-2 px-2 whitespace-nowrap">
                          <span
                            className="xiya-badge text-[10px]"
                            style={{ color: 'var(--success)', background: 'rgba(34,197,94,0.12)' }}
                          >
                            {inst.deviceType === 'real' ? '云真机' : inst.deviceType || '虚拟'}
                          </span>
                        </td>
                        <td className="py-2 px-2 whitespace-nowrap">
                          {inst.adbPort ? (
                            <button
                              type="button"
                              className="font-mono text-[11px] text-[var(--accent)] hover:underline cursor-pointer"
                              title="点击复制 adb connect 命令"
                              onClick={() => void copyText(`adb connect ${adbCmd}`, ' ADB 连接命令')}
                            >
                              {adbCmd}
                            </button>
                          ) : (
                            <span className="text-[var(--muted)]">-</span>
                          )}
                        </td>
                        <td className="py-2 px-2 whitespace-nowrap">
                          <span className="xiya-badge inline-flex items-center gap-1 text-[11px]" style={{ color: tone.colorVar }}>
                            <span className={`xiya-status-dot ${tone.live ? 'xiya-status-dot-live' : ''}`} style={{ background: tone.colorVar }} />
                            {tone.label}
                          </span>
                        </td>
                        <td className="py-2 px-2 whitespace-nowrap">
                          <div className="text-[var(--text)]">{inst.adiName}</div>
                          <div className="text-[10px] text-[var(--muted)]">Android {inst.aospVersion}</div>
                        </td>
                        <td className="py-2 px-2">
                          <div className="flex flex-col gap-1">
                            <div className="flex items-center gap-1.5">
                              <EdgeNodePicker
                                currentLabel={inst.proxyLabel}
                                hasTransit={inst.hasTransit}
                                matchedKey={matchedKey}
                                proxies={proxies}
                                vpnNodes={vpnNodes}
                                globalDefault={globalDefault}
                                busy={busyProxyIds.includes(inst.dbId)}
                                compact
                                onSelectProxy={(p) => void bindProxyToPhone(inst.dbId, p)}
                                onSelectVpn={(v) => void bindVpnToPhone(inst.dbId, v)}
                                onClear={() => setConfirmStopProxyIds([inst.dbId])}
                              />
                            </div>
                            {inst.proxyLabel && (
                              <ProxyEgressBadge
                                status={computeK30ProxyStatus(proxyProbes[inst.dbId], {
                                  engineType: inst.proxyEngineType,
                                  appliedRev: inst.proxyAppliedRev
                                })}
                                probing={probingIds.includes(inst.dbId)}
                                busy={busyProxyIds.includes(inst.dbId)}
                                onProbe={() =>
                                  scheduleProbe(activeHost?.id ?? '', inst.dbId, {
                                    announce: true,
                                    force: true
                                  })
                                }
                              />
                            )}
                          </div>
                        </td>
                        <td className="py-2 px-2 max-w-[160px] truncate font-mono text-[10px] text-[var(--muted)]" title={inst.image}>
                          {inst.image || '-'}
                        </td>
                        <td className="py-2 px-2 whitespace-nowrap font-mono text-[10px] text-[var(--muted)]">
                          {inst.createdAt || '-'}
                        </td>
                        <td className="py-2 px-3 whitespace-nowrap text-right">
                          <div className="inline-flex items-center gap-1" data-row-menu>
                            <button
                              type="button"
                              className="xiya-btn xiya-btn-secondary py-1 px-2 text-[11px] cursor-pointer"
                              onClick={() => {
                                setWorkbenchDbIds([inst.dbId]);
                                setWorkbenchGroupControl(false);
                                setWorkbenchOpen(true);
                              }}
                            >
                              <Smartphone className="w-3 h-3" />
                              实时投屏
                            </button>
                            <div className="relative">
                              <button
                                type="button"
                                className="xiya-btn xiya-btn-ghost p-1 cursor-pointer"
                                onClick={() => setRowMenuId(rowMenuId === inst.dbId ? null : inst.dbId)}
                              >
                                <MoreHorizontal className="w-4 h-4" />
                              </button>
                              {rowMenuId === inst.dbId && (
                                <div className="absolute right-0 top-full mt-1 z-40 w-44 rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] shadow-xl py-1 text-left text-xs">
                                  <RowMenuItem label="高级代理 / 中转链" onClick={() => { setRowMenuId(null); setProxyModalTarget(inst); }} />
                                  <RowMenuItem label={inst.status === 'running' ? '关闭云机' : '启动云机'} onClick={() => { setRowMenuId(null); void handleAction(inst.status === 'running' ? 'stop' : 'run', [inst.dbId], inst.status === 'running' ? '关闭' : '启动'); }} />
                                  <RowMenuItem label="重启云机" onClick={() => { setRowMenuId(null); void handleAction('reboot', [inst.dbId], '重启'); }} />
                                  <RowMenuItem label="一键新机" onClick={() => { setRowMenuId(null); void handleAction('replace_devinfo', [inst.dbId], '一键新机'); }} />
                                  <RowMenuItem label="克隆云机" onClick={() => openBatchOp('clone', [inst])} />
                                  <RowMenuItem label="执行命令 (Shell)" onClick={() => openBatchOp('shell', [inst])} />
                                  <RowMenuItem
                                    label="复制官方 MCP 配置 (SSE)"
                                    onClick={() => {
                                      setRowMenuId(null);
                                      const snippet = buildVmosMcpConfigSnippet(
                                        activeHost?.baseUrl ?? '',
                                        inst
                                      );
                                      void copyText(
                                        snippet,
                                        `「${inst.userName}」VMOS 原生 MCP SSE 配置`
                                      );
                                    }}
                                  />
                                  <RowMenuItem label="修改位置 (GPS)" onClick={() => openBatchOp('gps', [inst])} />
                                  <RowMenuItem label="修改系统属性" onClick={() => openBatchOp('prop', [inst])} />
                                  <RowMenuItem label="重置云机" onClick={() => { setRowMenuId(null); void handleAction('reset', [inst.dbId], '重置'); }} />
                                  <RowMenuItem label="删除云机" danger onClick={() => { setRowMenuId(null); setConfirmDeleteIds([inst.dbId]); }} />
                                </div>
                              )}
                            </div>
                          </div>
                        </td>
                      </tr>
                    );
                  })
                )}
              </tbody>
            </table>
          </div>
        </div>
      ) : (
        /* 实时缩略图宫格视图 */
        <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4 gap-3">
          {filteredInstances.map((inst) => {
            const tone = statusTone(inst.status);
            const matched = matchInstanceToNode(inst, proxies, vpnNodes);
            const matchedKey = matched ? `${matched.source}:${matched.id}` : null;
            const thumb = thumbnails[inst.dbId];
            const checked = selectedIds.includes(inst.dbId);

            return (
              <div
                key={inst.dbId}
                className={`xiya-card-elevated overflow-hidden flex flex-col border ${
                  checked ? 'border-[var(--accent)]' : 'border-[var(--border)]'
                }`}
              >
                <div
                  className="relative aspect-[9/14] max-h-60 bg-[var(--bg-subtle)] flex items-center justify-center cursor-pointer overflow-hidden"
                  onClick={() => {
                    setWorkbenchDbIds([inst.dbId]);
                    setWorkbenchGroupControl(false);
                    setWorkbenchOpen(true);
                  }}
                >
                  {thumb ? (
                    <img src={thumb} alt={inst.userName} className="w-full h-full object-contain" />
                  ) : (
                    <div className="text-center text-[11px] text-[var(--muted)] space-y-1">
                      <Smartphone className="w-6 h-6 mx-auto opacity-40" />
                      <div>{inst.status === 'running' ? '点击刷新画面或打开窗口' : '实例未运行'}</div>
                    </div>
                  )}
                  <input
                    type="checkbox"
                    checked={checked}
                    onClick={(e) => e.stopPropagation()}
                    onChange={() => toggleSelect(inst.dbId)}
                    className="absolute left-2 top-2 w-4 h-4 cursor-pointer"
                  />
                  <span
                    className="xiya-badge absolute right-2 top-2 text-[10px] backdrop-blur-sm bg-black/50"
                    style={{ color: tone.colorVar }}
                  >
                    {tone.label}
                  </span>
                </div>
                <div className="p-2.5 space-y-2 text-xs">
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-semibold text-[var(--text)] truncate">{inst.userName}</span>
                    <span className="text-[10px] font-mono text-[var(--muted)]">{inst.adbPort ? `:${inst.adbPort}` : ''}</span>
                  </div>
                  <EdgeNodePicker
                    currentLabel={inst.proxyLabel}
                    hasTransit={inst.hasTransit}
                    matchedKey={matchedKey}
                    proxies={proxies}
                    vpnNodes={vpnNodes}
                    globalDefault={globalDefault}
                    busy={busyProxyIds.includes(inst.dbId)}
                    compact
                    onSelectProxy={(p) => void bindProxyToPhone(inst.dbId, p)}
                    onSelectVpn={(v) => void bindVpnToPhone(inst.dbId, v)}
                    onClear={() => setConfirmStopProxyIds([inst.dbId])}
                  />
                  {inst.proxyLabel && (
                    <ProxyEgressBadge
                      status={computeK30ProxyStatus(proxyProbes[inst.dbId], {
                        engineType: inst.proxyEngineType,
                        appliedRev: inst.proxyAppliedRev
                      })}
                      probing={probingIds.includes(inst.dbId)}
                      busy={busyProxyIds.includes(inst.dbId)}
                      onProbe={() =>
                        scheduleProbe(activeHost?.id ?? '', inst.dbId, {
                          announce: true,
                          force: true
                        })
                      }
                    />
                  )}
                  <div className="flex items-center justify-between gap-1 pt-0.5">
                    <button
                      type="button"
                      className="xiya-btn xiya-btn-secondary py-1 px-2 text-[11px] flex-1 cursor-pointer"
                      onClick={() => {
                        setWorkbenchDbIds([inst.dbId]);
                        setWorkbenchGroupControl(false);
                        setWorkbenchOpen(true);
                      }}
                    >
                      实时投屏
                    </button>
                    <button
                      type="button"
                      className="xiya-btn xiya-btn-ghost p-1 cursor-pointer"
                      title="重启"
                      onClick={() => void handleAction('reboot', [inst.dbId], '重启')}
                    >
                      <RotateCw className="w-3.5 h-3.5" />
                    </button>
                    <button
                      type="button"
                      className="xiya-btn xiya-btn-ghost p-1 cursor-pointer"
                      title="高级代理配置"
                      onClick={() => setProxyModalTarget(inst)}
                    >
                      <Sliders className="w-3.5 h-3.5" />
                    </button>
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {/* 子弹窗 / 抽屉 */}
      {hostModalOpen && (
        <HostModal
          editing={editingHost}
          name={hostFormName}
          url={hostFormUrl}
          note={hostFormNote}
          saving={savingHost}
          onName={setHostFormName}
          onUrl={setHostFormUrl}
          onNote={setHostFormNote}
          onCancel={() => setHostModalOpen(false)}
          onSave={() => void handleSaveHost()}
        />
      )}

      <CreateEdgeInstanceModal
        open={createModalOpen}
        hostId={activeHost?.id ?? ''}
        images={overview?.images ?? []}
        adiList={overview?.adiList ?? []}
        onClose={() => setCreateModalOpen(false)}
        onCreated={() => {
          setCreateModalOpen(false);
          if (activeHost) void loadOverview(activeHost.id);
        }}
        onNotify={notify}
      />

      <EdgeProxyModal
        open={proxyModalTarget !== null}
        hostId={activeHost?.id ?? ''}
        hostBaseUrl={activeHost?.baseUrl ?? ''}
        instance={proxyModalTarget}
        proxies={proxies}
        onClose={() => setProxyModalTarget(null)}
        onUpdated={() => {
          if (activeHost && proxyModalTarget) {
            resetProbe(activeHost.id, proxyModalTarget.dbId);
          }
          if (activeHost) void loadOverview(activeHost.id);
        }}
        onProbeRequest={(targetDbId, label) => {
          if (!activeHost) return false;
          scheduleProbe(activeHost.id, targetDbId, {
            announce: true,
            force: true,
            label
          });
          return true;
        }}
        onNotify={notify}
      />

      <EdgeStreamWorkbench
        open={workbenchOpen}
        hostId={activeHost?.id ?? ''}
        instances={instances}
        proxyStatusByDbId={proxyStatusByDbId}
        initialDbIds={workbenchDbIds}
        initialGroupControl={workbenchGroupControl}
        onClose={() => setWorkbenchOpen(false)}
        onOpenProxy={(inst) => {
          setWorkbenchOpen(false);
          setProxyModalTarget(inst);
        }}
        onAction={(action, dbId) => handleAction(action, [dbId], action)}
        onNotify={notify}
      />

      <EdgeBatchOpsModal
        mode={batchOpMode}
        hostId={activeHost?.id}
        targets={batchOpTargets}
        onClose={() => setBatchOpMode(null)}
        onDone={() => {
          if (activeHost) void loadOverview(activeHost.id);
        }}
        onNotify={notify}
      />

      {/* 一键分配节点弹窗 */}
      {assignAllOpen && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4">
          <div className="xiya-card-elevated max-w-md w-full p-5 space-y-4 text-xs">
            <h3 className="text-sm font-semibold text-[var(--text)]">一键分配代理节点到云手机</h3>
            <p className="text-[var(--muted)]">
              目标：{selectedIds.length > 0 ? `已选 ${selectedIds.length} 台` : `全部 ${instances.length} 台`}。
              K30 1.1.9.3.1 真机验证 SOCKS5 / Shadowsocks / VLESS / Hysteria2 可用；anytls 已确认不可用（返回 healthy 但容器无法出网），trojan 为实验性未验证，均自动跳过。优先选择低延迟节点。
            </p>
            <div className="space-y-2">
              <label className="flex items-start gap-2 cursor-pointer xiya-subtle p-2.5 rounded-lg">
                <input
                  type="radio"
                  checked={assignMode === 'roundRobin'}
                  onChange={() => setAssignMode('roundRobin')}
                />
                <div>
                  <div className="font-medium text-[var(--text)]">一机一节点（按顺序轮询分配）</div>
                  <div className="text-[11px] text-[var(--muted)]">优先使用 Xiya 代理池与低延迟 K30 兼容 VPN 节点，尽量避免多台撞 IP。</div>
                </div>
              </label>
              <label className="flex items-start gap-2 cursor-pointer xiya-subtle p-2.5 rounded-lg">
                <input
                  type="radio"
                  checked={assignMode === 'single'}
                  onChange={() => setAssignMode('single')}
                />
                <div>
                  <div className="font-medium text-[var(--text)]">统一绑定首个兼容节点</div>
                  <div className="text-[11px] text-[var(--muted)]">所有目标云手机共用同一个出口节点。</div>
                </div>
              </label>
            </div>
            <div className="flex justify-end gap-2">
              <button type="button" className="xiya-btn xiya-btn-secondary cursor-pointer" onClick={() => setAssignAllOpen(false)}>
                取消
              </button>
              <button
                type="button"
                className="xiya-btn xiya-btn-primary cursor-pointer"
                onClick={() => void handleRoundRobinAssign(selectedIds.length ? selectedInstances : instances)}
              >
                立即分配
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Fail-open 停止代理二次确认 */}
      {confirmStopProxyIds && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4">
          <div className="xiya-card-elevated max-w-sm w-full p-5 space-y-3 text-xs">
            <h3 className="text-sm font-semibold text-[var(--danger)] flex items-center gap-1.5">
              <AlertTriangle className="w-4 h-4" />
              确认停止代理（fail-open 提醒）
            </h3>
            <p className="text-[var(--muted)] leading-relaxed">
              停止代理后，所选 <b>{confirmStopProxyIds.length}</b> 台云手机将恢复<b>宿主机直连</b>，可能暴露真实网络 IP。如只是切换节点，请直接在下拉框选择新节点覆盖即可。
            </p>
            <div className="flex justify-end gap-2 pt-1">
              <button type="button" className="xiya-btn xiya-btn-secondary cursor-pointer" onClick={() => setConfirmStopProxyIds(null)}>
                取消
              </button>
              <button
                type="button"
                className="xiya-btn bg-[var(--danger)] text-white cursor-pointer"
                onClick={() => void handleStopProxyConfirmed(confirmStopProxyIds)}
              >
                确认停止并直连
              </button>
            </div>
          </div>
        </div>
      )}

      {/* 删除确认 */}
      {confirmDeleteIds && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4">
          <div className="xiya-card-elevated max-w-sm w-full p-5 space-y-3 text-xs">
            <h3 className="text-sm font-semibold text-[var(--danger)]">确认删除云手机？</h3>
            <p className="text-[var(--muted)]">
              即将永久删除 <b>{confirmDeleteIds.length}</b> 台云手机实例及其容器数据，此操作不可恢复。
            </p>
            <div className="flex justify-end gap-2 pt-1">
              <button type="button" className="xiya-btn xiya-btn-secondary cursor-pointer" onClick={() => setConfirmDeleteIds(null)}>
                取消
              </button>
              <button
                type="button"
                className="xiya-btn bg-[var(--danger)] text-white cursor-pointer"
                onClick={() => {
                  const ids = confirmDeleteIds;
                  setConfirmDeleteIds(null);
                  setSelectedIds([]);
                  void handleAction('delete', ids, '删除');
                }}
              >
                确认删除
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

function MenuGroup({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div className="space-y-1">
      <div className="text-[10px] uppercase tracking-wider text-[var(--muted)]">{title}</div>
      <div className="grid grid-cols-3 gap-1">{children}</div>
    </div>
  );
}

function MenuBtn({
  icon,
  label,
  onClick,
  disabled,
  danger
}: {
  icon: React.ReactNode;
  label: string;
  onClick: () => void;
  disabled?: boolean;
  danger?: boolean;
}) {
  return (
    <button
      type="button"
      disabled={disabled}
      onClick={onClick}
      className={`flex items-center gap-1.5 rounded-lg px-2 py-1.5 text-[11px] border border-[var(--border)]/60 bg-[var(--bg-subtle)] hover:bg-[var(--bg-elevated)] transition cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed ${
        danger ? 'text-[var(--danger)]' : 'text-[var(--text)]'
      }`}
    >
      {icon}
      <span className="truncate">{label}</span>
    </button>
  );
}

function RowMenuItem({ label, onClick, danger }: { label: string; onClick: () => void; danger?: boolean }) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={`w-full px-3 py-1.5 text-left hover:bg-[var(--bg-subtle)] cursor-pointer ${
        danger ? 'text-[var(--danger)]' : 'text-[var(--text)]'
      }`}
    >
      {label}
    </button>
  );
}

function HostModal({
  editing,
  name,
  url,
  note,
  saving,
  onName,
  onUrl,
  onNote,
  onCancel,
  onSave
}: {
  editing: K30HostConfig | null;
  name: string;
  url: string;
  note: string;
  saving: boolean;
  onName: (v: string) => void;
  onUrl: (v: string) => void;
  onNote: (v: string) => void;
  onCancel: () => void;
  onSave: () => void;
}) {
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4">
      <div className="xiya-card-elevated max-w-md w-full p-5 space-y-3 text-xs">
        <h3 className="text-sm font-semibold text-[var(--text)]">
          {editing ? '编辑 K30 宿主机' : '添加 K30 宿主机'}
        </h3>
        <label className="block space-y-1">
          <span className="text-[var(--muted)]">别名</span>
          <input value={name} onChange={(e) => onName(e.target.value)} className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 text-[var(--text)]" />
        </label>
        <label className="block space-y-1">
          <span className="text-[var(--muted)]">地址（局域网 IP:18182）</span>
          <input value={url} onChange={(e) => onUrl(e.target.value)} className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 font-mono text-[var(--text)]" />
        </label>
        <label className="block space-y-1">
          <span className="text-[var(--muted)]">备注</span>
          <input value={note} onChange={(e) => onNote(e.target.value)} className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 text-[var(--text)]" />
        </label>
        <div className="flex justify-end gap-2 pt-2">
          <button type="button" className="xiya-btn xiya-btn-secondary cursor-pointer" onClick={onCancel}>
            取消
          </button>
          <button type="button" className="xiya-btn xiya-btn-primary cursor-pointer" disabled={saving} onClick={onSave}>
            {saving ? '保存中…' : '保存'}
          </button>
        </div>
      </div>
    </div>
  );
}
