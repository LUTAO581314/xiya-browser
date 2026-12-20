import { useEffect, useRef, useState, type FormEvent } from 'react';
import { Sparkles } from 'lucide-react';
import {
  inferProxyCountry,
  normalizeCountryCode,
  parseProxyLine,
  prependCountryPrefix,
  type ProxyProtocol
} from '../../utils/proxyParser';
import type { CreateProxyInput, ProxyView } from '../../types';
import { useEscapeToClose } from '../../hooks/useEscapeToClose';

interface Props {
  editing: ProxyView | null;
  saving: boolean;
  onSavingChange: (saving: boolean) => void;
  onSaveProxy: (input: CreateProxyInput, id?: string) => Promise<boolean>;
  onClose: () => void;
  onSaved: () => void;
}

export function ProxyForm({
  editing,
  saving,
  onSavingChange,
  onSaveProxy,
  onClose,
  onSaved
}: Props) {
  // Manual form state + smart single-line autofill
  const [smartLine, setSmartLine] = useState('');
  const [smartHint, setSmartHint] = useState<string | null>(null);
  const [label, setLabel] = useState(editing?.label ?? '');
  const [proxyType, setProxyType] = useState<ProxyProtocol>(editing?.proxyType === 'http' ? 'http' : 'socks5');
  const [host, setHost] = useState(editing?.host ?? '');
  const [port, setPort] = useState(String(editing?.port ?? 1080));
  const [username, setUsername] = useState(editing?.username ?? '');
  const [password, setPassword] = useState('');
  const [expectedCountry, setExpectedCountry] = useState(editing?.expectedCountry ?? '');
  const [removePassword, setRemovePassword] = useState(false);
  const formRef = useRef<HTMLFormElement>(null);
  useEscapeToClose(true, saving, () => {
    if (saving) return;
    setPassword('');
    setSmartLine('');
    onClose();
  });

  useEffect(() => {
    if (editing) {
      formRef.current?.scrollIntoView({ block: 'nearest' });
      formRef.current?.querySelector('input')?.focus({ preventScroll: true });
    }
  }, [editing]);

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
    onSavingChange(true);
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
        onSaved();
      }
    } finally {
      onSavingChange(false);
    }
  };

  return (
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
            onClose();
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
  );
}
