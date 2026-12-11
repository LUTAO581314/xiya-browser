import { useCallback, useEffect, useState } from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  X,
  XCircle
} from 'lucide-react';
import { api } from '../api';
import type { EnvironmentHealthReport, HygieneCleanOptions, HygieneCleanResult } from '../types';

interface Props {
  onClose: () => void;
  onCleaned: (summary: string) => Promise<void> | void;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function levelBadge(level: string): { label: string; color: string; bg: string } {
  if (level === 'error') {
    return { label: '需处理', color: 'var(--danger)', bg: 'rgba(239, 68, 68, 0.14)' };
  }
  if (level === 'warn') {
    return { label: '建议优化', color: 'var(--warning)', bg: 'rgba(245, 158, 11, 0.14)' };
  }
  return { label: '正常', color: 'var(--success)', bg: 'rgba(34, 197, 94, 0.14)' };
}

export function EnvironmentHygieneModal({ onClose, onCleaned }: Props) {
  const [report, setReport] = useState<EnvironmentHealthReport | null>(null);
  const [loading, setLoading] = useState(true);
  const [cleaning, setCleaning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [lastResult, setLastResult] = useState<HygieneCleanResult | null>(null);
  const [options, setOptions] = useState<HygieneCleanOptions>({
    clearBrowserCache: true,
    clearStaleLocksAndTemp: true,
    removeOrphanDirsAndRefs: true,
    repairDuplicateSeeds: false
  });

  const runInspect = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const next = await api.inspectEnvironmentHealth();
      setReport(next);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void runInspect();
  }, [runInspect]);

  const handleClean = async () => {
    if (cleaning) return;
    setCleaning(true);
    setError(null);
    try {
      const result = await api.cleanEnvironmentHygiene(options);
      setLastResult(result);
      setReport(result.report);
      const summary = `环境清洗完成：释放 ${formatBytes(result.freedBytes)}，清理 ${result.cleanedProfiles} 个环境缓存、${result.clearedLocks} 个残留锁/临时文件、${result.removedOrphanDirs} 个孤立目录${result.repairedRefs ? `、修复 ${result.repairedRefs} 处失效引用` : ''}${result.repairedSeeds ? `、重分配 ${result.repairedSeeds} 个重复种子` : ''}`;
      await onCleaned(summary);
    } catch (err) {
      setError(String(err));
    } finally {
      setCleaning(false);
    }
  };

