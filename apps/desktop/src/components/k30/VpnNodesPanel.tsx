import { useMemo, useState } from 'react';
import {
  ArrowUpDown,
  Link2,
  Loader2,
  Plus,
  RefreshCw,
  Search,
  Smartphone,
  Star,
  Trash2,
  Zap
} from 'lucide-react';
import { api } from '../../api';
import {
  type K30GlobalDefaultProxy,
  type K30VpnNode,
  type K30VpnSubscription,
  extractTrafficSummaryFromNodes,
  formatCleanNodeSubtitle,
  formatLatencyTone,
  getK30ProtocolSupport,
  isInfoNode,
} from '../../utils/vpnParser';
import {
  getVpnLegacyHint,
  vpnSubscriptionSourceLabel
} from '../../utils/vpnSubscriptionHints';
import { formatReadableError } from '../../utils/readableError';

const TCP_SPEED_HINT = 'TCP 建连测速（仅端口可达，不代表协议可用或真实出网）';

interface VpnNodesPanelProps {
  nodes: K30VpnNode[];
  subscriptions: K30VpnSubscription[];
  globalDefault: K30GlobalDefaultProxy | null;
  boundPhonesByVpnId: Record<string, string[]>;
  onOpenImport: () => void;
  onNodesChange: (nextNodes: K30VpnNode[], nextSubs?: K30VpnSubscription[]) => void;
  onGlobalDefaultChange: (next: K30GlobalDefaultProxy | null) => void;
  onBindNodeToPhones: (node: K30VpnNode) => void;
  onApplyGlobalToAllPhones: () => void;
  onRefreshSubscription: (sub: K30VpnSubscription) => Promise<void>;
  onNotify: (msg: string, tone?: 'success' | 'error' | 'info') => void;
}

