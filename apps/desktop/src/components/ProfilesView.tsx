import { useEffect, useState } from 'react';
import { CloudUpload, Copy, Play, Plus, RefreshCw, Search, ShieldCheck, Square, Trash2, X } from 'lucide-react';
import { CookieBotPanel } from './CookieBotPanel';
import { ProfileDrawer } from './ProfileDrawer';
import type {
  DensityMode,
  ExtensionItem,
  IpCheckResult,
  Profile,
  ProxyView,
  RunningSessionView,
  TeamShareResult,
  TeamStatus
} from '../types';
import { profileBadgeText } from '../utils/cookieHelper';

interface Props {
  groups: string[];
  profiles: Profile[];
  teamResourceCreators: ReadonlyMap<string, string>;
  proxies: ProxyView[];
  extensions: ExtensionItem[];
  runningSessions: RunningSessionView[];
  density: DensityMode;
  kernelVersion: string;
  useSystemFontFallback: boolean;
  activeGroup: string;
  soundAlert: boolean;
  onSelectGroup: (group: string) => void;
  onCreateGroup: (name: string) => Promise<void>;
  onDeleteGroup: (name: string) => Promise<void>;
  onOpenNewProfile: () => void;
  onOpenHygiene?: () => void;
  onUpdateProfile: (id: string, updates: Partial<Profile>) => Promise<void>;
  onDeleteProfile: (id: string) => Promise<void>;
  onDeleteProfiles: (ids: string[]) => void;
  onCloneProfile: (id: string) => Promise<void>;
  onLaunchProfile: (id: string, mode?: string, restartIfRunning?: boolean) => Promise<void>;
  onCloseProfile: (id: string) => Promise<void>;
  onTestProxy?: (id: string) => Promise<IpCheckResult | null>;
  teamStatus?: TeamStatus | null;
  onRefreshTeam?: () => Promise<void> | void;
  onRefresh?: () => Promise<void>;
  onSyncAll?: () => Promise<unknown>;
  onShareProfiles?: (profileIds: string[], group?: string) => Promise<TeamShareResult | null>;
  onPushProfileSnapshot?: (profileId: string) => Promise<string | null>;
  onTakeoverChange?: (session: RunningSessionView, needsHuman: boolean) => void;
}