  const overall = report ? levelBadge(report.overall) : null;
  const anyOptionChecked =
    options.clearBrowserCache ||
    options.clearStaleLocksAndTemp ||
    options.removeOrphanDirsAndRefs ||
    options.repairDuplicateSeeds;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby="hygiene-modal-title"
      onClick={(event) => {
        if (event.target === event.currentTarget && !cleaning) onClose();
      }}
    >
      <div className="xiya-card flex max-h-[88vh] w-full max-w-3xl flex-col overflow-hidden text-xs text-[var(--text)]">
        {/* Header */}
        <div className="flex items-center justify-between gap-3 border-b border-[var(--border)] px-5 py-3.5 shrink-0">
          <div className="flex items-center gap-2.5 min-w-0">
            <div
              className="flex h-8 w-8 items-center justify-center rounded-lg shrink-0"
              style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
            >
              <ShieldCheck className="h-4 w-4" aria-hidden="true" />
            </div>
            <div className="min-w-0">
              <div className="flex items-center gap-2">
                <h2 id="hygiene-modal-title" className="text-sm font-semibold">
                  环境清洗与自检
                </h2>
                {overall && (
                  <span
                    className="rounded-full px-2 py-0.5 text-[11px] font-medium"
                    style={{ background: overall.bg, color: overall.color }}
                  >
                    {overall.label}
                  </span>
                )}
              </div>
              <p className="text-[var(--muted)]">
                全面体检指纹防关联状态、残留锁与磁盘缓存；清洗时自动跳过运行中窗口，完整保留账号 Cookie 与登录态。
              </p>
            </div>
          </div>
          <button
            type="button"
            disabled={cleaning}
            onClick={onClose}
            aria-label="关闭环境清洗与自检"
            className="xiya-btn border border-[var(--border)] bg-[var(--bg-subtle)] p-1.5 text-[var(--muted)] cursor-pointer"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Scrollable Body */}
        <div className="flex-1 overflow-y-auto p-5 space-y-4">
          {error && (
            <div
              role="alert"
              className="rounded-lg border px-3.5 py-2.5 text-xs"
              style={{ borderColor: 'var(--danger)', color: 'var(--danger)', background: 'rgba(239, 68, 68, 0.08)' }}
            >
              {error}
            </div>
          )}

          {lastResult && (
            <div
              role="status"
              className="rounded-lg border px-3.5 py-2.5 text-xs space-y-1"
              style={{ borderColor: 'var(--success)', color: 'var(--success)', background: 'rgba(34, 197, 94, 0.08)' }}
            >
              <div className="font-semibold">清洗完成，已自动重新自检：</div>
              <div>
                释放空间 <span className="font-mono">{formatBytes(lastResult.freedBytes)}</span> · 清理缓存环境{' '}
                {lastResult.cleanedProfiles} 个 · 残留锁/临时文件 {lastResult.clearedLocks} 个 · 孤立目录{' '}
                {lastResult.removedOrphanDirs} 个 · 修复失效引用 {lastResult.repairedRefs} 处
                {lastResult.repairedSeeds > 0 ? ` · 重分配重复种子 ${lastResult.repairedSeeds} 个` : ''}
                {lastResult.skippedRunning > 0 ? `（已跳过 ${lastResult.skippedRunning} 个运行中环境）` : ''}
              </div>
            </div>
          )}

          {/* Summary KPI Strip */}
          <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-4">
            <div className="xiya-subtle p-3 space-y-1">
              <div className="text-[var(--muted)]">环境数 / 运行中</div>
              <div className="text-base font-semibold font-mono">
                {report ? `${report.totalProfiles} / ${report.runningProfiles}` : '—'}
              </div>
            </div>
            <div className="xiya-subtle p-3 space-y-1">
              <div className="text-[var(--muted)]">可安全释放空间</div>
              <div className="text-base font-semibold font-mono" style={{ color: 'var(--accent)' }}>
                {report ? formatBytes(report.reclaimableBytes) : '—'}
              </div>
            </div>
            <div className="xiya-subtle p-3 space-y-1">
              <div className="text-[var(--muted)]">重复指纹种子</div>
              <div
                className="text-base font-semibold font-mono"
                style={{ color: report && report.duplicateSeedCount > 0 ? 'var(--danger)' : 'var(--success)' }}
              >
                {report ? `${report.duplicateSeedCount} 处` : '—'}
              </div>
            </div>
            <div className="xiya-subtle p-3 space-y-1">
              <div className="text-[var(--muted)]">残留锁 / 孤立目录</div>
              <div
                className="text-base font-semibold font-mono"
                style={{
                  color:
                    report && (report.staleLockCount > 0 || report.orphanDirCount > 0)
                      ? 'var(--warning)'
                      : 'var(--success)'
                }}
              >
                {report ? `${report.staleLockCount} / ${report.orphanDirCount}` : '—'}
              </div>
            </div>
          </div>

          {/* 6 Check Cards */}
          <div className="space-y-2">
            <div className="flex items-center justify-between">
              <h3 className="text-xs font-semibold text-[var(--text)]">六项环境自检结果</h3>
              {report && (
                <span className="font-mono text-[11px] text-[var(--muted)]">检测时间：{report.checkedAt}</span>
              )}
            </div>

            {loading && !report ? (
              <div className="xiya-subtle p-6 text-center text-[var(--muted)]">正在扫描本地环境与磁盘缓存…</div>
            ) : (
              <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
                {(report?.items ?? []).map((item) => {
                  const badge = levelBadge(item.level);
                  const Icon =
                    item.level === 'error' ? XCircle : item.level === 'warn' ? AlertTriangle : CheckCircle2;
                  return (
                    <div key={item.id} className="xiya-subtle p-3 space-y-1.5">
                      <div className="flex items-center justify-between gap-2">
                        <div className="flex items-center gap-1.5 font-medium">
                          <Icon className="h-3.5 w-3.5 shrink-0" style={{ color: badge.color }} aria-hidden="true" />
                          <span>{item.title}</span>
                        </div>
                        <span
                          className="rounded-full px-2 py-0.5 text-[11px] font-medium shrink-0"
                          style={{ background: badge.bg, color: badge.color }}
                        >
                          {badge.label}
                        </span>
                      </div>
                      <p className="text-[var(--text)]">{item.summary}</p>
                      {item.details.length > 0 && (
                        <ul className="space-y-0.5 text-[11px] text-[var(--muted)] list-disc ps-4">
                          {item.details.slice(0, 4).map((line, index) => (
                            <li key={index} className="break-all">
                              {line}
                            </li>
                          ))}
                          {item.details.length > 4 && (
                            <li>其余 {item.details.length - 4} 项细节已折叠</li>
                          )}
                        </ul>
                      )}
                    </div>
                  );
                })}
              </div>
            )}
          </div>

          {/* Cleanup Options */}
          <div className="xiya-subtle p-3.5 space-y-2.5">
            <div className="flex items-center justify-between gap-2">
              <div className="font-semibold text-[var(--text)]">选择清洗项目（无损账号登录态）</div>
              <span className="text-[11px] text-[var(--muted)]">绝不删除 Cookies / Local Storage / IndexedDB</span>
            </div>

            <label className="flex items-start gap-2.5 cursor-pointer">
              <input
                type="checkbox"
                checked={options.clearBrowserCache}
                onChange={(e) => setOptions((prev) => ({ ...prev, clearBrowserCache: e.target.checked }))}
                className="mt-0.5"
                style={{ accentColor: 'var(--accent)' }}
              />
              <div>
                <div className="font-medium">清理未运行环境的浏览器缓存与崩溃转储</div>
                <div className="text-[var(--muted)]">
                  清理 Cache、Code Cache、GPUCache、ShaderCache、Crashpad 等冗余目录，保留全部账号登录 Cookie。
                </div>
              </div>
            </label>

            <label className="flex items-start gap-2.5 cursor-pointer">
              <input
                type="checkbox"
                checked={options.clearStaleLocksAndTemp}
                onChange={(e) => setOptions((prev) => ({ ...prev, clearStaleLocksAndTemp: e.target.checked }))}
                className="mt-0.5"
                style={{ accentColor: 'var(--accent)' }}
              />
              <div>
                <div className="font-medium">清理异常退出残留锁与临时文件</div>
                <div className="text-[var(--muted)]">
                  移除已关闭环境中的 SingletonLock / lockfile、Preferences.tmp 及残留 state.json.*.tmp，解决窗口无法启动问题。
                </div>
              </div>
            </label>

            <label className="flex items-start gap-2.5 cursor-pointer">
              <input
                type="checkbox"
                checked={options.removeOrphanDirsAndRefs}
                onChange={(e) => setOptions((prev) => ({ ...prev, removeOrphanDirsAndRefs: e.target.checked }))}
                className="mt-0.5"
                style={{ accentColor: 'var(--accent)' }}
              />
              <div>
                <div className="font-medium">清理孤立环境目录与失效代理/扩展引用</div>
                <div className="text-[var(--muted)]">
                  清理已删除环境遗留在磁盘上的孤立文件夹，并自动剔除指向已删除代理或扩展的无效引用。
                </div>
              </div>
            </label>

            <label className="flex items-start gap-2.5 cursor-pointer">
              <input
                type="checkbox"
                checked={options.repairDuplicateSeeds}
                onChange={(e) => setOptions((prev) => ({ ...prev, repairDuplicateSeeds: e.target.checked }))}
                className="mt-0.5"
                style={{ accentColor: 'var(--accent)' }}
              />
              <div>
                <div className="font-medium">自动修复重复指纹种子（防关联去重）</div>
                <div className="text-[var(--muted)]">
                  若自检发现多个环境共用了相同 --fingerprint 种子，为重复项重新分配唯一随机种子（仅影响已关闭环境）。
                </div>
              </div>
            </label>
          </div>
        </div>

        {/* Footer Actions */}
        <div className="flex flex-wrap items-center justify-between gap-2 border-t border-[var(--border)] px-5 py-3 shrink-0">
          <button
            type="button"
            disabled={loading || cleaning}
            onClick={() => void runInspect()}
            className="xiya-btn inline-flex items-center gap-1.5 border border-[var(--border)] bg-[var(--bg-subtle)] px-3 py-1.5 cursor-pointer disabled:opacity-50"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} aria-hidden="true" />
            {loading ? '自检中…' : '重新自检'}
          </button>

          <div className="flex items-center gap-2">
            <button
              type="button"
              disabled={cleaning}
              onClick={onClose}
              className="xiya-btn border border-[var(--border)] bg-[var(--bg-subtle)] px-3.5 py-1.5 cursor-pointer"
            >
              关闭
            </button>
            <button
              type="button"
              disabled={cleaning || loading || !anyOptionChecked}
              onClick={() => void handleClean()}
              className="xiya-btn inline-flex items-center gap-1.5 bg-[var(--accent)] px-4 py-1.5 font-medium text-[var(--accent-fg)] cursor-pointer disabled:opacity-50"
            >
              <Sparkles className="h-3.5 w-3.5" aria-hidden="true" />
              {cleaning ? '正在清洗…' : '一键执行环境清洗'}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
