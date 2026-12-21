import { useEffect, useRef, useState, type FormEvent } from 'react';
import { Network, Sparkles } from 'lucide-react';
import {
  inferProxyCountry,
  normalizeCountryCode,
  parseProxyLine,
  prependCountryPrefix,
  type ProxyProtocol
} from '../../utils/proxyParser';
import type { CreateProxyInput, ProxyView } from '../../types';
import { useEscapeToClose } from '../../hooks/useEscapeToClose';
import {
  relayExitModeLongLabel,
  relayNodeSummary,
  relayPrimaryDisplayName
} from './relayUi';

interface Props {
  editing: ProxyView | null;
  saving: boolean;
  onSavingChange: (saving: boolean) => void;
  onSaveProxy: (input: CreateProxyInput, id?: string) => Promise<boolean>;
  onClose: () => void;
  onSaved: () => void;
}

type RelayExitMode = 'relay' | 'chain';

export function ProxyForm({
  editing,
  saving,
  onSavingChange,
  onSaveProxy,
  onClose,
  onSaved
}: Props) {
  const editingRelay = editing?.relay ?? null;
  // Manual form state + smart single-line autofill
  const [smartLine, setSmartLine] = useState('');
  const [smartHint, setSmartHint] = useState<string | null>(null);
  const [label, setLabel] = useState(editing?.label ?? '');
  const [proxyType, setProxyType] = useState<ProxyProtocol>(editing?.proxyType === 'http' ? 'http' : 'socks5');
  const [host, setHost] = useState(editing?.host ?? '');
  const [port, setPort] = useState(
    editing?.port && editing.port > 0 ? String(editing.port) : '1080'
  );
  const [username, setUsername] = useState(editing?.username ?? '');
  const [password, setPassword] = useState('');
  const [expectedCountry, setExpectedCountry] = useState(editing?.expectedCountry ?? '');
  const [removePassword, setRemovePassword] = useState(false);
  const [relayEnabled, setRelayEnabled] = useState(Boolean(editingRelay));
  const [removeRelay, setRemoveRelay] = useState(false);
  const [exitMode, setExitMode] = useState<RelayExitMode>(
    editingRelay && editingRelay.exitMode === 'chain' ? 'chain' : 'relay'
  );
  const [primaryUri, setPrimaryUri] = useState('');
  const [primaryName, setPrimaryName] = useState('');
  const [backupUri, setBackupUri] = useState('');
  const [backupName, setBackupName] = useState('');
  const [formError, setFormError] = useState<string | null>(null);
  const formRef = useRef<HTMLFormElement>(null);

  const clearSensitiveFields = () => {
    setPassword('');
    setSmartLine('');
    setPrimaryUri('');
    setBackupUri('');
  };

  useEscapeToClose(true, saving, () => {
    if (saving) return;
    clearSensitiveFields();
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

  const relayDirect = relayEnabled && exitMode === 'relay';
  const canKeepExistingPrimaryUri = Boolean(editingRelay?.hasPrimaryUri);
  const primaryUriRequired = relayEnabled && !canKeepExistingPrimaryUri;

  const handleRelayToggle = (checked: boolean) => {
    setRelayEnabled(checked);
    setFormError(null);
    if (editingRelay) setRemoveRelay(!checked);
  };

  const handleRemoveRelayToggle = (checked: boolean) => {
    setRemoveRelay(checked);
    setRelayEnabled(!checked);
    setFormError(null);
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (saving) return;
    setFormError(null);
    const trimmedHost = host.trim();
    const trimmedUsername = username.trim();
    const parsedPort = Number(port);
    const portValid = Number.isInteger(parsedPort) && parsedPort >= 1 && parsedPort <= 65535;
    const trimmedPrimaryUri = primaryUri.trim();
    const trimmedBackupUri = backupUri.trim();
    const trimmedPrimaryName = primaryName.trim();
    const trimmedBackupName = backupName.trim();

    if (relayEnabled && primaryUriRequired && !trimmedPrimaryUri) {
      setFormError('请填写主 Relay 的 VLESS + Reality URI');
      return;
    }
    if (!relayDirect) {
      if (!trimmedHost) {
        setFormError(relayEnabled ? '链式落地模式请填写 Exit 主机 IP / 域名' : '请填写代理主机 IP / 域名');
        return;
      }
      if (!portValid) {
        setFormError('端口须为 1-65535 的整数');
        return;
      }
    }

    onSavingChange(true);
    try {
      const normalizedExpected = expectedCountry.trim().toUpperCase();
      let fallbackLabel: string;
      if (relayDirect) {
        const relayBase = trimmedPrimaryName ? `Relay ${trimmedPrimaryName}` : 'Relay Direct';
        fallbackLabel = prependCountryPrefix(relayBase, normalizeCountryCode(normalizedExpected));
      } else {
        fallbackLabel = prependCountryPrefix(
          `${proxyType.toUpperCase()} ${trimmedHost}`,
          normalizeCountryCode(normalizedExpected) ||
            inferProxyCountry({ host: trimmedHost, username: trimmedUsername })
        );
      }
      const input: CreateProxyInput = {
        label: label.trim() || fallbackLabel,
        proxyType: relayDirect ? 'direct' : proxyType,
        host: relayDirect ? '' : trimmedHost,
        port: relayDirect ? 0 : parsedPort,
        username: relayDirect ? '' : trimmedUsername,
        password: relayDirect ? '' : removePassword ? '' : password || undefined,
        expectedCountry: normalizedExpected
      };
      if (relayEnabled) {
        input.relay = {
          primaryUri: trimmedPrimaryUri || undefined,
          backupUri: trimmedBackupUri || undefined,
          primaryName: trimmedPrimaryName || undefined,
          backupName: trimmedBackupName || undefined,
          exitMode
        };
      } else if (editingRelay) {
        input.removeRelay = true;
      }
      const saved = await onSaveProxy(input, editing?.id);
      if (saved) {
        clearSensitiveFields();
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

      {!relayDirect && (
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
      )}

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
          <span className="text-[var(--muted)]">
            {relayDirect ? '出口协议（Relay direct）' : relayEnabled ? 'Exit 协议类型' : '协议类型'}
          </span>
          <select
            value={relayDirect ? 'direct' : proxyType}
            disabled={relayDirect}
            onChange={(e) => setProxyType(e.target.value as ProxyProtocol)}
            className="xiya-select w-full px-3 py-2 text-xs disabled:opacity-50"
          >
            {relayDirect && (
              <option value="direct" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                DIRECT（出口由 Relay 服务端决定）
              </option>
            )}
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
        {!relayDirect && (
          <>
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">
                {relayEnabled ? 'Exit 主机 IP / 域名 *' : '主机 IP / 域名 *'}
              </span>
              <input
                required
                value={host}
                onChange={(e) => {
                  setHost(e.target.value);
                  if (formError) setFormError(null);
                }}
                placeholder={relayEnabled ? '127.0.0.1 或 Exit 域名' : '127.0.0.1 或代理商域名'}
                className="xiya-input w-full px-3 py-2 font-mono text-xs"
              />
            </label>
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">{relayEnabled ? 'Exit 端口 *' : '端口 *'}</span>
              <input
                required
                type="number"
                min={1}
                max={65535}
                value={port}
                onChange={(e) => {
                  setPort(e.target.value);
                  if (formError) setFormError(null);
                }}
                className="xiya-input w-full px-3 py-2 font-mono tabular-nums text-xs"
              />
            </label>
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">
                {relayEnabled ? 'Exit 用户名（选填）' : '用户名（选填）'}
              </span>
              <input
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                className="xiya-input w-full px-3 py-2 font-mono text-xs"
              />
            </label>
            <div className="space-y-2 sm:col-span-2">
              <label className="space-y-1 block">
                <span className="text-[var(--muted)]">
                  {relayEnabled
                    ? editing?.hasPassword
                      ? 'Exit 新密码（留空保留已保存密码）'
                      : 'Exit 密码（选填）'
                    : editing?.hasPassword
                      ? '新密码（留空保留已保存密码）'
                      : '密码（选填）'}
                </span>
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
          </>
        )}
      </div>

      {relayDirect && (
        <div className="xiya-subtle px-3 py-2 text-[11px] text-[var(--muted)]">
          Relay direct（免本机 VPN）已启用：出口由 Relay 服务端决定，主机 / 端口 / 用户名 / 密码由 Relay 配置接管，无需填写本机出口信息；保存时按 DIRECT 协议提交。
        </div>
      )}

      <div className="xiya-subtle p-3 space-y-2.5">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div className="space-y-0.5">
            <label className="inline-flex items-center gap-2 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={relayEnabled}
                onChange={(e) => handleRelayToggle(e.target.checked)}
                style={{ accentColor: 'var(--accent)' }}
              />
              <span className="inline-flex items-center gap-1.5 font-medium text-[var(--text)]">
                <Network className="w-3.5 h-3.5" style={{ color: 'var(--accent)' }} />
                Relay + Exit（免本机 VPN）
              </span>
            </label>
            <p className="text-[11px] text-[var(--muted)] pl-5">
              通过 VLESS + Reality Relay 中继出口，无需本机 VPN；Relay URI 含凭据，仅保存在本地，不会出现在通知或日志中。
            </p>
          </div>
          {editingRelay && (
            <label
              className="inline-flex items-center gap-1.5 cursor-pointer select-none shrink-0"
              title="保存后移除 Relay 配置，改为普通 SOCKS5 / HTTP 代理"
            >
              <input
                type="checkbox"
                checked={removeRelay}
                onChange={(e) => handleRemoveRelayToggle(e.target.checked)}
                style={{ accentColor: 'var(--danger)' }}
              />
              <span style={{ color: removeRelay ? 'var(--danger)' : 'var(--text-secondary)' }}>
                移除 Relay
              </span>
            </label>
          )}
        </div>

        {editingRelay && (
          <div className="rounded-md border border-[var(--border)] bg-[var(--bg-surface)] px-2.5 py-2 text-[11px] space-y-1">
            <div className="flex flex-wrap items-center gap-1.5">
              <span
                className="xiya-badge font-medium"
                style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
              >
                <Network className="w-3 h-3" />
                当前 Relay：{relayPrimaryDisplayName(editingRelay)}
              </span>
              <span className="text-[var(--muted)]">{relayExitModeLongLabel(editingRelay.exitMode)}</span>
            </div>
            <div className="text-[var(--muted)]">
              主节点：{relayNodeSummary(editingRelay.primaryName, editingRelay.primaryServer, editingRelay.primaryPort)}
              {(editingRelay.backupName || editingRelay.backupServer || editingRelay.hasBackupUri) && (
                <>
                  {' '}
                  · 备用：
                  {relayNodeSummary(
                    editingRelay.backupName,
                    editingRelay.backupServer,
                    editingRelay.backupPort
                  )}
                </>
              )}
            </div>
            <div className="text-[var(--muted)]">
              URI 凭据已保存在本地且不会回显；URI 留空将保持当前配置。
            </div>
          </div>
        )}

        {!relayEnabled && editingRelay && (
          <div
            className="rounded-md px-2.5 py-2 text-[11px]"
            style={{ background: 'var(--danger-soft)', color: 'var(--danger)' }}
          >
            保存后将移除 Relay 配置，并按普通代理保存；请在上方填写 SOCKS5 / HTTP 主机 IP / 域名与端口。
          </div>
        )}

        {relayEnabled && (
          <div className="space-y-2.5 max-h-[420px] overflow-y-auto pr-1">
            <div className="space-y-1">
              <div className="text-[var(--muted)]">出口模式</div>
              <div className="grid grid-cols-1 md:grid-cols-2 gap-2">
                {[
                  {
                    value: 'relay' as const,
                    title: 'Relay direct（出口由 Relay 服务端决定）',
                    desc: '免本机 VPN，选择对应 UUID 的 Relay 节点作为出口；无需填写本机 SOCKS5 / HTTP 出口。'
                  },
                  {
                    value: 'chain' as const,
                    title: '链式落地（经 Relay 连接 SOCKS5/HTTP Exit）',
                    desc: '使用表单上方的 Exit 主机 / 端口 / 用户名 / 密码连接 SOCKS5 或 HTTP 出口。'
                  }
                ].map((opt) => {
                  const active = exitMode === opt.value;
                  return (
                    <label
                      key={opt.value}
                      className="flex items-start gap-2 rounded-lg border p-2.5 cursor-pointer"
                      style={{
                        borderColor: active ? 'var(--accent)' : 'var(--border)',
                        background: active ? 'var(--accent-soft)' : 'var(--bg-surface)'
                      }}
                    >
                      <input
                        type="radio"
                        name="relay-exit-mode"
                        value={opt.value}
                        checked={active}
                        onChange={() => {
                          setExitMode(opt.value);
                          setFormError(null);
                        }}
                        className="mt-0.5"
                        style={{ accentColor: 'var(--accent)' }}
                      />
                      <span className="space-y-0.5">
                        <span className="block font-medium text-[var(--text)]">{opt.title}</span>
                        <span className="block text-[11px] text-[var(--muted)] leading-relaxed">
                          {opt.desc}
                        </span>
                      </span>
                    </label>
                  );
                })}
              </div>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5">
              <label className="space-y-1 block sm:col-span-2">
                <span className="text-[var(--muted)]">
                  主 Relay URI（VLESS + Reality）{primaryUriRequired ? ' *' : ''}
                </span>
                <input
                  type="password"
                  autoComplete="new-password"
                  spellCheck={false}
                  required={primaryUriRequired}
                  value={primaryUri}
                  onChange={(e) => {
                    setPrimaryUri(e.target.value);
                    if (formError) setFormError(null);
                  }}
                  placeholder={
                    editingRelay
                      ? canKeepExistingPrimaryUri
                        ? '留空保持当前 Relay URI'
                        : '当前未保存 Relay URI，请粘贴 vless://...'
                      : 'vless://UUID@host:443?...security=reality...'
                  }
                  title="URI 含中继凭据，输入内容已隐藏"
                  className="xiya-input w-full px-3 py-2 font-mono text-xs"
                />
              </label>
              <label className="space-y-1 block">
                <span className="text-[var(--muted)]">主 Relay 名称（选填）</span>
                <input
                  value={primaryName}
                  onChange={(e) => setPrimaryName(e.target.value)}
                  maxLength={80}
                  placeholder={
                    canKeepExistingPrimaryUri
                      ? `留空沿用当前名称${editingRelay?.primaryName ? `（${editingRelay.primaryName}）` : ''}`
                      : '留空使用 URI 中的节点名'
                  }
                  className="xiya-input w-full px-3 py-2 text-xs"
                />
              </label>
            </div>
            <div className="text-[11px] text-[var(--muted)] space-y-0.5">
              <div>
                {editingRelay
                  ? canKeepExistingPrimaryUri
                    ? '留空保持当前主 Relay URI；粘贴新 URI 将替换现有主 Relay。'
                    : '当前记录缺少 Relay URI，请重新填写主 Relay 的 VLESS + Reality URI。'
                  : '必填：请粘贴主 Relay 的 VLESS + Reality URI（后端校验格式并返回脱敏错误）。'}
              </div>
              {primaryUri.trim() && !primaryUri.trim().toLowerCase().startsWith('vless://') && (
                <div style={{ color: 'var(--warning)' }}>
                  URI 需以 vless:// 开头；最终格式由后端校验。
                </div>
              )}
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5">
              <label className="space-y-1 block sm:col-span-2">
                <span className="text-[var(--muted)]">备用 Relay URI（选填）</span>
                <input
                  type="password"
                  autoComplete="new-password"
                  spellCheck={false}
                  value={backupUri}
                  onChange={(e) => setBackupUri(e.target.value)}
                  placeholder={
                    editingRelay?.hasBackupUri
                      ? '留空保持当前备用 Relay URI'
                      : 'vless://UUID@host:443?...security=reality...'
                  }
                  title="URI 含中继凭据，输入内容已隐藏"
                  className="xiya-input w-full px-3 py-2 font-mono text-xs"
                />
              </label>
              <label className="space-y-1 block">
                <span className="text-[var(--muted)]">备用 Relay 名称（选填）</span>
                <input
                  value={backupName}
                  onChange={(e) => setBackupName(e.target.value)}
                  maxLength={80}
                  placeholder="留空使用 URI 中的节点名"
                  className="xiya-input w-full px-3 py-2 text-xs"
                />
              </label>
            </div>
            <div className="text-[11px] text-[var(--muted)]">
              {editingRelay?.hasBackupUri
                ? '备用 Relay 可选；留空保持当前备用 Relay URI，填写新 URI 将替换现有备用 Relay。'
                : '备用 Relay 可选；填写后可用于中继故障切换，留空表示不配置备用 Relay。'}
            </div>

            <div className="text-[11px] text-[var(--muted)]">
              {relayDirect
                ? 'Relay direct 模式已隐藏上方主机 / 端口 / 用户名 / 密码；出口由 Relay 服务端按 UUID 选择对应节点。'
                : '链式落地模式请在表单上方填写 Exit 主机 / 端口 / 用户名 / 密码（SOCKS5 或 HTTP）。'}
            </div>
          </div>
        )}
      </div>

      {formError && (
        <div
          role="alert"
          className="rounded-md px-3 py-2 text-xs"
          style={{ background: 'var(--danger-soft)', color: 'var(--danger)' }}
        >
          {formError}
        </div>
      )}
      <div className="flex justify-end gap-2">
        <button
          type="button"
          disabled={saving}
          onClick={() => {
            clearSensitiveFields();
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
