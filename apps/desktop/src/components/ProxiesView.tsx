import { useEffect, useMemo, useRef, useState, type ChangeEvent, type FormEvent } from 'react';
import {
  Activity,
  CheckCircle2,
  ClipboardPaste,
  CloudUpload,
  FileUp,
  Globe,
  Link2,
  Pencil,
  Plus,
  Search,
  Smartphone,
  Sparkles,
  Star,
  Trash2,
  Upload,
  X,
  XCircle
} from 'lucide-react';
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
import {
  PROXY_FORMAT_OPTIONS,
  inferProxyCountry,
  normalizeCountryCode,
  parseProxyBatch,
  parseProxyLine,
  prependCountryPrefix,
  type ParsedProxyLine,
  type ProxyFormatMode,
  type ProxyProtocol
} from '../utils/proxyParser';

type ProxyStatusFilter = 'all' | 'ok' | 'failed' | 'untested';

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

interface PreviewRow {
  parsed: ParsedProxyLine;
  status: 'valid' | 'duplicate' | 'error';
  reason?: string;
}

const SAMPLE_PROXIES = [
  '198.51.100.12:1080:tk_jp_01:Pass@2026 #日本住宅01',
  'socks5://fb_us_user:Secret99@203.0.113.45:10808#北美独享',
  'wa_vn_user:Pass1234@192.0.2.88:9000',
  'proxy.example.com:8080@team_user:Pwd:WithColon'
].join('\n');

function proxyDedupKey(proxyType: string, host: string, port: number, username: string): string {
  return `${proxyType.toLowerCase()}|${host.trim().toLowerCase()}|${port}|${username.trim()}`;
}

