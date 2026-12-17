import { Lock, RefreshCw, Unlock } from 'lucide-react';
import { LEASE_HEARTBEAT_INTERVAL_SEC, LEASE_TTL_SEC } from '../syncContract';
import type { SnapshotConflict, TeamLease, TeamStatus } from '../types';
import { button, formatTime, remainingSeconds } from './teamViewShared';

interface Props {
  locks: TeamLease[];
  conflicts: SnapshotConflict[];
  now: number;
  busy: boolean;
  manager: boolean;
  status: TeamStatus | null;
  targetNameResolver: ReadonlyMap<string, string>;
  refreshError: string | null;
  onRefresh: () => Promise<void>;
  onResolveConflict: (item: SnapshotConflict, strategy: 'use_team' | 'keep_local') => Promise<void>;
  onForceUnlock: (lease: TeamLease) => Promise<void>;
}

export function TeamLocksPanel({
  locks,
  conflicts,
  now,
  busy,
  manager,
  status,
  targetNameResolver,
  refreshError,
  onRefresh,
  onResolveConflict,
  onForceUnlock
}: Props) {
  const actionsDisabled = busy || refreshError !== null;

  return (
    <div className="space-y-3">
      <section className="xiya-card-interactive space-y-2 p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Lock className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
            <strong className="text-sm">环境独占锁</strong>
            <span className="xiya-badge tabular-nums bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--muted)]">
              {locks.length} 个活跃
            </span>
          </div>
          <button type="button" className={button} disabled={busy} onClick={() => void onRefresh()}>
            <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
            刷新
          </button>
        </div>
        <p className="text-xs text-[var(--muted)]">
          同一环境同一时间只允许一人启动。锁 TTL 默认 <span className="tabular-nums">{LEASE_TTL_SEC}</span> 秒，客户端每 <span className="tabular-nums">{LEASE_HEARTBEAT_INTERVAL_SEC}</span> 秒心跳续租；持有者断线后到期自动释放。
        </p>
      </section>

      {refreshError && (
        <section role="alert" className="xiya-card space-y-2 border border-[var(--danger)] p-4 text-xs">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="space-y-1">
              <strong className="text-sm" style={{ color: 'var(--danger)' }}>
                刷新失败，过期数据上的危险操作已禁用
              </strong>
              <p className="break-words text-[var(--muted)]">{refreshError}</p>
            </div>
            <button type="button" className={button} disabled={busy} onClick={() => void onRefresh()}>
              <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
              重试刷新
            </button>
          </div>
        </section>
      )}

      {conflicts.length > 0 && (
        <section className="xiya-card space-y-2 border border-[var(--warning,#d97706)] p-4 text-xs">
          <strong className="text-sm">待处理会话冲突（{conflicts.length}）</strong>
          <p className="text-[var(--muted)]">
            这些环境在本机有未上传成功的会话，且云端版本可能已被其他设备更新。请选择保留哪一份；未处理前该环境无法启动，但不会占用独占锁。
          </p>
          {conflicts.map((item) => (
            <div key={item.profileId} className="flex flex-wrap items-center justify-between gap-2 rounded border border-[var(--border)] px-3 py-2">
              <div>
                <div className="font-medium">{item.profileName}</div>
                <div className="font-mono text-[var(--muted)]">
                  {item.kind === 'conflict' ? '版本冲突' : '待上传'} · 本机基于 r{item.localRevision} · 云端 r{item.remoteRevision}
                  {item.remoteUpdatedBy ? ` · 最近由 @${item.remoteUpdatedBy} 于 ${formatTime(item.remoteUpdatedAt)} 更新` : ''}
                </div>
              </div>
              <div className="flex gap-2">
                <button type="button" className={button} disabled={actionsDisabled} onClick={() => void onResolveConflict(item, 'use_team')}>使用云端版本（本地先备份）</button>
                <button type="button" className="xiya-btn-danger px-2.5 py-1 text-xs" disabled={actionsDisabled} onClick={() => void onResolveConflict(item, 'keep_local')}>保留本地并覆盖云端</button>
              </div>
            </div>
          ))}
        </section>
      )}

      <div className="xiya-card overflow-hidden">
        <div className="overflow-x-auto">
          <table className="xiya-table w-full border-collapse text-left text-xs">
            <thead>
              <tr>
                <th scope="col" className="px-3 py-2.5 font-medium">环境</th>
                <th scope="col" className="px-3 py-2.5 font-medium">持有成员</th>
                <th scope="col" className="px-3 py-2.5 font-medium">设备</th>
                <th scope="col" className="px-3 py-2.5 font-medium">到期时间</th>
                <th scope="col" className="px-3 py-2.5 font-medium">剩余秒数</th>
                {manager && <th scope="col" className="px-3 py-2.5 text-right font-medium">操作</th>}
              </tr>
            </thead>
            <tbody>
              {locks.map((lease) => {
                const remaining = remainingSeconds(lease.expiresAt, now);
                const group = status?.profiles.find((item) => item.profileId === lease.profileId)?.group;
                const localName = targetNameResolver.get(lease.profileId);
                const countdownColor =
                  remaining === null
                    ? 'var(--muted)'
                    : remaining > 20
                      ? 'var(--success)'
                      : 'var(--danger)';
                return (
                  <tr key={lease.leaseId} className="align-top">
                    <td className="px-3 py-2.5">
                      <div className="font-medium">{localName || lease.profileId}</div>
                      <div className="text-[var(--muted)] font-mono">
                        {localName ? `${lease.profileId} · ` : ''}{group || '未分组'}
                      </div>
                    </td>
                    <td className="whitespace-nowrap px-3 py-2.5 font-mono">@{lease.holderUsername || lease.holderUserId}</td>
                    <td className="whitespace-nowrap px-3 py-2.5">
                      <span className="xiya-badge font-mono bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--text-secondary)]">
                        {lease.deviceName || '—'}
                      </span>
                    </td>
                    <td className="whitespace-nowrap px-3 py-2.5 text-[var(--muted)] font-mono tabular-nums">{formatTime(lease.expiresAt)}</td>
                    <td className="whitespace-nowrap px-3 py-2.5 font-mono tabular-nums font-semibold" style={{ color: countdownColor }}>
                      {remaining === null ? '—' : remaining > 0 ? `${remaining} 秒` : '已到期'}
                    </td>
                    {manager && (
                      <td className="whitespace-nowrap px-3 py-2.5 text-right">
                        <button type="button" className="xiya-btn-danger inline-flex items-center gap-1.5 px-2.5 py-1 text-xs" disabled={actionsDisabled} onClick={() => void onForceUnlock(lease)}>
                          <Unlock className="h-3.5 w-3.5" aria-hidden="true" />
                          强制解锁
                        </button>
                      </td>
                    )}
                  </tr>
                );
              })}
              {locks.length === 0 && (
                <tr>
                  <td colSpan={manager ? 6 : 5} className="px-3 py-8 text-center text-[var(--muted)]">
                    当前没有环境被占用。
                  </td>
                </tr>
              )}
            </tbody>
          </table>
        </div>
      </div>
    </div>
  );
}
