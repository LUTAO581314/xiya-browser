import { formatReadableError } from '../utils/readableError';
import { useState, type FormEvent } from 'react';
import { CloudUpload, FolderOpen, FolderPlus, Puzzle, Trash2 } from 'lucide-react';
import { api } from '../api';
import type { ExtensionItem, TeamStatus } from '../types';
import { isTeamAdmin } from '../utils/teamPermissions';

interface Props {
  extensions: ExtensionItem[];
  teamResourceCreators: ReadonlyMap<string, string>;
  groups: string[];
  teamStatus?: TeamStatus | null;
  onShareExtension?: (extId: string, group: string) => Promise<void>;
  onImportDir: (dirPath: string, scope: string) => Promise<boolean>;
  onUpdateScope: (extId: string, scope: string, enabled: boolean) => Promise<void>;
  onDeleteExtension: (extId: string) => Promise<void>;
}

export function ExtensionsView({
  extensions,
  teamResourceCreators,
  groups,
  teamStatus,
  onShareExtension,
  onImportDir,
  onUpdateScope,
  onDeleteExtension
}: Props) {
  const [dirPath, setDirPath] = useState('');
  const [scope, setScope] = useState('ALL');
  const [importing, setImporting] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const [pickerError, setPickerError] = useState('');
  const [sharingExtId, setSharingExtId] = useState<string | null>(null);
  const [shareGroup, setShareGroup] = useState('');
  const [sharingBusy, setSharingBusy] = useState(false);
  const canBrowse = api.isTauri();
  const teamConnected = Boolean(teamStatus?.enabled && teamStatus.loggedIn);
  const teamAdmin = isTeamAdmin(teamStatus);
  const shareableGroups = groups.filter((g) => g.trim() && g.trim() !== '*');

  const scopes: { id: string; label: string }[] = [
    { id: 'ALL', label: '全环境挂载' },
    { id: 'MANUAL', label: '仅手动勾选' },
    ...groups.map((g) => ({ id: `GROUP:${g}`, label: `仅分组：${g}` }))
  ];

  const handleImport = async (e: FormEvent) => {
    e.preventDefault();
    if (!dirPath.trim() || importing || browsing) return;
    setImporting(true);
    try {
      if (await onImportDir(dirPath.trim(), scope)) setDirPath('');
    } finally {
      setImporting(false);
    }
  };

  const browseFolder = async () => {
    if (!canBrowse || browsing || importing) return;
    setPickerError('');
    setBrowsing(true);
    try {
      const selected = await api.chooseExtensionFolder();
      if (selected !== null) setDirPath(selected);
    } catch (error) {
      setPickerError(formatReadableError(error));
    } finally {
      setBrowsing(false);
    }
  };

  const openSharePrompt = (ext: ExtensionItem) => {
    if (sharingExtId === ext.id) {
      setSharingExtId(null);
      return;
    }
    const scopedGroup = ext.scope.startsWith('GROUP:') ? ext.scope.slice(6) : '';
    setShareGroup(scopedGroup || shareableGroups[0] || 'default');
    setSharingExtId(ext.id);
  };

  const confirmShareExtension = async (extId: string) => {
    if (!onShareExtension || sharingBusy) return;
    const targetGroup = shareGroup.trim() || 'default';
    setSharingBusy(true);
    try {
      await onShareExtension(extId, targetGroup);
      setSharingExtId(null);
    } finally {
      setSharingBusy(false);
    }
  };

  return (
    <div className="space-y-3 text-xs">
      <div className="xiya-card-elevated p-4 space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="space-y-0.5">
            <div className="flex items-center gap-2 text-sm font-semibold">
              <Puzzle className="w-4 h-4 text-[var(--accent)]" aria-hidden="true" />
              <span>Chrome 扩展热挂载仓库</span>
            </div>
            <div className="text-[var(--muted)]">
              选择或输入已解压的扩展文件夹。文件夹中须包含 <code className="font-mono">manifest.json</code>。
            </div>
            {teamConnected && !teamAdmin && (
              <div className="text-[var(--muted)]">
                扩展共享仅 Owner / Admin 可操作；当前角色可在本机挂载已同步的扩展，不能共享或覆盖团队扩展。
              </div>
            )}
          </div>
          <span className="xiya-badge bg-[var(--bg-chip)] font-mono tabular-nums text-[var(--muted)]">
            已挂载 {extensions.filter((e) => e.enabled).length} / {extensions.length}
          </span>
        </div>

        <form onSubmit={handleImport} className="flex flex-wrap gap-2">
          <div className="flex min-w-0 flex-1 basis-full gap-2 md:basis-auto">
            <input
              aria-label="扩展文件夹路径"
              value={dirPath}
              onChange={(e) => {
                setDirPath(e.target.value);
                if (pickerError) setPickerError('');
              }}
              placeholder="输入已解压的扩展文件夹路径"
              disabled={browsing || importing}
              className="xiya-input min-w-0 flex-1 px-3 py-2 font-mono text-xs"
            />
            <button
              type="button"
              disabled={!canBrowse || browsing || importing}
              onClick={browseFolder}
              title={canBrowse ? undefined : '请在桌面版中浏览文件夹'}
              className="xiya-btn xiya-btn-secondary inline-flex shrink-0 items-center gap-1.5 px-3 py-2 font-medium cursor-pointer disabled:opacity-50"
            >
              <FolderOpen className="w-3.5 h-3.5" aria-hidden="true" />
              {browsing ? '选择中…' : '浏览文件夹'}
            </button>
          </div>
          <select
            aria-label="扩展挂载范围"
            value={scope}
            onChange={(e) => setScope(e.target.value)}
            disabled={browsing || importing}
            className="xiya-select max-w-full px-3 py-2 text-xs cursor-pointer"
          >
            {scopes.map((s) => (
              <option key={s.id} value={s.id} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                {s.label}
              </option>
            ))}
          </select>
          <button
            type="submit"
            disabled={importing || browsing || !dirPath.trim()}
            className="xiya-btn xiya-btn-primary inline-flex items-center justify-center gap-1.5 px-4 py-2 font-medium cursor-pointer shrink-0 disabled:opacity-50"
          >
            <FolderPlus className="w-3.5 h-3.5" />
            {importing ? '导入中...' : '导入扩展目录'}
          </button>
        </form>
        {pickerError && <p role="alert" className="text-[var(--danger)]">{pickerError}</p>}
      </div>

      {extensions.length === 0 ? (
        <div className="xiya-card p-8 text-center text-[var(--muted)]">
          当前尚未导入本地扩展。你也可以直接把扩展文件夹放到数据目录的 <span className="font-mono">extensions\</span> 下，刷新即可自动识别。
        </div>
      ) : (
        <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
          {extensions.map((ext) => (
            <div key={ext.id} className="xiya-card xiya-card-interactive p-4 space-y-3 flex flex-col justify-between">
              <div className="space-y-2">
                <div className="flex items-start justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-1.5 min-w-0">
                    <span className="text-sm font-semibold truncate">{ext.name}</span>
                    <span className="xiya-badge bg-[var(--bg-chip)] font-mono tabular-nums text-[var(--text-secondary)]">
                      v{ext.version}
                    </span>
                    <span
                      className="xiya-badge font-medium"
                      style={{
                        background: ext.enabled ? 'var(--success-soft)' : 'var(--bg-chip)',
                        color: ext.enabled ? 'var(--success)' : 'var(--muted)'
                      }}
                    >
                      <span
                        className="xiya-status-dot"
                        style={{ background: ext.enabled ? 'var(--success)' : 'var(--muted)' }}
                      />
                      {ext.enabled ? '已启用' : '已停用'}
                    </span>
                  </div>
                  <div className="flex items-center gap-2 shrink-0">
                    {teamAdmin && onShareExtension && (
                      <button
                        type="button"
                        disabled={sharingBusy}
                        onClick={() => openSharePrompt(ext)}
                        className="xiya-btn xiya-btn-ghost inline-flex items-center gap-1 px-2 py-1 text-xs cursor-pointer disabled:opacity-50"
                        style={{ color: 'var(--accent)' }}
                        title="加密打包扩展目录并共享到团队"
                      >
                        <CloudUpload className="w-3 h-3" />
                        共享
                      </button>
                    )}
                    <label
                      className="relative inline-flex items-center cursor-pointer"
                      title={ext.enabled ? '停用扩展' : '启用扩展'}
                    >
                      <input
                        type="checkbox"
                        aria-label={`启用扩展 ${ext.name}`}
                        checked={ext.enabled}
                        onChange={(e) => onUpdateScope(ext.id, ext.scope, e.target.checked)}
                        className="sr-only peer"
                      />
                      <span className="w-8 h-4 rounded-full bg-[var(--bg-chip)] border border-[var(--border-strong)] peer-checked:bg-[var(--accent)] peer-checked:border-[var(--accent)] transition-colors relative after:content-[''] after:absolute after:top-0.5 after:left-0.5 after:w-2.5 after:h-2.5 after:rounded-full after:bg-white after:transition-transform peer-checked:after:translate-x-4" />
                    </label>
                    <button
                      type="button"
                      onClick={() => onDeleteExtension(ext.id)}
                      aria-label={`删除扩展 ${ext.name}`}
                      className="xiya-btn xiya-btn-danger p-1.5 cursor-pointer"
                    >
                      <Trash2 className="w-3.5 h-3.5" />
                    </button>
                  </div>
                </div>
                {teamResourceCreators.has(ext.id) && (
                  <p className="text-[var(--muted)]">团队创建者 @{teamResourceCreators.get(ext.id)}</p>
                )}
                {ext.description && <p className="text-[var(--text-secondary)]">{ext.description}</p>}
                <div className="xiya-subtle px-2.5 py-1.5 font-mono text-[11px] text-[var(--muted)] break-all">
                  {ext.path}
                </div>
                {teamAdmin && onShareExtension && sharingExtId === ext.id && (
                  <div className="flex flex-wrap items-center gap-1.5 pt-1">
                    <span className="text-[var(--muted)]">目标分组：</span>
                    {shareableGroups.length > 0 && (
                      <select
                        aria-label="扩展共享分组"
                        value={shareableGroups.includes(shareGroup) ? shareGroup : '__custom__'}
                        onChange={(e) => {
                          if (e.target.value !== '__custom__') setShareGroup(e.target.value);
                        }}
                        className="xiya-select px-2 py-1 text-xs"
                      >
                        {shareableGroups.map((g) => (
                          <option key={g} value={g} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                            {g}
                          </option>
                        ))}
                        <option value="__custom__" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                          自定义…
                        </option>
                      </select>
                    )}
                    <input
                      type="text"
                      value={shareGroup}
                      onChange={(e) => setShareGroup(e.target.value)}
                      placeholder="分组名（如 default）"
                      className="xiya-input w-28 px-2 py-1 text-xs"
                    />
                    <button
                      type="button"
                      disabled={sharingBusy}
                      onClick={() => void confirmShareExtension(ext.id)}
                      className="xiya-btn xiya-btn-primary px-2.5 py-1 font-medium cursor-pointer disabled:opacity-50"
                    >
                      {sharingBusy ? '共享中…' : '确认共享'}
                    </button>
                    <button
                      type="button"
                      disabled={sharingBusy}
                      onClick={() => setSharingExtId(null)}
                      className="xiya-btn xiya-btn-secondary px-2 py-1 cursor-pointer"
                    >
                      取消
                    </button>
                  </div>
                )}
              </div>

              <div className="xiya-segmented flex-wrap" role="group" aria-label={`扩展 ${ext.name} 挂载范围`}>
                {scopes.map((s) => {
                  const act = ext.scope === s.id;
                  return (
                    <button
                      key={s.id}
                      type="button"
                      data-active={act}
                      aria-pressed={act}
                      onClick={() => onUpdateScope(ext.id, s.id, ext.enabled)}
                      className="xiya-segmented-item cursor-pointer"
                    >
                      {s.label}
                    </button>
                  );
                })}
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
