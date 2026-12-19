import { useCallback, useEffect, useRef, useState, type PointerEvent } from 'react';
import {
  ArrowLeft,
  Circle,
  Copy,
  Download,
  Loader2,
  Power,
  RefreshCw,
  Send,
  Smartphone,
  Sparkles,
  Square,
  Volume1,
  Volume2,
  Wifi,
  X
} from 'lucide-react';
import { api } from '../../api';
import { parseK30Error, type K30InstanceAction, type K30InstanceView } from './edgeUtils';

interface EdgePreviewDrawerProps {
  open: boolean;
  hostId: string;
  instance: K30InstanceView | null;
  onClose: () => void;
  onAction: (action: K30InstanceAction, dbId: string) => Promise<void>;
  onOpenProxy: (instance: K30InstanceView) => void;
  onNotify: (msg: string, tone?: 'info' | 'success' | 'error') => void;
}

type AutoRefreshOption = 'off' | '1' | '2' | '5';

interface AdbInfoState {
  command?: string;
  serial?: string;
  msg?: string;
  [key: string]: unknown;
}

const AUTO_OPTIONS: Array<{ value: AutoRefreshOption; label: string }> = [
  { value: 'off', label: '暂停' },
  { value: '1', label: '1s' },
  { value: '2', label: '2s' },
  { value: '5', label: '5s' }
];

