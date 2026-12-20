import { useCallback, useEffect, useMemo, useState } from 'react';
import { X, AlertTriangle, Loader2 } from 'lucide-react';
import { api } from '../../api';
import { parseK30Error } from './edgeUtils';
import { useEscapeToClose } from '../../hooks/useEscapeToClose';

interface CreateEdgeInstanceModalProps {
  open: boolean;
  hostId: string;
  hostOffline?: boolean;
  images: unknown[];
  adiList: unknown[];
  onClose: () => void;
  onCreated: () => void;
  onNotify: (msg: string, tone?: 'info' | 'success' | 'error') => void;
}

type ImageOption = { key: string; label: string; value: string };
type AdiOption = { adiID: string; label: string };

const RESOLUTIONS = [
  { value: '1080x2424@420', label: '1080x2424 @420' },
  { value: '1440x3120@560', label: '1440x3120 @560' },
  { value: '1080x2160@440', label: '1080x2160 @440' },
];

function extractImageOptions(images: unknown[]): ImageOption[] {
  const result: ImageOption[] = [];
  const seen = new Set<string>();
  for (const item of images) {
    if (typeof item === 'string') {
      const s = item.trim();
      if (s && !seen.has(s)) {
        seen.add(s);
        result.push({ key: s, label: s, value: s });
      }
      continue;
    }
    if (item && typeof item === 'object') {
      const obj = item as Record<string, unknown>;
      const repoRaw =
        obj.repository ?? obj.image_repository ?? obj.name ?? '';
      const repo = String(repoRaw).trim();
      const tagRaw = obj.tag ?? '';
      const tag = String(tagRaw).trim();
      let full = repo;
      if (tag && full && !full.includes(':')) full = `${full}:${tag}`;
      if (full && !seen.has(full)) {
        seen.add(full);
        result.push({ key: full, label: full, value: full });
      }
    }
  }
  return result;
}

function extractAdiOptions(adiList: unknown[]): AdiOption[] {
  const result: AdiOption[] = [];
  const seen = new Set<string>();
  for (const item of adiList) {
    if (!item || typeof item !== 'object') continue;
    const obj = item as Record<string, unknown>;
    const adiIDRaw = obj.adiID ?? obj.adi_id ?? obj.id ?? '';
    const adiID = String(adiIDRaw).trim();
    if (!adiID || seen.has(adiID)) continue;
    seen.add(adiID);

    const brand = String(obj.brand ?? obj.manufacturer ?? '').trim();
    const model = String(obj.model ?? obj.device_model ?? obj.name ?? '').trim();
    const aosp = String(
      obj.aospVersion ?? obj.aosp_version ?? obj.aosp ?? obj.androidVersion ?? '',
    ).trim();
    const layout = String(
      obj.layout ?? obj.screen_layout ?? obj.screenLayout ?? '',
    ).trim();

    const bm = [brand, model].filter(Boolean).join(' ').trim();
    const details: string[] = [];
    if (aosp) details.push(`AOSP ${aosp}`);
    if (layout) details.push(layout);

    const base = bm || adiID;
    const label = details.length > 0 ? `${base} (${details.join(', ')})` : base;
    result.push({ adiID, label });
  }
  return result;
}

