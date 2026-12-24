import { useEffect, useState } from 'react';
import {
  AlertTriangle,
  CloudUpload,
  Copy,
  Lock,
  Play,
  Plus,
  RefreshCw,
  Search,
  ShieldCheck,
  Square,
  Trash2,
  X
} from 'lucide-react';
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
import {
  allowedShareGroups,
  canUploadOwnStatus,
  hasAllowedGroups,
  isTeamAdmin,
  ownsTeamProfile,
  teamShareBlockedReason
} from '../utils/teamPermissions';

type QuickFilter = 'all' | 'running' | 'human' | 'shared';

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
  const [quickFilter, setQuickFilter] = useState<QuickFilter>('all');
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
  const teamAdmin = isTeamAdmin(teamStatus);
  const canUploadOwn = canUploadOwnStatus(teamStatus);
  const teamHasAllowedGroups = hasAllowedGroups(teamStatus);
  const teamViewer = Boolean(teamStatus?.enabled && teamStatus.role === 'viewer');
  const teamOperator = canUploadOwn && !teamAdmin;
  const shareableGroups = allowedShareGroups(teamStatus, groups);
  const shareBlockedReason = teamShareBlockedReason(teamStatus);

  const ownsProfile = (profileId: string): boolean => {
    if (!canUploadOwn) return false;
    if (teamAdmin) return true;
    const meta = teamProfilesById.get(profileId);
    const templateCreator = teamResourceCreators.get(profileId);
    // 已共享环境（含配置模板）严格按 createdBy === userId 判断；仅完全未共享的本地环境视为本人可共享。
    if (meta) {
      if (!ownsTeamProfile(teamStatus, meta)) return false;
      if (templateCreator && templateCreator !== teamStatus?.userId) return false;
      return true;
    }
    if (templateCreator) return Boolean(teamStatus?.userId) && templateCreator === teamStatus?.userId;
    return true;
  };

  const canShareOwnProfile = (profileId: string): boolean =>
    canUploadOwn && ownsProfile(profileId);

  const shareGroupForProfile = (profileId: string): string | undefined => {
    if (teamAdmin || !teamOperator || shareableGroups.length === 0) return undefined;
    const group = profiles.find((item) => item.id === profileId)?.group ?? '';
    if (group && shareableGroups.includes(group)) return group;
    return shareableGroups[0];
  };

  const lockBlocker = (profileId: string) => {
    const lock = teamLocksByProfile.get(profileId);
    if (lock && teamStatus?.username && lock.holderUsername !== teamStatus.username) {
      return `已被 ${lock.holderUsername} 占用（设备 ${lock.deviceName}）`;
    }
    if (teamViewer) return '当前团队角色为 viewer，禁止启动环境';
    return '';
  };

  const isTeamSharedProfile = (profileId: string) =>
    teamProfilesById.has(profileId) || teamResourceCreators.has(profileId);

  const runningCount = profiles.filter((p) => sessionsByProfile.has(p.id)).length;
  const humanCount = profiles.filter((p) => Boolean(sessionsByProfile.get(p.id)?.needsHuman)).length;
  const sharedCount = profiles.filter((p) => isTeamSharedProfile(p.id)).length;

  const query = search.trim().toLowerCase();
  const hasFilters = Boolean(query) || quickFilter !== 'all';
  const filtered = profiles.filter((profile) => {
    if (activeGroup !== 'ALL' && profile.group !== activeGroup) return false;
    const sess = sessionsByProfile.get(profile.id);
    if (quickFilter === 'running' && !sess) return false;
    if (quickFilter === 'human' && !sess?.needsHuman) return false;
    if (quickFilter === 'shared' && !isTeamSharedProfile(profile.id)) return false;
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
  const selectedShareableForTeam = canUploadOwn
    ? selectedForDelete.filter((profile) => canShareOwnProfile(profile.id))
    : [];
  const effectiveBatchShareGroup = teamAdmin
    ? batchShareGroup
    : (shareableGroups.includes(batchShareGroup) ? batchShareGroup : (shareableGroups[0] ?? ''));
  const batchShareDisabledReason =
    shareBlockedReason || (!teamHasAllowedGroups ? '当前账号未分配团队分组，请联系管理员' : '');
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
        className="size-3.5 cursor-pointer rounded"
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
      className="xiya-btn xiya-btn-ghost inline-flex items-center gap-1 px-2 py-1 text-xs cursor-pointer disabled:opacity-40 disabled:cursor-default"
    >
      <Copy className="w-3 h-3" aria-hidden="true" />
      {cloningId === profile.id ? '克隆中…' : '克隆'}
    </button>
  );

  const shareBadge = (profileId: string) => {
    if (!teamConnected) return null;
    const hasTemplate = teamResourceCreators.has(profileId);
    const meta = teamProfilesById.get(profileId);
    if (hasTemplate && meta && meta.snapshotRevision > 0) {
      return (
        <span
          className="xiya-badge tabular-nums shrink-0"
          style={{ background: 'var(--success-soft)', color: 'var(--success)' }}
          title={`配置模板独立同步；状态快照仍有效 · 快照 v${meta.snapshotRevision} · 配置 v${meta.revision}`}
        >
          团队共享 · 快照 v{meta.snapshotRevision}
        </span>
      );
    }
    if (hasTemplate) {
      return (
        <span
          className="xiya-badge shrink-0"
          style={{ background: 'var(--accent-soft)', color: 'var(--accent)', borderColor: 'var(--accent-border)' }}
          title="仅同步环境配置模板；各设备使用独立浏览器会话，不传输 Cookie、浏览历史或状态快照。"
        >
          配置模板 · 不同步会话
        </span>
      );
    }
    if (!meta) {
      if (!canUploadOwn) return null;
      return (
        <span className="inline-flex items-center gap-1 shrink-0">
          <span
            className="xiya-badge shrink-0"
            style={{ background: 'var(--bg-chip)', color: 'var(--muted)', borderColor: 'var(--border)' }}
            title="尚未共享到团队，授权成员暂不可见"
          >
            仅本机
          </span>
          {onShareProfiles && canShareOwnProfile(profileId) && (
            <button
              type="button"
              disabled={sharingProfileId !== null || Boolean(shareBlockedReason) || !teamHasAllowedGroups}
              onClick={(e) => {
                e.stopPropagation();
                void runShareProfiles([profileId], shareGroupForProfile(profileId));
              }}
              title={shareBlockedReason || '一键共享此环境到团队（含绑定代理、Cookie 与指纹）'}
              className="xiya-badge cursor-pointer transition hover:opacity-80 disabled:opacity-40 disabled:cursor-default"
              style={{
                background: 'var(--accent-soft)',
                color: 'var(--accent)',
                borderColor: 'var(--accent-border)'
              }}
            >
              {sharingProfileId === profileId ? '共享中…' : teamOperator ? '共享到团队' : '共享'}
            </button>
          )}
        </span>
      );
    }
    if (meta && meta.snapshotRevision > 0) {
      return (
        <span
          className="xiya-badge tabular-nums shrink-0"
          style={{ background: 'var(--success-soft)', color: 'var(--success)' }}
          title={`快照 v${meta.snapshotRevision} · 配置 v${meta.revision}`}
        >
          团队共享 · v{meta.snapshotRevision}
        </span>
      );
    }
    return (
      <span
        className="xiya-badge shrink-0"
        style={{ background: 'var(--accent-soft)', color: 'var(--accent)', borderColor: 'var(--accent-border)' }}
        title="当前暂无会话快照；已共享配置，关闭一次浏览器后将自动上传快照"
      >
        团队共享 · 仅配置
      </span>
    );
  };

  const proxyStatusDotColor = (px?: ProxyView) => {
    if (!px?.lastCheck) return 'var(--muted)';
    return px.lastCheck.ok ? 'var(--success)' : 'var(--danger)';
  };

  const renderStatusPill = (sess?: RunningSessionView) => {
    if (!sess) {
      return (
        <span className="xiya-badge text-[var(--muted)] bg-[var(--bg-chip)]">
          <span className="xiya-status-dot" style={{ background: 'var(--muted)' }} />
          已停止
        </span>
      );
    }
    return (
      <div className="inline-flex flex-wrap items-center gap-1.5">
        <span
          className="xiya-badge tabular-nums"
          style={{ background: 'var(--success-soft)', color: 'var(--success)' }}
        >
          <span className="xiya-status-dot xiya-status-dot-live" style={{ background: 'var(--success)' }} />
          运行中{sess.cdpPort ? ` :${sess.cdpPort}` : ''}
        </span>
        {sess.needsHuman && (
          <span
            className="xiya-badge font-medium"
            style={{ background: 'var(--warning-soft)', color: 'var(--warning)' }}
            title="AI 自动化已暂停，等待人工处理验证码或风控"
          >
            <AlertTriangle className="w-3 h-3" aria-hidden="true" />
            待人工接管
          </span>
        )}
      </div>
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

  const kpiPills: { id: QuickFilter; label: string; count: number; tone?: string }[] = [
    { id: 'all', label: '全部环境', count: profiles.length },
    { id: 'running', label: '运行中', count: runningCount, tone: runningCount > 0 ? 'var(--success)' : undefined },
    { id: 'human', label: '待人工接管', count: humanCount, tone: humanCount > 0 ? 'var(--warning)' : undefined },
    { id: 'shared', label: '团队共享', count: sharedCount, tone: sharedCount > 0 ? 'var(--accent)' : undefined }
  ];

  return (
    <div className="space-y-3">
      {/* Top Secondary Switcher: 环境列表 | Cookie Bot */}
      <div className="flex flex-wrap items-center justify-between gap-2 pb-2.5 border-b border-[var(--border)]">
        <div className="xiya-segmented" role="tablist" aria-label="环境子视图">
          <button
            type="button"
            role="tab"
            aria-selected={subTab === 'list'}
            data-active={subTab === 'list'}
            onClick={() => setSubTab('list')}
            className="xiya-segmented-item cursor-pointer"
          >
            环境列表
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={subTab === 'cookiebot'}
            data-active={subTab === 'cookiebot'}
            onClick={() => setSubTab('cookiebot')}
            className="xiya-segmented-item cursor-pointer"
          >
            Cookie Bot
          </button>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {teamConnected && onSyncAll ? (
            <button
              type="button"
              disabled={syncingAll}
              onClick={() => void runSyncAll()}
              className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs cursor-pointer disabled:opacity-50"
              title="一键同步团队环境、Cookie/历史快照、代理与扩展"
            >
              <RefreshCw className={`w-3.5 h-3.5 ${syncingAll ? 'animate-spin' : ''}`} />
              {syncingAll ? '同步团队中…' : '同步团队资源'}
            </button>
          ) : teamStatus?.enabled ? (
            <button
              type="button"
              onClick={() => void onRefreshTeam?.()}
              className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs cursor-pointer"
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
              className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium cursor-pointer"
              title="检查内核、重复指纹种子、残留锁与磁盘缓存，并安全清洗"
            >
              <ShieldCheck className="w-3.5 h-3.5 text-[var(--accent)]" aria-hidden="true" />
              环境清洗与自检
            </button>
          )}
          <button
            type="button"
            onClick={onOpenNewProfile}
            className="xiya-btn xiya-btn-primary inline-flex items-center gap-1.5 px-3.5 py-1.5 text-xs font-medium cursor-pointer"
          >
            <Plus className="w-3.5 h-3.5" />
            新建环境
          </button>
        </div>
      </div>

      {teamConnected && teamOperator && shareBlockedReason && (
        <div
          role="status"
          className="xiya-subtle px-3 py-2 border text-xs"
          style={{ background: 'var(--warning-soft)', borderColor: 'rgba(245, 158, 11, 0.35)' }}
        >
          {shareBlockedReason}
        </div>
      )}

      {subTab === 'cookiebot' ? (
        <CookieBotPanel profiles={profiles} soundAlert={soundAlert} />
      ) : (
        <div className="space-y-3">
          {/* KPI Quick Filter Pills + Search */}
          <div className="flex flex-wrap items-center justify-between gap-2.5 text-xs">
            <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="快捷状态筛选">
              {kpiPills.map((kpi) => {
                const active = quickFilter === kpi.id;
                return (
                  <button
                    key={kpi.id}
                    type="button"
                    aria-pressed={active}
                    onClick={() => setQuickFilter((curr) => (curr === kpi.id && kpi.id !== 'all' ? 'all' : kpi.id))}
                    className="xiya-btn inline-flex items-center gap-2 px-3 py-1.5 text-xs font-medium border transition cursor-pointer"
                    style={{
                      background: active ? 'var(--accent-soft)' : 'var(--bg-surface)',
                      color: active ? 'var(--accent)' : 'var(--text-secondary)',
                      borderColor: active ? 'var(--accent-border)' : 'var(--border)',
                      boxShadow: active ? '0 0 0 1px var(--accent-ring)' : undefined
                    }}
                  >
                    {kpi.tone && (
                      <span
                        className={`xiya-status-dot ${kpi.id === 'running' && kpi.count > 0 ? 'xiya-status-dot-live' : ''}`}
                        style={{ background: kpi.tone }}
                      />
                    )}
                    <span>{kpi.label}</span>
                    <span
                      className="px-1.5 py-0.5 rounded-full text-[11px] font-mono tabular-nums"
                      style={{
                        background: active ? 'var(--bg-elevated)' : 'var(--bg-chip)',
                        color: active ? 'var(--accent)' : 'var(--muted)'
                      }}
                    >
                      {kpi.count}
                    </span>
                  </button>
                );
              })}
            </div>

            <div className="flex flex-wrap items-center gap-2 grow sm:grow-0 sm:min-w-[300px] md:min-w-[360px]">
              <label className="relative flex-1 min-w-[240px]">
                <Search className="absolute left-2.5 top-1/2 -translate-y-1/2 w-3.5 h-3.5 text-[var(--muted)] pointer-events-none" aria-hidden="true" />
                <input
                  type="search"
                  data-xiya-search="true"
                  value={search}
                  onChange={(event) => setSearch(event.target.value)}
                  aria-label="搜索环境"
                  placeholder="搜索名称、平台、账号、标签或代理"
                  className="xiya-input w-full pl-8 pr-8 xl:pr-16 py-1.5 text-xs"
                />
                <div className="absolute right-2 top-1/2 -translate-y-1/2 flex items-center gap-1">
                  {search ? (
                    <button
                      type="button"
                      onClick={() => setSearch('')}
                      aria-label="清空搜索"
                      className="p-0.5 rounded hover:bg-[var(--bg-hover)] text-[var(--muted)] hover:text-[var(--text)] cursor-pointer"
                    >
                      <X className="w-3.5 h-3.5" />
                    </button>
                  ) : (
                    <kbd className="xiya-kbd hidden xl:inline-flex pointer-events-none">Ctrl+K</kbd>
                  )}
                </div>
              </label>
              <select
                aria-label="环境状态"
                value={quickFilter}
                onChange={(event) => setQuickFilter(event.target.value as QuickFilter)}
                className="xiya-select px-2.5 py-1.5 text-xs cursor-pointer"
              >
                <option value="all" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>全部状态</option>
                <option value="running" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>运行中</option>
                <option value="human" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>待人工接管</option>
                <option value="shared" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>团队共享</option>
              </select>
            </div>
          </div>

          {/* Dynamic Environment Groups Bar */}
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1.5">
              <button
                type="button"
                onClick={() => onSelectGroup('ALL')}
                className="px-2.5 py-1 rounded-full text-xs font-medium cursor-pointer transition tabular-nums"
                style={{
                  background: activeGroup === 'ALL' ? 'var(--accent-soft)' : 'var(--bg-subtle)',
                  color: activeGroup === 'ALL' ? 'var(--accent)' : 'var(--muted)',
                  border: activeGroup === 'ALL' ? '1px solid var(--accent-border)' : '1px solid var(--border)'
                }}
              >
                全部分组 ({profiles.length})
              </button>
              {groups.map((g) => {
                const act = activeGroup === g;
                const count = profiles.filter((p) => p.group === g).length;
                return (
                  <div
                    key={g}
                    className="inline-flex items-center rounded-full text-xs font-medium transition tabular-nums"
                    style={{
                      background: act ? 'var(--accent-soft)' : 'var(--bg-subtle)',
                      color: act ? 'var(--accent)' : 'var(--muted)',
                      border: act ? '1px solid var(--accent-border)' : '1px solid var(--border)'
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
                    className="xiya-input px-2.5 py-1 rounded-full text-xs w-36"
                  />
                  <button
                    type="button"
                    onClick={submitGroup}
                    className="xiya-btn-primary px-2.5 py-1 rounded-full text-xs font-medium cursor-pointer"
                  >
                    创建
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setAddingGroup(false);
                      setNewGroupName('');
                    }}
                    className="xiya-btn-secondary px-2.5 py-1 rounded-full text-xs cursor-pointer"
                  >
                    取消
                  </button>
                </div>
              ) : (
                <button
                  type="button"
                  onClick={() => setAddingGroup(true)}
                  className="px-2.5 py-1 rounded-full text-xs font-medium cursor-pointer hover:bg-[var(--accent-soft)] transition"
                  style={{ border: '1px dashed var(--accent)', color: 'var(--accent)' }}
                >
                  + 新建分组
                </button>
              )}
            </div>

            <span className="text-xs font-mono tabular-nums text-[var(--muted)]" role="status">
              显示 {filtered.length} / {profiles.length} 个环境
            </span>
          </div>

          {profiles.length > 0 && (
            <div
              role="group"
              aria-label="环境批量操作"
              className="xiya-card-elevated px-3.5 py-2 flex flex-wrap items-center justify-between gap-2 text-xs"
            >
              <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
                <label className="inline-flex items-center gap-2 has-[:enabled]:cursor-pointer font-medium">
                  <input
                    type="checkbox"
                    checked={allVisibleChecked}
                    disabled={filtered.length === 0}
                    ref={(input) => {
                      if (input) input.indeterminate = visibleCheckedCount > 0 && !allVisibleChecked;
                    }}
                    onChange={(event) => setProfilesChecked(filtered.map((profile) => profile.id), event.currentTarget.checked)}
                    className="size-3.5 rounded"
                    style={{ accentColor: 'var(--accent)' }}
                  />
                  全选当前结果
                </label>
                <span role="status" className="text-[var(--muted)] tabular-nums">
                  已选 <strong className="text-[var(--text)]">{selectedForDelete.length}</strong> 个环境
                  {visibleCheckedCount !== selectedForDelete.length && ` · 当前可见 ${visibleCheckedCount} 个`}
                </span>
              </div>
              <div className="flex flex-wrap items-center gap-1.5">
                {canUploadOwn && onShareProfiles && (
                  <>
                    {teamAdmin ? (
                      <select
                        aria-label="共享目标分组"
                        value={batchShareGroup}
                        onChange={(e) => setBatchShareGroup(e.currentTarget.value)}
                        className="xiya-select px-2 py-1 text-xs cursor-pointer"
                        title="可选指定共享分组；留空则使用环境原分组"
                      >
                        <option value="">按原分组共享</option>
                        {shareableGroups.map((g) => (
                          <option key={g} value={g}>{g}</option>
                        ))}
                      </select>
                    ) : (
                      <select
                        aria-label="共享目标分组"
                        value={effectiveBatchShareGroup}
                        disabled={sharingProfileId !== null || Boolean(shareBlockedReason)}
                        onChange={(e) => setBatchShareGroup(e.currentTarget.value)}
                        className="xiya-select px-2 py-1 text-xs cursor-pointer disabled:opacity-40 disabled:cursor-default"
                        title={shareBlockedReason || '仅可上传到账号已授权的团队分组'}
                      >
                        {shareableGroups.length === 0 && (
                          <option value="">
                            {teamHasAllowedGroups ? '按原分组共享' : '未授权分组'}
                          </option>
                        )}
                        {shareableGroups.map((g) => (
                          <option key={g} value={g}>{g}</option>
                        ))}
                      </select>
                    )}
                    {teamOperator && selectedForDelete.length > selectedShareableForTeam.length && (
                      <span className="text-[11px] text-[var(--muted)]">仅共享本人创建或未共享的环境</span>
                    )}
                    <button
                      type="button"
                      disabled={
                        selectedShareableForTeam.length === 0 ||
                        sharingProfileId !== null ||
                        Boolean(batchShareDisabledReason)
                      }
                      onClick={() =>
                        void runShareProfiles(
                          selectedShareableForTeam.map((profile) => profile.id),
                          teamAdmin
                            ? (batchShareGroup || undefined)
                            : (effectiveBatchShareGroup || undefined)
                        )
                      }
                      className="xiya-btn inline-flex items-center gap-1.5 px-2.5 py-1 border border-[var(--accent-border)] text-[var(--accent)] bg-[var(--accent-soft)] cursor-pointer disabled:opacity-40 disabled:cursor-default"
                      title={
                        batchShareDisabledReason ||
                        (teamOperator
                          ? '上传本人创建或未共享的环境及其快照到授权分组'
                          : '一键共享选中环境及其 Cookie、历史、档案账号、代理与扩展到团队（不含浏览器已存密码）')
                      }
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
                  className="xiya-btn xiya-btn-ghost px-2.5 py-1 cursor-pointer disabled:opacity-40 disabled:cursor-default"
                >
                  清除选择
                </button>
                <button
                  type="button"
                  disabled={selectedForDelete.length === 0}
                  onClick={() => onDeleteProfiles(selectedForDelete.map((profile) => profile.id))}
                  className="xiya-btn xiya-btn-danger inline-flex items-center gap-1.5 px-2.5 py-1 cursor-pointer disabled:opacity-40 disabled:cursor-default"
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
                <p className="text-xs text-[var(--muted)]">
                  {hasFilters ? '尝试调整搜索词或切换状态筛选器。' : '点击下方按钮创建独立指纹与代理隔离环境。'}
                </p>
                {hasFilters ? (
                  <button
                    type="button"
                    onClick={() => {
                      setSearch('');
                      setQuickFilter('all');
                    }}
                    className="xiya-btn xiya-btn-secondary px-4 py-2 text-xs font-medium cursor-pointer"
                  >
                    清除筛选
                  </button>
                ) : (
                  <button
                    type="button"
                    onClick={onOpenNewProfile}
                    className="xiya-btn xiya-btn-primary px-4 py-2 text-xs font-medium cursor-pointer"
                  >
                    新建环境
                  </button>
                )}
              </div>
            ) : density === 'table' ? (
              <div className="xiya-card-elevated flex-1 w-full min-w-0 overflow-hidden">
                <div className="overflow-x-auto max-h-[calc(100vh-17rem)]">
                  <table className="xiya-table w-full text-left border-collapse text-xs">
                    <thead className="sticky top-0 z-10 bg-[var(--bg-elevated)]">
                      <tr className="border-b border-[var(--border)] text-[var(--muted)]">
                        <th scope="col" className="w-9 pl-2.5 py-2.5"><span className="sr-only">选择</span></th>
                        <th className="py-2.5 px-3 font-medium">账号环境</th>
                        <th className="py-2.5 px-3 font-medium">代理节点</th>
                        {!selectedProfile && <th className="py-2.5 px-3 font-medium">指纹 / 系统</th>}
                        <th className="py-2.5 px-3 font-medium">运行状态</th>
                        <th className="py-2.5 px-3 font-medium" style={{ textAlign: 'right' }}>操作</th>
                      </tr>
                    </thead>
                    <tbody>
                      {filtered.map((p) => {
                        const sess = sessionsByProfile.get(p.id);
                        const px = p.proxyId ? proxiesById.get(p.proxyId) : undefined;
                        const isSel = selectedProfile?.id === p.id;
                        const teamBlock = lockBlocker(p.id);
                        const creator = teamResourceCreators.get(p.id);
                        const meta = teamProfilesById.get(p.id);
                        const subMeta = [
                          p.platform ? p.platform : null,
                          p.accountUsername ? `@${p.accountUsername}` : null,
                          p.tags.length > 0 ? p.tags.slice(0, 2).map((t) => `#${t}`).join(' ') : null,
                          creator ? `团队 @${creator}` : null
                        ].filter(Boolean);
                        return (
                          <tr
                            key={p.id}
                            data-selected={isSel}
                            onClick={() => setSelectedId(p.id)}
                            className="cursor-pointer transition"
                          >
                            <td className="pl-2.5 align-middle">{profileCheckbox(p)}</td>
                            <td className="py-2.5 px-3">
                              <div className="flex items-center gap-2.5 min-w-0">
                                <span
                                  className="w-8 h-8 rounded-lg flex items-center justify-center text-[11px] font-bold text-white shrink-0 shadow-sm"
                                  style={{ background: p.windowColor }}
                                >
                                  {profileBadgeText(p.platform, p.name, 4)}
                                </span>
                                <div className="min-w-0 space-y-0.5">
                                  <div className="flex items-center gap-1.5 flex-wrap">
                                    <span className="font-semibold text-[var(--text)] truncate max-w-[190px]">{p.name}</span>
                                    {shareBadge(p.id)}
                                    {teamBlock && (
                                      <span
                                        className="xiya-badge truncate max-w-[200px]"
                                        style={{ background: 'var(--warning-soft)', color: 'var(--warning)' }}
                                        title={teamBlock}
                                      >
                                        <Lock className="w-3 h-3 shrink-0" aria-hidden="true" />
                                        {teamBlock}
                                      </span>
                                    )}
                                  </div>
                                  <div className="font-mono text-[11px] text-[var(--muted)] truncate max-w-[280px]">
                                    {subMeta.length > 0 ? subMeta.join(' · ') : (p.group ? `分组 ${p.group}` : '本地独立环境')}
                                  </div>
                                </div>
                              </div>
                            </td>
                            <td className="py-2.5 px-3 whitespace-nowrap">
                              <div className="inline-flex items-center gap-1.5 font-mono text-[var(--text-secondary)]">
                                <span
                                  className="xiya-status-dot shrink-0"
                                  style={{ background: proxyStatusDotColor(px) }}
                                  title={
                                    px?.lastCheck
                                      ? px.lastCheck.ok
                                        ? `在线 ${px.lastCheck.latencyMs}ms`
                                        : px.lastCheck.error || '测活失败'
                                      : '未测活'
                                  }
                                />
                                <span className="truncate max-w-[160px]" title={px ? `${px.host}:${px.port}` : '直连'}>
                                  {px ? px.label : '直连'}
                                </span>
                              </div>
                            </td>
                            {!selectedProfile && (
                              <td className="py-2.5 px-3 whitespace-nowrap text-[var(--muted)]">
                                <span className="font-mono tabular-nums">#{p.seed}</span> · {p.os}
                              </td>
                            )}
                            <td className="py-2.5 px-3 whitespace-nowrap">
                              {renderStatusPill(sess)}
                            </td>
                            <td
                              className="py-2.5 px-3 whitespace-nowrap text-right"
                              onClick={(e) => e.stopPropagation()}
                            >
                              <div className="inline-flex items-center gap-1">
                                {sess ? (
                                  <button
                                    type="button"
                                    onClick={() => onCloseProfile(p.id)}
                                    className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1 px-2.5 py-1 text-xs font-medium cursor-pointer"
                                  >
                                    <Square className="w-3 h-3" />
                                    关闭
                                  </button>
                                ) : (
                                  <button
                                    type="button"
                                    disabled={Boolean(teamBlock)}
                                    onClick={() => onLaunchProfile(p.id)}
                                    className="xiya-btn xiya-btn-primary inline-flex items-center gap-1 px-2.5 py-1 text-xs font-medium cursor-pointer disabled:opacity-40 disabled:cursor-default"
                                    title={teamBlock || '启动环境'}
                                  >
                                    <Play className="w-3 h-3" />
                                    启动
                                  </button>
                                )}
                                <button
                                  type="button"
                                  disabled={Boolean(teamBlock) || Boolean(sess?.needsHuman)}
                                  className="xiya-btn xiya-btn-secondary px-2 py-1 text-xs cursor-pointer disabled:opacity-40 disabled:cursor-default"
                                  onClick={() => void onLaunchProfile(p.id, sess?.mode === 'agent' ? 'manual' : 'agent', Boolean(sess))}
                                >
                                  {sess?.mode === 'agent' ? '转人工' : sess ? '转自动化' : '自动化'}
                                </button>
                                {onShareProfiles && canUploadOwn && canShareOwnProfile(p.id) && (
                                  <button
                                    type="button"
                                    disabled={
                                      sharingProfileId !== null ||
                                      Boolean(shareBlockedReason) ||
                                      !teamHasAllowedGroups
                                    }
                                    onClick={() => void runShareProfiles([p.id], shareGroupForProfile(p.id))}
                                    title={
                                      shareBlockedReason ||
                                      (teamOperator
                                        ? meta
                                          ? '上传本人环境的最新配置与快照到授权分组'
                                          : '共享本人环境及其快照到授权分组'
                                        : '一键共享并同步配置、Cookie、历史、档案账号、代理与扩展到团队（不含浏览器已存密码）')
                                    }
                                    className="xiya-btn xiya-btn-ghost inline-flex items-center gap-1 px-2 py-1 text-xs cursor-pointer disabled:opacity-40 disabled:cursor-default"
                                    style={{ color: 'var(--accent)' }}
                                  >
                                    <CloudUpload className="w-3 h-3" aria-hidden="true" />
                                    {sharingProfileId === p.id
                                      ? '同步中…'
                                      : teamOperator
                                        ? (meta ? '上传更新' : '共享到团队')
                                        : '同步'}
                                  </button>
                                )}
                                {cloneButton(p)}
                                <button
                                  type="button"
                                  onClick={() => setSelectedId(p.id)}
                                  className="xiya-btn px-2 py-1 border text-xs cursor-pointer transition"
                                  style={{
                                    background: isSel ? 'var(--accent-soft)' : 'transparent',
                                    color: isSel ? 'var(--accent)' : 'var(--muted)',
                                    borderColor: isSel ? 'var(--accent-border)' : 'var(--border)'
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
                  const meta = teamProfilesById.get(p.id);
                  return (
                    <div
                      key={p.id}
                      data-selected={isSel}
                      onClick={() => setSelectedId(p.id)}
                      className="xiya-card xiya-card-interactive p-3.5 space-y-2.5 cursor-pointer"
                      style={{
                        borderColor: isSel ? 'var(--accent-border)' : undefined,
                        boxShadow: isSel ? '0 0 0 1px var(--accent-ring)' : undefined
                      }}
                    >
                      <div className="flex items-start justify-between gap-2">
                        <div className="flex items-center gap-2 min-w-0">
                          {profileCheckbox(p)}
                          <span
                            className="w-7 h-7 rounded-lg flex items-center justify-center text-[11px] font-bold text-white shrink-0"
                            style={{ background: p.windowColor }}
                          >
                            {profileBadgeText(p.platform, p.name, 4)}
                          </span>
                          <div className="min-w-0">
                            <div className="flex items-center gap-1.5 flex-wrap">
                              <span className="text-xs font-semibold truncate">{p.name}</span>
                              {shareBadge(p.id)}
                            </div>
                            {p.accountUsername && (
                              <div className="font-mono text-[11px] text-[var(--muted)] truncate">
                                @{p.accountUsername}
                              </div>
                            )}
                          </div>
                        </div>
                        <div className="shrink-0">{renderStatusPill(sess)}</div>
                      </div>

                      {teamBlock && (
                        <div
                          className="xiya-badge w-fit"
                          style={{ background: 'var(--warning-soft)', color: 'var(--warning)' }}
                          title={teamBlock}
                        >
                          <Lock className="w-3 h-3 shrink-0" aria-hidden="true" />
                          {teamBlock}
                        </div>
                      )}

                      <div className="text-xs font-mono text-[var(--muted)] flex flex-wrap items-center gap-x-3 gap-y-1">
                        <span className="inline-flex items-center gap-1.5 text-[var(--text-secondary)]">
                          <span className="xiya-status-dot" style={{ background: proxyStatusDotColor(px) }} />
                          {px ? px.label : '直连'}
                        </span>
                        <span className="tabular-nums">#{p.seed} · {p.os}</span>
                        <span>{p.group || '未分组'}</span>
                        {creator && <span>团队创建者 @{creator}</span>}
                      </div>
                      <div
                        className="flex flex-wrap items-center justify-between gap-2 pt-2 border-t border-[var(--border)]"
                        onClick={(e) => e.stopPropagation()}
                      >
                        <div className="flex flex-wrap items-center gap-1.5">
                          <button
                            type="button"
                            onClick={() => setSelectedId(p.id)}
                            className="xiya-btn xiya-btn-ghost px-2.5 py-1 text-xs cursor-pointer"
                          >
                            详情
                          </button>
                          <button
                            type="button"
                            disabled={Boolean(teamBlock) || Boolean(sess?.needsHuman)}
                            className="xiya-btn xiya-btn-secondary px-2 py-1 text-xs cursor-pointer disabled:opacity-40"
                            onClick={() => void onLaunchProfile(p.id, sess?.mode === 'agent' ? 'manual' : 'agent', Boolean(sess))}
                          >
                            {sess?.mode === 'agent' ? '重启为人工' : sess ? '重启为自动化' : '自动化启动'}
                          </button>
                          {onShareProfiles && canUploadOwn && canShareOwnProfile(p.id) && (
                            <button
                              type="button"
                              disabled={
                                sharingProfileId !== null ||
                                Boolean(shareBlockedReason) ||
                                !teamHasAllowedGroups
                              }
                              onClick={() => void runShareProfiles([p.id], shareGroupForProfile(p.id))}
                              title={
                                shareBlockedReason ||
                                (teamOperator
                                  ? meta
                                    ? '上传本人环境的最新配置与快照到授权分组'
                                    : '共享本人环境及其快照到授权分组'
                                  : '一键共享并同步配置、Cookie、历史、档案账号、代理与扩展到团队（不含浏览器已存密码）')
                              }
                              className="xiya-btn xiya-btn-ghost inline-flex items-center gap-1 px-2 py-1 text-xs cursor-pointer disabled:opacity-40 disabled:cursor-default"
                              style={{ color: 'var(--accent)' }}
                            >
                              <CloudUpload className="w-3 h-3" aria-hidden="true" />
                              {sharingProfileId === p.id
                                ? '同步中…'
                                : teamOperator
                                  ? (meta ? '上传更新' : '共享到团队')
                                  : '同步到团队'}
                            </button>
                          )}
                          {cloneButton(p)}
                        </div>
                        {sess ? (
                          <button
                            type="button"
                            onClick={() => onCloseProfile(p.id)}
                            className="xiya-btn xiya-btn-secondary px-3 py-1 text-xs cursor-pointer"
                          >
                            关闭环境
                          </button>
                        ) : (
                          <button
                            type="button"
                            disabled={Boolean(teamBlock)}
                            onClick={() => onLaunchProfile(p.id)}
                            className="xiya-btn xiya-btn-primary px-3 py-1 text-xs font-medium cursor-pointer disabled:opacity-40 disabled:cursor-default"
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
