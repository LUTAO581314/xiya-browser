import { useEffect, useState } from 'react';
import { Copy, KeyRound } from 'lucide-react';
import { api } from '../api';
import type { TeamDevice, TeamDeviceStatus, TeamStatus } from '../types';

const button = 'xiya-btn inline-flex items-center gap-1.5 px-3 py-1.5 border border-[var(--border)] bg-[var(--bg-subtle)] disabled:opacity-50';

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

  if (!loggedIn) return <p className="xiya-card p-4">登录 Team Server 后可申请设备授权。</p>;

  return (
    <div className="space-y-3">
      <section className="xiya-card space-y-2 p-4">
        <h2 className="text-sm font-semibold">本机设备</h2>
        <p className="text-[var(--muted)]">申请后将设备配对码交给管理员。批准完成后，点击「立即同步团队环境」领取密钥并同步。</p>
        <div className="flex flex-wrap items-center gap-2">
          {(!own?.device || !own.device.revision) && (
            <button type="button" className={button} disabled={busy} onClick={() => void run(async () => {
              setOwn(await api.requestTeamDevice());
              setMessage('已提交设备申请。');
            })}><KeyRound size={14} aria-hidden="true" />申请设备授权</button>
          )}
          {own?.device && (
            <>
              <span>{own.device.revision === 0 ? '等待批准' : own.appliedRevision < own.device.revision ? '已批准，待同步' : '已领取授权'}</span>
              <button type="button" className={button} disabled={busy} onClick={() => void run(async () => {
                await onCopy(own.pairingCode);
                setMessage('设备配对码已复制。');
              })}><Copy size={14} aria-hidden="true" />复制设备配对码</button>
              <button type="button" className={button} disabled={busy} onClick={() => void run(async () => {
                setOwn(await api.getOwnTeamDevice());
              })}>刷新状态</button>
            </>
          )}
        </div>
      </section>
      {admin && (
        <section className="xiya-card space-y-2 p-4">
          <div className="flex items-center justify-between gap-2">
            <h2 className="text-sm font-semibold">成员设备审批</h2>
            <button type="button" className={button} disabled={busy} onClick={() => void run(async () => {
              setDevices(await api.listTeamDevices());
              setSelected(null);
              setCode('');
            })}>刷新申请</button>
          </div>
          {devices.length === 0 && <p className="text-[var(--muted)]">当前没有成员设备申请。</p>}
          {devices.map((device) => (
            <div key={device.id} className="flex flex-wrap items-center justify-between gap-2 border-t border-[var(--border)] py-2">
              <span className="break-all">@{device.username} · {device.label} · <span className="text-[var(--muted)]">{device.approvedBy ? `已由 @${device.approvedBy} 批准` : '待批准'}</span></span>
              <button type="button" className={button} disabled={busy || !status?.vaultKeySet} onClick={() => { setSelected(device); setCode(''); }}>
                {device.revision > 0 ? '重新批准' : '批准'}
              </button>
            </div>
          ))}
          {!status?.vaultKeySet && <p className="text-[var(--muted)]">配置当前团队的密钥后即可批准设备。</p>}
          {selected && (
            <form className="xiya-subtle flex flex-wrap items-end gap-2 p-3" onSubmit={(event) => {
              event.preventDefault();
              void run(async () => {
                const approved = await api.approveTeamDevice(selected.id, selected.revision, code.trim());
                setDevices((previous) => previous.map((item) => item.id === approved.id ? approved : item));
                setSelected(null);
                setCode('');
                setMessage(`已批准 @${approved.username} 的设备，成员可直接同步。`);
              });
            }}>
              <label className="grid grow gap-1">
                <span>来自 @{selected.username} 的设备配对码</span>
                <input type="password" className="xiya-subtle px-2 py-1.5" autoComplete="off" spellCheck={false}
                  value={code} onChange={(event) => setCode(event.currentTarget.value)} required />
              </label>
              <button type="submit" className={button} disabled={busy || !code.trim()}>批准并加密交付</button>
            </form>
          )}
        </section>
      )}
      {message && <p role="status">{message}</p>}
      {error && <p role="alert" className="break-words text-[var(--danger)]">{error}</p>}
    </div>
  );
}