function latencyBadgeStyle(latencyMs: number): { color: string; background: string } {
  if (latencyMs < 300) return { color: 'var(--success)', background: 'var(--success-soft)' };
  if (latencyMs < 1000) return { color: 'var(--warning)', background: 'var(--warning-soft)' };
  return { color: 'var(--danger)', background: 'var(--danger-soft)' };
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
  const [removePassword, setRemovePassword] = useState(false);
  const formRef = useRef<HTMLFormElement>(null);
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
  if (!probeQueueRef.current) probeQueueRef.current = new BoundedProbeQueue(2);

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
      if (onNotify) onNotify(`刷新订阅失败：${String(err)}`, 'error');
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

  const teamManager = Boolean(
    teamStatus?.enabled &&
      teamStatus.loggedIn &&
      (teamStatus.role === 'owner' || teamStatus.role === 'admin')
  );
  const shareableGroups = groups.filter((g) => g.trim() && g.trim() !== '*');

  // Batch import & auto-parse state
  const [rawText, setRawText] = useState('');
  const [formatMode, setFormatMode] = useState<ProxyFormatMode>('auto');
  const [defaultProtocol, setDefaultProtocol] = useState<ProxyProtocol>('socks5');
  const [batchPrefix, setBatchPrefix] = useState('');
  const [batchCountry, setBatchCountry] = useState('');
  const [skipDuplicates, setSkipDuplicates] = useState(true);
  const [autoTest, setAutoTest] = useState(false);
  const [importing, setImporting] = useState(false);
  const [clipboardMsg, setClipboardMsg] = useState<string | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  // Manual form state + smart single-line autofill
  const [smartLine, setSmartLine] = useState('');
  const [smartHint, setSmartHint] = useState<string | null>(null);
  const [label, setLabel] = useState('');
  const [proxyType, setProxyType] = useState<ProxyProtocol>('socks5');
  const [host, setHost] = useState('');
  const [port, setPort] = useState('1080');
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [expectedCountry, setExpectedCountry] = useState('');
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
        px.lastCheck?.exitIp ?? ''
      ].some((v) => v.toLowerCase().includes(q));
    });
  }, [proxies, search, statusFilter]);

  useEffect(() => {
    if (showAdd && editing) {
      formRef.current?.scrollIntoView({ block: 'nearest' });
      formRef.current?.querySelector('input')?.focus({ preventScroll: true });
    }
  }, [showAdd, editing]);

  const previewRows = useMemo<PreviewRow[]>(() => {
    if (!rawText.trim()) return [];
    const parsedList = parseProxyBatch(rawText, {
      format: formatMode,
      defaultProtocol
    });
    const existingKeys = new Set(
      proxies.map((px) => proxyDedupKey(px.proxyType, px.host, px.port, px.username))
    );
    const seenInBatch = new Set<string>();

    return parsedList.map((parsed) => {
      if (!parsed.ok || !parsed.proxyType || !parsed.host || !parsed.port) {
        return { parsed, status: 'error', reason: parsed.error || '解析失败' };
      }
      const key = proxyDedupKey(
        parsed.proxyType,
        parsed.host,
        parsed.port,
        parsed.username || ''
      );
      if (existingKeys.has(key)) {
        return { parsed, status: 'duplicate', reason: '节点库中已存在相同代理' };
      }
      if (seenInBatch.has(key)) {
        return { parsed, status: 'duplicate', reason: '与当前批次前序行重复' };
      }
      seenInBatch.add(key);
      return { parsed, status: 'valid' };
    });
  }, [rawText, formatMode, defaultProtocol, proxies]);

  const counts = useMemo(() => {
    let valid = 0;
    let duplicate = 0;
    let error = 0;
    for (const row of previewRows) {
      if (row.status === 'valid') valid += 1;
      else if (row.status === 'duplicate') duplicate += 1;
      else error += 1;
    }
    return { valid, duplicate, error };
  }, [previewRows]);

  const importableRows = useMemo(() => {
    return previewRows.filter((row) =>
      skipDuplicates ? row.status === 'valid' : row.status === 'valid' || row.status === 'duplicate'
    );
  }, [previewRows, skipDuplicates]);

  const toggleImportPanel = () => {
    if (saving) return;
    const next = !showImport;
    setShowImport(next);
    if (next) setShowAdd(false);
  };

  const openProxyForm = (proxy: ProxyView | null) => {
    if (saving) return;
    setEditing(proxy);
    setSmartLine('');
    setSmartHint(null);
    setLabel(proxy?.label ?? '');
    setProxyType(proxy?.proxyType === 'http' ? 'http' : 'socks5');
    setHost(proxy?.host ?? '');
    setPort(String(proxy?.port ?? 1080));
    setUsername(proxy?.username ?? '');
    setPassword('');
    setRemovePassword(false);
    setExpectedCountry(proxy?.expectedCountry ?? '');
    setShowImport(false);
    setShowAdd(true);
  };

  const handlePasteClipboard = async () => {
    setClipboardMsg(null);
    if (!navigator.clipboard?.readText) {
      setClipboardMsg('当前运行环境不支持直接读取剪贴板，请在下方输入框按 Ctrl+V 粘贴');
      return;
    }
    try {
      const text = await navigator.clipboard.readText();
      if (!text.trim()) {
        setClipboardMsg('剪贴板为空，请先复制代理文本');
        return;
      }
      setRawText((prev) => (prev.trim() ? `${prev.trimEnd()}\n${text.trim()}` : text.trim()));
    } catch {
      setClipboardMsg('读取剪贴板权限受限，请直接用 Ctrl+V 粘贴到文本框');
    }
  };

  const handleFileChange = async (e: ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;
    try {
      const text = await file.text();
      setRawText((prev) => (prev.trim() ? `${prev.trimEnd()}\n${text.trim()}` : text.trim()));
      setClipboardMsg(null);
    } catch {
      setClipboardMsg('读取本地文件失败');
    } finally {
      e.target.value = '';
    }
  };

  const handleBatchImport = async () => {
    if (importableRows.length === 0 || importing) return;
    setImporting(true);
    try {
      const prefix = batchPrefix.trim();
      const country = batchCountry.trim().toUpperCase();
      const payloads: CreateProxyInput[] = importableRows.map(({ parsed }, idx) => {
        const protocol = parsed.proxyType || defaultProtocol;
        const labelCountry =
          normalizeCountryCode(country) ||
          inferProxyCountry({
            host: parsed.host,
            username: parsed.username,
            expectedCountry: parsed.expectedCountry
          });
        const baseName = parsed.remark || `${protocol.toUpperCase()} ${parsed.host}`;
        const rawLabel = prefix
          ? parsed.remark
            ? `${prefix} · ${parsed.remark}`
            : `${prefix} #${idx + 1}`
          : baseName;
        const finalLabel = prependCountryPrefix(rawLabel, labelCountry);
        return {
          label: finalLabel,
          proxyType: protocol,
          host: parsed.host!,
          port: parsed.port!,
          username: parsed.username || '',
          password: parsed.password || '',
          expectedCountry: country
        };
      });
      await onImportProxies(payloads, autoTest);
      setRawText('');
      setBatchPrefix('');
      setBatchCountry('');
      setClipboardMsg(null);
      setShowImport(false);
    } finally {
      setImporting(false);
    }
  };

  const handleSmartFill = (value: string) => {
    setSmartLine(value);
    const trimmed = value.trim();
    if (!trimmed) {
      setSmartHint(null);
      return;
    }
    const res = parseProxyLine(trimmed, { format: 'auto', defaultProtocol: proxyType });
    if (res.ok && res.host && res.port && res.proxyType) {
      setProxyType(res.proxyType);
      setHost(res.host);
      setPort(String(res.port));
      setUsername(res.username || '');
      setPassword(res.password || '');
      setRemovePassword(false);
      const explicitCountry = normalizeCountryCode(res.expectedCountry);
      if (explicitCountry && !expectedCountry.trim()) {
        setExpectedCountry(explicitCountry);
      }
      if (!label.trim()) {
        const autoLabel = res.remark || `${res.proxyType.toUpperCase()} ${res.host}`;
        const labelCountry =
          normalizeCountryCode(expectedCountry) || explicitCountry || inferProxyCountry(res);
        setLabel(prependCountryPrefix(autoLabel, labelCountry));
      }
      setSmartHint(`已识别为 ${res.detectedFormat}，已自动填充下方表单`);
    } else {
      setSmartHint(res.error || '暂未识别，请继续粘贴完整代理串');
    }
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!host.trim() || !Number(port) || saving) return;
    setSaving(true);
    try {
      const trimmedHost = host.trim();
      const trimmedUsername = username.trim();
      const normalizedExpected = expectedCountry.trim().toUpperCase();
      const fallbackLabel = prependCountryPrefix(
        `${proxyType.toUpperCase()} ${trimmedHost}`,
        normalizeCountryCode(normalizedExpected) ||
          inferProxyCountry({ host: trimmedHost, username: trimmedUsername })
      );
      const saved = await onSaveProxy({
        label: label.trim() || fallbackLabel,
        proxyType,
        host: trimmedHost,
        port: Number(port),
        username: trimmedUsername,
        password: removePassword ? '' : password || undefined,
        expectedCountry: normalizedExpected
      }, editing?.id);
      if (saved) {
        setSmartLine('');
        setPassword('');
        setShowAdd(false);
        setEditing(null);
      }
    } finally {
      setSaving(false);
    }
  };

  const handleTest = async (id: string) => {
    setTestingId(id);
    try {
      await onTestProxy(id);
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
    setShareGroup(boundGroup || shareableGroups[0] || 'default');
    setSharingProxyId(px.id);
  };

  const confirmShareProxy = async (proxyId: string) => {
    if (!onShareProxy || sharingBusy) return;
    const targetGroup = shareGroup.trim() || 'default';
    setSharingBusy(true);
    try {
      await onShareProxy(proxyId, targetGroup);
      setSharingProxyId(null);
    } finally {
      setSharingBusy(false);
    }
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
      <div className="grid grid-cols-2 md:grid-cols-5 gap-2">
        <div className="xiya-card px-3 py-2 flex items-center justify-between gap-2">
          <span className="text-[11px] text-[var(--muted)]">代理节点</span>
          <span className="text-sm font-semibold font-mono tabular-nums">{kpis.total}</span>
        </div>
        <div className="xiya-card px-3 py-2 flex items-center justify-between gap-2">
          <span className="text-[11px] text-[var(--muted)]">测活可用</span>
          <div className="flex items-baseline gap-1.5">
            <span className="text-sm font-semibold font-mono tabular-nums" style={{ color: kpis.okCount > 0 ? 'var(--success)' : undefined }}>
              {kpis.okCount}
            </span>
            {kpis.failedCount > 0 && (
              <span className="text-[10px] font-mono tabular-nums" style={{ color: 'var(--danger)' }}>
                {kpis.failedCount} 异常
              </span>
            )}
          </div>
        </div>
        <div className="xiya-card px-3 py-2 flex items-center justify-between gap-2">
          <span className="text-[11px] text-[var(--muted)]">平均延迟</span>
          <span className="text-sm font-semibold font-mono tabular-nums">
            {kpis.avgLatency !== null ? `${kpis.avgLatency}ms` : '—'}
          </span>
        </div>
        <div className="xiya-card px-3 py-2 flex items-center justify-between gap-2">
          <span className="text-[11px] text-[var(--muted)]">VPN 订阅节点</span>
          <span className="text-sm font-semibold font-mono tabular-nums text-[var(--accent)]">
            {vpnNodes.filter((n) => !(n.isInfo || isInfoNode(n.name))).length}
          </span>
        </div>
        <div className="xiya-card px-3 py-2 flex items-center justify-between gap-2">
          <span className="text-[11px] text-[var(--muted)]">国家 / 已绑云机</span>
          <div className="flex items-center gap-1.5 text-sm font-semibold font-mono tabular-nums">
            <Globe className="w-3.5 h-3.5 text-[var(--accent)]" aria-hidden="true" />
            <span>{kpis.countryCount}</span>
            <span className="text-[var(--muted)] font-normal">/</span>
            <span>{edgeInstances.filter((i) => Boolean(i.proxyLabel)).length}</span>
          </div>
        </div>
      </div>

      {/* Header Action Bar */}
      <div className="xiya-card-elevated p-4 flex flex-wrap items-center justify-between gap-2">
        <div className="space-y-0.5">
          <div className="text-sm font-semibold">网络代理与 Rust 本地转发桥</div>
          <div className="text-[var(--muted)]">
            支持任意代理串一键粘贴自动解析；Chromium 启动环境时自动拉起本地无密码转发桥（动态端口避让系统保留段）。
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-2 shrink-0">
          <button
            type="button"
            disabled={proxies.length === 0 || testingAll || Boolean(testingId)}
            onClick={onTestAll}
            className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1.5 px-3.5 py-1.5 font-medium cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed"
          >
            <Activity className="w-3.5 h-3.5 text-[var(--accent)]" />
            {testingAll ? '批量测活中…' : '全部一键测活'}
          </button>
          <button
            type="button"
            onClick={() => setVpnModalOpen(true)}
            className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1.5 px-3.5 py-1.5 font-medium cursor-pointer"
          >
            <Link2 className="w-3.5 h-3.5 text-[var(--accent)]" />
            导入 VPN / 订阅
          </button>
          <button
            type="button"
            onClick={toggleImportPanel}
            className="xiya-btn xiya-btn-primary inline-flex items-center gap-1.5 px-3.5 py-1.5 font-medium cursor-pointer"
          >
            <Upload className="w-3.5 h-3.5" />
            一键导入
          </button>
          <button
            type="button"
            onClick={() => openProxyForm(null)}
            className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1.5 px-3.5 py-1.5 font-medium cursor-pointer"
          >
            <Plus className="w-3.5 h-3.5" />
            手动添加
          </button>
        </div>
      </div>

      {showImport && (
        <div className="xiya-card-elevated p-4 space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-1.5 font-semibold text-sm">
              <Sparkles className="w-4 h-4" style={{ color: 'var(--accent)' }} />
              <span>一键导入 &amp; 自动解析代理</span>
            </div>
            <span className="text-[var(--muted)]">
              每行一条，自动跳过空行与 # 注释行；支持行尾 <code className="font-mono">#备注</code>
            </span>
          </div>

          <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-2.5">
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">解析格式</span>
              <select
                value={formatMode}
                onChange={(e) => setFormatMode(e.target.value as ProxyFormatMode)}
                className="xiya-select w-full px-3 py-2 font-mono text-xs"
              >
                {PROXY_FORMAT_OPTIONS.map((opt) => (
                  <option
                    key={opt.value}
                    value={opt.value}
                    style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}
                  >
                    {opt.label}
                  </option>
                ))}
              </select>
            </label>

            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">默认协议（带前缀自动覆盖）</span>
              <select
                value={defaultProtocol}
                onChange={(e) => setDefaultProtocol(e.target.value as ProxyProtocol)}
                className="xiya-select w-full px-3 py-2 text-xs"
              >
                <option value="socks5" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                  SOCKS5（默认）
                </option>
                <option value="http" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                  HTTP
                </option>
              </select>
            </label>

            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">批量别名前缀（选填）</span>
              <input
                value={batchPrefix}
                onChange={(e) => setBatchPrefix(e.target.value)}
                placeholder="如 JP住宅"
                className="xiya-input w-full px-3 py-2 text-xs"
              />
            </label>

            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">期望出口国家代码（选填）</span>
              <input
                value={batchCountry}
                onChange={(e) => setBatchCountry(e.target.value)}
                placeholder="如 JP / US / VN"
                className="xiya-input w-full px-3 py-2 font-mono uppercase text-xs"
              />
            </label>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                onClick={handlePasteClipboard}
                className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1 px-2.5 py-1.5 cursor-pointer"
              >
                <ClipboardPaste className="w-3.5 h-3.5" />
                从剪贴板粘贴
              </button>
              <button
                type="button"
                onClick={() => fileInputRef.current?.click()}
                className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1 px-2.5 py-1.5 cursor-pointer"
              >
                <FileUp className="w-3.5 h-3.5" />
                上传 .txt 文件
              </button>
              <input
                ref={fileInputRef}
                type="file"
                accept=".txt,.csv,.list,text/plain"
                onChange={handleFileChange}
                className="hidden"
              />
              <button
                type="button"
                onClick={() => {
                  setRawText(SAMPLE_PROXIES);
                  setClipboardMsg(null);
                }}
                className="xiya-btn xiya-btn-ghost px-2.5 py-1.5 cursor-pointer"
              >
                填入示例
              </button>
              {rawText && (
                <button
                  type="button"
                  onClick={() => {
                    setRawText('');
                    setClipboardMsg(null);
                  }}
                  className="xiya-btn xiya-btn-ghost px-2.5 py-1.5 cursor-pointer"
                >
                  清空
                </button>
              )}
            </div>

            {clipboardMsg && (
              <span style={{ color: 'var(--warning)' }}>{clipboardMsg}</span>
            )}
          </div>

          <textarea
            rows={5}
            value={rawText}
            onChange={(e) => setRawText(e.target.value)}
            placeholder={
              '粘贴单条或批量代理文本（每行一条），支持：\nhostname:port:username:password\nsocks5://username:password@hostname:port\nusername:password@hostname:port\nhostname:port@username:password\nhostname:port'
            }
            className="xiya-textarea w-full p-3 font-mono text-xs resize-y leading-relaxed"
          />

          {previewRows.length > 0 && (
            <div className="space-y-2">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-3 font-mono tabular-nums">
                  <span style={{ color: 'var(--success)' }}>● 有效 {counts.valid} 条</span>
                  <span style={{ color: 'var(--warning)' }}>● 重复 {counts.duplicate} 条</span>
                  <span style={{ color: 'var(--danger)' }}>● 异常 {counts.error} 条</span>
                </div>
                <div className="flex flex-wrap items-center gap-4">
                  <label className="inline-flex items-center gap-1.5 cursor-pointer select-none">
                    <input
                      type="checkbox"
                      checked={skipDuplicates}
                      onChange={(e) => setSkipDuplicates(e.target.checked)}
                      style={{ accentColor: 'var(--accent)' }}
                    />
                    <span>跳过重复节点</span>
                  </label>
                  <label className="inline-flex items-center gap-1.5 cursor-pointer select-none">
                    <input
                      type="checkbox"
                      checked={autoTest}
                      onChange={(e) => setAutoTest(e.target.checked)}
                      style={{ accentColor: 'var(--accent)' }}
                    />
                    <span>导入后自动测活</span>
                  </label>
                </div>
              </div>

              <div className="max-h-56 overflow-y-auto rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)]">
                <table className="xiya-table w-full text-left border-collapse">
                  <thead className="sticky top-0 bg-[var(--bg-elevated)]">
                    <tr className="border-b border-[var(--border)] text-[var(--muted)]">
                      <th className="px-2.5 py-1.5 font-medium">#</th>
                      <th className="px-2.5 py-1.5 font-medium">状态</th>
                      <th className="px-2.5 py-1.5 font-medium">协议</th>
                      <th className="px-2.5 py-1.5 font-medium">主机 : 端口</th>
                      <th className="px-2.5 py-1.5 font-medium">用户名</th>
                      <th className="px-2.5 py-1.5 font-medium">密码</th>
                      <th className="px-2.5 py-1.5 font-medium">识别格式 / 说明</th>
                    </tr>
                  </thead>
                  <tbody>
                    {previewRows.map(({ parsed, status, reason }) => (
                      <tr
                        key={`${parsed.lineNumber}-${parsed.raw}`}
                        className="font-mono"
                      >
                        <td className="px-2.5 py-1.5 text-[var(--muted)] tabular-nums">{parsed.lineNumber}</td>
                        <td className="px-2.5 py-1.5">
                          {status === 'valid' && (
                            <span
                              className="xiya-badge inline-flex items-center gap-1"
                              style={{ background: 'var(--success-soft)', color: 'var(--success)' }}
                            >
                              <CheckCircle2 className="w-3 h-3" />
                              有效
                            </span>
                          )}
                          {status === 'duplicate' && (
                            <span
                              className="xiya-badge inline-flex items-center gap-1"
                              style={{ background: 'var(--warning-soft)', color: 'var(--warning)' }}
                            >
                              重复
                            </span>
                          )}
                          {status === 'error' && (
                            <span
                              className="xiya-badge inline-flex items-center gap-1"
                              style={{ background: 'var(--danger-soft)', color: 'var(--danger)' }}
                            >
                              <XCircle className="w-3 h-3" />
                              异常
                            </span>
                          )}
                        </td>
                        <td className="px-2.5 py-1.5">
                          {parsed.proxyType ? parsed.proxyType.toUpperCase() : '-'}
                        </td>
                        <td className="px-2.5 py-1.5 tabular-nums">
                          {parsed.host && parsed.port ? `${parsed.host}:${parsed.port}` : '-'}
                        </td>
                        <td className="px-2.5 py-1.5 text-[var(--muted)]">
                          {parsed.username || '-'}
                        </td>
                        <td className="px-2.5 py-1.5 text-[var(--muted)]">
                          {parsed.password ? '••••••' : '无'}
                        </td>
                        <td className="px-2.5 py-1.5 text-[var(--muted)] truncate max-w-[260px]">
                          {status === 'valid'
                            ? `${parsed.detectedFormat || ''}${parsed.remark ? ` · 备注: ${parsed.remark}` : ''}`
                            : reason || parsed.error}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          )}

          <div className="flex justify-end gap-2">
            <button
              type="button"
              onClick={() => setShowImport(false)}
              className="xiya-btn xiya-btn-secondary px-3.5 py-1.5 cursor-pointer"
            >
              取消
            </button>
            <button
              type="button"
              disabled={importableRows.length === 0 || importing}
              onClick={handleBatchImport}
              className="xiya-btn xiya-btn-primary inline-flex items-center gap-1.5 px-4 py-1.5 font-medium cursor-pointer disabled:opacity-50"
            >
              <Upload className="w-3.5 h-3.5" />
              {importing
                ? autoTest
                  ? '导入并测活中...'
                  : '导入中...'
                : `一键导入 ${importableRows.length} 条代理`}
            </button>
          </div>
        </div>
      )}

      {showAdd && (
        <form ref={formRef} onSubmit={handleSubmit} className="xiya-card-elevated p-4 space-y-3">
          <div className="font-semibold text-sm">{editing ? `编辑代理「${editing.label}」` : '新增 HTTP / SOCKS5 代理'}</div>
          {editing && <p className="text-[var(--muted)]">已有环境绑定保留，运行中的环境在下次启动时应用修改。</p>}

          <div className="xiya-subtle p-2.5 space-y-1.5">
            <div className="flex items-center justify-between gap-2">
              <span className="inline-flex items-center gap-1 font-medium" style={{ color: 'var(--accent)' }}>
                <Sparkles className="w-3.5 h-3.5" />
                智能粘贴自动填充
              </span>
              {smartHint && <span className="text-[var(--muted)]">{smartHint}</span>}
            </div>
            <input
              value={smartLine}
              onChange={(e) => handleSmartFill(e.target.value)}
              placeholder="直接粘贴任意格式代理串（如 socks5://user:pass@host:port 或 host:port:user:pass）自动拆分填充"
              className="xiya-input w-full px-3 py-1.5 font-mono text-xs"
            />
          </div>

          <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5">
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">节点别名</span>
              <input
                value={label}
                onChange={(e) => setLabel(e.target.value)}
                placeholder="例如：JP 住宅 #01"
                className="xiya-input w-full px-3 py-2 text-xs"
              />
            </label>
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">协议类型</span>
              <select
                value={proxyType}
                onChange={(e) => setProxyType(e.target.value as ProxyProtocol)}
                className="xiya-select w-full px-3 py-2 text-xs"
              >
                <option value="socks5" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                  SOCKS5
                </option>
                <option value="http" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                  HTTP
                </option>
              </select>
            </label>
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">期望出口国家代码（选填，用于防串线拦截）</span>
              <input
                value={expectedCountry}
                onChange={(e) => setExpectedCountry(e.target.value)}
                placeholder="如 JP / VN / US"
                maxLength={2}
                className="xiya-input w-full px-3 py-2 font-mono uppercase text-xs"
              />
            </label>
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">主机 IP / 域名 *</span>
              <input
                required
                value={host}
                onChange={(e) => setHost(e.target.value)}
                placeholder="127.0.0.1 或代理商域名"
                className="xiya-input w-full px-3 py-2 font-mono text-xs"
              />
            </label>
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">端口 *</span>
              <input
                required
                type="number"
                min={1}
                max={65535}
                value={port}
                onChange={(e) => setPort(e.target.value)}
                className="xiya-input w-full px-3 py-2 font-mono tabular-nums text-xs"
              />
            </label>
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">用户名（选填）</span>
              <input
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                className="xiya-input w-full px-3 py-2 font-mono text-xs"
              />
            </label>
            <div className="space-y-2 sm:col-span-2">
              <label className="space-y-1 block">
                <span className="text-[var(--muted)]">{editing?.hasPassword ? '新密码（留空保留已保存密码）' : '密码（选填）'}</span>
                <input
                  type="password"
                  autoComplete="new-password"
                  disabled={removePassword}
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  className="xiya-input w-full px-3 py-2 font-mono text-xs disabled:opacity-50"
                />
              </label>
              {editing?.hasPassword && (
                <label className="inline-flex items-center gap-2 cursor-pointer">
                  <input
                    type="checkbox"
                    checked={removePassword}
                    onChange={(e) => setRemovePassword(e.target.checked)}
                    style={{ accentColor: 'var(--accent)' }}
                  />
                  清除已保存密码
                </label>
              )}
            </div>
          </div>
          <div className="flex justify-end gap-2">
            <button
              type="button"
              disabled={saving}
              onClick={() => {
                setPassword('');
                setSmartLine('');
                setShowAdd(false);
                setEditing(null);
              }}
              className="xiya-btn xiya-btn-secondary px-3.5 py-1.5 cursor-pointer"
            >
              取消
            </button>
            <button
              type="submit"
              disabled={saving}
              className="xiya-btn xiya-btn-primary px-4 py-1.5 font-medium cursor-pointer"
            >
              {saving ? '保存中…' : '保存代理'}
            </button>
          </div>
        </form>
      )}

      {/* Search & Status Filter Bar */}
      {proxies.length > 0 && (
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="xiya-segmented" role="tablist" aria-label="代理测活状态筛选">
            {filterTabs.map((ft) => (
              <button
                key={ft.id}
                type="button"
                role="tab"
                aria-selected={statusFilter === ft.id}
                data-active={statusFilter === ft.id}
                onClick={() => setStatusFilter(ft.id)}
                className="xiya-segmented-item inline-flex items-center gap-1.5 cursor-pointer tabular-nums"
              >
                <span>{ft.label}</span>
                <span className="text-[11px] opacity-75 font-mono">{ft.count}</span>
              </button>
            ))}
          </div>

          <label className="relative grow sm:grow-0 min-w-[240px] max-w-sm">
            <Search className="absolute left-2.5 top-1/2 -translate-y-1/2 w-3.5 h-3.5 text-[var(--muted)] pointer-events-none" aria-hidden="true" />
            <input
              type="search"
              data-xiya-search="true"
              aria-label="搜索代理节点"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="搜索别名、主机、国家或出口 IP"
              className="xiya-input w-full pl-8 pr-8 py-1.5 text-xs"
            />
            {search && (
              <button
                type="button"
                onClick={() => setSearch('')}
                aria-label="清空代理搜索"
                className="absolute right-2 top-1/2 -translate-y-1/2 p-0.5 rounded hover:bg-[var(--bg-hover)] text-[var(--muted)] hover:text-[var(--text)] cursor-pointer"
              >
                <X className="w-3.5 h-3.5" />
              </button>
            )}
          </label>
        </div>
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
            <table className="xiya-table w-full text-left border-collapse text-xs">
              <thead className="sticky top-0 z-10 bg-[var(--bg-elevated)]">
                <tr className="border-b border-[var(--border)] text-[var(--muted)]">
                  <th className="py-2.5 px-3 font-medium">节点别名 / 地址</th>
                  <th className="py-2.5 px-3 font-medium">协议</th>
                  <th className="py-2.5 px-3 font-medium">国家 / 出口 IP</th>
                  <th className="py-2.5 px-3 font-medium">测活延迟</th>
                  <th className="py-2.5 px-3 font-medium">绑定环境 / 云手机</th>
                  <th className="py-2.5 px-3 font-medium" style={{ textAlign: 'right' }}>操作</th>
                </tr>
              </thead>
              <tbody>
                {filteredProxies.map((px) => {
                  const countryCode =
                    normalizeCountryCode(px.lastCheck?.country) ||
                    normalizeCountryCode(px.expectedCountry) ||
                    inferProxyCountry({ host: px.host, username: px.username, expectedCountry: px.expectedCountry });
                  const boundCount = boundCounts.get(px.id) ?? 0;
                  return (
                    <tr key={px.id}>
                      <td className="py-2.5 px-3">
                        <div className="space-y-1 min-w-0">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="font-semibold text-[var(--text)]">{px.label}</span>
                            {teamResourceCreators.has(px.id) && (
                              <span className="xiya-badge bg-[var(--bg-chip)] text-[var(--muted)]">
                                团队 @{teamResourceCreators.get(px.id)}
                              </span>
                            )}
                          </div>
                          <div className="font-mono text-[11px] text-[var(--muted)] truncate max-w-[280px]">
                            {px.host}:{px.port}
                            {px.username ? ` · ${px.username}` : ''}
                            {px.hasPassword ? ' · 已存密' : ''}
                          </div>
                          {teamManager && onShareProxy && sharingProxyId === px.id && (
                            <div className="flex flex-wrap items-center gap-1.5 pt-1">
                              <span className="text-[var(--muted)]">目标分组：</span>
                              {shareableGroups.length > 0 && (
                                <select
                                  aria-label="代理共享分组"
                                  value={shareableGroups.includes(shareGroup) ? shareGroup : '__custom__'}
                                  onChange={(e) => {
                                    if (e.target.value !== '__custom__') setShareGroup(e.target.value);
                                  }}
                                  className="xiya-select px-2 py-1 text-xs"
                                >
                                  {shareableGroups.map((g) => (
                                    <option key={g} value={g} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                                      {g}
                                    </option>
                                  ))}
                                  <option value="__custom__" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                                    自定义…
                                  </option>
                                </select>
                              )}
                              <input
                                type="text"
                                value={shareGroup}
                                onChange={(e) => setShareGroup(e.target.value)}
                                placeholder="分组名（如 default）"
                                className="xiya-input w-28 px-2 py-1 text-xs"
                              />
                              <button
                                type="button"
                                disabled={sharingBusy}
                                onClick={() => void confirmShareProxy(px.id)}
                                className="xiya-btn xiya-btn-primary px-2.5 py-1 font-medium cursor-pointer disabled:opacity-50"
                              >
                                {sharingBusy ? '共享中…' : '确认共享'}
                              </button>
                              <button
                                type="button"
                                disabled={sharingBusy}
                                onClick={() => setSharingProxyId(null)}
                                className="xiya-btn xiya-btn-secondary px-2 py-1 cursor-pointer"
                              >
                                取消
                              </button>
                            </div>
                          )}
                        </div>
                      </td>
                      <td className="py-2.5 px-3 whitespace-nowrap">
                        <span className="xiya-badge bg-[var(--bg-chip)] font-mono text-[var(--text-secondary)]">
                          {px.proxyType.toUpperCase()}
                        </span>
                      </td>
                      <td className="py-2.5 px-3 whitespace-nowrap">
                        <div className="flex items-center gap-1.5 flex-wrap">
                          {countryCode && (
                            <span
                              className="xiya-badge font-mono font-semibold"
                              style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
                            >
                              {countryCode}
                            </span>
                          )}
                          {px.lastCheck?.ok && px.lastCheck.exitIp ? (
                            <span className="font-mono text-[11px] text-[var(--text-secondary)] tabular-nums">
                              {px.lastCheck.exitIp}
                            </span>
                          ) : px.expectedCountry ? (
                            <span className="text-[11px] text-[var(--muted)]">期望 {px.expectedCountry}</span>
                          ) : (
                            <span className="text-[11px] text-[var(--muted)]">—</span>
                          )}
                          {px.lastCheck?.ok && px.lastCheck.geoConflict && (
                            <span
                              className="xiya-badge font-medium cursor-help"
                              style={{ background: 'var(--warning-soft)', color: 'var(--warning)' }}
                              title={px.lastCheck.geoNote || '不同地理库对该出口 IP 归属判定不一致'}
                            >
                              地理库分歧
                            </span>
                          )}
                        </div>
                      </td>
                      <td className="py-2.5 px-3 whitespace-nowrap">
                        {!px.lastCheck ? (
                          <span className="xiya-badge bg-[var(--bg-chip)] text-[var(--muted)]">未测活</span>
                        ) : px.lastCheck.ok ? (
                          <span
                            className="xiya-badge font-mono tabular-nums font-medium"
                            style={latencyBadgeStyle(px.lastCheck.latencyMs)}
                          >
                            <span className="xiya-status-dot" style={{ background: latencyBadgeStyle(px.lastCheck.latencyMs).color }} />
                            {px.lastCheck.latencyMs}ms
                          </span>
                        ) : (
                          <span
                            className="xiya-badge font-mono max-w-[180px] truncate"
                            style={{ background: 'var(--danger-soft)', color: 'var(--danger)' }}
                            title={px.lastCheck.error || '校验失败'}
                          >
                            {px.lastCheck.error || '校验失败'}
                          </span>
                        )}
                      </td>
                      <td className="py-2.5 px-3 whitespace-nowrap">
                        <div className="flex flex-wrap items-center gap-1">
                          <span
                            className="xiya-badge font-mono tabular-nums"
                            style={{
                              background: boundCount > 0 ? 'var(--accent-soft)' : 'var(--bg-chip)',
                              color: boundCount > 0 ? 'var(--accent)' : 'var(--muted)'
                            }}
                          >
                            {boundCount} 个环境
                          </span>
                          {(boundPhonesByProxyId[px.id] ?? []).map((phoneName) => (
                            <span
                              key={phoneName}
                              className="xiya-badge inline-flex items-center gap-0.5 text-[10px]"
                              style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
                            >
                              <Smartphone className="w-2.5 h-2.5" />
                              {phoneName}
                            </span>
                          ))}
                        </div>
                      </td>
                      <td className="py-2.5 px-3 whitespace-nowrap text-right">
                        <div className="inline-flex items-center gap-1.5">
                          {teamManager && onShareProxy && (
                            <button
                              type="button"
                              disabled={sharingBusy}
                              onClick={() => openSharePrompt(px)}
                              className="xiya-btn xiya-btn-ghost inline-flex items-center gap-1 px-2 py-1 font-medium cursor-pointer disabled:opacity-50"
                              style={{ color: 'var(--accent)' }}
                              title="加密共享代理节点及账密到团队"
                            >
                              <CloudUpload className="w-3.5 h-3.5" />
                              共享
                            </button>
                          )}
                          <button
                            type="button"
                            onClick={() => {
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
                                  if (onNotify) onNotify(`设置失败：${String(err)}`, 'error');
                                });
                            }}
                            className="xiya-btn xiya-btn-ghost p-1 cursor-pointer"
                            title={
                              globalDefault?.source === 'proxy' && globalDefault.id === px.id
                                ? '当前云手机全局默认节点'
                                : '设为云手机全局默认节点'
                            }
                          >
                            <Star
                              className={`w-3.5 h-3.5 ${
                                globalDefault?.source === 'proxy' && globalDefault.id === px.id
                                  ? 'text-[var(--accent)] fill-[var(--accent)]'
                                  : 'text-[var(--muted)]'
                              }`}
                            />
                          </button>
                          <button
                            type="button"
                            onClick={() => setBindingEdgeProxy(px)}
                            className="xiya-btn xiya-btn-ghost inline-flex items-center gap-1 px-2 py-1 font-medium cursor-pointer"
                            title="一键绑定该代理到云手机（支持 transit 链式代理）"
                          >
                            <Smartphone className="w-3.5 h-3.5" />
                            云手机
                          </button>
                          <button
                            type="button"
                            disabled={testingAll || Boolean(testingId)}
                            onClick={() => handleTest(px.id)}
                            className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1 px-2.5 py-1 font-medium cursor-pointer disabled:opacity-50"
                            style={{ color: 'var(--accent)' }}
                          >
                            <Activity className="w-3.5 h-3.5" />
                            {testingId === px.id ? '测活中…' : '测活校验'}
                          </button>
                          <button
                            type="button"
                            disabled={saving}
                            onClick={() => openProxyForm(px)}
                            className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1 px-2.5 py-1 cursor-pointer"
                            aria-label={`编辑代理 ${px.label}`}
                          >
                            <Pencil className="w-3.5 h-3.5" />
                            编辑
                          </button>
                          <button
                            type="button"
                            onClick={() => onDeleteProxy(px.id)}
                            className="xiya-btn xiya-btn-danger p-1.5 cursor-pointer"
                            title="删除代理"
                            aria-label={`删除代理 ${px.label}`}
                          >
                            <Trash2 className="w-3.5 h-3.5" />
                          </button>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </div>
      )}
      <BindProxyToEdgeModal
        open={bindingEdgeProxy !== null || bindingVpnNode !== null}
        proxy={bindingEdgeProxy}
        vpnNode={bindingVpnNode}
        proxies={proxies}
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
