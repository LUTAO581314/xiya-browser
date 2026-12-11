import { useState, type FormEvent } from 'react';
import { CloudUpload, FolderOpen, FolderPlus, Trash2 } from 'lucide-react';
import { api } from '../api';
import type { ExtensionItem, TeamStatus } from '../types';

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

export function ExtensionsView({ extensions, teamResourceCreators, groups, teamStatus, onShareExtension, onImportDir, onUpdateScope, onDeleteExtension }: Props) {
  const [dirPath, setDirPath] = useState('');
  const [scope, setScope] = useState('ALL');
  const [importing, setImporting] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const [pickerError, setPickerError] = useState('');
  const [sharingExtId, setSharingExtId] = useState<string | null>(null);
  const [shareGroup, setShareGroup] = useState('');
  const [sharingBusy, setSharingBusy] = useState(false);
  const canBrowse = api.isTauri();
  const teamManager = Boolean(
    teamStatus?.enabled &&
      teamStatus.loggedIn &&
      (teamStatus.role === 'owner' || teamStatus.role === 'admin')
  );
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
      setPickerError(String(error));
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
      <div className="xiya-card p-4 space-y-3">
        <div className="space-y-0.5">
          <div className="text-sm font-semibold">Chrome 扩展热挂载仓库</div>
          <div className="text-[var(--muted)]">
            选择或输入已解压的扩展文件夹。文件夹中须包含 <code>manifest.json</code>。
          </div>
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
              className="min-w-0 flex-1 px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] font-mono outline-none"
            />
            <button
              type="button"
              disabled={!canBrowse || browsing || importing}
              onClick={browseFolder}
              title={canBrowse ? undefined : '请在桌面版中浏览文件夹'}
              className="xiya-btn inline-flex shrink-0 items-center gap-1.5 border border-[var(--border)] bg-[var(--bg-subtle)] px-3 py-2 font-medium disabled:opacity-50"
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
            className="max-w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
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
            className="xiya-btn inline-flex items-center justify-center gap-1.5 px-4 py-2 font-medium bg-[var(--accent)] text-[var(--accent-fg)] cursor-pointer shrink-0 disabled:opacity-50"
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
            <div key={ext.id} className="xiya-card p-3.5 space-y-2.5 flex flex-col justify-between">
              <div className="space-y-1.5">
                <div className="flex items-start justify-between gap-2">
                  <div className="flex items-center gap-2 min-w-0">
                    <span className="text-sm font-semibold truncate">{ext.name}</span>
                    <span className="px-1.5 py-0.5 rounded bg-[var(--bg-chip)] font-mono text-[var(--muted)]">
                      v{ext.version}
                    </span>
                  </div>
                  <div className="flex items-center gap-2 shrink-0">
                    {teamManager && onShareExtension && (
                      <button
                        type="button"
                        disabled={sharingBusy}
                        onClick={() => openSharePrompt(ext)}
                        className="xiya-btn inline-flex items-center gap-1 px-2 py-0.5 text-xs border border-[var(--accent)] bg-[var(--accent-soft)] cursor-pointer disabled:opacity-50"
                        style={{ color: 'var(--accent)' }}
                        title="加密打包扩展目录并共享到团队"
                      >
                        <CloudUpload className="w-3 h-3" />
                        共享到团队
                      </button>
                    )}
                    <input
                      type="checkbox"
                      checked={ext.enabled}
                      onChange={(e) => onUpdateScope(ext.id, ext.scope, e.target.checked)}
                      title="启用/停用"
                      style={{ accentColor: 'var(--accent)' }}
                    />
                    <button
                      type="button"
                      onClick={() => onDeleteExtension(ext.id)}
                      className="text-[var(--muted)] hover:text-[var(--danger)] cursor-pointer"
                    >
                      <Trash2 className="w-3.5 h-3.5" />
                    </button>
                  </div>
                </div>
                {teamResourceCreators.has(ext.id) && (
                  <p className="text-[var(--muted)]">团队创建者 @{teamResourceCreators.get(ext.id)}</p>
                )}
                <p className="text-[var(--muted)]">{ext.description}</p>
                <div className="xiya-subtle px-2.5 py-1.5 font-mono text-[var(--muted)] break-all">
                  {ext.path}
                </div>
                {teamManager && onShareExtension && sharingExtId === ext.id && (
                  <div className="flex flex-wrap items-center gap-1.5 pt-1">
                    <span className="text-[var(--muted)]">目标分组：</span>
                    {shareableGroups.length > 0 && (
                      <select
                        aria-label="扩展共享分组"
                        value={shareableGroups.includes(shareGroup) ? shareGroup : '__custom__'}
                        onChange={(e) => {
                          if (e.target.value !== '__custom__') setShareGroup(e.target.value);
                        }}
                        className="px-2 py-1 rounded border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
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
                      className="w-28 px-2 py-1 rounded border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
                    />
                    <button
                      type="button"
                      disabled={sharingBusy}
                      onClick={() => void confirmShareExtension(ext.id)}
                      className="xiya-btn px-2.5 py-1 font-medium bg-[var(--accent)] text-[var(--accent-fg)] cursor-pointer disabled:opacity-50"
                    >
                      {sharingBusy ? '共享中…' : '确认共享'}
                    </button>
                    <button
                      type="button"
                      disabled={sharingBusy}
                      onClick={() => setSharingExtId(null)}
                      className="xiya-btn px-2 py-1 border border-[var(--border)] bg-[var(--bg-subtle)] cursor-pointer"
                    >
                      取消
                    </button>
                  </div>
                )}
              </div>

              <div className="flex flex-wrap items-center gap-1 pt-1">
                {scopes.map((s) => {
                  const act = ext.scope === s.id;
                  return (
                    <button
                      key={s.id}
                      type="button"
                      onClick={() => onUpdateScope(ext.id, s.id, ext.enabled)}
                      className="px-2 py-1 rounded text-xs cursor-pointer transition"
                      style={{
                        background: act ? 'var(--accent-soft)' : 'var(--bg-subtle)',
                        color: act ? 'var(--accent)' : 'var(--muted)',
                        border: act ? '1px solid var(--accent)' : '1px solid var(--border)'
                      }}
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
