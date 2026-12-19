import { useCallback, useEffect, useMemo, useState } from 'react';
import { AlertTriangle, Check, Loader2, Shield, Smartphone, X } from 'lucide-react';
import { api } from '../../api';
import type { ProxyView } from '../../types';
import type { K30GlobalDefaultProxy, K30VpnNode } from '../../utils/vpnParser';
import { isK30SupportedProtocol } from '../../utils/vpnParser';
import {
  type K30HostConfig,
  type K30InstanceView,
  buildK30ProxyRequestFromVpnNode,
  normalizeInstanceRow,
  parseCommaLines,
  parseK30Error,
  statusTone
} from './edgeUtils';

interface BindProxyToEdgeModalProps {
  open: boolean;
  proxy: ProxyView | null;
  vpnNode?: K30VpnNode | null;
  proxies: ProxyView[];
  onClose: () => void;
  onGlobalDefaultChange?: (next: K30GlobalDefaultProxy | null) => void;
  onNotify: (msg: string, tone?: 'info' | 'success' | 'error') => void;
}

export function BindProxyToEdgeModal({
  open,
  proxy,
  vpnNode = null,
  proxies,
  onClose,
  onGlobalDefaultChange,
  onNotify
}: BindProxyToEdgeModalProps) {
  const [hosts, setHosts] = useState<K30HostConfig[]>([]);
  const [hostId, setHostId] = useState('');
  const [instances, setInstances] = useState<K30InstanceView[]>([]);
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [transitProxyId, setTransitProxyId] = useState('');
  const [bypassIps, setBypassIps] = useState('192.168.1.0/24');
  const [loading, setLoading] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [conflictIds, setConflictIds] = useState<string[]>([]);
  const [setAsGlobal, setSetAsGlobal] = useState(false);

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
    setTransitProxyId('');
    setSelectedIds([]);
    setConflictIds([]);
    setError(null);
    setSetAsGlobal(false);
    let cancelled = false;
    (async () => {
      setLoading(true);
      try {
        const hostList = await api.k30ListHosts();
        if (cancelled) return;
        setHosts(hostList);
        const picked = hostList.find((h) => h.isDefault)?.id ?? hostList[0]?.id ?? '';
        setHostId(picked);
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

  const transitOptions = useMemo(
    () => proxies.filter((p) => p.id !== proxy?.id),
    [proxies, proxy?.id]
  );

  const selectedTransit = useMemo(
    () => transitOptions.find((p) => p.id === transitProxyId) ?? null,
    [transitOptions, transitProxyId]
  );

  if (!open || (!proxy && !vpnNode)) return null;
  const activeLabel = proxy ? proxy.label : vpnNode ? vpnNode.name : '';
  const activeType = proxy ? proxy.proxyType : vpnNode ? vpnNode.protocol : '';
  const k30Compat = isK30SupportedProtocol(activeType);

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
    if (!hostId || targetIds.length === 0) return;
    setSubmitting(true);
    setError(null);
    const bypassIpList = parseCommaLines(bypassIps);
    let okCount = 0;
    const newConflicts: string[] = [];
    const failed: string[] = [];

    for (const dbId of targetIds) {
      try {
        if (switchLegacyFirst) {
          await api.k30ProxyStop(hostId, dbId, true);
        }
        if (vpnNode) {
          await api.k30ProxySet(
            hostId,
            dbId,
            buildK30ProxyRequestFromVpnNode(vpnNode, null, bypassIpList)
          );
        } else if (proxy) {
          await api.k30ProxySetFromXiya(
            hostId,
            dbId,
            proxy.id,
            transitProxyId || null,
            bypassIpList,
            []
          );
        }
        okCount++;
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

    if (okCount > 0) {
      if (setAsGlobal) {
        try {
          const def = await api.k30SetGlobalDefaultProxy({
            source: proxy ? 'proxy' : 'vpn',
            id: proxy ? proxy.id : vpnNode!.id,
            label: activeLabel,
            transitProxyId: proxy ? transitProxyId || null : null
          });
          onGlobalDefaultChange?.(def);
        } catch {
          // 忽略默认设置失败，主绑定已成功
        }
      }
      onNotify(`已将节点「${activeLabel}」绑定至 ${okCount} 台云手机`, 'success');
      void loadInstances(hostId);
    }
    if (newConflicts.length > 0) {
      setError(`以下 ${newConflicts.length} 台云手机正在使用旧版代理，可点击下方按钮一键切换。`);
    } else if (failed.length > 0) {
      setError(failed.join('；'));
    } else if (okCount === targetIds.length) {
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
              （{activeType.toUpperCase()}）· shared-mihomo TPROXY · Fail-close
            </p>
          </div>
          <button type="button" className="xiya-btn xiya-btn-ghost p-1" onClick={onClose}>
            <X className="w-4 h-4" />
          </button>
        </div>

        {!k30Compat && (
          <div className="rounded-lg border border-[var(--warning)]/40 bg-[var(--warning-soft)] px-3 py-2 text-xs text-[var(--warning)] flex items-start gap-2">
            <AlertTriangle className="w-4 h-4 shrink-0 mt-0.5" />
            <span>
              K30 CBS shared-mihomo 支持 <code>ss / vmess / vless / trojan / hysteria2 / anytls / socks5 / http</code>，暂不支持{' '}
              <b>{activeType.toUpperCase()}</b>，绑定将会被宿主机拒绝。建议切换至兼容节点或 SOCKS5/HTTP 代理。
            </span>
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

              {proxy && (
                <label className="block space-y-1">
                  <span className="text-[var(--text-secondary)]">中转节点（可选 transit）</span>
                  <select
                    value={transitProxyId}
                    onChange={(e) => setTransitProxyId(e.target.value)}
                    className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 text-[var(--text)]"
                  >
                    <option value="">无（单跳直连出口）</option>
                    {transitOptions.map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.label} ({p.proxyType.toUpperCase()})
                      </option>
                    ))}
                  </select>
                </label>
              )}
            </div>

            {selectedTransit && proxy && (
              <div className="xiya-subtle rounded-lg px-3 py-1.5 text-[11px] font-mono text-[var(--text-secondary)] flex items-center gap-1.5 flex-wrap">
                <Shield className="w-3.5 h-3.5 text-[var(--accent)] shrink-0" />
                <span>云手机</span>
                <span>→</span>
                <span className="text-[var(--accent)]">{selectedTransit.label}</span>
                <span>→</span>
                <span className="text-[var(--text)]">{proxy.label}</span>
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
                placeholder="192.168.1.0/24"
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
                className="rounded border-[var(--border)]"
              />
              同时将「{activeLabel}」设为云手机全局默认节点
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
                disabled={submitting}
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
            disabled={submitting || selectedIds.length === 0 || !hostId || !k30Compat}
            onClick={() => void applyBind(selectedIds, false)}
          >
            {submitting ? '绑定中…' : `绑定到所选云手机（${selectedIds.length}）`}
          </button>
        </div>
      </div>
    </div>
  );
}
