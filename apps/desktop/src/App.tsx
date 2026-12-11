import { useCallback, useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import {
  AlertCircle,
  BookOpen,
  CheckCircle2,
  Code2,
  Globe,
  MessageSquareShare,
  Monitor,
  Moon,
  Puzzle,
  Settings,
  Sun,
  Users,
  X
} from 'lucide-react';
import { api } from './api';
import { ApiView } from './components/ApiView';
import { EnvironmentHygieneModal } from './components/EnvironmentHygieneModal';
import { ExtensionsView } from './components/ExtensionsView';
import { HelpGuideModal } from './components/HelpGuideModal';
import { NewProfileModal } from './components/NewProfileModal';
import { ProfilesView } from './components/ProfilesView';
import { ProxiesView } from './components/ProxiesView';
import { SettingsView } from './components/SettingsView';
import { TeamView } from './components/TeamView';
import { TeamHubView } from './components/TeamHubView';
import { applyThemeTokens } from './theme';
import type {
  AppSettings,
  AppStateResponse,
  CreateProfileInput,
  CreateProxyInput,
  IpCheckResult,
  MainTabId,
  Profile,
  ProxyView,
  RunningSessionView,
  TeamResourceKind,
  TeamResourceMeta,
  TeamShareResult,
  TeamStatus,
  TeamSyncAllResult
} from './types';

function canonicalResourceId(resourceId: string): string {
  return resourceId.split('__g_')[0] || resourceId;
}

const NAV_TABS: { id: MainTabId; label: string; icon: typeof Monitor }[] = [
  { id: 'profiles', label: '环境配置', icon: Monitor },
  { id: 'proxies', label: '网络代理', icon: Globe },
  { id: 'extensions', label: '插件扩展', icon: Puzzle },
  { id: 'api', label: 'API', icon: Code2 },
  { id: 'team', label: '团队管理', icon: Users }
];

interface DeleteConfirmation {
  title: string;
  detail: string;
  items?: string[];
  action: () => Promise<void>;
}

export default function App() {
  const [appState, setAppState] = useState<AppStateResponse | null>(null);
  const [activeTab, setActiveTab] = useState<MainTabId>('profiles');
  const [activeGroup, setActiveGroup] = useState<string>('ALL');
  const [showNewProfile, setShowNewProfile] = useState(false);
  const [showHygiene, setShowHygiene] = useState(false);
  const [showHelp, setShowHelp] = useState(false);
  const [toast, setToast] = useState<{ msg: string; kind: 'ok' | 'err' } | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [confirmation, setConfirmation] = useState<DeleteConfirmation | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [testingProxies, setTestingProxies] = useState(false);
  const [teamStatus, setTeamStatus] = useState<TeamStatus | null>(null);
  const [teamCatalog, setTeamCatalog] = useState<{ scope: string; resources: TeamResourceMeta[] } | null>(null);
  const [hubPendingCount, setHubPendingCount] = useState<number>(0);
  const dialog = useRef<HTMLDialogElement>(null);
  const toastTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const refreshVersion = useRef(0);
  const teamRefreshVersion = useRef(0);
  const teamCatalogVersion = useRef(0);
  const activeTeamCatalogScope = useRef('');
  const activeTeamSyncScope = useRef('');
  const syncAllPromiseRef = useRef<Promise<TeamSyncAllResult | null> | null>(null);
  const profileUpdates = useRef(new Map<string, Promise<void>>());
  const teamLoggedIn = Boolean(teamStatus?.enabled && teamStatus.loggedIn);
  const teamCatalogScope = teamLoggedIn && teamStatus
    ? JSON.stringify([teamStatus.serverUrl, teamStatus.userId, teamStatus.role, teamStatus.allowedGroups])
    : '';
  const teamSyncScope = teamLoggedIn && teamStatus?.vaultKeySet
    ? JSON.stringify([teamStatus.serverUrl, teamStatus.userId, teamStatus.role, teamStatus.allowedGroups, teamStatus.vaultKeySet])
    : '';

  const notify = useCallback((msg: string, kind: 'ok' | 'err' = 'ok') => {
    if (toastTimer.current !== null) clearTimeout(toastTimer.current);
    setToast({ msg, kind });
    toastTimer.current = setTimeout(() => {
      setToast(null);
      toastTimer.current = null;
    }, 3500);
  }, []);

  useEffect(() => () => {
    if (toastTimer.current !== null) clearTimeout(toastTimer.current);
  }, []);

  useEffect(() => {
    if (confirmation) dialog.current?.showModal();
  }, [confirmation]);

  const refresh = useCallback(async () => {
    const version = ++refreshVersion.current;
    try {
      const next = await api.getAppState();
      if (version !== refreshVersion.current) return;
      setLoadError(null);
      setAppState(next);
      applyThemeTokens(next.settings.theme, next.settings.accent);
    } catch (e) {
      if (version !== refreshVersion.current) return;
      setLoadError(String(e));
      notify(String(e), 'err');
    }
  }, [notify]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  const refreshTeam = useCallback(async () => {
    const version = ++teamRefreshVersion.current;
    try {
      const status = await api.getTeamStatus();
      if (version === teamRefreshVersion.current) setTeamStatus(status);
    } catch {
      // 团队服务不可达时保持上次状态，由团队页面展示错误
    }
  }, []);

  // 团队同步（拉取 / 登录 / 退出）后同时刷新团队状态与环境列表，避免列表残缺需要重启。
  const refreshTeamAndData = useCallback(async () => {
    await Promise.allSettled([refreshTeam(), refresh()]);
  }, [refreshTeam, refresh]);

  const refreshTeamCatalog = useCallback(async () => {
    const version = ++teamCatalogVersion.current;
    const resources = await api.listTeamResources();
    if (version === teamCatalogVersion.current && activeTeamCatalogScope.current === teamCatalogScope) {
      setTeamCatalog({ scope: teamCatalogScope, resources });
    }
    return resources;
  }, [teamCatalogScope]);

  useEffect(() => {
    activeTeamCatalogScope.current = teamCatalogScope;
    if (teamCatalogScope) void refreshTeamCatalog().catch(() => {});
    else setTeamCatalog(null);
    return () => { activeTeamCatalogScope.current = ''; };
  }, [refreshTeamCatalog, teamCatalogScope]);

  useEffect(() => {
    void refreshTeam();
    if (!api.isTauri()) return;
    const timer = setInterval(() => { void refreshTeam(); }, 20_000);
    return () => clearInterval(timer);
  }, [refreshTeam]);

  // 退出 Team Server 时若停留在「团队协同」则自动切回「环境配置」
  useEffect(() => {
    if (teamStatus !== null && !teamLoggedIn && activeTab === 'team-hub') {
      setActiveTab('profiles');
    }
  }, [teamStatus, teamLoggedIn, activeTab]);

  // 登录后立即与每 20 秒静默拉取待发协同作品计数（无 toast 弹窗干扰）
  useEffect(() => {
    if (!teamLoggedIn || !api.isTauri()) {
      setHubPendingCount(0);
      return;
    }
    let active = true;
    const fetchPendingCount = async () => {
      try {
        const overview = await api.teamHubOverview({ group: '*' });
        if (active) setHubPendingCount(overview.stats.pendingPostCount);
      } catch {
        // 静默忽略后台计数轮询错误
      }
    };
    void fetchPendingCount();
    const timer = setInterval(() => { void fetchPendingCount(); }, 20_000);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, [teamLoggedIn, teamCatalogScope]);

  const runTeamSyncAll = useCallback(async (silent: boolean): Promise<TeamSyncAllResult | null> => {
    if (syncAllPromiseRef.current) {
      return syncAllPromiseRef.current;
    }
    const scopeAtStart = activeTeamSyncScope.current;
    const catalogScopeAtStart = activeTeamCatalogScope.current;
    let task: Promise<TeamSyncAllResult | null> | null = null;
    task = (async (): Promise<TeamSyncAllResult | null> => {
      try {
        const res = await api.teamSyncAll();
        if (activeTeamSyncScope.current === scopeAtStart && scopeAtStart !== '') {
          ++teamRefreshVersion.current;
          setTeamStatus(res.status);
          if (catalogScopeAtStart) {
            ++teamCatalogVersion.current;
            setTeamCatalog({ scope: catalogScopeAtStart, resources: res.resources });
          }
          await refresh();
        }
        if (!silent) {
          const summary = `同步完成：环境 ${res.profilesSynced} 个，导入资源 ${res.resourcesImported} 项，跳过 ${res.resourcesSkipped} 项`;
          if (res.errors.length > 0) {
            notify(`${summary}（${res.errors[0]}）`, 'err');
          } else {
            notify(summary);
          }
        }
        return res;
      } catch (e) {
        if (!silent) notify(String(e), 'err');
        return null;
      } finally {
        if (syncAllPromiseRef.current === task) {
          syncAllPromiseRef.current = null;
        }
      }
    })();
    syncAllPromiseRef.current = task;
    return task;
  }, [notify, refresh]);

  // 登录且配置 Vault Key 后：激活时静默全量同步一次，此后每 30 秒静默同步
  useEffect(() => {
    activeTeamSyncScope.current = teamSyncScope;
    if (!teamSyncScope || !api.isTauri()) return () => { activeTeamSyncScope.current = ''; };
    void runTeamSyncAll(true);
    const timer = setInterval(() => {
      void runTeamSyncAll(true);
    }, 30_000);
    return () => {
      activeTeamSyncScope.current = '';
      clearInterval(timer);
    };
  }, [teamSyncScope, runTeamSyncAll]);

  useEffect(() => {
    if (!api.isTauri()) return;
    let active = true;
    const unlisten = listen('local-api-state-changed', () => { if (active) void refresh(); })
      .catch(() => undefined);
    return () => {
      active = false;
      void unlisten.then((remove) => remove?.());
    };
  }, [refresh]);

  // Periodically poll running sessions so window closes by user are reflected
  useEffect(() => {
    if (!api.isTauri()) return;
    const timer = setInterval(async () => {
      try {
        const running = await api.listRunning();
        setAppState((prev) => (prev ? { ...prev, runningSessions: running } : prev));
      } catch {
        // ignore
      }
    }, 3000);
    return () => clearInterval(timer);
  }, []);

  if (!appState) {
    return (
      <div className="h-screen flex flex-col items-center justify-center gap-2 px-8 text-center text-sm text-[var(--muted)]">
        {loadError ? (
          <div role="alert" className="space-y-2">
            <p className="font-semibold text-[var(--text)]">{loadError}</p>
            <p>请确认数据目录可访问，并使用原 Windows 账户重新启动应用。</p>
          </div>
        ) : '正在加载 Xiya Browser...'}
      </div>
    );
  }

  const { settings, groups, profiles, proxies, extensions, runningSessions, kernels, dataDir, dpapiProtected } = appState;
  const resources = teamCatalog?.scope === teamCatalogScope ? teamCatalog.resources : [];
  const resourceCreators = (kind: TeamResourceKind) => {
    const map = new Map<string, string>();
    for (const resource of resources) {
      if (resource.kind !== kind) continue;
      map.set(resource.resourceId, resource.createdBy);
      const canonical = canonicalResourceId(resource.resourceId);
      if (!map.has(canonical)) map.set(canonical, resource.createdBy);
    }
    return map;
  };

  const publishTeamResource = async (kind: TeamResourceKind, resourceId: string, group: string) => {
    if (kind === 'profile') await profileUpdates.current.get(resourceId);
    const published = await api.publishTeamResource(kind, resourceId, group);
    if (activeTeamCatalogScope.current === teamCatalogScope) {
      ++teamCatalogVersion.current;
      setTeamCatalog((previous) => ({
        scope: teamCatalogScope,
        resources: [
          published,
          ...(previous?.scope === teamCatalogScope ? previous.resources : []).filter(
            (resource) => resource.kind !== kind || resource.resourceId !== resourceId
          )
        ]
      }));
    }
    return published;
  };

  const syncTeamResources = async () => {
    const result = await api.syncTeamResources();
    if (activeTeamCatalogScope.current === teamCatalogScope) {
      ++teamCatalogVersion.current;
      setTeamCatalog({ scope: teamCatalogScope, resources: result.resources });
      await refresh();
    }
    return result;
  };

  const handleShareProfiles = async (profileIds: string[], group?: string): Promise<TeamShareResult | null> => {
    try {
      await Promise.allSettled(profileIds.map((id) => profileUpdates.current.get(id)));
      const res = await api.teamShareProfiles(profileIds, group);
      ++teamRefreshVersion.current;
      setTeamStatus(res.status);
      await Promise.allSettled([refresh(), refreshTeamCatalog().catch(() => {})]);
      const parts = [
        `环境 ${res.profilesShared} 个`,
        res.proxiesShared ? `代理 ${res.proxiesShared} 条` : '',
        res.extensionsShared ? `扩展 ${res.extensionsShared} 个` : ''
      ].filter(Boolean).join('、');
      if (res.errors.length > 0) {
        notify(`已共享 ${parts}，但有 ${res.errors.length} 项失败：${res.errors[0]}`, 'err');
      } else if (res.skipped.length > 0) {
        notify(`已共享 ${parts}；${res.skipped[0]}`);
      } else {
        notify(`已一键共享到团队：${parts}`);
      }
      return res;
    } catch (e) {
      notify(String(e), 'err');
      return null;
    }
  };

  const handlePushProfileSnapshot = async (profileId: string): Promise<string | null> => {
    try {
      await profileUpdates.current.get(profileId);
      const msg = await api.teamPushProfile(profileId);
      await Promise.allSettled([refreshTeam(), refresh()]);
      notify(msg || '已同步环境配置与最新 Cookie / 历史快照到团队');
      return msg;
    } catch (e) {
      notify(String(e), 'err');
      return null;
    }
  };

  const handleUnshareResource = async (kind: TeamResourceKind | 'stateful_profile', resourceId: string): Promise<void> => {
    try {
      await api.teamUnshareResource(kind, resourceId);
      await Promise.allSettled([refreshTeam(), refreshTeamCatalog().catch(() => {}), refresh()]);
      notify('已从团队目录取消共享');
    } catch (e) {
      notify(String(e), 'err');
      throw e;
    }
  };

  const handleTakeoverChange = (session: RunningSessionView, needsHuman: boolean) => {
    setAppState((current) => current && ({
      ...current,
      runningSessions: current.runningSessions.map((item) =>
        item.profileId === session.profileId && item.pid === session.pid ? { ...item, needsHuman } : item
      )
    }));
  };

  const updateSettings = async (next: AppSettings) => {
    applyThemeTokens(next.theme, next.accent);
    setAppState((prev) => (prev ? { ...prev, settings: next } : prev));
    try {
      await api.saveSettings(next);
    } catch (e) {
      notify(String(e), 'err');
    }
  };

  const handleCreateGroup = async (name: string) => {
    const nextGroups = await api.createGroup(name);
    setAppState((prev) => (prev ? { ...prev, groups: nextGroups } : prev));
    notify(`已新建环境分组「${name}」`);
  };

  const handleDeleteGroup = async (name: string) => {
    const count = profiles.filter((profile) => profile.group === name).length;
    setConfirmation({
      title: `删除分组「${name}」？`,
      detail: count ? `此分组中的 ${count} 个环境会移到「未分组」，环境与本地数据将保留。` : '此分组将被移除。',
      action: async () => {
        await api.deleteGroup(name);
        await refresh();
        setActiveGroup((group) => group === name ? 'ALL' : group);
        notify(`已删除分组「${name}」`);
      }
    });
  };

  const handleCreateProfile = async (input: CreateProfileInput) => {
    try {
      const created = await api.createProfile(input);
      setAppState((prev) => (prev ? { ...prev, profiles: [created, ...prev.profiles] } : prev));
      notify(`已创建环境「${created.name}」`);
    } catch (e) {
      notify(String(e), 'err');
    }
  };

  const handleUpdateProfile = async (id: string, updates: Partial<Profile>) => {
    const previous = profileUpdates.current.get(id);
    const save = (previous?.catch(() => {}) ?? Promise.resolve()).then(async () => {
      const profile = await api.updateProfile(id, updates);
      const savedFields = Object.fromEntries(
        (Object.keys(updates) as (keyof Profile)[]).map((key) => [key, profile[key]])
      );
      setAppState((prev) => prev ? {
        ...prev, profiles: prev.profiles.map((p) => p.id === id ? { ...p, ...savedFields } : p)
      } : prev);
    });
    profileUpdates.current.set(id, save);
    try {
      await save;
    } catch (e) {
      notify(String(e), 'err');
      throw e;
    } finally {
      if (profileUpdates.current.get(id) === save) profileUpdates.current.delete(id);
    }
  };

  const handleCloneProfile = async (id: string) => {
    try {
      await profileUpdates.current.get(id);
      const clone = await api.cloneProfile(id);
      setAppState((prev) => prev ? { ...prev, profiles: [clone, ...prev.profiles.filter((p) => p.id !== clone.id)] } : prev);
      notify(`已克隆「${clone.name}」，已分配新种子和独立数据目录`);
    } catch (e) {
      notify(String(e), 'err');
    }
  };

  const handleDeleteProfiles = (ids: string[]) => {
    const requested = new Set(ids);
    const selected = profiles.filter((profile) => requested.has(profile.id));
    if (selected.length === 0) return;
    setConfirmation({
      title: selected.length === 1 ? `永久删除环境「${selected[0].name}」？` : `永久删除 ${selected.length} 个环境？`,
      detail: '所选环境的档案、登录 Cookie、浏览记录和本地浏览器数据会被永久删除。此操作无法撤销。',
      items: selected.length > 1 ? selected.map((profile) => profile.name) : undefined,
      action: async () => {
        const profileIds = selected.map((profile) => profile.id);
        await Promise.allSettled(profileIds.map((id) => profileUpdates.current.get(id)));
        await api.deleteProfiles(profileIds);
        await refresh();
        notify(`已删除 ${selected.length} 个环境及其本地数据目录`);
      }
    });
  };

  const handleDeleteProfile = async (id: string) => handleDeleteProfiles([id]);

  const handleLaunchProfile = async (id: string, mode?: string, restartIfRunning?: boolean) => {
    try {
      await profileUpdates.current.get(id);
      const sess = await api.launchProfile(id, mode, restartIfRunning);
      await refresh();
      notify(`环境已启动（PID ${sess.pid}${sess.bridgePort ? ` · 代理桥 :${sess.bridgePort}` : ''}）`);
    } catch (e) {
      await refresh();
      notify(String(e), 'err');
    }
  };

  const handleCloseProfile = async (id: string) => {
    try {
      await api.closeProfile(id);
      await refresh();
      notify('已关闭环境并释放进程与代理桥');
    } catch (e) {
      notify(String(e), 'err');
    }
  };

  const handleSaveProxy = async (input: CreateProxyInput, id?: string) => {
    try {
      const proxy = id ? await api.updateProxy(id, input) : await api.createProxy(input);
      await refresh();
      notify(`已保存代理「${proxy.label}」`);
      return true;
    } catch (e) {
      notify(String(e), 'err');
      return false;
    }
  };

  const handleTestProxies = async (ids: string[]) => {
    if (ids.length === 0 || testingProxies) return;
    setTestingProxies(true);
    let okCount = 0;
    try {
      const batchSize = 4;
      for (let start = 0; start < ids.length; start += batchSize) {
        const results = await Promise.allSettled(ids.slice(start, start + batchSize).map((id) => api.testProxy(id)));
        okCount += results.filter((r) => r.status === 'fulfilled' && r.value.ok).length;
      }
      await refresh();
      notify(`测活完成，${okCount} 条可用，${ids.length - okCount} 条未通过`, okCount === ids.length ? 'ok' : 'err');
    } finally {
      setTestingProxies(false);
    }
  };

  const handleImportProxies = async (inputs: CreateProxyInput[], autoTest = false) => {
    if (inputs.length === 0) return;
    const created: ProxyView[] = [];
    let failedCount = 0;

    for (const item of inputs) {
      try {
        const px = await api.createProxy(item);
        created.push(px);
      } catch {
        failedCount += 1;
      }
    }

    await refresh();
    if (created.length === 0) {
      notify(`导入失败，共 ${failedCount} 条异常`, 'err');
      return;
    }

    notify(
      failedCount > 0
        ? `已一键导入 ${created.length} 条代理，${failedCount} 条失败`
        : `已一键导入 ${created.length} 条代理`
    );

    if (autoTest) await handleTestProxies(created.map((proxy) => proxy.id));
  };

  const handleDeleteProxy = async (id: string) => {
    const proxy = proxies.find((p) => p.id === id);
    if (!proxy) return;
    const count = profiles.filter((profile) => profile.proxyId === id).length;
    setConfirmation({
      title: `删除代理「${proxy.label}」？`,
      detail: count ? `有 ${count} 个环境绑定此代理。删除后这些环境会解除绑定。` : '此代理节点及其凭据将被移除。',
      action: async () => {
        await api.deleteProxy(id);
        await refresh();
        notify('已删除代理');
      }
    });
  };

  const confirmDeletion = async () => {
    if (!confirmation || deleting) return;
    setDeleting(true);
    try {
      await confirmation.action();
    } catch (e) {
      await refresh();
      notify(String(e), 'err');
    } finally {
      setDeleting(false);
      setConfirmation(null);
    }
  };

  const handleTestProxy = async (id: string): Promise<IpCheckResult | null> => {
    try {
      const res = await api.testProxy(id);
      await refresh();
      if (res.ok) {
        notify(`代理正常：${res.exitIp || ''} (${res.country || ''}) · ${res.latencyMs}ms`);
      } else {
        notify(res.error || '代理检测失败', 'err');
      }
      return res;
    } catch (e) {
      notify(String(e), 'err');
      return null;
    }
  };

  const handleImportExt = async (dirPath: string, scope: string) => {
    try {
      const item = await api.importExtensionDir(dirPath, scope);
      await refresh();
      notify(`已导入扩展「${item.name}」`);
      return true;
    } catch (e) {
      notify(String(e), 'err');
      return false;
    }
  };

  const handleUpdateExtScope = async (extId: string, scope: string, enabled: boolean) => {
    try {
      await api.updateExtensionScope(extId, scope, enabled);
      await refresh();
    } catch (e) {
      notify(String(e), 'err');
    }
  };

  const handleDeleteExt = async (extId: string) => {
    try {
      await api.deleteExtension(extId);
      await refresh();
      notify('已移除扩展');
    } catch (e) {
      notify(String(e), 'err');
    }
  };

  const navTabs = teamLoggedIn
    ? [...NAV_TABS, { id: 'team-hub' as MainTabId, label: '团队协同', icon: MessageSquareShare }]
    : NAV_TABS;

  const currentTabTitle =
    activeTab === 'settings'
      ? '设置'
      : navTabs.find((t) => t.id === activeTab)?.label || '环境配置';

  return (
    <div
      className="h-screen flex flex-col overflow-hidden"
      style={{ backgroundColor: 'var(--bg-window)', backgroundImage: 'var(--bg-glow)', color: 'var(--text)' }}
    >
      {/* Top Bar */}
      <header
        className="px-4 py-2.5 flex items-center justify-between gap-3 border-b border-[var(--border)] shrink-0"
        style={{ background: 'var(--bg-titlebar)', backdropFilter: 'var(--blur)' }}
      >
        <div className="flex items-center gap-2.5 min-w-0">
          <svg className="w-6 h-6 shrink-0" viewBox="0 0 24 24" fill="none">
            <rect x="2" y="2" width="20" height="20" rx="6" fill="var(--accent)" />
            <path d="M7 8l10 8M17 8l-10 8" stroke="var(--accent-fg)" strokeWidth="2.2" strokeLinecap="round" />
          </svg>
          <span className="text-sm font-semibold tracking-tight">Xiya Browser</span>
          <span className="px-2 py-0.5 rounded-full text-xs font-mono bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--muted)]">
            {settings.kernelVersion}
          </span>
          {!api.isTauri() && (
            <span className="px-2 py-0.5 rounded text-xs bg-[var(--bg-chip)] text-[var(--warning)]">
              Web 预览模式
            </span>
          )}
        </div>

        <div className="flex items-center gap-2 shrink-0">
          <button
            type="button"
            data-testid="open-help-btn"
            onClick={() => setShowHelp(true)}
            className="inline-flex items-center gap-1.5 px-3 py-1 rounded-full text-xs font-medium bg-[var(--bg-chip)] border border-[var(--border)] cursor-pointer"
            title="查看希雅指纹浏览器使用说明与作者联系邮箱"
          >
            <BookOpen className="w-3.5 h-3.5 text-[var(--accent)]" aria-hidden="true" />
            帮助说明
          </button>
          <button
            type="button"
            onClick={() => updateSettings({ ...settings, theme: settings.theme === 'darkA' ? 'lightD' : 'darkA' })}
            className="inline-flex items-center gap-1.5 px-3 py-1 rounded-full text-xs font-medium bg-[var(--bg-chip)] border border-[var(--border)] cursor-pointer"
          >
            {settings.theme === 'darkA' ? <Sun className="w-3.5 h-3.5" /> : <Moon className="w-3.5 h-3.5" />}
            {settings.theme === 'darkA' ? '切到日照 D' : '切到暗夜 A'}
          </button>
          <span
            className="px-2.5 py-1 rounded-full text-xs font-medium"
            style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
          >
            {runningSessions.length} 运行中
          </span>
        </div>
      </header>

      {/* Main Split: 5-Tab + Bottom-Left Settings Sidebar + Workspace */}
      <div className="flex-1 flex min-h-0">
        <aside
          className="w-48 border-r border-[var(--border)] p-3 flex flex-col gap-1 shrink-0"
          style={{ background: 'var(--bg-sidebar)', backdropFilter: 'var(--blur)' }}
        >
          <div className="space-y-1">
            {navTabs.map((tab) => {
              const Icon = tab.icon;
              const active = activeTab === tab.id;
              return (
                <button
                  key={tab.id}
                  type="button"
                  onClick={() => setActiveTab(tab.id)}
                  className="xiya-btn w-full flex items-center justify-between gap-2 px-3 py-2 text-xs font-medium transition cursor-pointer"
                  style={{
                    background: active ? 'var(--accent-soft)' : 'transparent',
                    color: active ? 'var(--accent)' : 'var(--muted)'
                  }}
                >
                  <span className="flex items-center gap-2.5 min-w-0">
                    <Icon className="w-4 h-4 shrink-0" />
                    <span className="truncate">{tab.label}</span>
                  </span>
                  {tab.id === 'team-hub' && hubPendingCount > 0 && (
                    <span
                      className="px-1.5 py-0.5 rounded-full text-[10px] font-mono font-semibold leading-none shrink-0"
                      style={{
                        background: 'rgba(245, 158, 11, 0.18)',
                        color: 'var(--warning)',
                        border: '1px solid rgba(245, 158, 11, 0.38)'
                      }}
                      title={`当前有 ${hubPendingCount} 个待发布协同作品`}
                    >
                      {hubPendingCount}
                    </span>
                  )}
                </button>
              );
            })}
          </div>

          <div className="mt-auto pt-3 border-t border-[var(--border)] space-y-1">
            <button
              type="button"
              onClick={() => setActiveTab('settings')}
              className="xiya-btn w-full flex items-center gap-2.5 px-3 py-2 text-xs font-medium transition cursor-pointer"
              style={{
                background: activeTab === 'settings' ? 'var(--accent-soft)' : 'transparent',
                color: activeTab === 'settings' ? 'var(--accent)' : 'var(--muted)'
              }}
            >
              <Settings className="w-4 h-4 shrink-0" />
              <span>设置</span>
            </button>
          </div>
        </aside>

        <main className="flex-1 overflow-y-auto p-4 sm:p-5 space-y-3 min-w-0">
          <div className="flex items-center justify-between">
            <h1 className="text-base font-semibold">{currentTabTitle}</h1>
          </div>

          {activeTab === 'profiles' && (
            <ProfilesView
              groups={groups}
              profiles={profiles}
              teamResourceCreators={resourceCreators('profile')}
              proxies={proxies}
              extensions={extensions}
              runningSessions={runningSessions}
              density={settings.density}
              kernelVersion={settings.kernelVersion}
              useSystemFontFallback={settings.useSystemFontFallback}
              activeGroup={activeGroup}
              soundAlert={settings.soundCaptchaAlert}
              teamStatus={teamStatus}
              onRefreshTeam={refreshTeam}
              onRefresh={refresh}
              onSyncAll={() => runTeamSyncAll(false)}
              onShareProfiles={handleShareProfiles}
              onPushProfileSnapshot={handlePushProfileSnapshot}
              onTakeoverChange={handleTakeoverChange}
              onSelectGroup={setActiveGroup}
              onCreateGroup={handleCreateGroup}
              onDeleteGroup={handleDeleteGroup}
              onOpenNewProfile={() => setShowNewProfile(true)}
              onOpenHygiene={() => setShowHygiene(true)}
              onUpdateProfile={handleUpdateProfile}
              onCloneProfile={handleCloneProfile}
              onDeleteProfile={handleDeleteProfile}
              onDeleteProfiles={handleDeleteProfiles}
              onLaunchProfile={handleLaunchProfile}
              onCloseProfile={handleCloseProfile}
              onTestProxy={handleTestProxy}
            />
          )}

          {activeTab === 'proxies' && (
            <ProxiesView
              proxies={proxies}
              teamResourceCreators={resourceCreators('proxy')}
              profiles={profiles}
              groups={groups}
              teamStatus={teamStatus}
              onShareProxy={async (proxyId, group) => {
                try {
                  const meta = await publishTeamResource('proxy', proxyId, group);
                  notify(`代理已加密共享到团队分组「${meta.group}」`);
                } catch (e) {
                  notify(String(e), 'err');
                }
              }}
              onSaveProxy={handleSaveProxy}
              onImportProxies={handleImportProxies}
              onDeleteProxy={handleDeleteProxy}
              onTestProxy={handleTestProxy}
              onTestAll={() => handleTestProxies(proxies.map((proxy) => proxy.id))}
              testingAll={testingProxies}
            />
          )}

          {activeTab === 'extensions' && (
            <ExtensionsView
              extensions={extensions}
              teamResourceCreators={resourceCreators('extension')}
              groups={groups}
              teamStatus={teamStatus}
              onShareExtension={async (extId, group) => {
                try {
                  const meta = await publishTeamResource('extension', extId, group);
                  notify(`扩展已加密共享到团队分组「${meta.group}」`);
                } catch (e) {
                  notify(String(e), 'err');
                }
              }}
              onImportDir={handleImportExt}
              onUpdateScope={handleUpdateExtScope}
              onDeleteExtension={handleDeleteExt}
            />
          )}

          {activeTab === 'api' && (
            <ApiView
              profiles={profiles}
              runningSessions={runningSessions}
              soundAlert={settings.soundCaptchaAlert}
              onCloseProfile={handleCloseProfile}
              onTakeoverChange={handleTakeoverChange}
            />
          )}

          {activeTab === 'team' && (
            <TeamView
              status={teamStatus}
              onRefresh={refreshTeamAndData}
              onSyncAll={() => runTeamSyncAll(false)}
              onOpenHygiene={() => setShowHygiene(true)}
              resourcePanel={{
                groups, profiles, proxies, extensions, resources,
                onRefreshCatalog: refreshTeamCatalog,
                onPublish: publishTeamResource,
                onSync: syncTeamResources,
                onShareProfiles: handleShareProfiles,
                onPushProfileSnapshot: handlePushProfileSnapshot,
                onUnshareResource: handleUnshareResource
              }}
            />
          )}

          {activeTab === 'team-hub' && teamStatus?.enabled && teamStatus.loggedIn && (
            <TeamHubView
              teamStatus={teamStatus}
              profiles={profiles}
              groups={groups}
              notify={notify}
              onStatsChange={(stats) => setHubPendingCount(stats.pendingPostCount)}
            />
          )}

          {activeTab === 'settings' && (
            <SettingsView
              settings={settings}
              kernels={kernels}
              dataDir={dataDir}
              dpapiProtected={dpapiProtected}
              onUpdateSettings={updateSettings}
              onOpenDataDir={() => api.openDataDir()}
            />
          )}
        </main>
      </div>

      {/* Bottom Telemetry Bar */}
      <footer
        className="px-4 py-1.5 border-t border-[var(--border)] flex flex-wrap items-center justify-between gap-2 text-xs font-mono text-[var(--muted)] shrink-0"
        style={{ background: 'var(--bg-titlebar)' }}
      >
        <span>主题：{settings.theme === 'darkA' ? '暗夜 A' : '日照 D'}</span>
        <span>
          内核：{settings.kernelVersion} ({kernels.find((k) => k.version === settings.kernelVersion)?.installed ? '本地就绪' : '未安装'})
        </span>
        <span>代理桥：按需动态分配端口 · AGPL-3.0 开源版</span>
      </footer>

      {showNewProfile && (
        <NewProfileModal
          groups={groups}
          defaultGroup={activeGroup}
          proxies={proxies}
          useSystemFontFallback={settings.useSystemFontFallback}
          onClose={() => setShowNewProfile(false)}
          onCreate={handleCreateProfile}
          onTestProxy={handleTestProxy}
        />
      )}

      {showHygiene && (
        <EnvironmentHygieneModal
          onClose={() => setShowHygiene(false)}
          onCleaned={async (summary) => {
            await refresh();
            notify(summary);
          }}
        />
      )}

      {showHelp && (
        <HelpGuideModal onClose={() => setShowHelp(false)} />
      )}

      {confirmation && (
        <dialog
          ref={dialog}
          aria-labelledby="delete-confirm-title"
          aria-describedby="delete-confirm-detail"
          onCancel={(event) => {
            event.preventDefault();
            if (!deleting) setConfirmation(null);
          }}
          className="xiya-card w-[calc(100%-2rem)] max-w-md p-5 text-[var(--text)] backdrop:bg-black/60"
        >
          <form onSubmit={(event) => { event.preventDefault(); void confirmDeletion(); }}>
            <h2 id="delete-confirm-title" className="text-base font-semibold break-words">{confirmation.title}</h2>
            <p id="delete-confirm-detail" className="mt-2 text-sm text-[var(--muted)]">{confirmation.detail}</p>
            {confirmation.items && (
              <ul aria-label="待删除环境" className="mt-3 max-h-36 overflow-auto list-disc ps-6 text-sm">
                {confirmation.items.map((name, index) => <li key={index} className="break-words">{name}</li>)}
              </ul>
            )}
            <div className="mt-5 flex justify-end gap-2 text-sm">
              <button
                type="button"
                autoFocus
                disabled={deleting}
                onClick={() => setConfirmation(null)}
                className="xiya-btn px-4 py-2 border border-[var(--border)] bg-[var(--bg-chip)]"
              >
                取消
              </button>
              <button
                type="submit"
                disabled={deleting}
                className="xiya-btn px-4 py-2 font-medium border border-[var(--danger)] text-[var(--danger)]"
              >
                {deleting ? '删除中…' : '确认删除'}
              </button>
            </div>
          </form>
        </dialog>
      )}
      {toast && (
        <div className="pointer-events-none fixed inset-x-0 top-3 z-[70] flex justify-center px-4">
          <div
            role={toast.kind === 'err' ? 'alert' : 'status'}
            className="pointer-events-auto max-w-lg rounded-xl px-3.5 py-2 text-xs font-medium border shadow-2xl flex items-center gap-2.5"
            style={{
              background: 'var(--bg-surface)',
              backdropFilter: 'blur(12px)',
              borderColor: toast.kind === 'err' ? 'var(--danger)' : 'var(--success)',
              color: toast.kind === 'err' ? 'var(--danger)' : 'var(--success)',
              boxShadow: '0 10px 28px rgba(0, 0, 0, 0.38)'
            }}
          >
            {toast.kind === 'err' ? (
              <AlertCircle className="w-4 h-4 shrink-0" aria-hidden="true" />
            ) : (
              <CheckCircle2 className="w-4 h-4 shrink-0" aria-hidden="true" />
            )}
            <span className="break-words">{toast.msg}</span>
            <button
              type="button"
              onClick={() => setToast(null)}
              aria-label="关闭提示"
              className="ml-1 rounded p-0.5 opacity-70 hover:opacity-100 transition cursor-pointer shrink-0"
            >
              <X className="w-3.5 h-3.5" aria-hidden="true" />
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