export default function CreateEdgeInstanceModal({
  open,
  hostId,
  hostOffline = false,
  images,
  adiList,
  onClose,
  onCreated,
  onNotify,
}: CreateEdgeInstanceModalProps) {
  const [userName, setUserName] = useState('');
  const [image, setImage] = useState('');
  const [adiID, setAdiID] = useState('');
  const [count, setCount] = useState(1);
  const [networkMode, setNetworkMode] = useState<'nat' | 'macvlan'>('nat');
  const [country, setCountry] = useState('US');
  const [language, setLanguage] = useState('en-US');
  const [timezone, setTimezone] = useState('America/New_York');
  const [resolution, setResolution] = useState('1080x2424@420');
  const [autoStart, setAutoStart] = useState(true);
  const [submitting, setSubmitting] = useState(false);
  useEscapeToClose(open, submitting, onClose);

  const imageOptions = useMemo(() => extractImageOptions(images), [images]);
  const adiOptions = useMemo(() => extractAdiOptions(adiList), [adiList]);
  const noImages = !hostOffline && imageOptions.length === 0;

  // Auto-select sensible defaults when options become available
  useEffect(() => {
    if (!open) return;
    setImage(prev => {
      if (prev && imageOptions.some(o => o.value === prev)) return prev;
      return imageOptions[0]?.value ?? '';
    });
    setAdiID(prev => {
      if (prev && adiOptions.some(o => o.adiID === prev)) return prev;
      return adiOptions[0]?.adiID ?? '';
    });
  }, [open, imageOptions, adiOptions]);

  // Reset state when the modal is closed
  useEffect(() => {
    if (open) return;
    setUserName('');
    setCount(1);
    setNetworkMode('nat');
    setCountry('US');
    setLanguage('en-US');
    setTimezone('America/New_York');
    setResolution('1080x2424@420');
    setAutoStart(true);
    setSubmitting(false);
  }, [open]);

  const canSubmit =
    !submitting && !hostOffline && !noImages && userName.trim().length > 0;

  const handleSubmit = useCallback(async () => {
    if (!canSubmit) return;
    const trimmed = userName.trim();
    if (trimmed.length === 0) {
      onNotify('请填写实例名', 'error');
      return;
    }
    if (!Number.isFinite(count) || count < 1 || count > 12) {
      onNotify('数量需为 1-12 之间的整数', 'error');
      return;
    }
    setSubmitting(true);
    try {
      const m = /^(\d+)x(\d+)@(\d+)$/.exec(resolution);
      const resObj = m
        ? { width: Number(m[1]), height: Number(m[2]), dpi: Number(m[3]), fps: 30 }
        : undefined;
      await api.k30CreateInstance(hostId, {
        userName: trimmed,
        imageRepository: image,
        adiId: adiID ? Number(adiID) || undefined : undefined,
        count,
        boolStart: autoStart,
        boolMacvlan: networkMode === 'macvlan',
        country,
        locale: language,
        timezone,
        resolution: resObj
      });
      onNotify('实例创建已提交', 'success');
      onCreated();
      onClose();
    } catch (e) {
      const parsed = parseK30Error(e);
      onNotify(parsed.message || '创建实例失败', 'error');
    } finally {
      setSubmitting(false);
    }
  }, [
    canSubmit,
    userName,
    count,
    image,
    adiID,
    networkMode,
    country,
    language,
    timezone,
    resolution,
    autoStart,
    hostId,
    onNotify,
    onCreated,
    onClose,
  ]);

  if (!open) return null;

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center">
      <div
        className="absolute inset-0 bg-black/60"
        onClick={() => {
          if (!submitting) onClose();
        }}
      />
      <div
        role="dialog"
        aria-modal="true"
        aria-label="创建 Edge 实例"
        className="xiya-modal-enter relative z-10 mx-4 flex max-h-[90vh] w-full max-w-xl flex-col rounded-xl border border-[var(--border)] bg-[var(--bg-surface)] shadow-2xl"
      >
        {/* Header */}
        <div className="flex items-center justify-between border-b border-[var(--border)] px-5 py-4">
          <h2 className="text-base font-semibold text-[var(--text)]">创建 Edge 实例</h2>
          <button
            type="button"
            onClick={() => {
              if (!submitting) onClose();
            }}
            disabled={submitting}
            className="rounded p-1 hover:bg-[var(--bg-subtle)] disabled:opacity-60"
            aria-label="关闭"
          >
            <X className="h-4 w-4 text-[var(--muted)]" />
          </button>
        </div>

        {/* Body */}
        <div className="flex-1 space-y-4 overflow-y-auto p-5">
          {hostOffline ? (
            <div className="flex items-start gap-2 rounded-lg border border-[var(--danger)]/40 bg-[var(--danger-soft)] p-3">
              <AlertTriangle className="mt-0.5 h-4 w-4 flex-shrink-0 text-[var(--danger)]" />
              <div className="text-sm">
                <div className="font-medium text-[var(--danger)]">宿主机当前离线</div>
                <div className="mt-1 text-[var(--text-secondary)]">
                  无法读取系统镜像与设备模板，请检查宿主机地址、网络或中继连接后重试。
                </div>
              </div>
            </div>
          ) : noImages && (
            <div className="flex items-start gap-2 rounded-lg border border-[var(--warning)] bg-[var(--bg-elevated)] p-3">
              <AlertTriangle className="mt-0.5 h-4 w-4 flex-shrink-0 text-[var(--warning)]" />
              <div className="text-sm">
                <div className="font-medium text-[var(--warning)]">
                  暂无可用的 Android 系统镜像
                </div>
                <div className="mt-1 text-[var(--text-secondary)]">
                  请先通过 VMOS Edge 客户端导入 Android 系统镜像，或调用{' '}
                  <code className="rounded bg-[var(--bg-subtle)] px-1 text-[var(--text)]">
                    /v1/import_image
                  </code>{' '}
                  接口导入后再创建实例。
                </div>
              </div>
            </div>
          )}

          {/* 系统镜像 */}
          <div>
            <label className="mb-1.5 block text-sm font-medium text-[var(--text)]">
              系统镜像 <span className="text-[var(--danger)]">*</span>
            </label>
            <select
              value={image}
              onChange={e => setImage(e.target.value)}
              disabled={hostOffline || noImages || submitting}
              className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] px-3 py-2 text-sm text-[var(--text)] disabled:opacity-60"
            >
              {hostOffline && <option value="">宿主机离线</option>}
              {!hostOffline && noImages && <option value="">无可用镜像</option>}
              {imageOptions.map(o => (
                <option key={o.key} value={o.value}>
                  {o.label}
                </option>
              ))}
            </select>
          </div>

          {/* ADI 设备模板 */}
          <div>
            <label className="mb-1.5 block text-sm font-medium text-[var(--text)]">
              ADI 设备模板
            </label>
            <select
              value={adiID}
              onChange={e => setAdiID(e.target.value)}
              disabled={hostOffline || adiOptions.length === 0 || submitting}
              className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] px-3 py-2 text-sm text-[var(--text)] disabled:opacity-60"
            >
              {hostOffline && <option value="">宿主机离线</option>}
              {!hostOffline && adiOptions.length === 0 && <option value="">无可用设备模板</option>}
              {adiOptions.map(o => (
                <option key={o.adiID} value={o.adiID}>
                  {o.label}
                </option>
              ))}
            </select>
          </div>

          {/* 实例名 + 数量 */}
          <div className="grid grid-cols-3 gap-3">
            <div className="col-span-2">
              <label className="mb-1.5 block text-sm font-medium text-[var(--text)]">
                实例名 <span className="text-[var(--danger)]">*</span>
              </label>
              <input
                type="text"
                value={userName}
                onChange={e => setUserName(e.target.value)}
                placeholder="例如 edge-phone-01"
                disabled={submitting}
                className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] px-3 py-2 text-sm text-[var(--text)] disabled:opacity-60"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-sm font-medium text-[var(--text)]">
                数量
              </label>
              <input
                type="number"
                min={1}
                max={12}
                value={count}
                onChange={e => {
                  const v = e.target.value === '' ? 1 : Number(e.target.value);
                  setCount(
                    Number.isFinite(v)
                      ? Math.max(1, Math.min(12, Math.floor(v)))
                      : 1,
                  );
                }}
                disabled={submitting}
                className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] px-3 py-2 text-sm text-[var(--text)] disabled:opacity-60"
              />
            </div>
          </div>

          {/* 网络模式 */}
          <div>
            <label className="mb-1.5 block text-sm font-medium text-[var(--text)]">
              网络模式
            </label>
            <div className="grid grid-cols-2 gap-2">
              <button
                type="button"
                onClick={() => setNetworkMode('nat')}
                disabled={submitting}
                className={`rounded-lg border px-3 py-2 text-left text-sm transition-colors ${
                  networkMode === 'nat'
                    ? 'border-[var(--accent)] bg-[var(--bg-elevated)] text-[var(--text)]'
                    : 'border-[var(--border)] bg-[var(--bg-subtle)] text-[var(--text-secondary)] hover:bg-[var(--bg-elevated)]'
                } disabled:opacity-60`}
              >
                <div className="font-medium">NAT</div>
                <div className="mt-0.5 text-xs text-[var(--muted)]">
                  共享宿主机网络
                </div>
              </button>
              <button
                type="button"
                onClick={() => setNetworkMode('macvlan')}
                disabled={submitting}
                className={`rounded-lg border px-3 py-2 text-left text-sm transition-colors ${
                  networkMode === 'macvlan'
                    ? 'border-[var(--accent)] bg-[var(--bg-elevated)] text-[var(--text)]'
                    : 'border-[var(--border)] bg-[var(--bg-subtle)] text-[var(--text-secondary)] hover:bg-[var(--bg-elevated)]'
                } disabled:opacity-60`}
              >
                <div className="font-medium">Macvlan 独立局域网 IP</div>
                <div className="mt-0.5 text-xs text-[var(--muted)]">
                  独立局域网 IP 地址
                </div>
              </button>
            </div>
          </div>

          {/* 国家 / 语言 / 时区 */}
          <div className="grid grid-cols-3 gap-3">
            <div>
              <label className="mb-1.5 block text-sm font-medium text-[var(--text)]">
                国家
              </label>
              <input
                type="text"
                value={country}
                onChange={e => setCountry(e.target.value)}
                disabled={submitting}
                className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] px-3 py-2 text-sm text-[var(--text)] disabled:opacity-60"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-sm font-medium text-[var(--text)]">
                语言
              </label>
              <input
                type="text"
                value={language}
                onChange={e => setLanguage(e.target.value)}
                disabled={submitting}
                className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] px-3 py-2 text-sm text-[var(--text)] disabled:opacity-60"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-sm font-medium text-[var(--text)]">
                时区
              </label>
              <input
                type="text"
                value={timezone}
                onChange={e => setTimezone(e.target.value)}
                disabled={submitting}
                className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] px-3 py-2 text-sm text-[var(--text)] disabled:opacity-60"
              />
            </div>
          </div>

          {/* 分辨率 */}
          <div>
            <label className="mb-1.5 block text-sm font-medium text-[var(--text)]">
              分辨率
            </label>
            <select
              value={resolution}
              onChange={e => setResolution(e.target.value)}
              disabled={submitting}
              className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] px-3 py-2 text-sm text-[var(--text)] disabled:opacity-60"
            >
              {RESOLUTIONS.map(r => (
                <option key={r.value} value={r.value}>
                  {r.label}
                </option>
              ))}
            </select>
          </div>

          {/* 创建后自动启动 */}
          <div className="flex items-center justify-between rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-3 py-2.5">
            <div>
              <div className="text-sm font-medium text-[var(--text)]">
                创建后自动启动
              </div>
              <div className="mt-0.5 text-xs text-[var(--muted)]">
                实例创建完成后立即启动运行
              </div>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={autoStart}
              aria-pressed={autoStart}
              onClick={() => setAutoStart(v => !v)}
              disabled={submitting}
              className={`relative inline-flex h-6 w-11 items-center rounded-full transition-colors disabled:opacity-60 ${
                autoStart ? 'bg-[var(--accent)]' : 'bg-[var(--border)]'
              }`}
            >
              <span
                className={`inline-block h-4 w-4 transform rounded-full bg-white transition-transform ${
                  autoStart ? 'translate-x-6' : 'translate-x-1'
                }`}
              />
            </button>
          </div>
        </div>

        {/* Footer */}
        <div className="flex items-center justify-end gap-2 border-t border-[var(--border)] px-5 py-4">
          <button
            type="button"
            onClick={onClose}
            disabled={submitting}
            className="xiya-btn xiya-btn-secondary rounded-lg px-4 py-2 text-sm disabled:opacity-60"
          >
            取消
          </button>
          <button
            type="button"
            onClick={handleSubmit}
            disabled={!canSubmit}
            className="xiya-btn xiya-btn-primary inline-flex items-center gap-2 rounded-lg px-4 py-2 text-sm disabled:opacity-60"
          >
            {submitting && <Loader2 className="h-4 w-4 animate-spin" />}
            {submitting ? '创建中…' : '创建实例'}
          </button>
        </div>
      </div>
    </div>
  );
}
