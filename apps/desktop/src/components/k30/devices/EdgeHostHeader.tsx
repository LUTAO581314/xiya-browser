import { AlertTriangle, HardDrive, Pencil, Plus, Server, Star, Trash2 } from 'lucide-react';
import type { K30GlobalDefaultProxy } from '../../../utils/vpnParser';
import {
  readK30StorageInfo,
  readK30SwapStatus,
  unwrapEnvelope,
  unwrapK30SystemInfo,
  type K30HostConfig,
  type K30HostOverview,
  type K30InstanceView
} from '../edgeUtils';
import { HostKpiGrid, SwapWarningBanner } from './EdgeHostSummary';

interface EdgeHostHeaderProps {
  hosts: K30HostConfig[];
  activeHost: K30HostConfig | null;
  loadingOverview: boolean;
  overview: K30HostOverview | null;
  instances: K30InstanceView[];
  globalDefault: K30GlobalDefaultProxy | null;
  selectedIds: string[];
  busyKey: string | null;
  hostError: string | null;
  onSelectHost: (hostId: string) => void;
  onAddHost: () => void;
  onEditHost: (host: K30HostConfig) => void;
  onDeleteHost: () => void;
  onApplyGlobal: (targetIds: string[]) => void | Promise<void>;
}

export function EdgeHostHeader({
  hosts,
  activeHost,
  loadingOverview,
  overview,
  instances,
  globalDefault,
  selectedIds,
  busyKey,
  hostError,
  onSelectHost,
  onAddHost,
  onEditHost,
  onDeleteHost,
  onApplyGlobal
}: EdgeHostHeaderProps) {
  // 解包 { code, data } —— 修复此前 KPI 全显示 `-` 的 Bug
  const sysInfo = unwrapK30SystemInfo(overview?.systemInfo);
  const swapStatus = readK30SwapStatus(overview?.systemInfo);
  const hbData = unwrapEnvelope(overview?.heartbeat);
  const storageStatus = unwrapEnvelope(overview?.storageStatus);
  const hardwareCfg = overview?.hardwareCfg
    ? unwrapEnvelope(overview.hardwareCfg)
    : null;
  const storageInfo = readK30StorageInfo(hardwareCfg, storageStatus);

  const cbsVersion = String(sysInfo?.cbs_version ?? hbData?.version ?? '-');
  const kernelVersion = String(sysInfo?.kernel_version ?? '-');
  const imagesEmpty = overview !== null && overview.images.length === 0;

  return (
    <div className="xiya-card-elevated p-3.5 space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <Server className="w-4 h-4 text-[var(--accent)]" />
          <select
            value={activeHost?.id ?? ''}
            onChange={(e) => onSelectHost(e.target.value)}
            className="rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 text-xs font-medium text-[var(--text)]"
          >
            {hosts.map((h) => (
              <option key={h.id} value={h.id}>
                {h.name} ({h.baseUrl})
              </option>
            ))}
          </select>
          <span className="xiya-badge inline-flex items-center gap-1.5 text-[11px]">
            <span
              className={`xiya-status-dot ${overview?.online ? 'xiya-status-dot-live' : ''}`}
              style={{ background: overview?.online ? 'var(--success)' : 'var(--danger)' }}
            />
            {loadingOverview ? '探测中...' : overview?.online ? '在线' : '离线'}
          </span>
          {overview && (
            <span className="text-[11px] font-mono text-[var(--muted)]">
              CBS {cbsVersion} · Kernel {kernelVersion}
            </span>
          )}
        </div>
        <div className="flex items-center gap-1.5">
          <button type="button" className="xiya-btn xiya-btn-secondary text-xs cursor-pointer" onClick={onAddHost}>
            <Plus className="w-3.5 h-3.5" />
            添加宿主机
          </button>
          {activeHost && (
            <>
              <button
                type="button"
                className="xiya-btn xiya-btn-ghost p-1.5 cursor-pointer"
                title="编辑宿主机"
                onClick={() => onEditHost(activeHost)}
              >
                <Pencil className="w-3.5 h-3.5" />
              </button>
              <button
                type="button"
                className="xiya-btn xiya-btn-ghost p-1.5 text-[var(--danger)] cursor-pointer"
                title="移除宿主机"
                disabled={busyKey === 'delete-host'}
                onClick={() => void onDeleteHost()}
              >
                <Trash2 className="w-3.5 h-3.5" />
              </button>
            </>
          )}
        </div>
      </div>

      {/* KPI 条（已修复 systemInfo.data 解包，附资源水位条） */}
      <HostKpiGrid sysInfo={sysInfo} hardwareCfg={hardwareCfg} instances={instances} />

      <SwapWarningBanner warning={swapStatus.warning} level={swapStatus.level} />

      {/* 全局默认节点条 */}
      {globalDefault && (
        <div className="rounded-lg border border-[var(--accent)]/35 bg-[var(--accent)]/10 px-3 py-1.5 flex flex-wrap items-center justify-between gap-2 text-xs">
          <div className="flex items-center gap-1.5">
            <Star className="w-3.5 h-3.5 text-[var(--accent)] fill-[var(--accent)]" />
            <span className="text-[var(--muted)]">全局默认节点：</span>
            <span className="font-medium text-[var(--text)]">{globalDefault.label}</span>
          </div>
          <div className="flex items-center gap-1.5">
            {selectedIds.length > 0 && (
              <button
                type="button"
                className="xiya-btn xiya-btn-secondary py-1 px-2 text-[11px] cursor-pointer"
                onClick={() => void onApplyGlobal(selectedIds)}
              >
                应用到已选（{selectedIds.length}）
              </button>
            )}
            <button
              type="button"
              className="xiya-btn xiya-btn-primary py-1 px-2 text-[11px] cursor-pointer"
              onClick={() => void onApplyGlobal(instances.map((i) => i.dbId))}
            >
              应用到全部（{instances.length}）
            </button>
          </div>
        </div>
      )}

      {hostError && (
        <div className="rounded-lg border border-[var(--danger)]/40 bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)] flex items-center gap-2">
          <AlertTriangle className="w-4 h-4 shrink-0" />
          <span>连接 K30 失败：{hostError}</span>
        </div>
      )}
      {imagesEmpty && (
        <div className="rounded-lg border border-[var(--warning)]/40 bg-[var(--warning-soft)] px-3 py-2 text-xs text-[var(--warning)] flex items-center gap-2">
          <AlertTriangle className="w-4 h-4 shrink-0" />
          <span>尚未导入 Android 系统镜像，请先通过 VMOS Edge 或 /v1/import_image 导入后再创建云机。</span>
        </div>
      )}
      {storageInfo.notice && (
        <div
          className={`rounded-lg border px-3 py-1.5 text-[11px] flex items-center gap-2 ${
            storageInfo.tone === 'warning'
              ? 'border-[var(--warning)]/40 bg-[var(--warning-soft)] text-[var(--warning)]'
              : storageInfo.tone === 'success'
                ? 'border-[var(--success)]/35 bg-[var(--bg-subtle)] text-[var(--text-secondary)]'
                : 'border-[var(--border)] bg-[var(--bg-subtle)] text-[var(--muted)]'
          }`}
        >
          <HardDrive className="w-3.5 h-3.5 shrink-0" />
          <span>{storageInfo.notice}</span>
        </div>
      )}
    </div>
  );
}
