import { useEffect, useState } from 'react';
import { Download, ExternalLink, RefreshCw } from 'lucide-react';
import { api } from '../api';
import type { AppUpdateStatus, UpdateDownloadProgress } from '../types';

type CheckState =
  | { status: 'idle' | 'checking' }
  | { status: 'complete'; result: AppUpdateStatus }
  | { status: 'error'; message: string };

type InstallState =
  | { status: 'idle' | 'opened' }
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
  const showDownload = result?.updateAvailable && result.hasWindowsInstaller;
  const installing = install.status === 'downloading';

  const checkForUpdate = async () => {
    setCheck({ status: 'checking' });
    setInstall({ status: 'idle' });
    try {
      const result = await api.checkAppUpdate();
      setVersion(result.currentVersion);
      setCheck({ status: 'complete', result });
    } catch (error) {
      setCheck({ status: 'error', message: String(error) });
    }
  };

  const installUpdate = async () => {
    if (!result?.canInstallUpdate || installing) return;
    setInstall({ status: 'downloading' });
    try {
      await api.installAppUpdate(result.latestVersion, (progress) => {
        setInstall((previous) => previous.status === 'downloading' ? { status: 'downloading', progress } : previous);
      });
      setInstall({ status: 'opened' });
    } catch (error) {
      setInstall({ status: 'error', message: String(error) });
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
          disabled={checking || installing}
          onClick={checkForUpdate}
          className="xiya-btn inline-flex items-center gap-1.5 px-3 py-1.5 font-medium bg-[var(--accent)] text-[var(--accent-fg)] cursor-pointer disabled:opacity-60 disabled:cursor-default"
        >
          <RefreshCw className={`w-3.5 h-3.5 ${checking ? 'animate-spin' : ''}`} aria-hidden="true" />
          {checking ? '正在检查…' : '检查更新'}
        </button>
        {result?.canInstallUpdate && (
          <button
            type="button"
            disabled={installing}
            onClick={installUpdate}
            className="xiya-btn inline-flex items-center gap-1.5 px-3 py-1.5 font-medium bg-[var(--accent)] text-[var(--accent-fg)] cursor-pointer disabled:opacity-60 disabled:cursor-default"
          >
            <Download className="w-3.5 h-3.5" aria-hidden="true" />
            {installing ? '正在下载…' : '一键更新'}
          </button>
        )}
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
        {install.status === 'downloading' && (
          <p className="text-[var(--muted)]">
            {install.progress
              ? `下载进度 ${Math.floor(install.progress.downloaded * 100 / install.progress.total)}%`
              : '正在获取官方安装包…'}
          </p>
        )}
        {install.status === 'opened' && <p>校验通过，请在 Windows 安装窗口完成更新。</p>}
      </div>
      {install.status === 'error' && <p role="alert" className="text-[var(--danger)] break-words">{install.message}</p>}
      {check.status === 'error' && (
        <p role="alert" className="text-[var(--danger)] break-words">检查更新失败。{check.message}</p>
      )}
      {releaseError && (
        <p role="alert" className="text-[var(--danger)] break-words">无法打开官方发布页。{releaseError}</p>
      )}
    </section>
  );
}
