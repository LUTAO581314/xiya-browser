import { useMemo, useRef, useState, type ChangeEvent } from 'react';
import { CheckCircle2, ClipboardPaste, FileUp, Sparkles, Upload, XCircle } from 'lucide-react';
import {
  PROXY_FORMAT_OPTIONS,
  inferProxyCountry,
  normalizeCountryCode,
  parseProxyBatch,
  prependCountryPrefix,
  type ParsedProxyLine,
  type ProxyFormatMode,
  type ProxyProtocol
} from '../../utils/proxyParser';
import type { CreateProxyInput, ProxyView } from '../../types';
import { useEscapeToClose } from '../../hooks/useEscapeToClose';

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

interface Props {
  open: boolean;
  proxies: ProxyView[];
  onImportProxies: (inputs: CreateProxyInput[], autoTest?: boolean) => Promise<void>;
  onClose: () => void;
}

export function ProxyImportPanel({ open, proxies, onImportProxies, onClose }: Props) {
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
  useEscapeToClose(open, importing, onClose);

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
      onClose();
    } finally {
      setImporting(false);
    }
  };

  if (!open) return null;

  return (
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
          onClick={onClose}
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
  );
}
