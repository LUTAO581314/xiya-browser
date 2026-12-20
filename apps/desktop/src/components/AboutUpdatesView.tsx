import { formatReadableError } from '../utils/readableError';
import { useEffect, useState } from 'react';
import { CheckCircle2, Download, ExternalLink, RefreshCw, Sparkles } from 'lucide-react';
import { api } from '../api';
import type { AppUpdateStatus, UpdateDownloadProgress } from '../types';

type CheckState =
  | { status: 'idle' | 'checking' }
  | { status: 'complete'; result: AppUpdateStatus }
  | { status: 'error'; message: string };

type InstallState =
  | { status: 'idle' }
  | { status: 'opened'; message: string }
  | { status: 'downloading'; progress?: UpdateDownloadProgress }
  | { status: 'error'; message: string };

export function AboutUpdatesView() {
  const [version, setVersion] = useState<string | null>();
  const [check, setCheck] = useState<CheckState>({ status: 'idle' });
  const [install, setInstall] = useState<InstallState>({ status: 'idle' });
  const [openingRelease, setOpeningRelease] = useState(false);
  const [releaseError, setReleaseError] = useState('');

  useEffect(() => {
    let mounted = true;
    api.getAppVersion().then((installedVersion) => {
      if (mounted) setVersion(installedVersion);
    }).catch(() => {
      if (mounted) setVersion((current) => current ?? null);
    });
    return () => { mounted = false; };
  }, []);

  const checking = check.status === 'checking';
  const result = check.status === 'complete' ? check.result : undefined;
  const showDownload = result?.updateAvailable && result.hasPlatformInstaller;
  const installing = install.status === 'downloading';
  const downloadPercent =
    install.status === 'downloading' && install.progress && install.progress.total > 0
      ? Math.min(100, Math.floor((install.progress.downloaded * 100) / install.progress.total))
      : null;

  const checkForUpdate = async () => {
    setCheck({ status: 'checking' });
    setInstall({ status: 'idle' });
    try {
      const next = await api.checkAppUpdate();
      setVersion(next.currentVersion);
      setCheck({ status: 'complete', result: next });
    } catch (error) {
      setCheck({ status: 'error', message: formatReadableError(error) });
    }
  };

  const installUpdate = async () => {
    if (!result?.canInstallUpdate || installing) return;
    setInstall({ status: 'downloading' });
    try {
      const message = await api.installAppUpdate(result.latestVersion, (progress) => {
        setInstall((previous) => previous.status === 'downloading' ? { status: 'downloading', progress } : previous);
      });
      setInstall({ status: 'opened', message });
    } catch (error) {
      setInstall({ status: 'error', message: formatReadableError(error) });
    }
  };

  const openRelease = async () => {
    setReleaseError('');
    setOpeningRelease(true);
    try {
      await api.openAppRelease(result?.latestVersion);
    } catch (error) {
      setReleaseError(formatReadableError(error));
    } finally {
      setOpeningRelease(false);
    }
  };

  return (
    <section aria-label="关于与更新" className="xiya-card p-5 space-y-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="flex items-center gap-3">
          <svg className="w-9 h-9 shrink-0" viewBox="0 0 24 24" fill="none">
            <rect x="2" y="2" width="20" height="20" rx="6" fill="var(--accent)" />
            <path d="M7 8l10 8M17 8l-10 8" stroke="var(--accent-fg)" strokeWidth="2.2" strokeLinecap="round" />
          </svg>
          <div className="space-y-0.5">
            <div className="flex items-center gap-2">
              <h2 className="text-sm font-semibold">希雅浏览器</h2>
              <span className="xiya-badge font-mono">
                {version ?? (version === null ? '暂不可用' : '读取中…')}
              </span>
            </div>
            <p className="text-[var(--muted)]">
              当前版本 <span className="text-[var(--text)] font-mono">{version ?? (version === null ? '暂不可用' : '读取中…')}</span> · AGPL-3.0 开源版
            </p>
          </div>
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          disabled={checking || installing}
          onClick={checkForUpdate}
          className="xiya-btn-primary px-3.5 py-1.5"
        >
          <RefreshCw className={`w-3.5 h-3.5 ${checking ? 'animate-spin' : ''}`} aria-hidden="true" />
          {checking ? '正在检查…' : '检查更新'}
        </button>
        {result?.canInstallUpdate && (
          <button
            type="button"
            disabled={installing}
            onClick={installUpdate}
            className="xiya-btn-primary px-3.5 py-1.5"
          >
            <Download className="w-3.5 h-3.5" aria-hidden="true" />
            {installing ? '正在下载…' : '一键更新'}
          </button>
        )}
        <button
          type="button"
          disabled={openingRelease}
          onClick={openRelease}
          className="xiya-btn-secondary px-3.5 py-1.5"
        >
          <ExternalLink className="w-3.5 h-3.5" aria-hidden="true" />
          {showDownload ? '前往官方发布页下载' : '查看官方发布'}
        </button>
      </div>

      <div role="status" className="space-y-2.5">
        {result?.updateAvailable && (
          <div
            className="xiya-subtle px-3.5 py-2.5 flex items-center gap-2"
            style={{ background: 'var(--accent-soft)', borderColor: 'var(--accent-border)', color: 'var(--accent)' }}
          >
            <Sparkles className="w-4 h-4 shrink-0" aria-hidden="true" />
            <p>
              发现新版本 <span className="font-mono font-semibold">{result.latestVersion}</span>
              {!result.hasPlatformInstaller && ' · 该版本暂未提供当前平台安装包'}
            </p>
          </div>
        )}
        {result && !result.updateAvailable && (
          <div className="xiya-subtle px-3.5 py-2.5 flex items-center gap-2 text-[var(--success)]" style={{ background: 'var(--success-soft)', borderColor: 'transparent' }}>
            <CheckCircle2 className="w-4 h-4 shrink-0" aria-hidden="true" />
            <p>没有发现新版本。</p>
          </div>
        )}
        {install.status === 'downloading' && (
          <div className="xiya-subtle p-3 space-y-2">
            <div className="flex items-center justify-between text-xs">
              <span className="text-[var(--text-secondary)] font-medium">
                {downloadPercent !== null ? `下载进度 ${downloadPercent}%` : '正在获取官方安装包…'}
              </span>
              {install.progress && (
                <span className="font-mono text-[var(--muted)] tabular-nums">
                  {(install.progress.downloaded / (1024 * 1024)).toFixed(1)} / {(install.progress.total / (1024 * 1024)).toFixed(1)} MB
                </span>
              )}
            </div>
            <div className="h-2 w-full rounded-full overflow-hidden bg-[var(--bg-chip)] border border-[var(--border)]">
              <div
                className="h-full rounded-full transition-all duration-200"
                style={{
                  width: `${downloadPercent ?? 35}%`,
                  background: 'var(--accent)'
                }}
              />
            </div>
          </div>
        )}
        {install.status === 'opened' && (
          <div className="xiya-subtle px-3.5 py-2.5 flex items-center gap-2 text-[var(--success)]" style={{ background: 'var(--success-soft)', borderColor: 'transparent' }}>
            <CheckCircle2 className="w-4 h-4 shrink-0" aria-hidden="true" />
            <p>{install.message}</p>
          </div>
        )}
      </div>

      {install.status === 'error' && (
        <p role="alert" className="xiya-subtle px-3.5 py-2 text-[var(--danger)] break-words" style={{ background: 'var(--danger-soft)', borderColor: 'var(--danger)' }}>
          {install.message}
        </p>
      )}
      {check.status === 'error' && (
        <p role="alert" className="xiya-subtle px-3.5 py-2 text-[var(--danger)] break-words" style={{ background: 'var(--danger-soft)', borderColor: 'var(--danger)' }}>
          检查更新失败。{check.message}
        </p>
      )}
      {releaseError && (
        <p role="alert" className="xiya-subtle px-3.5 py-2 text-[var(--danger)] break-words" style={{ background: 'var(--danger-soft)', borderColor: 'var(--danger)' }}>
          无法打开官方发布页。{releaseError}
        </p>
      )}
    </section>
  );
}
