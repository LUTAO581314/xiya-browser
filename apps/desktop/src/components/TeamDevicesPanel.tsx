import { useEffect, useState } from 'react';
import { Copy, KeyRound, RefreshCw } from 'lucide-react';
import { api } from '../api';
import type { TeamDevice, TeamDeviceStatus, TeamStatus } from '../types';

export function TeamDevicesPanel({ status, onCopy }: { status: TeamStatus | null; onCopy: (text: string) => Promise<void> }) {
  const [own, setOwn] = useState<TeamDeviceStatus | null>(null);
  const [devices, setDevices] = useState<TeamDevice[]>([]);
  const [selected, setSelected] = useState<TeamDevice | null>(null);
  const [code, setCode] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [message, setMessage] = useState('');
  const loggedIn = Boolean(status?.loggedIn);
  const admin = status?.role === 'owner' || status?.role === 'admin';

  useEffect(() => {
    if (!loggedIn) return;
    let active = true;
    void api.getOwnTeamDevice().then((result) => { if (active) setOwn(result); })
      .catch((reason) => { if (active) setError(String(reason)); });
    if (admin) {
      void api.listTeamDevices().then((result) => { if (active) setDevices(result); })
        .catch((reason) => { if (active) setError(String(reason)); });
    }
    return () => { active = false; };
  }, [loggedIn, admin]);

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError('');
    setMessage('');
    try { await action(); }
    catch (reason) { setError(String(reason)); }
    finally { setBusy(false); }
  }

  if (!loggedIn) return <p className="xiya-card-interactive p-4 text-[var(--muted)]">登录 Team Server 后可申请设备授权。</p>;

  return (
    <div className="space-y-3">
      <section className="xiya-card-interactive space-y-3 p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <KeyRound className="w-4 h-4 text-[var(--accent)]" aria-hidden="true" />
            <h2 className="text-sm font-semibold">本机设备</h2>
          </div>
          {own?.device && (
            <span
              className="xiya-badge border"
              style={
                own.device.revision === 0
                  ? {
                      background: 'var(--warning-soft)',
                      borderColor: 'rgba(245, 158, 11, 0.35)',
                      color: 'var(--warning)'
                    }
                  : own.appliedRevision < own.device.revision
                    ? {
                        background: 'var(--accent-soft)',
                        borderColor: 'var(--accent-border)',
                        color: 'var(--accent)'
                      }
                    : {
                        background: 'var(--success-soft)',
                        borderColor: 'rgba(34, 197, 94, 0.35)',
                        color: 'var(--success)'
                      }
              }
            >
              {own.device.revision === 0 ? '等待批准' : own.appliedRevision < own.device.revision ? '已批准，待同步' : '已领取授权'}
            </span>
          )}
        </div>
        <p className="text-[var(--muted)]">申请后将设备配对码交给管理员。批准完成后，点击「立即同步团队环境」领取密钥并同步。</p>
        <div className="flex flex-wrap items-center gap-2">
          {(!own?.device || !own.device.revision) && (
            <button
              type="button"
              className="xiya-btn-primary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium"
              disabled={busy}
              onClick={() => void run(async () => {
                setOwn(await api.requestTeamDevice());
                setMessage('已提交设备申请。');
              })}
            >
              <KeyRound size={14} aria-hidden="true" />
              申请设备授权
            </button>
          )}
          {own?.device && (
            <>
              <button
                type="button"
                className="xiya-btn-secondary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs"
                disabled={busy}
                onClick={() => void run(async () => {
                  await onCopy(own.pairingCode);
                  setMessage('设备配对码已复制。');
                })}
              >
                <Copy size={14} aria-hidden="true" />
                复制设备配对码
              </button>
              <button
                type="button"
                className="xiya-btn-secondary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs"
                disabled={busy}
                onClick={() => void run(async () => {
                  setOwn(await api.getOwnTeamDevice());
                })}
              >
                <RefreshCw size={13} aria-hidden="true" />
                刷新状态
              </button>
            </>
          )}
        </div>
      </section>

      {admin && (
        <section className="xiya-card-interactive space-y-3 p-4">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <h2 className="text-sm font-semibold">成员设备审批</h2>
              <span className="xiya-badge tabular-nums bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--muted)]">
                {devices.length} 台
              </span>
            </div>
            <button
              type="button"
              className="xiya-btn-secondary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs"
              disabled={busy}
              onClick={() => void run(async () => {
                setDevices(await api.listTeamDevices());
                setSelected(null);
                setCode('');
              })}
            >
              <RefreshCw size={13} aria-hidden="true" />
              刷新申请
            </button>
          </div>
          {devices.length === 0 && <p className="text-[var(--muted)]">当前没有成员设备申请。</p>}
          <div className="divide-y divide-[var(--border)]">
            {devices.map((device) => (
              <div key={device.id} className="flex flex-wrap items-center justify-between gap-2 py-2.5">
                <div className="flex flex-wrap items-center gap-2 break-all">
                  <span className="font-mono font-medium">@{device.username}</span>
                  <span className="text-[var(--text-secondary)]">{device.label}</span>
                  <span
                    className="xiya-badge border"
                    style={
                      device.approvedBy
                        ? {
                            background: 'var(--success-soft)',
                            borderColor: 'rgba(34, 197, 94, 0.35)',
                            color: 'var(--success)'
                          }
                        : {
                            background: 'var(--warning-soft)',
                            borderColor: 'rgba(245, 158, 11, 0.35)',
                            color: 'var(--warning)'
                          }
                    }
                  >
                    {device.approvedBy ? `已由 @${device.approvedBy} 批准` : '待批准'}
                  </span>
                </div>
                <button
                  type="button"
                  className={device.revision > 0 ? 'xiya-btn-secondary px-3 py-1.5 text-xs' : 'xiya-btn-primary px-3 py-1.5 text-xs font-medium'}
                  disabled={busy || !status?.vaultKeySet}
                  onClick={() => { setSelected(device); setCode(''); }}
                >
                  {device.revision > 0 ? '重新批准' : '批准'}
                </button>
              </div>
            ))}
          </div>
          {!status?.vaultKeySet && <p className="text-[var(--muted)]">配置当前团队的密钥后即可批准设备。</p>}
          {selected && (
            <form
              className="xiya-subtle flex flex-wrap items-end gap-2 p-3 border"
              style={{ background: 'var(--bg-elevated)', borderColor: 'var(--accent-border)' }}
              onSubmit={(event) => {
                event.preventDefault();
                void run(async () => {
                  const approved = await api.approveTeamDevice(selected.id, selected.revision, code.trim());
                  setDevices((previous) => previous.map((item) => item.id === approved.id ? approved : item));
                  setSelected(null);
                  setCode('');
                  setMessage(`已批准 @${approved.username} 的设备，成员可直接同步。`);
                });
              }}
            >
              <label className="grid grow gap-1">
                <span className="text-[var(--text-secondary)]">来自 @{selected.username} 的设备配对码</span>
                <input
                  type="password"
                  className="xiya-input px-2.5 py-1.5 text-xs"
                  autoComplete="off"
                  spellCheck={false}
                  value={code}
                  onChange={(event) => setCode(event.currentTarget.value)}
                  required
                />
              </label>
              <button
                type="submit"
                className="xiya-btn-primary px-3 py-1.5 text-xs font-medium"
                disabled={busy || !code.trim()}
              >
                批准并加密交付
              </button>
            </form>
          )}
        </section>
      )}

      {message && (
        <p role="status" className="text-xs font-medium" style={{ color: 'var(--success)' }}>
          {message}
        </p>
      )}
      {error && (
        <p role="alert" className="break-words text-xs text-[var(--danger)]">
          {error}
        </p>
      )}
    </div>
  );
}
