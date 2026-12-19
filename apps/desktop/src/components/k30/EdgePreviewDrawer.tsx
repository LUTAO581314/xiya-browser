import { useCallback, useEffect, useRef, useState } from 'react';
import {
  Copy,
  Download,
  Power,
  RefreshCw,
  Smartphone,
  Sparkles,
  Wifi,
  X,
} from 'lucide-react';
import { api } from '../../api';
import type { K30InstanceAction, K30InstanceView } from './edgeUtils';

interface EdgePreviewDrawerProps {
  open: boolean;
  hostId: string;
  instance: K30InstanceView | null;
  onClose: () => void;
  onAction: (action: K30InstanceAction, dbId: string) => Promise<void>;
  onOpenProxy: (instance: K30InstanceView) => void;
  onNotify: (msg: string, tone?: 'info' | 'success' | 'error') => void;
}

type AutoRefreshOption = 'off' | '2' | '5' | '10';
type BusyAction = 'restart' | 'replace_devinfo' | null;

interface ScreenshotState {
  dataUrl?: string;
  error?: string;
}

interface AdbInfoState {
  command?: string;
  serial?: string;
  msg?: string;
  [key: string]: unknown;
}

const RESTART_ACTION = 'restart' as unknown as K30InstanceAction;
const REPLACE_ACTION = 'replace_devinfo' as unknown as K30InstanceAction;

const AUTO_OPTIONS: Array<{ value: AutoRefreshOption; label: string }> = [
  { value: 'off', label: '关闭' },
  { value: '2', label: '2s' },
  { value: '5', label: '5s' },
  { value: '10', label: '10s' },
];

