import { useMemo, useState } from 'react';
import { AlertTriangle, Download, Link2, Loader2, Shield, X } from 'lucide-react';
import { api } from '../../api';
import {
  type K30VpnNode,
  type K30VpnSubscription,
  deriveSubscriptionName,
  extractTrafficSummaryFromNodes,
  formatCleanNodeSubtitle,
  getK30ProtocolSupport,
  isInfoNode,
  parseSubscriptionUserinfo,
  parseVpnInput
} from '../../utils/vpnParser';
import { formatReadableError } from '../../utils/readableError';
import { useEscapeToClose } from '../../hooks/useEscapeToClose';

interface VpnSubscribeModalProps {
  open: boolean;
  onClose: () => void;
  onSaved: (nodes: K30VpnNode[], subscriptions: K30VpnSubscription[]) => void;
  onNotify: (msg: string, tone?: 'info' | 'success' | 'error') => void;
}

export function VpnSubscribeModal({ open, onClose, onSaved, onNotify }: VpnSubscribeModalProps) {
  const [subUrl, setSubUrl] = useState('');
  const [subName, setSubName] = useState('');
  const [rawText, setRawText] = useState('');
  const [trafficInfo, setTrafficInfo] = useState('');
  const [fetching, setFetching] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEscapeToClose(open, fetching || saving, onClose);

  const parsedNodes = useMemo(() => {
    if (!rawText.trim()) return [];
    const fallbackGroup = subName.trim() || 'VPN 订阅';
    return parseVpnInput(rawText, fallbackGroup).map((n) => ({
      ...n,
      isInfo: Boolean(n.isInfo || isInfoNode(n.name))
    }));
  }, [rawText, subName]);

  const stats = useMemo(() => {
    const real = parsedNodes.filter((n) => !n.isInfo);
    const compat = real.filter((n) => getK30ProtocolSupport(n.protocol).usable);
    const info = parsedNodes.filter((n) => n.isInfo);
    return { realCount: real.length, compatCount: compat.length, infoCount: info.length };
  }, [parsedNodes]);

  if (!open) return null;

  const handleFetch = async () => {
    const url = subUrl.trim();
    if (!url) {
      setError('请先填写订阅链接（http:// 或 https://）');
      return;
    }
    setFetching(true);
    setError(null);
    try {
      const meta = await api.k30FetchSubscriptionMeta(url);
      setRawText(meta.content);
      if (!subName.trim()) {
        setSubName(deriveSubscriptionName(url));
      }
      const headerTraffic = parseSubscriptionUserinfo(meta.userinfo || '');
      const parsedPreview = parseVpnInput(meta.content, subName.trim() || 'VPN 订阅');
      const fallbackTraffic = extractTrafficSummaryFromNodes(parsedPreview);
      setTrafficInfo(headerTraffic || fallbackTraffic);

      const real = parsedPreview.filter((n) => !isInfoNode(n.name));
      if (real.length === 0 && parsedPreview.length === 0) {
        setError('已拉取订阅内容，但未识别出可用节点，请检查是否为 Base64 / URI / Clash YAML 格式');
      } else {
        onNotify(`已拉取订阅，识别出 ${real.length} 个有效节点`, 'success');
      }
    } catch (err) {
      setError(formatReadableError(err));
    } finally {
      setFetching(false);
    }
  };

  const handleSave = async () => {
    if (parsedNodes.length === 0) {
      setError('暂无可保存的节点');
      return;
    }
    const finalName =
      subName.trim() ||
      (subUrl.trim() ? deriveSubscriptionName(subUrl.trim()) : `手动导入 ${new Date().toLocaleDateString()}`);
    const subId = `sub-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`;
    const finalTraffic = trafficInfo || extractTrafficSummaryFromNodes(parsedNodes);

    const subscription: K30VpnSubscription = {
      id: subId,
      name: finalName,
      url: subUrl.trim(),
      updatedAt: Math.floor(Date.now() / 1000),
      nodeCount: stats.realCount,
      trafficInfo: finalTraffic
    };

    const taggedNodes: K30VpnNode[] = parsedNodes.map((n) => ({
      ...n,
      subscriptionId: subId,
      subscriptionName: finalName,
      group: finalName
    }));

    setSaving(true);
    setError(null);
    try {
      const res = await api.k30SaveVpnSubscription(subscription, taggedNodes);
      onSaved(res.nodes, res.subscriptions);
      onNotify(`已保存订阅「${finalName}」（${stats.realCount} 个节点）`, 'success');
      setRawText('');
      setSubUrl('');
      setSubName('');
      setTrafficInfo('');
      onClose();
    } catch (err) {
      setError(formatReadableError(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4">
      <div className="xiya-card-elevated xiya-modal-enter w-full max-w-2xl p-5 space-y-4">
        <div className="flex items-start justify-between gap-2">
          <div>
            <h3 className="text-sm font-semibold text-[var(--text)] flex items-center gap-1.5">
              <Link2 className="w-4 h-4 text-[var(--accent)]" />
              导入 VPN / 机场订阅（支持多订阅管理）
            </h3>
            <p className="text-[11px] text-[var(--muted)] mt-0.5">
              支持订阅链接、明文节点 URI、Base64 与 Clash YAML（含多行 proxies 段）。每个订阅独立分组，可随时测速与删除；带远端链接的订阅支持刷新。
            </p>
          </div>
          <button type="button" className="xiya-btn xiya-btn-ghost p-1 cursor-pointer" onClick={onClose}>
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="space-y-3 text-xs">
          <div className="grid grid-cols-1 sm:grid-cols-3 gap-2">
            <label className="block space-y-1 sm:col-span-2">
              <span className="text-[var(--text-secondary)]">订阅链接（可选）</span>
              <div className="flex gap-2">
                <input
                  type="url"
                  value={subUrl}
                  onChange={(e) => setSubUrl(e.target.value)}
                  placeholder="https://example.com/api/v1/client/subscribe?token=..."
                  className="flex-1 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 text-[var(--text)]"
                />
                <button
                  type="button"
                  className="xiya-btn xiya-btn-secondary shrink-0 cursor-pointer"
                  disabled={fetching}
                  onClick={() => void handleFetch()}
                >
                  {fetching ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <Download className="w-3.5 h-3.5" />}
                  {fetching ? '拉取中…' : '拉取订阅'}
                </button>
              </div>
            </label>
            <label className="block space-y-1">
              <span className="text-[var(--text-secondary)]">订阅名称</span>
              <input
                type="text"
                value={subName}
                onChange={(e) => setSubName(e.target.value)}
                placeholder="例如：日本专线 / 主力机场"
                className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 text-[var(--text)]"
              />
            </label>
          </div>

          <label className="block space-y-1">
            <span className="text-[var(--text-secondary)]">或直接粘贴节点 / Base64 / Clash YAML 内容</span>
            <textarea
              value={rawText}
              onChange={(e) => setRawText(e.target.value)}
              rows={5}
              placeholder="vless://...&#10;vmess://...&#10;ss://...&#10;socks5://user:pass@host:port"
              className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-2 font-mono text-[11px] text-[var(--text)]"
            />
          </label>

          {parsedNodes.length > 0 && (
            <div className="space-y-1.5">
              <div className="flex flex-wrap items-center justify-between gap-2 text-[11px]">
                <span className="text-[var(--text-secondary)]">
                  预览：有效节点 <b className="text-[var(--text)]">{stats.realCount}</b> · K30 可用{' '}
                  <b style={{ color: stats.compatCount > 0 ? 'var(--success)' : 'var(--warning)' }}>
                    {stats.compatCount}
                  </b>
                  {stats.infoCount > 0 ? ` · 自动识别信息条 ${stats.infoCount}` : ''}
                </span>
                {trafficInfo && (
                  <span className="text-[var(--muted)] truncate max-w-xs" title={trafficInfo}>
                    {trafficInfo}
                  </span>
                )}
              </div>

              {stats.compatCount === 0 && stats.realCount > 0 && (
                <div className="rounded-lg border border-[var(--warning)]/40 bg-[var(--warning-soft)] px-3 py-2 text-[11px] text-[var(--warning)] flex items-start gap-2">
                  <AlertTriangle className="w-3.5 h-3.5 shrink-0 mt-0.5" />
                  <span>
          当前订阅不含当前 K30 固件可用的协议（<code>ss / vmess / vless / hysteria2 / socks5 / http</code>；anytls / trojan 已确认不可用）。可尝试向服务商索取 v2ray/ss 格式订阅，或直接使用「网络代理」中的 SOCKS5/HTTP 节点。
                  </span>
                </div>
              )}

              <div className="max-h-40 overflow-y-auto rounded-lg border border-[var(--border)] divide-y divide-[var(--border)] bg-[var(--bg-subtle)]/40">
                {parsedNodes
                  .filter((n) => !n.isInfo)
                  .slice(0, 60)
                  .map((n) => {
                    const support = getK30ProtocolSupport(n.protocol);
                    const usable = support.usable;
                    const blocked = !support.supported || support.warning?.level === 'unsupported';
                    const experimental = support.warning?.level === 'experimental';
                    const badgeLabel = !support.supported
                      ? 'K30 不支持'
                      : support.warning?.level === 'unsupported'
                        ? 'K30 已停用'
                        : experimental
                          ? 'K30 实验性'
                          : 'K30 可用';
                    return (
                      <div key={n.id} className="px-3 py-1.5 flex items-center justify-between gap-2">
                        <div className="min-w-0">
                          <div className="font-medium text-[var(--text)] truncate">{n.name}</div>
                          <div className="text-[10px] font-mono text-[var(--muted)] truncate">
                            {formatCleanNodeSubtitle(n)}
                          </div>
                        </div>
                        <span
                          className="text-[10px] px-1.5 py-0.5 rounded shrink-0"
                          title={support.warning?.message || support.reason || '真机验证可用'}
                          style={
                            usable && !experimental
                              ? { color: 'var(--success)', background: 'rgba(34,197,94,0.12)' }
                              : blocked
                                ? { color: 'var(--danger)', background: 'rgba(239,68,68,0.12)' }
                                : { color: 'var(--warning)', background: 'rgba(245,158,11,0.12)' }
                          }
                        >
                          {badgeLabel}
                        </span>
                      </div>
                    );
                  })}
              </div>
            </div>
          )}

          <div className="xiya-subtle rounded-lg px-3 py-2 text-[11px] text-[var(--muted)] flex items-start gap-1.5">
            <Shield className="w-3.5 h-3.5 text-[var(--accent)] shrink-0 mt-0.5" />
            <span>
              所有节点 URI 与订阅地址均加密保存于本机状态文件；当前 VPN 节点用于绑定云手机内置 mihomo TPROXY（PC 指纹浏览器仍走原有 HTTP/SOCKS5 代理桥）。
            </span>
          </div>
        </div>

        {error && (
          <div className="rounded-lg border border-[var(--danger)]/40 bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)]">
            {error}
          </div>
        )}

        <div className="flex items-center justify-end gap-2">
          <button type="button" className="xiya-btn xiya-btn-secondary cursor-pointer" onClick={onClose}>
            取消
          </button>
          <button
            type="button"
            className="xiya-btn xiya-btn-primary cursor-pointer"
            disabled={saving || parsedNodes.length === 0}
            onClick={() => void handleSave()}
          >
            {saving ? '保存中…' : `保存订阅（${stats.realCount} 节点）`}
          </button>
        </div>
      </div>
    </div>
  );
}
