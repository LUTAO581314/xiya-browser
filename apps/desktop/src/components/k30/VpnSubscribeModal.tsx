import { useMemo, useState } from 'react';
import { AlertTriangle, Download, Link2, Loader2, Shield, X } from 'lucide-react';
import { api } from '../../api';
import { maskVpnUri, parseVpnInput, type K30VpnNode } from '../../utils/vpnParser';

interface VpnSubscribeModalProps {
  open: boolean;
  onClose: () => void;
  onSaved: (nodes: K30VpnNode[]) => void;
  onNotify: (msg: string, tone?: 'info' | 'success' | 'error') => void;
}

export function VpnSubscribeModal({
  open,
  onClose,
  onSaved,
  onNotify
}: VpnSubscribeModalProps) {
  const [subUrl, setSubUrl] = useState('');
  const [group, setGroup] = useState('购买的 VPN');
  const [rawText, setRawText] = useState('');
  const [fetching, setFetching] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const previewNodes = useMemo(() => parseVpnInput(rawText, group), [rawText, group]);

  if (!open) return null;

  const handleFetch = async () => {
    const trimmed = subUrl.trim();
    if (!trimmed) {
      setError('请输入购买的 VPN / 机场订阅地址（http:// 或 https://）');
      return;
    }
    setFetching(true);
    setError(null);
    try {
      const content = await api.k30FetchSubscription(trimmed);
      setRawText(content);
      const parsed = parseVpnInput(content, group);
      if (parsed.length === 0) {
        setError('订阅拉取成功，但未识别到可用节点（支持 vless/vmess/ss/trojan/socks5/http 或 Clash inline proxies）。');
      } else {
        onNotify(`已解析 ${parsed.length} 个 VPN 节点，请确认后保存`, 'success');
      }
    } catch (err) {
      setError(typeof err === 'string' ? err : err instanceof Error ? err.message : String(err));
    } finally {
      setFetching(false);
    }
  };

  const handleSave = async () => {
    if (previewNodes.length === 0) {
      setError('没有可保存的节点，请先拉取订阅或粘贴节点 URI');
      return;
    }
    setSaving(true);
    setError(null);
    try {
      const saved = await api.k30SaveVpnNodes(previewNodes);
      onSaved(saved);
      onNotify(`已加密保存 ${previewNodes.length} 个 VPN 节点`, 'success');
      setSubUrl('');
      setRawText('');
      onClose();
    } catch (err) {
      setError(typeof err === 'string' ? err : err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4">
      <div className="xiya-card-elevated xiya-modal-enter w-full max-w-2xl p-5 space-y-4 max-h-[90vh] flex flex-col">
        <div className="flex items-start justify-between gap-2 shrink-0">
          <div>
            <h3 className="text-sm font-semibold text-[var(--text)] flex items-center gap-1.5">
              <Link2 className="w-4 h-4 text-[var(--accent)]" />
              导入 VPN / 机场订阅
            </h3>
            <p className="text-[11px] text-[var(--muted)] mt-0.5">
              粘贴购买的订阅链接或节点 URI（VLESS / VMess / SS / Trojan / SOCKS5 / HTTP），加密保存在本地后可直接绑定到云手机或用作中转节点（transit）。
            </p>
          </div>
          <button type="button" className="xiya-btn xiya-btn-ghost p-1" onClick={onClose}>
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="space-y-3 text-xs overflow-y-auto flex-1 pr-1">
          <div className="grid grid-cols-1 sm:grid-cols-3 gap-2">
            <label className="block space-y-1 sm:col-span-2">
              <span className="text-[var(--text-secondary)]">VPN / 机场订阅地址</span>
              <div className="flex gap-1.5">
                <input
                  type="url"
                  value={subUrl}
                  onChange={(e) => setSubUrl(e.target.value)}
                  placeholder="https://your-vpn-provider/subscribe?token=..."
                  className="flex-1 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 font-mono text-[var(--text)] focus:outline-none focus:border-[var(--accent)]"
                />
                <button
                  type="button"
                  className="xiya-btn xiya-btn-secondary shrink-0"
                  disabled={fetching}
                  onClick={() => void handleFetch()}
                >
                  {fetching ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <Download className="w-3.5 h-3.5" />}
                  {fetching ? '拉取中…' : '拉取订阅'}
                </button>
              </div>
            </label>
            <label className="block space-y-1">
              <span className="text-[var(--text-secondary)]">分组名称</span>
              <input
                type="text"
                value={group}
                onChange={(e) => setGroup(e.target.value)}
                placeholder="购买的 VPN"
                className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 text-[var(--text)] focus:outline-none focus:border-[var(--accent)]"
              />
            </label>
          </div>

          <label className="block space-y-1">
            <span className="text-[var(--text-secondary)]">
              或直接粘贴节点 URI / Base64 订阅内容 / Clash YAML（每行一条）
            </span>
            <textarea
              rows={5}
              value={rawText}
              onChange={(e) => setRawText(e.target.value)}
              placeholder={'vless://...\nvmess://...\nss://...\nsocks5://user:pass@host:port'}
              className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-2 font-mono text-[11px] text-[var(--text)] focus:outline-none focus:border-[var(--accent)]"
            />
          </label>

          {error && (
            <div className="rounded-lg border border-[var(--warning)]/40 bg-[var(--warning-soft)] px-3 py-2 text-[var(--warning)] flex items-start gap-2">
              <AlertTriangle className="w-4 h-4 shrink-0 mt-0.5" />
              <span>{error}</span>
            </div>
          )}

          <div className="space-y-1.5">
            <div className="flex items-center justify-between text-[var(--text-secondary)]">
              <span className="inline-flex items-center gap-1.5">
                <Shield className="w-3.5 h-3.5 text-[var(--accent)]" />
                预览已识别节点（{previewNodes.length} 个，凭据已脱敏）
              </span>
            </div>
            {previewNodes.length > 0 && (
              <div className="max-h-48 overflow-y-auto rounded-lg border border-[var(--border)] divide-y divide-[var(--border)] bg-[var(--bg-surface)]">
                {previewNodes.map((node) => (
                  <div key={node.id} className="px-3 py-2 flex items-center justify-between gap-2">
                    <div className="min-w-0">
                      <div className="font-medium text-[var(--text)] truncate">{node.name}</div>
                      <div className="text-[10px] font-mono text-[var(--muted)] truncate">
                        {maskVpnUri(node.uri)}
                      </div>
                    </div>
                    <span className="xiya-badge text-[10px] uppercase shrink-0">{node.protocol}</span>
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>

        <div className="flex items-center justify-end gap-2 pt-2 border-t border-[var(--border)] shrink-0">
          <button type="button" className="xiya-btn xiya-btn-secondary" onClick={onClose}>
            取消
          </button>
          <button
            type="button"
            className="xiya-btn xiya-btn-primary"
            disabled={saving || previewNodes.length === 0}
            onClick={() => void handleSave()}
          >
            {saving ? '保存中…' : `保存 ${previewNodes.length} 个 VPN 节点`}
          </button>
        </div>
      </div>
    </div>
  );
}