export function VpnNodesPanel({
  nodes,
  subscriptions,
  globalDefault,
  boundPhonesByVpnId,
  onOpenImport,
  onNodesChange,
  onGlobalDefaultChange,
  onBindNodeToPhones,
  onApplyGlobalToAllPhones,
  onRefreshSubscription,
  onNotify
}: VpnNodesPanelProps) {
  const [activeSubId, setActiveSubId] = useState<string>('all');
  const [search, setSearch] = useState('');
  const [sortByLatency, setSortByLatency] = useState(false);
  const [onlyAvailable, setOnlyAvailable] = useState(false);
  const [onlyK30Compat, setOnlyK30Compat] = useState(false);
  const [hideInfo, setHideInfo] = useState(true);
  const [testingBatch, setTestingBatch] = useState(false);
  const [testingIds, setTestingIds] = useState<string[]>([]);
  const [refreshingSubId, setRefreshingSubId] = useState<string | null>(null);
  const [confirmDeleteSubId, setConfirmDeleteSubId] = useState<string | null>(null);

  const ungroupedCount = useMemo(
    () =>
      nodes.filter(
        (n) => !n.subscriptionId || !subscriptions.some((s) => s.id === n.subscriptionId)
      ).length,
    [nodes, subscriptions]
  );

  const activeSub = useMemo(
    () => subscriptions.find((s) => s.id === activeSubId) ?? null,
    [subscriptions, activeSubId]
  );
  const legacyHint = useMemo(() => getVpnLegacyHint(nodes, subscriptions), [nodes, subscriptions]);

  const tabNodes = useMemo(() => {
    if (activeSubId === 'all') return nodes;
    if (activeSubId === 'ungrouped') {
      return nodes.filter(
        (n) => !n.subscriptionId || !subscriptions.some((s) => s.id === n.subscriptionId)
      );
    }
    return nodes.filter((n) => n.subscriptionId === activeSubId);
  }, [nodes, subscriptions, activeSubId]);

  const realCount = useMemo(
    () => tabNodes.filter((n) => !(n.isInfo || isInfoNode(n.name))).length,
    [tabNodes]
  );

  const compatCount = useMemo(
    () =>
      tabNodes.filter(
        (n) => !(n.isInfo || isInfoNode(n.name)) && getK30ProtocolSupport(n.protocol).usable
      ).length,
    [tabNodes]
  );

  const visibleNodes = useMemo(() => {
    const kw = search.trim().toLowerCase();
    const filtered = tabNodes.filter((n) => {
      const info = Boolean(n.isInfo || isInfoNode(n.name));
      if (hideInfo && info) return false;
      if (onlyK30Compat && !getK30ProtocolSupport(n.protocol).usable) return false;
      if (onlyAvailable && (n.latencyMs === null || n.latencyMs === undefined)) return false;
      if (kw) {
        const hay = `${n.name} ${n.protocol} ${n.server ?? ''} ${n.subscriptionName ?? ''}`.toLowerCase();
        if (!hay.includes(kw)) return false;
      }
      return true;
    });
    if (!sortByLatency) return filtered;
    return [...filtered].sort((a, b) => {
      const la = a.latencyMs ?? Number.POSITIVE_INFINITY;
      const lb = b.latencyMs ?? Number.POSITIVE_INFINITY;
      return la - lb;
    });
  }, [tabNodes, search, hideInfo, onlyK30Compat, onlyAvailable, sortByLatency]);

  const handleBatchTest = async () => {
    const targets = tabNodes
      .filter((n) => !(n.isInfo || isInfoNode(n.name)))
      .map((n) => n.id);
    if (targets.length === 0) {
      onNotify('当前分组没有可测速的节点', 'info');
      return;
    }
    setTestingBatch(true);
    try {
      const next = await api.k30TestVpnNodes(targets);
      onNodesChange(next);
      const ok = next.filter(
        (n) => targets.includes(n.id) && n.latencyMs !== null && n.latencyMs !== undefined
      ).length;
      onNotify(
        `TCP 建连测速完成：${ok} / ${targets.length} 个节点端口可达（不代表协议可用或真实出网）`,
        ok > 0 ? 'success' : 'error'
      );
    } catch (err) {
      onNotify(`测速失败：${formatReadableError(err)}`, 'error');
    } finally {
      setTestingBatch(false);
    }
  };

  const handleSingleTest = async (node: K30VpnNode) => {
    setTestingIds((prev) => [...prev, node.id]);
    try {
      const next = await api.k30TestVpnNodes([node.id]);
      onNodesChange(next);
      const updated = next.find((n) => n.id === node.id);
      if (updated?.latencyMs !== null && updated?.latencyMs !== undefined) {
        onNotify(
          `${node.name}：TCP 建连延迟 ${updated.latencyMs}ms（仅端口可达，不代表协议可用或真实出网）`,
          'success'
        );
      } else {
        onNotify(`${node.name}：TCP 建连失败（${updated?.probeError || '连接超时'}）`, 'error');
      }
    } catch (err) {
      onNotify(`测速失败：${formatReadableError(err)}`, 'error');
    } finally {
      setTestingIds((prev) => prev.filter((id) => id !== node.id));
    }
  };

  const handleSetGlobal = async (node: K30VpnNode) => {
    const support = getK30ProtocolSupport(node.protocol);
    if (!support.usable) {
      onNotify(support.reason || `K30 CBS 暂不支持 ${node.protocol.toUpperCase()} 协议`, 'error');
      return;
    }
    if (support.warning?.level === 'experimental') {
      onNotify(support.warning.message, 'info');
    }
    try {
      const next = await api.k30SetGlobalDefaultProxy({
        source: 'vpn',
        id: node.id,
        label: node.name,
        transitProxyId: null
      });
      onGlobalDefaultChange(next);
      onNotify(`已将「${node.name}」设为云手机全局默认节点`, 'success');
    } catch (err) {
      onNotify(`设置失败：${formatReadableError(err)}`, 'error');
    }
  };

  const handleDeleteNode = async (node: K30VpnNode) => {
    try {
      const next = await api.k30DeleteVpnNode(node.id);
      const nextSubs = await api.k30ListVpnSubscriptions();
      onNodesChange(next, nextSubs);
      if (globalDefault?.source === 'vpn' && globalDefault.id === node.id) {
        onGlobalDefaultChange(null);
      }
      onNotify(`已删除节点「${node.name}」`, 'success');
    } catch (err) {
      onNotify(`删除失败：${formatReadableError(err)}`, 'error');
    }
  };

  const handleDeleteSub = async (sub: K30VpnSubscription) => {
    try {
      const res = await api.k30DeleteVpnSubscription(sub.id);
      onNodesChange(res.nodes, res.subscriptions);
      setActiveSubId('all');
      setConfirmDeleteSubId(null);
      onNotify(`已删除订阅「${sub.name}」及其节点`, 'success');
    } catch (err) {
      onNotify(`删除订阅失败：${formatReadableError(err)}`, 'error');
    }
  };

  const chipClass = (active: boolean) =>
    `px-2.5 py-1 rounded-full text-[11px] border transition cursor-pointer ${
      active
        ? 'border-[var(--accent)] bg-[var(--accent)]/15 text-[var(--accent)] font-medium'
        : 'border-[var(--border)] bg-[var(--bg-subtle)] text-[var(--muted)] hover:text-[var(--text)]'
    }`;

  if (nodes.length === 0 && subscriptions.length === 0) {
    return null;
  }

  const subTrafficText = activeSub
    ? activeSub.trafficInfo || extractTrafficSummaryFromNodes(tabNodes)
    : '';

  return (
    <div className="xiya-card-elevated p-4 space-y-3">
      {/* 标题与主操作 */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2 min-w-0">
          <Link2 className="w-4 h-4 text-[var(--accent)] shrink-0" />
          <span className="text-sm font-semibold text-[var(--text)]">
            VPN / 机场订阅节点（{realCount}）
          </span>
          <span className="text-[11px] text-[var(--muted)]">
            K30 可用 {compatCount} 个 · 加密保存在本机
          </span>
          <span className="text-[11px] text-[var(--muted)]">测速为 TCP 建连测速（仅端口可达，不代表协议可用或真实出网）</span>
        </div>
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            className="xiya-btn xiya-btn-secondary py-1 px-2.5 text-xs cursor-pointer"
            disabled={testingBatch}
            title={TCP_SPEED_HINT}
            onClick={() => void handleBatchTest()}
          >
            {testingBatch ? (
              <Loader2 className="w-3.5 h-3.5 animate-spin" />
            ) : (
              <Zap className="w-3.5 h-3.5" />
            )}
            {testingBatch ? 'TCP 测速中…' : 'TCP 建连测速'}
          </button>
          <button
            type="button"
            className="xiya-btn xiya-btn-primary py-1 px-2.5 text-xs cursor-pointer"
            onClick={onOpenImport}
          >
            <Plus className="w-3.5 h-3.5" />
            导入订阅
          </button>
        </div>
      </div>

      {/* 全局默认出口提示条 */}
      {globalDefault && (
        <div className="rounded-lg border border-[var(--accent)]/35 bg-[var(--accent)]/10 px-3 py-2 flex flex-wrap items-center justify-between gap-2 text-xs">
          <div className="flex items-center gap-1.5 min-w-0">
            <Star className="w-3.5 h-3.5 text-[var(--accent)] fill-[var(--accent)] shrink-0" />
            <span className="text-[var(--muted)]">云手机全局默认节点：</span>
            <span className="font-medium text-[var(--text)] truncate">{globalDefault.label}</span>
          </div>
          <div className="flex items-center gap-1.5 shrink-0">
            <button
              type="button"
              className="xiya-btn xiya-btn-secondary py-1 px-2 text-[11px] cursor-pointer"
              onClick={onApplyGlobalToAllPhones}
            >
              <Smartphone className="w-3 h-3" />
              一键应用到全部云机
            </button>
            <button
              type="button"
              className="xiya-btn xiya-btn-ghost py-1 px-2 text-[11px] text-[var(--muted)] cursor-pointer"
              onClick={() => {
                void api
                  .k30SetGlobalDefaultProxy(null)
                  .then((next) => {
                    onGlobalDefaultChange(next);
                    onNotify('已清除云手机全局默认节点', 'info');
                  })
                  .catch((err) => onNotify(`清除失败：${formatReadableError(err)}`, 'error'));
              }}
            >
              清除
            </button>
          </div>
        </div>
      )}

      {/* 多订阅标签页 */}
      <div className="flex flex-wrap items-center gap-1.5">
        <button
          type="button"
          className={chipClass(activeSubId === 'all')}
          onClick={() => setActiveSubId('all')}
        >
          全部订阅 ({nodes.filter((n) => !(n.isInfo || isInfoNode(n.name))).length})
        </button>
        {subscriptions.map((sub) => (
          <button
            key={sub.id}
            type="button"
            className={chipClass(activeSubId === sub.id)}
            onClick={() => {
              setActiveSubId(sub.id);
              setConfirmDeleteSubId(null);
            }}
          >
            {sub.name} ({sub.nodeCount})
          </button>
        ))}
        {ungroupedCount > 0 && (
          <button
            type="button"
            className={chipClass(activeSubId === 'ungrouped')}
            onClick={() => setActiveSubId('ungrouped')}
          >
            未分组 / 旧导入 ({ungroupedCount})
          </button>
        )}
      </div>

      {/* 旧版订阅节点缺少嵌套 rawConfig 时的自愈刷新提示 */}
      {legacyHint.showWarning && (
          <div className="rounded-lg border border-[var(--warning)]/40 bg-[var(--warning)]/10 px-3 py-2 flex flex-wrap items-center justify-between gap-2 text-xs">
            <span className="text-[var(--text)]">
              {legacyHint.message}
            </span>
            {legacyHint.refreshableSubscriptions.length > 0 && (
              <button
                type="button"
                className="xiya-btn xiya-btn-secondary py-1 px-2.5 text-[11px] cursor-pointer shrink-0"
                disabled={refreshingSubId !== null}
                onClick={async () => {
                  for (const sub of legacyHint.refreshableSubscriptions) {
                    setRefreshingSubId(sub.id);
                    try {
                      await onRefreshSubscription(sub);
                    } finally {
                      setRefreshingSubId(null);
                    }
                  }
                }}
              >
                <RefreshCw
                  className={`w-3 h-3 ${refreshingSubId !== null ? 'animate-spin' : ''}`}
                />
                一键刷新订阅补齐
              </button>
            )}
          </div>
      )}

      {/* 单订阅信息条（流量 / 到期 / 刷新 / 删除整条订阅） */}
      {activeSub && (
        <div className="xiya-subtle rounded-lg px-3 py-2 flex flex-wrap items-center justify-between gap-2 text-xs">
          <div className="min-w-0 space-y-0.5">
            <div className="font-medium text-[var(--text)] truncate">{activeSub.name}</div>
            <div className="text-[11px] text-[var(--muted)] truncate">
              {subTrafficText || '未提供流量信息'}
              {vpnSubscriptionSourceLabel(activeSub)
                ? ` · ${vpnSubscriptionSourceLabel(activeSub)}`
                : ''}
              {activeSub.updatedAt
                ? ` · 更新于 ${new Date(activeSub.updatedAt * 1000).toLocaleString()}`
                : ''}
            </div>
          </div>
          <div className="flex items-center gap-1.5 shrink-0">
            {activeSub.url && (
              <button
                type="button"
                className="xiya-btn xiya-btn-secondary py-1 px-2 text-[11px] cursor-pointer"
                disabled={refreshingSubId === activeSub.id}
                onClick={() => {
                  setRefreshingSubId(activeSub.id);
                  void onRefreshSubscription(activeSub).finally(() => setRefreshingSubId(null));
                }}
              >
                <RefreshCw
                  className={`w-3 h-3 ${refreshingSubId === activeSub.id ? 'animate-spin' : ''}`}
                />
                刷新订阅
              </button>
            )}
            {confirmDeleteSubId === activeSub.id ? (
              <button
                type="button"
                className="xiya-btn py-1 px-2 text-[11px] bg-[var(--danger)] text-white cursor-pointer"
                onClick={() => void handleDeleteSub(activeSub)}
              >
                确认删除整条订阅
              </button>
            ) : (
              <button
                type="button"
                className="xiya-btn xiya-btn-ghost py-1 px-2 text-[11px] text-[var(--danger)] cursor-pointer"
                onClick={() => setConfirmDeleteSubId(activeSub.id)}
              >
                <Trash2 className="w-3 h-3" />
                删除订阅
              </button>
            )}
          </div>
        </div>
      )}

      {/* 搜索与筛选工具条 */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            className={chipClass(sortByLatency)}
            title="按 TCP 建连延迟排序（仅端口可达，不代表协议可用或真实出网）"
            onClick={() => setSortByLatency((v) => !v)}
          >
            <ArrowUpDown className="w-3 h-3 inline mr-1" />
            按 TCP 延迟排序
          </button>
          <button
            type="button"
            className={chipClass(onlyAvailable)}
            title={`仅显示 TCP 端口可达节点（${TCP_SPEED_HINT}）`}
            onClick={() => setOnlyAvailable((v) => !v)}
          >
            仅看 TCP 可达
          </button>
          <button
            type="button"
            className={chipClass(onlyK30Compat)}
            onClick={() => setOnlyK30Compat((v) => !v)}
          >
            仅看 K30 可用
          </button>
          <button
            type="button"
            className={chipClass(hideInfo)}
            onClick={() => setHideInfo((v) => !v)}
          >
            隐藏信息条
          </button>
        </div>
        <div className="relative w-full sm:w-56">
          <Search className="w-3.5 h-3.5 text-[var(--muted)] absolute left-2.5 top-1/2 -translate-y-1/2" />
          <input
            type="text"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="搜索节点名、协议或域名…"
            className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] pl-8 pr-2.5 py-1 text-xs text-[var(--text)]"
          />
        </div>
      </div>

      {/* 节点卡片网格 */}
      {visibleNodes.length === 0 ? (
        <div className="xiya-subtle rounded-lg py-6 text-center text-xs text-[var(--muted)]">
          当前筛选条件下没有匹配节点
        </div>
      ) : (
        <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-2">
          {visibleNodes.map((node) => {
            const support = getK30ProtocolSupport(node.protocol);
            const k30Usable = support.usable;
            const k30Blocked = !support.supported || support.warning?.level === 'unsupported';
            const k30Experimental = support.warning?.level === 'experimental';
            const k30Tone = k30Usable && !k30Experimental
              ? { color: 'var(--success)', background: 'rgba(34,197,94,0.12)' }
              : k30Blocked
                ? { color: 'var(--danger)', background: 'rgba(239,68,68,0.12)' }
                : { color: 'var(--warning)', background: 'rgba(245,158,11,0.12)' };
            const k30Label = !support.supported
              ? 'K30 不支持'
              : support.warning?.level === 'unsupported'
                ? 'K30 已停用'
                : k30Experimental
                  ? 'K30 实验性'
                  : 'K30 可用';
            const latency = formatLatencyTone(node);
            const phones = boundPhonesByVpnId[node.id] ?? [];
            const isTesting = testingIds.includes(node.id);
            const isGlobal = globalDefault?.source === 'vpn' && globalDefault.id === node.id;

            return (
              <div
                key={node.id}
                className={`xiya-subtle rounded-lg px-3 py-2.5 flex flex-col gap-1.5 border ${
                  isGlobal ? 'border-[var(--accent)]/60' : 'border-transparent'
                }`}
              >
                <div className="flex items-start justify-between gap-2">
                  <div className="min-w-0">
                    <div className="text-xs font-medium text-[var(--text)] truncate flex items-center gap-1.5">
                      <span className="truncate">{node.name}</span>
                      {node.subscriptionName && activeSubId === 'all' && (
                        <span className="text-[10px] px-1.5 py-0.5 rounded bg-[var(--bg-elevated)] text-[var(--muted)] shrink-0">
                          {node.subscriptionName}
                        </span>
                      )}
                    </div>
                    <div className="text-[10px] font-mono text-[var(--muted)] truncate mt-0.5">
                      {formatCleanNodeSubtitle(node)}
                    </div>
                  </div>
                  <span
                    className="xiya-badge text-[10px] font-mono shrink-0"
                    style={{ color: latency.colorVar }}
                    title="TCP 建连延迟（仅端口可达，不代表协议可用或真实出网）"
                  >
                    {isTesting ? 'TCP 测速中' : `TCP ${latency.text}`}
                  </span>
                </div>

                <div className="flex flex-wrap items-center justify-between gap-1.5 pt-0.5">
                  <div className="flex flex-wrap items-center gap-1 min-w-0">
                    <span
                      className="text-[10px] px-1.5 py-0.5 rounded"
                      style={k30Tone}
                      title={
                        support.warning?.message ||
                        support.reason ||
                        '真机验证可用：SOCKS5 / Shadowsocks / VLESS / Hysteria2 / HTTP'
                      }
                    >
                      {k30Label}
                    </span>
                    {phones.map((phoneName) => (
                      <span
                        key={phoneName}
                        className="text-[10px] px-1.5 py-0.5 rounded bg-[var(--accent)]/15 text-[var(--accent)] inline-flex items-center gap-0.5"
                      >
                        <Smartphone className="w-2.5 h-2.5" />
                        {phoneName}
                      </span>
                    ))}
                  </div>

                  <div className="flex items-center gap-1 shrink-0">
                    <button
                      type="button"
                      className="xiya-btn xiya-btn-ghost p-1 cursor-pointer"
                      title={TCP_SPEED_HINT}
                      disabled={isTesting}
                      onClick={() => void handleSingleTest(node)}
                    >
                      {isTesting ? (
                        <Loader2 className="w-3 h-3 animate-spin" />
                      ) : (
                        <Zap className="w-3 h-3 text-[var(--muted)]" />
                      )}
                    </button>
                    <button
                      type="button"
                      className="xiya-btn xiya-btn-ghost p-1 cursor-pointer"
                      title={isGlobal ? '当前全局默认节点' : '设为云手机全局默认节点'}
                      onClick={() => void handleSetGlobal(node)}
                    >
                      <Star
                        className={`w-3 h-3 ${
                          isGlobal
                            ? 'text-[var(--accent)] fill-[var(--accent)]'
                            : 'text-[var(--muted)]'
                        }`}
                      />
                    </button>
                    <button
                      type="button"
                      className="xiya-btn xiya-btn-secondary py-0.5 px-2 text-[11px] cursor-pointer"
                      disabled={!k30Usable}
                      title={k30Usable ? '绑定到云手机' : support.reason || '当前 K30 固件不可用'}
                      onClick={() => onBindNodeToPhones(node)}
                    >
                      <Smartphone className="w-3 h-3" />
                      云手机
                    </button>
                    <button
                      type="button"
                      className="xiya-btn xiya-btn-ghost p-1 text-[var(--danger)] cursor-pointer"
                      title="删除 VPN 节点"
                      onClick={() => void handleDeleteNode(node)}
                    >
                      <Trash2 className="w-3 h-3" />
                    </button>
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