export function ProfilesView({
  groups,
  profiles,
  teamResourceCreators,
  proxies,
  extensions,
  runningSessions,
  density,
  kernelVersion,
  useSystemFontFallback,
  activeGroup,
  soundAlert,
  onSelectGroup,
  onCreateGroup,
  onDeleteGroup,
  onOpenNewProfile,
  onOpenHygiene,
  onUpdateProfile,
  onDeleteProfile,
  onDeleteProfiles,
  onCloneProfile,
  onLaunchProfile,
  onCloseProfile,
  onTestProxy,
  teamStatus,
  onRefreshTeam,
  onRefresh,
  onSyncAll,
  onShareProfiles,
  onPushProfileSnapshot,
  onTakeoverChange
}: Props) {
  const [subTab, setSubTab] = useState<'list' | 'cookiebot'>('list');
  const [selectedId, setSelectedId] = useState<string | null>(profiles[0]?.id ?? null);
  const [checkedIds, setCheckedIds] = useState<Set<string>>(() => new Set());
  const [addingGroup, setAddingGroup] = useState(false);
  const [newGroupName, setNewGroupName] = useState('');
  const [search, setSearch] = useState('');
  const [onlyRunning, setOnlyRunning] = useState(false);
  const [cloningId, setCloningId] = useState<string | null>(null);
  const [syncingAll, setSyncingAll] = useState(false);
  const [sharingProfileId, setSharingProfileId] = useState<string | null>(null);
  const [batchShareGroup, setBatchShareGroup] = useState('');

  useEffect(() => {
    setCheckedIds((current) => {
      if (!current.size) return current;
      const next = new Set(profiles.filter((profile) => current.has(profile.id)).map((profile) => profile.id));
      return next.size === current.size ? current : next;
    });
  }, [profiles]);

  const sessionsByProfile = new Map(runningSessions.map((session) => [session.profileId, session]));
  const proxiesById = new Map(proxies.map((proxy) => [proxy.id, proxy]));
  const teamLocksByProfile = new Map((teamStatus?.locks ?? []).map((lock) => [lock.profileId, lock]));
  const teamProfilesById = new Map((teamStatus?.profiles ?? []).map((meta) => [meta.profileId, meta]));
  const teamConnected = Boolean(teamStatus?.enabled && teamStatus.loggedIn);
  const teamManager = Boolean(teamConnected && (teamStatus?.role === 'owner' || teamStatus?.role === 'admin'));
  const teamViewer = Boolean(teamStatus?.enabled && teamStatus.role === 'viewer');
  const lockBlocker = (profileId: string) => {
    const lock = teamLocksByProfile.get(profileId);
    if (lock && teamStatus?.username && lock.holderUsername !== teamStatus.username) {
      return `已被 ${lock.holderUsername} 占用（设备 ${lock.deviceName}）`;
    }
    if (teamViewer) return '当前团队角色为 viewer，禁止启动环境';
    return '';
  };
  const query = search.trim().toLowerCase();
  const hasFilters = Boolean(query) || onlyRunning;
  const filtered = profiles.filter((profile) => {
    if (activeGroup !== 'ALL' && profile.group !== activeGroup) return false;
    if (onlyRunning && !sessionsByProfile.has(profile.id)) return false;
    if (!query) return true;
    const proxy = profile.proxyId ? proxiesById.get(profile.proxyId) : undefined;
    return [
      profile.name,
      profile.platform,
      profile.accountUsername,
      profile.note,
      ...profile.tags,
      proxy?.label ?? '直连',
      proxy?.host ?? '',
      proxy ? `${proxy.host}:${proxy.port}` : ''
    ].some((value) => value.toLowerCase().includes(query));
  });
  const selectedProfile = selectedId ? profiles.find((p) => p.id === selectedId) || null : null;
  const selectedForDelete = profiles.filter((profile) => checkedIds.has(profile.id));
  const visibleCheckedCount = filtered.filter((profile) => checkedIds.has(profile.id)).length;
  const allVisibleChecked = filtered.length > 0 && visibleCheckedCount === filtered.length;

  const setProfilesChecked = (ids: string[], checked: boolean) => {
    setCheckedIds((current) => {
      const next = new Set(current);
      for (const id of ids) {
        if (checked) next.add(id);
        else next.delete(id);
      }
      return next;
    });
  };

  const profileCheckbox = (profile: Profile) => (
    <label className="inline-flex shrink-0 items-center p-1 cursor-pointer" onClick={(event) => event.stopPropagation()}>
      <input
        type="checkbox"
        aria-label={`选择环境 ${profile.name}`}
        checked={checkedIds.has(profile.id)}
        onChange={(event) => setProfilesChecked([profile.id], event.currentTarget.checked)}
        className="size-3.5 cursor-pointer"
        style={{ accentColor: 'var(--accent)' }}
      />
    </label>
  );

  const cloneProfile = async (id: string) => {
    setCloningId(id);
    try {
      await onCloneProfile(id);
    } finally {
      setCloningId(null);
    }
  };

  const cloneButton = (profile: Profile) => (
    <button
      type="button"
      onClick={() => cloneProfile(profile.id)}
      disabled={cloningId !== null}
      aria-label={`克隆环境 ${profile.name}`}
      title="复制环境配置并生成新种子"
      className="xiya-btn inline-flex items-center gap-1 px-2 py-1 text-xs border border-[var(--border)] bg-[var(--bg-subtle)] text-[var(--muted)] cursor-pointer disabled:opacity-40 disabled:cursor-default"
    >
      <Copy className="w-3 h-3" aria-hidden="true" />
      {cloningId === profile.id ? '克隆中…' : '克隆'}
    </button>
  );

  const shareBadge = (profileId: string) => {
    if (!teamConnected) return null;
    const meta = teamProfilesById.get(profileId);
    const hasTemplate = teamResourceCreators.has(profileId);
    if (!meta && !hasTemplate) return null;
    if (meta && meta.snapshotRevision > 0) {
      return (
        <span
          className="px-1.5 py-0.5 rounded text-[11px] font-medium shrink-0"
          style={{ background: 'rgba(16, 185, 129, 0.14)', color: 'var(--success)' }}
          title={`快照 v${meta.snapshotRevision} · 配置 v${meta.revision}`}
        >
          团队共享 · 快照 v{meta.snapshotRevision}
        </span>
      );
    }
    return (
      <span
        className="px-1.5 py-0.5 rounded text-[11px] font-medium shrink-0"
        style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
        title="已共享配置到团队，关闭一次浏览器后将自动上传快照"
      >
        团队共享 · 仅配置
      </span>
    );
  };

  const runSyncAll = async () => {
    if (!onSyncAll || syncingAll) return;
    setSyncingAll(true);
    try {
      await onSyncAll();
    } finally {
      setSyncingAll(false);
    }
  };

  const runShareProfiles = async (ids: string[], group?: string) => {
    if (!onShareProfiles || sharingProfileId !== null || ids.length === 0) return;
    setSharingProfileId(ids.length === 1 ? ids[0] : '__batch__');
    try {
      await onShareProfiles(ids, group);
    } finally {
      setSharingProfileId(null);
    }
  };

  const submitGroup = async () => {
    const trimmed = newGroupName.trim();
    if (trimmed) {
      await onCreateGroup(trimmed);
      onSelectGroup(trimmed);
    }
    setAddingGroup(false);
    setNewGroupName('');
  };

  return (
    <div className="space-y-3">
      {/* Top Secondary Switcher: 环境列表 | Cookie Bot */}
      <div className="flex flex-wrap items-center justify-between gap-2 pb-2.5 border-b border-[var(--border)]">
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={() => setSubTab('list')}
            className="xiya-btn px-3 py-1.5 text-xs font-medium cursor-pointer transition"
            style={{
              background: subTab === 'list' ? 'var(--accent-soft)' : 'transparent',
              color: subTab === 'list' ? 'var(--accent)' : 'var(--muted)',
              border: subTab === 'list' ? '1px solid var(--accent)' : '1px solid var(--border)'
            }}
          >
            环境列表
          </button>
          <button
            type="button"
            onClick={() => setSubTab('cookiebot')}
            className="xiya-btn inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium cursor-pointer transition"
            style={{
              background: subTab === 'cookiebot' ? 'var(--accent-soft)' : 'transparent',
              color: subTab === 'cookiebot' ? 'var(--accent)' : 'var(--muted)',
              border: subTab === 'cookiebot' ? '1px solid var(--accent)' : '1px solid var(--border)'
            }}
          >
            <span>Cookie Bot</span>
          </button>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {teamConnected && onSyncAll ? (
            <button
              type="button"
              disabled={syncingAll}
              onClick={() => void runSyncAll()}
              className="xiya-btn inline-flex items-center gap-1.5 px-3 py-1.5 text-xs border border-[var(--border)] bg-[var(--bg-subtle)] cursor-pointer disabled:opacity-50"
              title="一键同步团队环境、Cookie/历史快照、代理与扩展"
            >
              <RefreshCw className={`w-3.5 h-3.5 ${syncingAll ? 'animate-spin' : ''}`} />
              {syncingAll ? '同步团队中…' : '同步团队资源'}
            </button>
          ) : teamStatus?.enabled ? (
            <button
              type="button"
              onClick={() => void onRefreshTeam?.()}
              className="xiya-btn inline-flex items-center gap-1.5 px-3 py-1.5 text-xs cursor-pointer"
              title="刷新团队状态（独占锁 / 角色 / 成员）"
            >
              <RefreshCw className="w-3.5 h-3.5" />
              刷新团队状态
            </button>
          ) : null}
          {onOpenHygiene && (
            <button
              type="button"
              data-testid="open-hygiene-btn"
              onClick={onOpenHygiene}
              className="xiya-btn inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium border border-[var(--border)] bg-[var(--bg-subtle)] cursor-pointer"
              title="检查内核、重复指纹种子、残留锁与磁盘缓存，并安全清洗"
            >
              <ShieldCheck className="w-3.5 h-3.5 text-[var(--accent)]" aria-hidden="true" />
              环境清洗与自检
            </button>
          )}
          <button
            type="button"
            onClick={onOpenNewProfile}
            className="xiya-btn inline-flex items-center gap-1.5 px-3.5 py-1.5 text-xs font-medium bg-[var(--accent)] text-[var(--accent-fg)] cursor-pointer"
          >
            <Plus className="w-3.5 h-3.5" />
            新建环境
          </button>
        </div>
      </div>

      {subTab === 'cookiebot' ? (
        <CookieBotPanel profiles={profiles} soundAlert={soundAlert} />
      ) : (
        <div className="space-y-3">
          <div className="flex flex-wrap items-center gap-2 text-xs">
            <label className="relative grow min-w-[200px] max-w-md">
              <Search className="absolute left-2.5 top-1/2 -translate-y-1/2 w-3.5 h-3.5 text-[var(--muted)] pointer-events-none" aria-hidden="true" />
              <input
                type="search"
                value={search}
                onChange={(event) => setSearch(event.target.value)}
                aria-label="搜索环境"
                placeholder="搜索名称、平台、账号、备注、标签或代理"
                className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] py-2 pl-8 pr-2.5 focus:border-[var(--accent)]"
              />
            </label>
            <select
              aria-label="环境状态"
              value={onlyRunning ? 'running' : 'all'}
              onChange={(event) => setOnlyRunning(event.target.value === 'running')}
              className="rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-2 cursor-pointer"
            >
              <option value="all" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>全部状态</option>
              <option value="running" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>运行中</option>
            </select>
          </div>
          {/* Dynamic Environment Groups Bar */}
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1.5">
              <button
                type="button"
                onClick={() => onSelectGroup('ALL')}
                className="px-2.5 py-1 rounded-full text-xs font-medium cursor-pointer transition"
                style={{
                  background: activeGroup === 'ALL' ? 'var(--accent-soft)' : 'var(--bg-subtle)',
                  color: activeGroup === 'ALL' ? 'var(--accent)' : 'var(--muted)',
                  border: activeGroup === 'ALL' ? '1px solid var(--accent)' : '1px solid var(--border)'
                }}
              >
                全部 ({profiles.length})
              </button>
              {groups.map((g) => {
                const act = activeGroup === g;
                const count = profiles.filter((p) => p.group === g).length;
                return (
                  <div
                    key={g}
                    className="inline-flex items-center rounded-full text-xs font-medium transition"
                    style={{
                      background: act ? 'var(--accent-soft)' : 'var(--bg-subtle)',
                      color: act ? 'var(--accent)' : 'var(--muted)',
                      border: act ? '1px solid var(--accent)' : '1px solid var(--border)'
                    }}
                  >
                    <button
                      type="button"
                      onClick={() => onSelectGroup(g)}
                      className="pl-2.5 pr-1 py-1 cursor-pointer"
                    >
                      {g} ({count})
                    </button>
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        onDeleteGroup(g);
                      }}
                      title="删除分组"
                      aria-label={`删除分组 ${g}`}
                      className="pr-2 pl-0.5 py-1 opacity-70 hover:opacity-100 cursor-pointer"
                    >
                      <X className="w-3 h-3" />
                    </button>
                  </div>
                );
              })}

              {addingGroup ? (
                <div className="inline-flex items-center gap-1">
                  <input
                    autoFocus
                    type="text"
                    value={newGroupName}
                    onChange={(e) => setNewGroupName(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') submitGroup();
                      if (e.key === 'Escape') {
                        setAddingGroup(false);
                        setNewGroupName('');
                      }
                    }}
                    placeholder="按地区/用途/频道命名..."
                    className="px-2.5 py-1 rounded-full text-xs border border-[var(--accent)] bg-[var(--bg-subtle)] outline-none w-36"
                  />
                  <button
                    type="button"
                    onClick={submitGroup}
                    className="px-2.5 py-1 rounded-full text-xs font-medium bg-[var(--accent)] text-[var(--accent-fg)] cursor-pointer"
                  >
                    创建
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setAddingGroup(false);
                      setNewGroupName('');
                    }}
                    className="px-2.5 py-1 rounded-full text-xs bg-[var(--bg-subtle)] border border-[var(--border)] text-[var(--muted)] cursor-pointer"
                  >
                    取消
                  </button>
                </div>
              ) : (
                <button
                  type="button"
                  onClick={() => setAddingGroup(true)}
                  className="px-2.5 py-1 rounded-full text-xs font-medium cursor-pointer"
                  style={{ border: '1px dashed var(--accent)', color: 'var(--accent)' }}
                >
                  + 新建分组
                </button>
              )}
            </div>

            <span className="text-xs font-mono text-[var(--muted)]" role="status">
              {filtered.length} 个环境
            </span>
          </div>

          {profiles.length > 0 && (
            <div
              role="group"
              aria-label="环境批量操作"
              className="xiya-subtle px-3 py-2 flex flex-wrap items-center justify-between gap-2 text-xs"
            >
              <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
                <label className="inline-flex items-center gap-2 has-[:enabled]:cursor-pointer">
                  <input
                    type="checkbox"
                    checked={allVisibleChecked}
                    disabled={filtered.length === 0}
                    ref={(input) => {
                      if (input) input.indeterminate = visibleCheckedCount > 0 && !allVisibleChecked;
                    }}
                    onChange={(event) => setProfilesChecked(filtered.map((profile) => profile.id), event.currentTarget.checked)}
                    className="size-3.5"
                    style={{ accentColor: 'var(--accent)' }}
                  />
                  全选当前结果
                </label>
                <span role="status" className="text-[var(--muted)]">
                  已选 {selectedForDelete.length} 个环境
                  {visibleCheckedCount !== selectedForDelete.length && ` · 当前可见 ${visibleCheckedCount} 个`}
                </span>
              </div>
              <div className="flex flex-wrap items-center gap-1.5">
                {teamManager && onShareProfiles && (
                  <>
                    <select
                      aria-label="共享目标分组"
                      value={batchShareGroup}
                      onChange={(e) => setBatchShareGroup(e.currentTarget.value)}
                      className="rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] px-2 py-1 text-xs cursor-pointer"
                      title="可选指定共享分组；留空则使用环境原分组"
                    >
                      <option value="">按原分组共享</option>
                      {groups.filter((g) => g && g !== '*').map((g) => (
                        <option key={g} value={g}>{g}</option>
                      ))}
                    </select>
                    <button
                      type="button"
                      disabled={selectedForDelete.length === 0 || sharingProfileId !== null}
                      onClick={() => void runShareProfiles(selectedForDelete.map((profile) => profile.id), batchShareGroup || undefined)}
                      className="xiya-btn inline-flex items-center gap-1.5 px-2.5 py-1 border border-[var(--accent)] text-[var(--accent)] bg-[var(--accent-soft)] cursor-pointer disabled:opacity-40 disabled:cursor-default"
                      title="一键共享选中环境及其 Cookie、历史、凭据、代理与扩展到团队"
                    >
                      <CloudUpload className="w-3.5 h-3.5" aria-hidden="true" />
                      {sharingProfileId === '__batch__' ? '共享中…' : '共享到团队'}
                    </button>
                  </>
                )}
                <button
                  type="button"
                  disabled={selectedForDelete.length === 0}
                  onClick={() => setCheckedIds(new Set())}
                  className="xiya-btn px-2.5 py-1 border border-[var(--border)] cursor-pointer disabled:opacity-40 disabled:cursor-default"
                >
                  清除选择
                </button>
                <button
                  type="button"
                  disabled={selectedForDelete.length === 0}
                  onClick={() => onDeleteProfiles(selectedForDelete.map((profile) => profile.id))}
                  className="xiya-btn inline-flex items-center gap-1.5 px-2.5 py-1 border border-[var(--border)] text-[var(--danger)] cursor-pointer disabled:opacity-40 disabled:cursor-default"
                >
                  <Trash2 className="w-3.5 h-3.5" aria-hidden="true" />
                  批量删除
                </button>
              </div>
            </div>
          )}

          <div className="flex flex-col lg:flex-row items-start gap-3">
            {filtered.length === 0 ? (
              <div className="xiya-card flex-1 w-full min-w-0 p-10 text-center space-y-3">
                <div className="text-sm font-medium">
                  {hasFilters ? '没有符合条件的环境' : '当前分组下还没有环境'}
                </div>
                {hasFilters ? (
                  <button
                    type="button"
                    onClick={() => {
                      setSearch('');
                      setOnlyRunning(false);
                    }}
                    className="xiya-btn px-4 py-2 text-xs font-medium border border-[var(--border)] bg-[var(--bg-subtle)] cursor-pointer"
                  >
                    清除筛选
                  </button>
                ) : (
                  <button
                    type="button"
                    onClick={onOpenNewProfile}
                    className="xiya-btn px-4 py-2 text-xs font-medium bg-[var(--accent)] text-[var(--accent-fg)] cursor-pointer"
                  >
                    新建环境
                  </button>
                )}
              </div>
            ) : density === 'table' ? (
              <div className="xiya-card flex-1 w-full min-w-0 overflow-hidden">
                <div className="overflow-x-auto">
                  <table className="w-full text-left border-collapse text-xs">
                    <thead>
                      <tr className="border-b border-[var(--border)] text-[var(--muted)]">
                        <th scope="col" className="w-8 pl-2"><span className="sr-only">选择</span></th>
                        <th className="py-2.5 px-3 font-medium">账号环境</th>
                        <th className="py-2.5 px-3 font-medium">代理</th>
                        {!selectedProfile && <th className="py-2.5 px-3 font-medium">种子 / 系统</th>}
                        <th className="py-2.5 px-3 font-medium">状态</th>
                        <th className="py-2.5 px-3 font-medium text-right">操作</th>
                      </tr>
                    </thead>
                    <tbody>
                      {filtered.map((p, idx) => {
                        const sess = sessionsByProfile.get(p.id);
                        const px = p.proxyId ? proxiesById.get(p.proxyId) : undefined;
                        const isSel = selectedProfile?.id === p.id;
                        const teamBlock = lockBlocker(p.id);
                        const creator = teamResourceCreators.get(p.id);
                        return (
                          <tr
                            key={p.id}
                            onClick={() => setSelectedId(p.id)}
                            className="cursor-pointer transition"
                            style={{
                              borderBottom: idx === filtered.length - 1 ? 'none' : '1px solid var(--border)',
                              background: isSel ? 'var(--accent-soft)' : 'transparent'
                            }}
                          >
                            <td className="pl-2">{profileCheckbox(p)}</td>
                            <td className="py-2.5 px-3 whitespace-nowrap">
                              <div className="flex items-center gap-2">
                                <span
                                  className="px-1.5 py-0.5 rounded text-xs font-semibold text-white"
                                  style={{ background: p.windowColor }}
                                >
                                  {profileBadgeText(p.platform, p.name, 6)}
                                </span>
                                <span className="font-medium">{p.name}</span>
                                {shareBadge(p.id)}
                                {teamBlock && (
                                  <span
                                    className="text-xs truncate max-w-[220px]"
                                    style={{ color: 'var(--warning, #c27c0e)' }}
                                    title={teamBlock}
                                  >
                                    · {teamBlock}
                                  </span>
                                )}
                                {p.accountUsername && (
                                  <span className="font-mono text-[var(--muted)] truncate max-w-[140px]">
                                    · {p.accountUsername}
                                  </span>
                                )}
                              </div>
                              {creator && <div className="text-[var(--muted)]">团队创建者 @{creator}</div>}
                            </td>
                            <td className="py-2.5 px-3 whitespace-nowrap font-mono text-[var(--muted)]">
                              {px ? px.label : '直连'}
                            </td>
                            {!selectedProfile && (
                              <td className="py-2.5 px-3 whitespace-nowrap text-[var(--muted)]">
                                <span className="font-mono">#{p.seed}</span> · {p.os}
                              </td>
                            )}
                            <td className="py-2.5 px-3 whitespace-nowrap">
                              {sess ? (
                                <span style={{ color: 'var(--success)' }}>
                                  ● 运行中{sess.cdpPort ? ` :${sess.cdpPort}` : ''}
                                </span>
                              ) : (
                                <span className="text-[var(--muted)]">○ 已停止</span>
                              )}
                            </td>
                            <td
                              className="py-2.5 px-3 whitespace-nowrap text-right"
                              onClick={(e) => e.stopPropagation()}
                            >
                              <div className="inline-flex items-center gap-1.5">
                                {sess ? (
                                  <button
                                    type="button"
                                    onClick={() => onCloseProfile(p.id)}
                                    className="xiya-btn inline-flex items-center gap-1 px-2.5 py-1 bg-[var(--bg-chip)] border border-[var(--border)] cursor-pointer"
                                  >
                                    <Square className="w-3 h-3" />
                                    关闭
                                  </button>
                                ) : (
                                  <button
                                    type="button"
                                    disabled={Boolean(teamBlock)}
                                    onClick={() => onLaunchProfile(p.id)}
                                    className="xiya-btn inline-flex items-center gap-1 px-2.5 py-1 font-medium bg-[var(--accent)] text-[var(--accent-fg)] cursor-pointer disabled:opacity-40 disabled:cursor-default"
                                    title={teamBlock || '启动环境'}
                                  >
                                    <Play className="w-3 h-3" />
                                    启动
                                  </button>
                                )}
                                <button
                                  type="button"
                                  disabled={Boolean(teamBlock) || Boolean(sess?.needsHuman)}
                                  className="xiya-btn px-2 py-1 border border-[var(--border)] text-xs disabled:opacity-40"
                                  onClick={() => void onLaunchProfile(p.id, sess?.mode === 'agent' ? 'manual' : 'agent', Boolean(sess))}
                                >
                                  {sess?.mode === 'agent' ? '重启为人工' : sess ? '重启为自动化' : '自动化启动'}
                                </button>
                                {teamManager && onShareProfiles && (
                                  <button
                                    type="button"
                                    disabled={sharingProfileId !== null}
                                    onClick={() => void runShareProfiles([p.id])}
                                    title="一键共享并同步配置、Cookie、历史、凭据、代理与扩展到团队"
                                    className="xiya-btn inline-flex items-center gap-1 px-2 py-1 text-xs border border-[var(--border)] bg-[var(--bg-subtle)] cursor-pointer disabled:opacity-40"
                                    style={{ color: 'var(--accent)' }}
                                  >
                                    <CloudUpload className="w-3 h-3" aria-hidden="true" />
                                    {sharingProfileId === p.id ? '同步中…' : '同步到团队'}
                                  </button>
                                )}
                                {cloneButton(p)}
                                <button
                                  type="button"
                                  onClick={() => setSelectedId(p.id)}
                                  className="xiya-btn px-2 py-1 border text-xs cursor-pointer"
                                  style={{
                                    background: 'var(--bg-subtle)',
                                    color: isSel ? 'var(--accent)' : 'var(--muted)',
                                    borderColor: isSel ? 'var(--accent)' : 'var(--border)'
                                  }}
                                >
                                  详情
                                </button>
                              </div>
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              </div>
            ) : (
              <div
                className={`flex-1 w-full min-w-0 grid grid-cols-1 ${
                  selectedProfile ? '' : 'sm:grid-cols-2'
                } gap-2.5`}
              >
                {filtered.map((p) => {
                  const sess = sessionsByProfile.get(p.id);
                  const px = p.proxyId ? proxiesById.get(p.proxyId) : undefined;
                  const isSel = selectedProfile?.id === p.id;
                  const teamBlock = lockBlocker(p.id);
                  const creator = teamResourceCreators.get(p.id);
                  return (
                    <div
                      key={p.id}
                      onClick={() => setSelectedId(p.id)}
                      className="xiya-card p-3.5 space-y-2.5 cursor-pointer"
                      style={{ borderColor: isSel ? 'var(--accent)' : undefined }}
                    >
                      <div className="flex items-start justify-between gap-2">
                        <div className="flex items-center gap-2 min-w-0">
                          {profileCheckbox(p)}
                          <span
                            className="px-1.5 py-0.5 rounded text-xs font-semibold text-white shrink-0"
                            style={{ background: p.windowColor }}
                          >
                            {profileBadgeText(p.platform, p.name, 6)}
                          </span>
                          <span className="text-xs font-semibold truncate">{p.name}</span>
                          {shareBadge(p.id)}
                          {teamBlock && (
                            <span
                              className="text-xs shrink-0"
                              style={{ color: 'var(--warning, #c27c0e)' }}
                              title={teamBlock}
                            >
                              {teamBlock}
                            </span>
                          )}
                        </div>
                        <span className="text-xs shrink-0" style={{ color: sess ? 'var(--success)' : 'var(--muted)' }}>
                          {sess ? `● 运行中${sess.cdpPort ? ` :${sess.cdpPort}` : ''}` : '○ 已停止'}
                        </span>
                      </div>
                      <div className="text-xs font-mono text-[var(--muted)] flex flex-wrap gap-x-3 gap-y-1">
                        <span>{px ? px.label : '直连'}</span>
                        <span>#{p.seed} · {p.os}</span>
                        <span>{p.group || '未分组'}</span>
                        {creator && <span>团队创建者 @{creator}</span>}
                        {p.accountUsername && <span>账号: {p.accountUsername}</span>}
                      </div>
                      <div
                        className="flex items-center justify-between pt-2 border-t border-[var(--border)]"
                        onClick={(e) => e.stopPropagation()}
                      >
                        <div className="flex items-center gap-1.5">
                          <button
                            type="button"
                            onClick={() => setSelectedId(p.id)}
                            className="xiya-btn px-2.5 py-1 text-xs border border-[var(--border)] bg-[var(--bg-subtle)] text-[var(--muted)] cursor-pointer"
                          >
                            详情
                          </button>
                          <button
                            type="button"
                            disabled={Boolean(teamBlock) || Boolean(sess?.needsHuman)}
                            className="xiya-btn px-2 py-1 border border-[var(--border)] text-xs disabled:opacity-40"
                            onClick={() => void onLaunchProfile(p.id, sess?.mode === 'agent' ? 'manual' : 'agent', Boolean(sess))}
                          >
                            {sess?.mode === 'agent' ? '重启为人工' : sess ? '重启为自动化' : '自动化启动'}
                          </button>
                          {teamManager && onShareProfiles && (
                            <button
                              type="button"
                              disabled={sharingProfileId !== null}
                              onClick={() => void runShareProfiles([p.id])}
                              title="一键共享并同步配置、Cookie、历史、凭据、代理与扩展到团队"
                              className="xiya-btn inline-flex items-center gap-1 px-2 py-1 text-xs border border-[var(--border)] bg-[var(--bg-subtle)] cursor-pointer disabled:opacity-40"
                              style={{ color: 'var(--accent)' }}
                            >
                              <CloudUpload className="w-3 h-3" aria-hidden="true" />
                              {sharingProfileId === p.id ? '同步中…' : '同步到团队'}
                            </button>
                          )}
                          {cloneButton(p)}
                        </div>
                        {sess ? (
                          <button
                            type="button"
                            onClick={() => onCloseProfile(p.id)}
                            className="xiya-btn px-3 py-1 text-xs bg-[var(--bg-chip)] border border-[var(--border)] cursor-pointer"
                          >
                            关闭环境
                          </button>
                        ) : (
                          <button
                            type="button"
                            disabled={Boolean(teamBlock)}
                            onClick={() => onLaunchProfile(p.id)}
                            className="xiya-btn px-3 py-1 text-xs font-medium bg-[var(--accent)] text-[var(--accent-fg)] cursor-pointer disabled:opacity-40 disabled:cursor-default"
                            title={teamBlock || '启动环境'}
                          >
                            启动窗口
                          </button>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            )}

            {selectedProfile && (
              <ProfileDrawer
                key={selectedProfile.id}
                profile={selectedProfile}
                groups={groups}
                proxies={proxies}
                extensions={extensions}
                kernelVersion={kernelVersion}
                useSystemFontFallback={useSystemFontFallback}
                session={sessionsByProfile.get(selectedProfile.id)}
                onCloseDrawer={() => setSelectedId(null)}
                onUpdateProfile={onUpdateProfile}
                onDeleteProfile={onDeleteProfile}
                onLaunch={onLaunchProfile}
                onCloseSession={onCloseProfile}
                onTestProxy={onTestProxy}
                teamStatus={teamStatus}
                onRefresh={onRefresh}
                onShareProfiles={onShareProfiles}
                onPushProfileSnapshot={onPushProfileSnapshot}
                onTakeoverChange={onTakeoverChange}
              />
            )}
          </div>
        </div>
      )}
    </div>
  );
}