export function EdgePreviewDrawer({
  open,
  hostId,
  instance,
  onClose,
  onAction,
  onOpenProxy,
  onNotify
}: EdgePreviewDrawerProps) {
  const dbId = instance?.dbId ?? '';
  const [dataUrl, setDataUrl] = useState<string>('');
  const [loading, setLoading] = useState(false);
  const [autoRefresh, setAutoRefresh] = useState<AutoRefreshOption>('2');
  const [adbInfo, setAdbInfo] = useState<AdbInfoState | null>(null);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [textInput, setTextInput] = useState('');
  const [sendingTouch, setSendingTouch] = useState(false);
  const [tapDot, setTapDot] = useState<{ xPct: number; yPct: number } | null>(null);
  const [deviceSize, setDeviceSize] = useState<{ w: number; h: number }>({ w: 1080, h: 2400 });

  const imgRef = useRef<HTMLImageElement>(null);
  const dragStartRef = useRef<{ x: number; y: number; clientX: number; clientY: number } | null>(null);
  const aliveRef = useRef(true);
  const fetchIdRef = useRef(0);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onClose]);

  const fetchScreenshot = useCallback(async () => {
    if (!open || !dbId || !hostId) return;
    const myId = ++fetchIdRef.current;
    setLoading(true);
    try {
      const res = await api.k30Screenshot(hostId, dbId);
      const url = res && typeof res.dataUrl === 'string' ? res.dataUrl : '';
      if (aliveRef.current && fetchIdRef.current === myId && url) {
        setDataUrl(url);
      }
    } catch {
      // 自动轮询失败不反复弹窗轰炸
    } finally {
      if (aliveRef.current && fetchIdRef.current === myId) {
        setLoading(false);
      }
    }
  }, [open, hostId, dbId]);

  const scheduleRefresh = useCallback(() => {
    window.setTimeout(() => {
      void fetchScreenshot();
    }, 350);
  }, [fetchScreenshot]);

  useEffect(() => {
    if (!open || !dbId) {
      fetchIdRef.current += 1;
      setDataUrl('');
      setAdbInfo(null);
      setBusyAction(null);
      setCopied(false);
      setTextInput('');
      return;
    }

    // 优先取实例 raw.width / raw.height
    const rw = Number(instance?.raw?.width ?? 0);
    const rh = Number(instance?.raw?.height ?? 0);
    if (rw > 0 && rh > 0) {
      setDeviceSize({ w: rw, h: rh });
    }

    void fetchScreenshot();
    setAutoRefresh('2');

    let cancelled = false;
    void api
      .k30AdbInfo(hostId, dbId)
      .then((info) => {
        if (!cancelled && aliveRef.current) setAdbInfo((info ?? null) as AdbInfoState | null);
      })
      .catch(() => {
        if (!cancelled && aliveRef.current) setAdbInfo(null);
      });

    void api
      .k30ControlForward(hostId, dbId, 'GET', 'display/info')
      .then((resp) => {
        const d = (resp as { data?: { width?: number; height?: number } })?.data;
        if (!cancelled && aliveRef.current && d && d.width && d.height) {
          setDeviceSize({ w: d.width, h: d.height });
        }
      })
      .catch(() => {
        // 保持实例分辨率回退
      });

    return () => {
      cancelled = true;
    };
  }, [open, dbId, hostId, instance?.raw?.width, instance?.raw?.height, fetchScreenshot]);

  useEffect(() => {
    if (!open || autoRefresh === 'off' || !dbId) return;
    const ms = Number(autoRefresh) * 1000;
    const timer = window.setInterval(() => {
      void fetchScreenshot();
    }, ms);
    return () => window.clearInterval(timer);
  }, [open, autoRefresh, dbId, fetchScreenshot]);

  if (!open) return null;

  const adbCommand =
    adbInfo?.command ??
    (typeof adbInfo?.msg === 'string' && adbInfo.msg.includes('adb') ? adbInfo.msg : undefined) ??
    (adbInfo?.serial ? `adb -s ${adbInfo.serial} shell` : '');

  // 将指针坐标映射为真实 Android 像素坐标（兼容 object-contain 留边）
  const mapPointToDevice = (clientX: number, clientY: number) => {
    const img = imgRef.current;
    if (!img) return null;
    const rect = img.getBoundingClientRect();
    const natW = img.naturalWidth || deviceSize.w;
    const natH = img.naturalHeight || deviceSize.h;
    const scale = Math.min(rect.width / natW, rect.height / natH);
    const drawW = natW * scale;
    const drawH = natH * scale;
    const offsetX = rect.left + (rect.width - drawW) / 2;
    const offsetY = rect.top + (rect.height - drawH) / 2;
    const rx = (clientX - offsetX) / drawW;
    const ry = (clientY - offsetY) / drawH;
    if (rx < 0 || rx > 1 || ry < 0 || ry > 1) return null;
    return {
      x: Math.round(rx * deviceSize.w),
      y: Math.round(ry * deviceSize.h),
      xPct: ((clientX - rect.left) / rect.width) * 100,
      yPct: ((clientY - rect.top) / rect.height) * 100
    };
  };

  const handlePointerDown = (e: PointerEvent<HTMLImageElement>) => {
    if (sendingTouch) return;
    const pt = mapPointToDevice(e.clientX, e.clientY);
    if (!pt) return;
    dragStartRef.current = { x: pt.x, y: pt.y, clientX: e.clientX, clientY: e.clientY };
  };

  const handlePointerUp = async (e: PointerEvent<HTMLImageElement>) => {
    const start = dragStartRef.current;
    dragStartRef.current = null;
    if (!start || !hostId || !dbId) return;
    const end = mapPointToDevice(e.clientX, e.clientY);
    if (!end) return;

    const dx = Math.abs(e.clientX - start.clientX);
    const dy = Math.abs(e.clientY - start.clientY);
    setTapDot({ xPct: end.xPct, yPct: end.yPct });
    window.setTimeout(() => setTapDot(null), 400);

    setSendingTouch(true);
    try {
      // 优先走 /android_api/v1/shell 的 Android input 命令，规避 K30 v2 代理偶发 HTTP malformed MIME header 故障
      if (dx > 12 || dy > 12) {
        await api.k30ExecShell(
          hostId,
          dbId,
          `input swipe ${start.x} ${start.y} ${end.x} ${end.y} 300`
        );
      } else {
        await api.k30ExecShell(hostId, dbId, `input tap ${end.x} ${end.y}`);
      }
      scheduleRefresh();
    } catch (err) {
      onNotify(`触控指令失败：${parseK30Error(err).message}`, 'error');
    } finally {
      setSendingTouch(false);
    }
  };

  const sendKey = async (keyCode: number, label: string) => {
    if (!hostId || !dbId) return;
    setSendingTouch(true);
    try {
      await api.k30ExecShell(hostId, dbId, `input keyevent ${Math.round(keyCode)}`);
      scheduleRefresh();
    } catch (err) {
      onNotify(`${label}失败：${parseK30Error(err).message}`, 'error');
    } finally {
      setSendingTouch(false);
    }
  };

  const sendText = async () => {
    const txt = textInput;
    if (!txt || !hostId || !dbId) return;
    // Android `input text` 中空格需转义为 `%s`，单引号按 POSIX sh 方式转义
    const safeSh = txt.replace(/ /g, '%s').replace(/'/g, `'\\''`);
    setSendingTouch(true);
    try {
      await api.k30ExecShell(hostId, dbId, `input text '${safeSh}'`);
      setTextInput('');
      scheduleRefresh();
    } catch (err) {
      onNotify(`输入失败：${parseK30Error(err).message}`, 'error');
    } finally {
      setSendingTouch(false);
    }
  };

  const handleDownload = () => {
    if (!dataUrl) return;
    const link = document.createElement('a');
    link.href = dataUrl;
    link.download = `k30-${dbId || 'shot'}-${Date.now()}.jpg`;
    document.body.appendChild(link);
    link.click();
    document.body.removeChild(link);
    onNotify('截图已下载', 'success');
  };

  const handleCopyAdb = async () => {
    if (!adbCommand) return;
    try {
      await navigator.clipboard.writeText(adbCommand);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
      onNotify('已复制 ADB 命令', 'success');
    } catch {
      onNotify('复制失败', 'error');
    }
  };

  const runAction = async (action: K30InstanceAction, label: string) => {
    if (!dbId) return;
    setBusyAction(action);
    try {
      await onAction(action, dbId);
      onNotify(`${label}已提交`, 'success');
    } catch (err) {
      onNotify(`${label}失败：${parseK30Error(err).message}`, 'error');
    } finally {
      setBusyAction(null);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex justify-end" role="dialog" aria-modal="true" aria-label="云手机控制窗">
      <div className="absolute inset-0 bg-black/45" onClick={onClose} aria-hidden="true" />
      <aside
        className="relative flex h-full w-full max-w-md flex-col border-l shadow-2xl"
        style={{
          backgroundColor: 'var(--bg-surface)',
          borderColor: 'var(--border)',
          color: 'var(--text)'
        }}
      >
        {/* 头部 */}
        <header
          className="flex items-center justify-between gap-2 border-b px-4 py-2.5"
          style={{ borderColor: 'var(--border)' }}
        >
          <div className="flex min-w-0 items-center gap-2">
            <Smartphone size={16} style={{ color: 'var(--accent)' }} />
            <div className="min-w-0">
              <div className="truncate text-sm font-semibold">{instance?.userName || '云手机'}</div>
              <div className="truncate text-[10px] font-mono" style={{ color: 'var(--muted)' }}>
                {dbId} · {deviceSize.w}×{deviceSize.h} · 直接点击/拖拽操控
              </div>
            </div>
          </div>
          <button type="button" className="xiya-btn xiya-btn-ghost p-1 cursor-pointer" onClick={onClose} aria-label="关闭">
            <X size={15} />
          </button>
        </header>

        {/* 刷新工具栏 */}
        <div
          className="flex items-center justify-between gap-2 border-b px-3 py-1.5 text-[11px]"
          style={{ borderColor: 'var(--border)' }}
        >
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              className="xiya-btn xiya-btn-secondary py-0.5 px-2 text-[11px] cursor-pointer"
              onClick={() => void fetchScreenshot()}
            >
              <RefreshCw size={12} className={loading ? 'animate-spin' : ''} />
              刷新
            </button>
            <div className="inline-flex rounded border border-[var(--border)] overflow-hidden">
              {AUTO_OPTIONS.map((opt) => (
                <button
                  key={opt.value}
                  type="button"
                  onClick={() => setAutoRefresh(opt.value)}
                  className={`px-2 py-0.5 cursor-pointer ${
                    autoRefresh === opt.value
                      ? 'bg-[var(--accent)] text-white'
                      : 'bg-[var(--bg-subtle)] text-[var(--muted)]'
                  }`}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          </div>
          <div className="flex items-center gap-1">
            <button type="button" className="xiya-btn xiya-btn-ghost py-0.5 px-1.5 cursor-pointer" onClick={handleDownload} title="下载截图">
              <Download size={13} />
            </button>
            <button type="button" className="xiya-btn xiya-btn-ghost py-0.5 px-1.5 cursor-pointer" onClick={() => void handleCopyAdb()} title="复制 ADB">
              <Copy size={13} />
              <span className="text-[10px] ml-0.5">{copied ? '已复制' : 'ADB'}</span>
            </button>
          </div>
        </div>

        {/* 可直接点击/滑动的手机画面 */}
        <div className="relative flex-1 min-h-0 flex items-center justify-center bg-black/90 overflow-hidden select-none p-2">
          {dataUrl ? (
            <div className="relative h-full w-full flex items-center justify-center">
              <img
                ref={imgRef}
                src={dataUrl}
                alt={instance?.userName || '云手机画面'}
                draggable={false}
                onPointerDown={handlePointerDown}
                onPointerUp={(e) => void handlePointerUp(e)}
                className="max-h-full max-w-full object-contain rounded-lg cursor-crosshair touch-none"
              />
              {tapDot && (
                <span
                  className="pointer-events-none absolute w-5 h-5 -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-[var(--accent)] bg-[var(--accent)]/30 animate-ping"
                  style={{ left: `${tapDot.xPct}%`, top: `${tapDot.yPct}%` }}
                />
              )}
              {sendingTouch && (
                <span className="absolute right-2 top-2 inline-flex items-center gap-1 rounded-full bg-black/70 px-2 py-0.5 text-[10px] text-white">
                  <Loader2 size={10} className="animate-spin" />
                  指令中
                </span>
              )}
            </div>
          ) : (
            <div className="text-center text-xs text-[var(--muted)] space-y-2">
              <Loader2 size={20} className="mx-auto animate-spin opacity-60" />
              <div>加载实时画面中…</div>
            </div>
          )}
        </div>

        {/* Android 导航键 + 音量/电源 */}
        <div
          className="flex items-center justify-around border-t px-2 py-1.5"
          style={{ borderColor: 'var(--border)', background: 'var(--bg-elevated)' }}
        >
          <NavBtn icon={<ArrowLeft size={14} />} label="返回" onClick={() => void sendKey(4, '返回')} disabled={sendingTouch} />
          <NavBtn icon={<Circle size={13} />} label="主页" onClick={() => void sendKey(3, '主页')} disabled={sendingTouch} />
          <NavBtn icon={<Square size={12} />} label="任务" onClick={() => void sendKey(187, '多任务')} disabled={sendingTouch} />
          <NavBtn icon={<Volume1 size={14} />} label="音量-" onClick={() => void sendKey(25, '音量-')} disabled={sendingTouch} />
          <NavBtn icon={<Volume2 size={14} />} label="音量+" onClick={() => void sendKey(24, '音量+')} disabled={sendingTouch} />
          <NavBtn icon={<Power size={13} />} label="电源" onClick={() => void sendKey(26, '电源键')} disabled={sendingTouch} />
        </div>

        {/* 文字输入栏 */}
        <div
          className="flex items-center gap-1.5 border-t px-3 py-2"
          style={{ borderColor: 'var(--border)' }}
        >
          <input
            type="text"
            value={textInput}
            onChange={(e) => setTextInput(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') void sendText();
            }}
            placeholder="输入文字发送到手机（回车发送）…"
            className="flex-1 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1 text-xs text-[var(--text)]"
          />
          <button
            type="button"
            disabled={sendingTouch || !textInput}
            onClick={() => void sendText()}
            className="xiya-btn xiya-btn-primary py-1 px-2.5 text-xs cursor-pointer disabled:opacity-40"
          >
            <Send size={12} />
            发送
          </button>
        </div>

        {/* 底部快捷动作 */}
        <div
          className="flex items-center justify-between gap-2 border-t px-3 py-2 text-xs"
          style={{ borderColor: 'var(--border)', background: 'var(--bg-subtle)' }}
        >
          <button
            type="button"
            className="xiya-btn xiya-btn-secondary py-1 px-2.5 text-[11px] flex-1 cursor-pointer"
            onClick={() => instance && onOpenProxy(instance)}
          >
            <Wifi size={12} />
            绑代理
          </button>
          <button
            type="button"
            className="xiya-btn xiya-btn-secondary py-1 px-2.5 text-[11px] flex-1 cursor-pointer"
            disabled={busyAction !== null}
            onClick={() => void runAction('reboot', '重启')}
          >
            <Power size={12} />
            重启
          </button>
          <button
            type="button"
            className="xiya-btn xiya-btn-secondary py-1 px-2.5 text-[11px] flex-1 cursor-pointer"
            disabled={busyAction !== null}
            onClick={() => void runAction('replace_devinfo', '一键新机')}
          >
            <Sparkles size={12} />
            一键新机
          </button>
        </div>
      </aside>
    </div>
  );
}

function NavBtn({
  icon,
  label,
  onClick,
  disabled
}: {
  icon: React.ReactNode;
  label: string;
  onClick: () => void;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      disabled={disabled}
      onClick={onClick}
      className="flex flex-col items-center gap-0.5 rounded-lg px-2.5 py-1 text-[10px] text-[var(--text)] hover:bg-[var(--bg-subtle)] cursor-pointer disabled:opacity-40"
    >
      {icon}
      <span>{label}</span>
    </button>
  );
}

export default EdgePreviewDrawer;
