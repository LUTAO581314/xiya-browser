import { useState } from 'react';
import { api } from '../api';
import type { TeamBatchResult, TeamBatchRow } from '../types';

const labels = { profile: '环境', proxy: '代理', extension: '扩展' };
const keyOf = (row: TeamBatchRow) => `${row.kind}:${row.resourceId}`;
const button = 'xiya-btn px-3 py-1.5 border border-[var(--border)] bg-[var(--bg-subtle)] disabled:opacity-50';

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
    <section className="xiya-card space-y-3 p-4">
      <h2 className="text-sm font-semibold">按分组批量重发</h2>
      <p className="text-[var(--muted)]">用当前团队密钥发布所选资源。代理连接凭据会加密交给有该组权限的成员，扩展由成员在本机启用。</p>
      <div className="flex flex-wrap items-center gap-2">
        <label className="flex items-center gap-2">
          授权分组
          <select className="xiya-subtle px-2 py-1.5" value={group} disabled={busy} onChange={(event) => {
            setGroup(event.currentTarget.value); setRows(null); setResult(null); setError('');
          }}>
            <option value="">请选择</option>
            {groups.map((name) => <option key={name} value={name}>{name}</option>)}
          </select>
        </label>
        <button type="button" className={button} disabled={busy || !group} onClick={() => void run(async () => {
          const preview = await api.previewTeamBatch(group);
          setSelected(new Set(preview.filter((row) => row.selected).map(keyOf)));
          setRows(preview);
          setResult(null);
        })}>预览资源</button>
      </div>
      {rows && (
        <div className="space-y-2">
          <div className="max-h-56 space-y-1 overflow-auto">
            {rows.length === 0 && <p>此分组暂无可发布的本机资源。</p>}
            {rows.map((row) => (
              <label key={keyOf(row)} className="flex items-center gap-2">
                <input type="checkbox" disabled={busy} checked={selected.has(keyOf(row))} onChange={(event) => {
                  const checked = event.currentTarget.checked;
                  setSelected((previous) => {
                    const next = new Set(previous);
                    if (checked) next.add(keyOf(row)); else next.delete(keyOf(row));
                    return next;
                  });
                }} />
                <span>{labels[row.kind]} · {row.name}</span>
              </label>
            ))}
          </div>
          <button type="button" className={button} disabled={busy || selected.size === 0} onClick={() => void run(async () => {
            const next = await api.republishTeamGroup(group, rows.filter((row) => selected.has(keyOf(row)))
              .map(({ kind, resourceId }) => ({ kind, resourceId })));
            setResult(next);
            await onPublished();
          })}>{busy ? '处理中…' : `用当前密钥重发 ${selected.size} 项`}</button>
        </div>
      )}
      {result && (
        <div role="status">
          <p>成功发布 {result.published.length} 项，失败 {result.errors.length} 项。</p>
          {result.errors.length > 0 && <ul className="mt-1 list-disc ps-5 text-[var(--danger)]">
            {result.errors.map((detail, index) => <li key={index}>{detail}</li>)}
          </ul>}
        </div>
      )}
      {error && <p role="alert" className="break-words text-[var(--danger)]">{error}</p>}
    </section>
  );
}
