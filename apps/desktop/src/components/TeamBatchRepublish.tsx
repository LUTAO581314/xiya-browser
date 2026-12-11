import { useState } from 'react';
import { api } from '../api';
import type { TeamBatchResult, TeamBatchRow } from '../types';

const labels = { profile: '环境', proxy: '代理', extension: '扩展' };
const keyOf = (row: TeamBatchRow) => `${row.kind}:${row.resourceId}`;

export function TeamBatchRepublish({ groups, onPublished }: { groups: string[]; onPublished: () => Promise<unknown> }) {
  const [group, setGroup] = useState('');
  const [rows, setRows] = useState<TeamBatchRow[] | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [result, setResult] = useState<TeamBatchResult | null>(null);

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError('');
    try { await action(); }
    catch (reason) { setError(String(reason)); }
    finally { setBusy(false); }
  }

  return (
    <section className="xiya-card-interactive space-y-3 p-4">
      <h2 className="text-sm font-semibold">按分组批量重发</h2>
      <p className="text-[var(--muted)]">用当前团队密钥发布所选资源。代理连接凭据会加密交给有该组权限的成员，扩展由成员在本机启用。</p>
      <div className="flex flex-wrap items-center gap-2">
        <label className="flex items-center gap-2">
          <span className="text-[var(--muted)]">授权分组</span>
          <select
            className="xiya-select px-2.5 py-1.5 text-xs"
            value={group}
            disabled={busy}
            onChange={(event) => {
              setGroup(event.currentTarget.value); setRows(null); setResult(null); setError('');
            }}
          >
            <option value="">请选择</option>
            {groups.map((name) => <option key={name} value={name}>{name}</option>)}
          </select>
        </label>
        <button
          type="button"
          className="xiya-btn-secondary px-3 py-1.5 text-xs"
          disabled={busy || !group}
          onClick={() => void run(async () => {
            const preview = await api.previewTeamBatch(group);
            setSelected(new Set(preview.filter((row) => row.selected).map(keyOf)));
            setRows(preview);
            setResult(null);
          })}
        >
          预览资源
        </button>
      </div>
      {rows && (
        <div className="space-y-2.5">
          <div className="max-h-56 space-y-1 overflow-auto rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] p-2">
            {rows.length === 0 && <p className="p-2 text-[var(--muted)]">此分组暂无可发布的本机资源。</p>}
            {rows.map((row) => (
              <label key={keyOf(row)} className="flex items-center gap-2 rounded px-2 py-1 cursor-pointer hover:bg-[var(--bg-hover)]">
                <input
                  type="checkbox"
                  disabled={busy}
                  checked={selected.has(keyOf(row))}
                  style={{ accentColor: 'var(--accent)' }}
                  onChange={(event) => {
                    const checked = event.currentTarget.checked;
                    setSelected((previous) => {
                      const next = new Set(previous);
                      if (checked) next.add(keyOf(row)); else next.delete(keyOf(row));
                      return next;
                    });
                  }}
                />
                <span className="xiya-badge bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--muted)]">{labels[row.kind]}</span>
                <span>{row.name}</span>
              </label>
            ))}
          </div>
          <button
            type="button"
            className="xiya-btn-primary px-3 py-1.5 text-xs font-medium"
            disabled={busy || selected.size === 0}
            onClick={() => void run(async () => {
              const next = await api.republishTeamGroup(group, rows.filter((row) => selected.has(keyOf(row)))
                .map(({ kind, resourceId }) => ({ kind, resourceId })));
              setResult(next);
              await onPublished();
            })}
          >
            {busy ? '处理中…' : `用当前密钥重发 ${selected.size} 项`}
          </button>
        </div>
      )}
      {result && (
        <div
          role="status"
          className="xiya-subtle p-2.5 text-xs border"
          style={{
            background: result.errors.length > 0 ? 'var(--warning-soft)' : 'var(--success-soft)',
            borderColor: result.errors.length > 0 ? 'rgba(245, 158, 11, 0.35)' : 'rgba(34, 197, 94, 0.35)'
          }}
        >
          <p className="tabular-nums font-medium">成功发布 {result.published.length} 项，失败 {result.errors.length} 项。</p>
          {result.errors.length > 0 && <ul className="mt-1 list-disc ps-5 text-[var(--danger)]">
            {result.errors.map((detail, index) => <li key={index}>{detail}</li>)}
          </ul>}
        </div>
      )}
      {error && <p role="alert" className="break-words text-xs text-[var(--danger)]">{error}</p>}
    </section>
  );
}
