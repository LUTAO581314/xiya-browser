import { useEffect, useState } from 'react';
import { ExternalLink, RefreshCw } from 'lucide-react';
import { api } from '../api';
import type { AppUpdateStatus } from '../types';

type CheckState =
  | { status: 'idle' | 'checking' }
  | { status: 'complete'; result: AppUpdateStatus }
  | { status: 'error'; message: string };

export function AboutUpdatesView() {
  const [version, setVersion] = useState<string | null>();
  const [check, setCheck] = useState<CheckState>({ status: 'idle' });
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
  const showDownload = result?.updateAvailable && result.hasWindowsInstaller;

  const checkForUpdate = async () => {
    setCheck({ status: 'checking' });
    try {
      const result = await api.checkAppUpdate();
      setVersion(result.currentVersion);
      setCheck({ status: 'complete', result });
    } catch (error) {
      setCheck({ status: 'error', message: String(error) });
    }
  };

  const openRelease = async () => {
    setReleaseError('');
    setOpeningRelease(true);
    try {
      await api.openAppRelease(result?.latestVersion);
    } catch (error) {
      setReleaseError(String(error));
    } finally {
      setOpeningRelease(false);
    }
  };

  return (
    <section aria-label="关于与更新" className="xiya-card p-4 space-y-3">
      <div className="space-y-1">
        <h2 className="text-sm font-semibold">希雅浏览器</h2>
        <p className="text-[var(--muted)]">
          当前版本 <span className="text-[var(--text)] font-mono">{version ?? (version === null ? '暂不可用' : '读取中…')}</span>
        </p>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          disabled={checking}
          onClick={checkForUpdate}
          className="xiya-btn inline-flex items-center gap-1.5 px-3 py-1.5 font-medium bg-[var(--accent)] text-[var(--accent-fg)] cursor-pointer disabled:opacity-60 disabled:cursor-default"
        >
          <RefreshCw className={`w-3.5 h-3.5 ${checking ? 'animate-spin' : ''}`} aria-hidden="true" />
          {checking ? '正在检查…' : '检查更新'}
        </button>
        <button
          type="button"
          disabled={openingRelease}
          onClick={openRelease}
          className="xiya-btn inline-flex items-center gap-1.5 px-3 py-1.5 border border-[var(--border)] bg-[var(--bg-subtle)] cursor-pointer disabled:opacity-60 disabled:cursor-default"
        >
          <ExternalLink className="w-3.5 h-3.5" aria-hidden="true" />
          {showDownload ? '前往官方发布页下载' : '查看官方发布'}
        </button>
      </div>
      <div role="status">
        {result?.updateAvailable && (
          <p className="text-[var(--accent)]">
            发现新版本 <span className="font-mono">{result.latestVersion}</span>
            {!result.hasWindowsInstaller && ' · 该版本暂未提供 Windows 安装包'}
          </p>
        )}
        {result && !result.updateAvailable && <p>没有发现新版本。</p>}
      </div>
      {check.status === 'error' && (
        <p role="alert" className="text-[var(--danger)] break-words">检查更新失败。{check.message}</p>
      )}
      {releaseError && (
        <p role="alert" className="text-[var(--danger)] break-words">无法打开官方发布页。{releaseError}</p>
      )}
    </section>
  );
}
