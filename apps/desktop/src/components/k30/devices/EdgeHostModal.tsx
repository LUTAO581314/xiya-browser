import type { K30HostConfig } from '../edgeUtils';

export function EdgeHostModal({
  editing,
  name,
  url,
  note,
  saving,
  onName,
  onUrl,
  onNote,
  onCancel,
  onSave
}: {
  editing: K30HostConfig | null;
  name: string;
  url: string;
  note: string;
  saving: boolean;
  onName: (v: string) => void;
  onUrl: (v: string) => void;
  onNote: (v: string) => void;
  onCancel: () => void;
  onSave: () => void;
}) {
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4">
      <div className="xiya-card-elevated max-w-md w-full p-5 space-y-3 text-xs">
        <h3 className="text-sm font-semibold text-[var(--text)]">
          {editing ? '编辑 K30 宿主机' : '添加 K30 宿主机'}
        </h3>
        <label className="block space-y-1">
          <span className="text-[var(--muted)]">别名</span>
          <input value={name} onChange={(e) => onName(e.target.value)} className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 text-[var(--text)]" />
        </label>
        <label className="block space-y-1">
          <span className="text-[var(--muted)]">地址（局域网 IP:18182）</span>
          <input value={url} onChange={(e) => onUrl(e.target.value)} className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 font-mono text-[var(--text)]" />
        </label>
        <label className="block space-y-1">
          <span className="text-[var(--muted)]">备注</span>
          <input value={note} onChange={(e) => onNote(e.target.value)} className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 text-[var(--text)]" />
        </label>
        <div className="flex justify-end gap-2 pt-2">
          <button type="button" className="xiya-btn xiya-btn-secondary cursor-pointer" onClick={onCancel}>
            取消
          </button>
          <button type="button" className="xiya-btn xiya-btn-primary cursor-pointer" disabled={saving} onClick={onSave}>
            {saving ? '保存中…' : '保存'}
          </button>
        </div>
      </div>
    </div>
  );
}