export function EdgePreviewDrawer({
  open,
  hostId,
  instance,
  onClose,
  onAction,
  onOpenProxy,
  onNotify,
}: EdgePreviewDrawerProps) {
  const dbId = instance?.dbId ?? '';

  const [screenshot, setScreenshot] = useState<ScreenshotState | null>(null);
  const [loading, setLoading] = useState(false);
  const [autoRefresh, setAutoRefresh] = useState<AutoRefreshOption>('off');
  const [adbInfo, setAdbInfo] = useState<AdbInfoState | null>(null);
  const [busyAction, setBusyAction] = useState<BusyAction>(null);
  const [copied, setCopied] = useState(false);

  const aliveRef = useRef(false);
  const fetchIdRef = useRef(0);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  // ESC 关闭
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onClose]);

  const fetchScreenshot = useCallback(async () => {
    if (!open || !dbId) return;
    const myId = ++fetchIdRef.current;
    setLoading(true);
    try {
      const res = await api.k30Screenshot(hostId, dbId);
      if (aliveRef.current && fetchIdRef.current === myId) {
        setScreenshot((res ?? null) as ScreenshotState | null);
      }
    } catch {
      if (aliveRef.current && fetchIdRef.current === myId) {
        onNotify('截图获取失败', 'error');
      }
    } finally {
      if (aliveRef.current && fetchIdRef.current === myId) {
        setLoading(false);
      }
    }
  }, [open, hostId, dbId, onNotify]);

  // 打开时拉取截图与 ADB 信息；关闭/切换实例时重置状态并作废在途请求
  useEffect(() => {
    if (!open || !dbId) {
      fetchIdRef.current += 1;
      setScreenshot(null);
      setAutoRefresh('off');
      setLoading(false);
      setAdbInfo(null);
      setBusyAction(null);
      setCopied(false);
      return;
    }

    fetchScreenshot();

    let cancelled = false;
    (async () => {
      try {
        const info = await api.k30AdbInfo(hostId, dbId);
        if (!cancelled && aliveRef.current) {
          setAdbInfo((info ?? null) as AdbInfoState | null);
        }
      } catch {
        if (!cancelled && aliveRef.current) setAdbInfo(null);
      }
    })();

    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, dbId, hostId]);

  // 自动刷新：关闭抽屉 / 卸载 / 切换选项时立即停止
  useEffect(() => {
    if (!open || autoRefresh === 'off' || !dbId) return;
    const ms = Number(autoRefresh) * 1000;
    const timer = window.setInterval(() => {
      fetchScreenshot();
    }, ms);
    return () => window.clearInterval(timer);
  }, [open, autoRefresh, dbId, fetchScreenshot]);

  if (!open) return null;

  const dataUrl = screenshot?.dataUrl;
  const adbCommand =
    adbInfo?.command ??
    (typeof adbInfo?.msg === 'string' && adbInfo.msg.includes('adb') ? adbInfo.msg : undefined) ??
    (adbInfo?.serial ? `adb -s ${adbInfo.serial} shell` : '');

  const handleDownload = () => {
    if (!dataUrl) {
      onNotify('暂无截图可下载', 'info');
      return;
    }
    const link = document.createElement('a');
    link.href = dataUrl;
    link.download = `k30-${dbId || 'shot'}-${Date.now()}.png`;
    document.body.appendChild(link);
    link.click();
    document.body.removeChild(link);
    onNotify('截图已下载', 'success');
  };

  const handleCopyAdb = async () => {
    if (!adbCommand) {
      onNotify('暂无 ADB 命令', 'info');
      return;
    }
    try {
      await navigator.clipboard.writeText(adbCommand);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
      onNotify('已复制 ADB 命令', 'success');
    } catch {
      onNotify('复制失败', 'error');
    }
  };

  const handleBindProxy = () => {
    if (!instance) return;
    onOpenProxy(instance);
  };

  const runAction = async (
    action: K30InstanceAction,
    key: Exclude<BusyAction, null>,
    label: string,
  ) => {
    if (!dbId) return;
    setBusyAction(key);
    try {
      await onAction(action, dbId);
      onNotify(`${label}已提交`, 'success');
    } catch {
      onNotify(`${label}失败`, 'error');
    } finally {
      setBusyAction(null);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex justify-end"
      role="dialog"
      aria-modal="true"
      aria-label="边缘预览"
    >
      <div
        className="absolute inset-0 bg-black/40"
        onClick={onClose}
        aria-hidden="true"
      />

      <aside
        className="relative flex h-full w-full max-w-md flex-col border-l shadow-2xl"
        style={{
          backgroundColor: 'var(--bg-surface)',
          borderColor: 'var(--border)',
          color: 'var(--text)',
        }}
      >
        {/* 头部 */}
        <header
          className="flex items-center justify-between gap-2 border-b px-4 py-3"
          style={{ borderColor: 'var(--border)' }}
        >
          <div className="flex min-w-0 items-center gap-2">
            <Smartphone size={16} style={{ color: 'var(--accent)' }} />
            <div className="min-w-0">
              <div className="truncate text-sm font-medium">
                {instance?.userName || 'K30 设备'}
              </div>
              <div
                className="truncate text-xs"
                style={{ color: 'var(--muted)' }}
              >
                {hostId} · {dbId || '—'}
              </div>
            </div>
          </div>
          <button
            type="button"
            className="xiya-btn"
            onClick={onClose}
            aria-label="关闭"
          >
            <X size={14} />
          </button>
        </header>

        {/* 工具栏 */}
        <div
          className="flex flex-wrap items-center gap-2 border-b px-4 py-2"
          style={{ borderColor: 'var(--border)' }}
        >
          <button
            type="button"
            className="xiya-btn"
            onClick={fetchScreenshot}
            disabled={loading || !dbId}
          >
            <RefreshCw size={12} className={loading ? 'animate-spin' : ''} />
            <span className="ml-1">刷新</span>
          </button>

          <div
            className="flex items-center gap-1 text-xs"
            style={{ color: 'var(--text-secondary)' }}
          >
            <span>自动</span>
            {AUTO_OPTIONS.map((opt) => (
              <button
                key={opt.value}
                type="button"
                className={`xiya-btn ${
                  autoRefresh === opt.value ? 'xiya-btn-primary' : ''
                }`}
                onClick={() => setAutoRefresh(opt.value)}
              >
                {opt.label}
              </button>
            ))}
          </div>

          <div className="ml-auto flex items-center gap-2">
            <button
              type="button"
              className="xiya-btn"
              onClick={handleDownload}
              disabled={!dataUrl}
            >
              <Download size={12} />
              <span className="ml-1">下载</span>
            </button>
            <button
              type="button"
              className="xiya-btn"
              onClick={handleCopyAdb}
              disabled={!adbCommand}
            >
              <Copy size={12} />
              <span className="ml-1">{copied ? '已复制' : '复制 ADB'}</span>
            </button>
          </div>
        </div>

        {/* 截图预览 */}
        <div
          className="flex flex-1 items-center justify-center overflow-auto p-4"
          style={{ backgroundColor: 'var(--bg-subtle)' }}
        >
          {dataUrl ? (
            <img
              src={dataUrl}
              alt="安卓屏幕预览"
              className="max-h-full max-w-full rounded-md border object-contain"
              style={{ borderColor: 'var(--border)' }}
            />
          ) : (
            <div
              className="flex flex-col items-center gap-2 text-xs"
              style={{ color: 'var(--muted)' }}
            >
              <Smartphone size={32} />
              <span>{loading ? '正在获取截图…' : '暂无截图'}</span>
            </div>
          )}
        </div>

        {/* ADB 信息 */}
        {adbCommand && (
          <div
            className="truncate border-t px-4 py-2 font-mono text-xs"
            style={{
              borderColor: 'var(--border)',
              color: 'var(--text-secondary)',
              backgroundColor: 'var(--bg-elevated)',
            }}
            title={adbCommand}
          >
            $ {adbCommand}
          </div>
        )}

        {/* 快捷操作 */}
        <div
          className="grid grid-cols-3 gap-2 border-t px-4 py-3"
          style={{ borderColor: 'var(--border)' }}
        >
          <button
            type="button"
            className="xiya-btn xiya-btn-secondary"
            onClick={handleBindProxy}
            disabled={!instance}
          >
            <Wifi size={12} />
            <span className="ml-1">绑代理</span>
          </button>
          <button
            type="button"
            className="xiya-btn xiya-btn-secondary"
            onClick={() => runAction(RESTART_ACTION, 'restart', '重启')}
            disabled={!dbId || busyAction !== null}
          >
            <Power size={12} />
            <span className="ml-1">
              {busyAction === 'restart' ? '重启中…' : '重启'}
            </span>
          </button>
          <button
            type="button"
            className="xiya-btn xiya-btn-secondary"
            style={
              busyAction === 'replace_devinfo'
                ? { color: 'var(--warning)' }
                : undefined
            }
            onClick={() =>
              runAction(REPLACE_ACTION, 'replace_devinfo', '一键新机')
            }
            disabled={!dbId || busyAction !== null}
          >
            <Sparkles size={12} />
            <span className="ml-1">
              {busyAction === 'replace_devinfo' ? '处理中…' : '一键新机'}
            </span>
          </button>
        </div>

        {/* 底部预留说明 */}
        <footer
          className="border-t px-4 py-2 text-[10px] leading-relaxed"
          style={{
            borderColor: 'var(--border)',
            color: 'var(--muted)',
            backgroundColor: 'var(--bg-elevated)',
          }}
        >
          预留位：后续接入 9999/9997 实时投屏与远程控制台
        </footer>
      </aside>
    </div>
  );
}

export default EdgePreviewDrawer;
