import { useEffect, useMemo, useRef, useState, type ChangeEvent, type FormEvent } from 'react';
import {
  Activity,
  CheckCircle2,
  ClipboardPaste,
  CloudUpload,
  FileUp,
  Pencil,
  Plus,
  Sparkles,
  Trash2,
  Upload,
  XCircle
} from 'lucide-react';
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
  testingAll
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

  return (
    <div className="space-y-3 text-xs">
      <div className="xiya-card p-4 flex flex-wrap items-center justify-between gap-2">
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
            className="xiya-btn inline-flex items-center gap-1.5 px-3.5 py-1.5 font-medium border border-[var(--border)] bg-[var(--bg-subtle)] cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed"
          >
            <Activity className="w-3.5 h-3.5" />
            {testingAll ? '批量测活中…' : '全部一键测活'}
          </button>
          <button
            type="button"
            onClick={toggleImportPanel}
            className="xiya-btn inline-flex items-center gap-1.5 px-3.5 py-1.5 font-medium bg-[var(--accent)] text-[var(--accent-fg)] cursor-pointer"
          >
            <Upload className="w-3.5 h-3.5" />
            一键导入
          </button>
          <button
            type="button"
            onClick={() => openProxyForm(null)}
            className="xiya-btn inline-flex items-center gap-1.5 px-3.5 py-1.5 font-medium border border-[var(--border)] bg-[var(--bg-subtle)] cursor-pointer"
          >
            <Plus className="w-3.5 h-3.5" />
            手动添加
          </button>
        </div>
      </div>

      {showImport && (
        <div className="xiya-card p-4 space-y-3">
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
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] font-mono outline-none"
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
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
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
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
              />
            </label>

            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">期望出口国家代码（选填）</span>
              <input
                value={batchCountry}
                onChange={(e) => setBatchCountry(e.target.value)}
                placeholder="如 JP / US / VN"
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] font-mono uppercase outline-none"
              />
            </label>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                onClick={handlePasteClipboard}
                className="xiya-btn inline-flex items-center gap-1 px-2.5 py-1.5 border border-[var(--border)] bg-[var(--bg-subtle)] cursor-pointer"
              >
                <ClipboardPaste className="w-3.5 h-3.5" />
                从剪贴板粘贴
              </button>
              <button
                type="button"
                onClick={() => fileInputRef.current?.click()}
                className="xiya-btn inline-flex items-center gap-1 px-2.5 py-1.5 border border-[var(--border)] bg-[var(--bg-subtle)] cursor-pointer"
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
                className="xiya-btn px-2.5 py-1.5 border border-[var(--border)] bg-[var(--bg-subtle)] text-[var(--muted)] cursor-pointer"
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
                  className="xiya-btn px-2.5 py-1.5 border border-[var(--border)] bg-[var(--bg-subtle)] text-[var(--muted)] cursor-pointer"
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
            className="w-full p-3 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] font-mono outline-none resize-y leading-relaxed"
          />

          {previewRows.length > 0 && (
            <div className="space-y-2">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-3 font-mono">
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
                    />
                    <span>跳过重复节点</span>
                  </label>
                  <label className="inline-flex items-center gap-1.5 cursor-pointer select-none">
                    <input
                      type="checkbox"
                      checked={autoTest}
                      onChange={(e) => setAutoTest(e.target.checked)}
                    />
                    <span>导入后自动测活</span>
                  </label>
                </div>
              </div>

              <div className="max-h-56 overflow-y-auto rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)]">
                <table className="w-full text-left border-collapse">
                  <thead>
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
                        className="border-b border-[var(--border)] last:border-b-0 font-mono"
                      >
                        <td className="px-2.5 py-1.5 text-[var(--muted)]">{parsed.lineNumber}</td>
                        <td className="px-2.5 py-1.5">
                          {status === 'valid' && (
                            <span
                              className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded"
                              style={{ background: 'var(--accent-soft)', color: 'var(--success)' }}
                            >
                              <CheckCircle2 className="w-3 h-3" />
                              有效
                            </span>
                          )}
                          {status === 'duplicate' && (
                            <span
                              className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-[var(--bg-chip)]"
                              style={{ color: 'var(--warning)' }}
                            >
                              重复
                            </span>
                          )}
                          {status === 'error' && (
                            <span
                              className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-[var(--bg-chip)]"
                              style={{ color: 'var(--danger)' }}
                            >
                              <XCircle className="w-3 h-3" />
                              异常
                            </span>
                          )}
                        </td>
                        <td className="px-2.5 py-1.5">
                          {parsed.proxyType ? parsed.proxyType.toUpperCase() : '-'}
                        </td>
                        <td className="px-2.5 py-1.5">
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
              className="xiya-btn px-3.5 py-1.5 bg-[var(--bg-chip)] border border-[var(--border)] cursor-pointer"
            >
              取消
            </button>
            <button
              type="button"
              disabled={importableRows.length === 0 || importing}
              onClick={handleBatchImport}
              className="xiya-btn inline-flex items-center gap-1.5 px-4 py-1.5 font-medium bg-[var(--accent)] text-[var(--accent-fg)] cursor-pointer disabled:opacity-50"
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
        <form ref={formRef} onSubmit={handleSubmit} className="xiya-card p-4 space-y-3">
          <div className="font-semibold">{editing ? `编辑代理「${editing.label}」` : '新增 HTTP / SOCKS5 代理'}</div>
          {editing && <p className="text-[var(--muted)]">已有环境绑定保留，运行中的环境在下次启动时应用修改。</p>}

          <div className="p-2.5 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] space-y-1.5">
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
              className="w-full px-3 py-1.5 rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] font-mono outline-none"
            />
          </div>

          <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5">
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">节点别名</span>
              <input
                value={label}
                onChange={(e) => setLabel(e.target.value)}
                placeholder="例如：JP 住宅 #01"
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
              />
            </label>
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">协议类型</span>
              <select
                value={proxyType}
                onChange={(e) => setProxyType(e.target.value as ProxyProtocol)}
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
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
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] font-mono uppercase outline-none"
              />
            </label>
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">主机 IP / 域名 *</span>
              <input
                required
                value={host}
                onChange={(e) => setHost(e.target.value)}
                placeholder="127.0.0.1 或代理商域名"
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] font-mono outline-none"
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
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] font-mono outline-none"
              />
            </label>
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">用户名（选填）</span>
              <input
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] font-mono outline-none"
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
                  className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] font-mono outline-none disabled:opacity-50"
                />
              </label>
              {editing?.hasPassword && (
                <label className="inline-flex items-center gap-2">
                  <input type="checkbox" checked={removePassword} onChange={(e) => setRemovePassword(e.target.checked)} />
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
              className="xiya-btn px-3.5 py-1.5 bg-[var(--bg-chip)] border border-[var(--border)] cursor-pointer"
            >
              取消
            </button>
            <button
              type="submit"
              disabled={saving}
              className="xiya-btn px-4 py-1.5 font-medium bg-[var(--accent)] text-[var(--accent-fg)] cursor-pointer"
            >
              {saving ? '保存中…' : '保存代理'}
            </button>
          </div>
        </form>
      )}

      {proxies.length === 0 ? (
        <div className="xiya-card p-8 text-center text-[var(--muted)]">
          暂无代理节点，点击右上角「一键导入」批量粘贴解析，或「手动添加」配置单条代理。
        </div>
      ) : (
        <div className="space-y-2">
          {proxies.map((px) => (
            <div key={px.id} className="xiya-card p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-3">
              <div className="space-y-1 min-w-0">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-sm font-semibold">{px.label}</span>
                  {teamResourceCreators.has(px.id) && (
                    <span className="text-[var(--muted)]">团队创建者 @{teamResourceCreators.get(px.id)}</span>
                  )}
                  <span className="px-2 py-0.5 rounded bg-[var(--bg-chip)] font-mono text-[var(--muted)]">
                    {px.proxyType.toUpperCase()}
                  </span>
                  {px.expectedCountry && (
                    <span className="px-2 py-0.5 rounded font-mono" style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}>
                      期望 {px.expectedCountry}
                    </span>
                  )}
                  <span className="text-[var(--muted)]">已绑定 {boundCounts.get(px.id) ?? 0} 个环境</span>
                  {px.lastCheck && (
                    <span style={{ color: px.lastCheck.ok ? 'var(--success)' : 'var(--danger)' }} className="font-mono">
                      {px.lastCheck.ok
                        ? `● ${px.lastCheck.exitIp || ''} (${px.lastCheck.country || ''}) · ${px.lastCheck.latencyMs}ms`
                        : `● ${px.lastCheck.error || '校验失败'}`}
                    </span>
                  )}
                </div>
                <div className="font-mono text-[var(--muted)] truncate">
                  {px.host}:{px.port}
                  {px.username ? ` · 用户 ${px.username}` : ''}
                  {px.hasPassword ? ' · 已保存密码' : ''}
                </div>
                {teamManager && onShareProxy && sharingProxyId === px.id && (
                  <div className="flex flex-wrap items-center gap-1.5 pt-1.5">
                    <span className="text-[var(--muted)]">目标分组：</span>
                    {shareableGroups.length > 0 && (
                      <select
                        aria-label="代理共享分组"
                        value={shareableGroups.includes(shareGroup) ? shareGroup : '__custom__'}
                        onChange={(e) => {
                          if (e.target.value !== '__custom__') setShareGroup(e.target.value);
                        }}
                        className="px-2 py-1 rounded border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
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
                      className="w-32 px-2 py-1 rounded border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
                    />
                    <button
                      type="button"
                      disabled={sharingBusy}
                      onClick={() => void confirmShareProxy(px.id)}
                      className="xiya-btn px-2.5 py-1 font-medium bg-[var(--accent)] text-[var(--accent-fg)] cursor-pointer disabled:opacity-50"
                    >
                      {sharingBusy ? '共享中…' : '确认共享'}
                    </button>
                    <button
                      type="button"
                      disabled={sharingBusy}
                      onClick={() => setSharingProxyId(null)}
                      className="xiya-btn px-2 py-1 border border-[var(--border)] bg-[var(--bg-subtle)] cursor-pointer"
                    >
                      取消
                    </button>
                  </div>
                )}
              </div>
              <div className="flex flex-wrap items-center gap-2 shrink-0">
                {teamManager && onShareProxy && (
                  <button
                    type="button"
                    disabled={sharingBusy}
                    onClick={() => openSharePrompt(px)}
                    className="xiya-btn inline-flex items-center gap-1 px-2.5 py-1.5 font-medium border border-[var(--accent)] bg-[var(--accent-soft)] cursor-pointer disabled:opacity-50"
                    style={{ color: 'var(--accent)' }}
                    title="加密共享代理节点及账密到团队"
                  >
                    <CloudUpload className="w-3.5 h-3.5" />
                    共享到团队
                  </button>
                )}
                <button
                  type="button"
                  disabled={testingAll || Boolean(testingId)}
                  onClick={() => handleTest(px.id)}
                  className="xiya-btn inline-flex items-center gap-1 px-3 py-1.5 font-medium border border-[var(--border)] bg-[var(--bg-subtle)] cursor-pointer"
                  style={{ color: 'var(--accent)' }}
                >
                  <Activity className="w-3.5 h-3.5" />
                  {testingId === px.id ? '测活中…' : '测活校验'}
                </button>
                <button
                  type="button"
                  disabled={saving}
                  onClick={() => openProxyForm(px)}
                  className="xiya-btn inline-flex items-center gap-1 px-3 py-1.5 border border-[var(--border)] bg-[var(--bg-subtle)] cursor-pointer"
                  aria-label={`编辑代理 ${px.label}`}
                >
                  <Pencil className="w-3.5 h-3.5" />
                  编辑
                </button>
                <button
                  type="button"
                  onClick={() => onDeleteProxy(px.id)}
                  className="xiya-btn p-1.5 border border-[var(--border)] bg-[var(--bg-subtle)] cursor-pointer"
                  style={{ color: 'var(--danger)' }}
                  title="删除代理"
                  aria-label={`删除代理 ${px.label}`}
                >
                  <Trash2 className="w-3.5 h-3.5" />
                </button>
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
