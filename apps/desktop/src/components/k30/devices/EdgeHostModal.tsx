import type { K30HostConfig } from '../edgeUtils';
import { useEscapeToClose } from '../../../hooks/useEscapeToClose';

export function EdgeHostModal({
  editing,
  name,
  url,
  note,
  shareViaRelay,
  saving,
  onName,
  onUrl,
  onNote,
  onShareViaRelay,
  onCancel,
  onSave
}: {
  editing: K30HostConfig | null;
  name: string;
  url: string;
  note: string;
  shareViaRelay: boolean;
  saving: boolean;
  onName: (v: string) => void;
  onUrl: (v: string) => void;
  onNote: (v: string) => void;
  onShareViaRelay: (v: boolean) => void;
  onCancel: () => void;
  onSave: () => void;
}) {
  useEscapeToClose(true, saving, onCancel);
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
        <label className="flex items-start gap-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] p-2.5 cursor-pointer">
          <input
            type="checkbox"
            className="mt-0.5"
            checked={shareViaRelay}
            onChange={(e) => onShareViaRelay(e.target.checked)}
          />
          <span className="space-y-1">
            <span className="block font-medium text-[var(--text)]">通过 Team Server 反向中继共享给团队成员</span>
            <span className="block text-[11px] leading-relaxed text-[var(--muted)]">
              开启后成员可在自己的「云手机」页看到此宿主机并使用 H.264 实时投屏/触控；依赖本机在线与 Team Server 反向中继。不暴露局域网地址与代理凭据。
            </span>
          </span>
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
