import { Component, Suspense, lazy, useCallback, useEffect, useRef, useState } from 'react';
import type { ReactNode } from 'react';
import { listen } from '@tauri-apps/api/event';
import { useTeamSync } from './hooks/useTeamSync';
import {
  AlertCircle,
  AlertTriangle,
  BookOpen,
  CheckCircle2,
  Code2,
  Cpu,
  Globe,
  MessageSquareShare,
  Monitor,
  Moon,
  Plus,
  Puzzle,
  Settings,
  ShieldCheck,
  Smartphone,
  Sun,
  Users,
  X
} from 'lucide-react';
import { api } from './api';
import { formatReadableError } from './utils/readableError';
import {
  canUploadOwnStatus,
  hasAllowedGroups,
  isTeamAdmin,
  ownsTeamProfile
} from './utils/teamPermissions';
import {
  areRunningSessionsUiEqual,
  runningSessionsSignature
} from './utils/runningSessions';
const ApiView = lazy(() => import('./components/ApiView').then((module) => ({ default: module.ApiView })));
import { EnvironmentHygieneModal } from './components/EnvironmentHygieneModal';
const ExtensionsView = lazy(() => import('./components/ExtensionsView').then((module) => ({ default: module.ExtensionsView })));
import { HelpGuideModal } from './components/HelpGuideModal';
import { NewProfileModal } from './components/NewProfileModal';
import { ProfilesView } from './components/ProfilesView';
const ProxiesView = lazy(() => import('./components/ProxiesView').then((module) => ({ default: module.ProxiesView })));
const SettingsView = lazy(() => import('./components/SettingsView').then((module) => ({ default: module.SettingsView })));
const TeamView = lazy(() => import('./components/TeamView').then((module) => ({ default: module.TeamView })));
const TeamHubView = lazy(() => import('./components/TeamHubView').then((module) => ({ default: module.TeamHubView })));
const EdgeDevicesView = lazy(() => import('./components/k30/EdgeDevicesView').then((module) => ({ default: module.EdgeDevicesView })));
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
  TeamShareResult
} from './types';

class ViewErrorBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  render() {
    if (this.state.failed) {
      return <div role="alert" className="text-sm text-[var(--danger)]">页面加载失败，请切换页面或重新启动应用后重试。</div>;
    }
    return this.props.children;
  }
}

function canonicalResourceId(resourceId: string): string {
  return resourceId.split('__g_')[0] || resourceId;
}

const CORE_NAV_TABS: { id: MainTabId; label: string; icon: typeof Monitor }[] = [
  { id: 'profiles', label: '环境配置', icon: Monitor },
  { id: 'edge', label: '云手机', icon: Smartphone },
  { id: 'proxies', label: '网络代理', icon: Globe },
  { id: 'extensions', label: '插件扩展', icon: Puzzle }
];

const COLLAB_NAV_TABS: { id: MainTabId; label: string; icon: typeof Monitor }[] = [
  { id: 'team', label: '团队管理', icon: Users },
  { id: 'api', label: 'API', icon: Code2 }
];

const TAB_HEADERS: Record<MainTabId, { title: string; subtitle: string }> = {
  profiles: {
    title: '环境配置',
    subtitle: '独立指纹种子、本地隔离目录与代理绑定，一环境一账号防关联运行'
  },
  edge: {
    title: '云手机',
    subtitle: '边缘实机监控、虚拟 Android 实例生命周期与一机一 IP 透明代理'
  },
  proxies: {
    title: '网络代理',
    subtitle: '集中管理 HTTP / SOCKS5 节点、批量导入与出口 IP 归属测活'
  },
  extensions: {
    title: '插件扩展',
    subtitle: '按业务分组或全局范围分发 Chromium 扩展目录，启动自动挂载'
  },
  'team-hub': {
    title: '团队协同',
    subtitle: '1H1G 媒体池素材流转、AI 发布指令生成与团队频道实时协同'
  },
  team: {
    title: '团队管理',
    subtitle: '本机一键 Team 服务、零知识 Vault 加密同步与独占防撞锁'
  },
  api: {
    title: 'API',
    subtitle: '本地 REST API、MCP 工具接入、运行会话人工接管与远程监工'
  },
  settings: {
    title: '设置',
    subtitle: '主题外观、FingerprintChromium 内核管理、启动门禁与本地隐私策略'
  }
};

interface DeleteConfirmation {
  title: string;
  detail: string;
  items?: string[];
  action: () => Promise<void>;
}

export default function App() {
  const [appState, setAppState] = useState<AppStateResponse | null>(null);
  const [activeTab, setActiveTab] = useState<MainTabId>('profiles');
  const [apiInitialTab, setApiInitialTab] = useState<'api' | 'sessions' | 'remote' | null>(null);
  const [apiTabRequest, setApiTabRequest] = useState(0);
  const [activeGroup, setActiveGroup] = useState<string>('ALL');
  const [showNewProfile, setShowNewProfile] = useState(false);
  const [showHygiene, setShowHygiene] = useState(false);
  const [showHelp, setShowHelp] = useState(false);
  const [toast, setToast] = useState<{ msg: string; kind: 'ok' | 'err' } | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [confirmation, setConfirmation] = useState<DeleteConfirmation | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [testingProxies, setTestingProxies] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);
  const toastTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const refreshVersion = useRef(0);
  const profileUpdates = useRef(new Map<string, Promise<void>>());
  const shareDebounceTimers = useRef(new Map<string, ReturnType<typeof setTimeout>>());

  const notify = useCallback((msg: string, kind: 'ok' | 'err' = 'ok') => {
    if (toastTimer.current !== null) clearTimeout(toastTimer.current);
    setToast({ msg, kind });
    toastTimer.current = setTimeout(() => {
      setToast(null);
      toastTimer.current = null;
    }, 3500);
  }, []);

  const runProfileShare = useCallback((id: string) => {
    void api.teamShareProfiles([id]).then((res) => {
      ++teamRefreshVersion.current;
      setTeamStatus(res.status);
    }).catch((error) => {
      notify(`环境已保存，但同步到团队失败：${formatReadableError(error)}`, 'err');
    });
  }, [notify]);

  const scheduleDebouncedShare = useCallback((id: string) => {
    const existing = shareDebounceTimers.current.get(id);
    if (existing !== undefined) clearTimeout(existing);
    const timer = setTimeout(() => {
      shareDebounceTimers.current.delete(id);
      runProfileShare(id);
    }, 800);
    shareDebounceTimers.current.set(id, timer);
  }, [runProfileShare]);

  const flushPendingShare = useCallback((id: string) => {
    const existing = shareDebounceTimers.current.get(id);
    if (existing === undefined) return;
    clearTimeout(existing);
    shareDebounceTimers.current.delete(id);
    runProfileShare(id);
  }, [runProfileShare]);

  const cancelPendingShare = useCallback((id: string) => {
    const existing = shareDebounceTimers.current.get(id);
    if (existing === undefined) return;
    clearTimeout(existing);
    shareDebounceTimers.current.delete(id);
  }, []);

  const handleViewNotify = useCallback((msg: string, tone?: 'info' | 'success' | 'error') => {
    notify(msg, tone === 'error' ? 'err' : 'ok');
  }, [notify]);

  const handleOpenRelay = useCallback(() => {
    setApiInitialTab('remote');
    setApiTabRequest((value) => value + 1);
    setActiveTab('api');
  }, []);

  useEffect(() => () => {
    if (toastTimer.current !== null) clearTimeout(toastTimer.current);
    for (const timer of shareDebounceTimers.current.values()) {
      clearTimeout(timer);
    }
    shareDebounceTimers.current.clear();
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
      setLoadError(formatReadableError(e));
      notify(formatReadableError(e), 'err');
    }
  }, [notify]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  const {
    teamStatus,
    setTeamStatus,
    teamCatalog,
    setTeamCatalog,
    hubPendingCount,
    setHubPendingCount,
    teamLoggedIn,
    teamCatalogScope,
    runTeamSyncAll,
    refreshTeam,
    refreshTeamAndData,
    refreshTeamCatalog,
    teamCatalogVersion,
    activeTeamCatalogScope,
    teamRefreshVersion
  } = useTeamSync({ notify, refresh, activeTab, setActiveTab });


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

  // Global keyboard shortcuts: Ctrl/Cmd+N, Ctrl/Cmd+K, Escape
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      const tag = target?.tagName;
      const isEditing =
        Boolean(target?.isContentEditable) ||
        tag === 'INPUT' ||
        tag === 'TEXTAREA' ||
        tag === 'SELECT';

      if (event.key === 'Escape') {
        if (showHelp) {
          event.preventDefault();
          setShowHelp(false);
        } else if (showHygiene) {
          event.preventDefault();
          setShowHygiene(false);
        } else if (showNewProfile) {
          event.preventDefault();
          setShowNewProfile(false);
        }
        return;
      }

      if (isEditing) return;

      const mod = event.ctrlKey || event.metaKey;
      if (!mod || event.altKey || event.shiftKey) return;
      const key = event.key.toLowerCase();

      if (key === 'n') {
        if (confirmation) return;
        event.preventDefault();
        setShowNewProfile(true);
      } else if (key === 'k') {
        event.preventDefault();
        if (activeTab !== 'profiles' && activeTab !== 'proxies') {
          setActiveTab('profiles');
        }
        setTimeout(() => {
          document.querySelector<HTMLInputElement>('[data-xiya-search="true"]')?.focus();
        }, 0);
      }
    };

    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [activeTab, confirmation, showHelp, showHygiene, showNewProfile]);

  // Periodically poll running sessions so window closes by user are reflected.
  // 会话集合变化（窗口关闭/模式切换）时后端已更新运行时长与活动记录，需整体刷新环境数据。
  const sessionSignatureRef = useRef<string | null>(null);
  useEffect(() => {
    if (!api.isTauri()) return;
    const timer = setInterval(async () => {
      try {
        const running = await api.listRunning();
        const signature = runningSessionsSignature(running);
        const previous = sessionSignatureRef.current;
        if (previous === signature) return;
        sessionSignatureRef.current = signature;
        setAppState((prev) => {
          if (!prev) return prev;
          return areRunningSessionsUiEqual(prev.runningSessions, running)
            ? prev
            : { ...prev, runningSessions: running };
        });
        if (previous !== null) {
          void refresh();
        }
      } catch {
        // ignore
      }
    }, 3000);
    return () => clearInterval(timer);
  }, [refresh]);

  if (!appState) {
    return (
      <div className="h-screen flex flex-col items-center justify-center gap-2 px-8 text-center text-sm text-[var(--muted)]">
        {loadError ? (
          <div role="alert" className="space-y-2">
            <p className="font-semibold text-[var(--text)]">{loadError}</p>
            <p>请确认数据目录及加密密钥可访问。Windows 用户请使用原账户；Linux 和 macOS 用户请确认 state.key 与 state.json 在同一数据目录中。</p>
          </div>
        ) : '正在加载 Xiya Browser...'}
      </div>
    );
  }

  const { settings, groups, profiles, proxies, extensions, runningSessions, kernels, dataDir, dpapiProtected } = appState;
  const mcpToolCount = appState.mcpToolCount ?? 0;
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
        notify(`已共享 ${parts}，但有 ${res.errors.length} 项失败：${formatReadableError(res.errors[0])}`, 'err');
      } else if (res.skipped.length > 0) {
        notify(`已共享 ${parts}；${formatReadableError(res.skipped[0])}`);
      } else {
        notify(`已一键共享到团队：${parts}`);
      }
      return res;
    } catch (e) {
      notify(formatReadableError(e), 'err');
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
      notify(formatReadableError(e), 'err');
      return null;
    }
  };

  const handleUnshareResource = async (kind: TeamResourceKind | 'stateful_profile', resourceId: string): Promise<void> => {
    try {
      await api.teamUnshareResource(kind, resourceId);
      await Promise.allSettled([refreshTeam(), refreshTeamCatalog().catch(() => {}), refresh()]);
      notify('已从团队目录取消共享');
    } catch (e) {
      notify(formatReadableError(e), 'err');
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
      notify(formatReadableError(e), 'err');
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

  const handleCreateProfile = async (input: CreateProfileInput, shareToTeam?: boolean) => {
    try {
      const created = await api.createProfile(input);
      setAppState((prev) => (prev ? { ...prev, profiles: [created, ...prev.profiles] } : prev));
      notify(`已创建环境「${created.name}」`);
      if (shareToTeam && teamLoggedIn) {
        await handleShareProfiles([created.id], created.group || undefined);
      }
    } catch (e) {
      notify(formatReadableError(e), 'err');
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
      const teamProfiles = teamStatus?.profiles ?? [];
      const teamMeta = teamProfiles.find((m) => m.profileId === id);
      const teamAdmin = isTeamAdmin(teamStatus);
      const canAutoSyncOwnedProfile = Boolean(
        teamMeta &&
        (teamAdmin || (canUploadOwnStatus(teamStatus) && ownsTeamProfile(teamStatus, teamMeta)))
      );
      if (
        teamLoggedIn &&
        teamStatus?.vaultKeySet &&
        canAutoSyncOwnedProfile
      ) {
        scheduleDebouncedShare(id);
      }
    } catch (e) {
      notify(formatReadableError(e), 'err');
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
      notify(formatReadableError(e), 'err');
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
        for (const profileId of profileIds) cancelPendingShare(profileId);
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
      flushPendingShare(id);
      const sess = await api.launchProfile(id, mode, restartIfRunning);
      await refresh();
      notify(`环境已启动（PID ${sess.pid}${sess.bridgePort ? ` · 代理桥 :${sess.bridgePort}` : ''}）`);
    } catch (e) {
      await refresh();
      notify(formatReadableError(e), 'err');
    }
  };

  const handleCloseProfile = async (id: string) => {
    try {
      await api.closeProfile(id);
      await refresh();
      notify('已关闭环境并释放进程与代理桥');
    } catch (e) {
      notify(formatReadableError(e), 'err');
    }
  };

  const handleSaveProxy = async (input: CreateProxyInput, id?: string) => {
    try {
      const proxy = id ? await api.updateProxy(id, input) : await api.createProxy(input);
      await refresh();
      notify(`已保存代理「${proxy.label}」`);
      return true;
    } catch (e) {
      notify(formatReadableError(e), 'err');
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
      notify(formatReadableError(e), 'err');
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
        if (res.geoConflict) {
          notify(`代理可用但地理库存在分歧：${res.geoNote || ''}`, 'err');
        } else {
          notify(
            `代理正常：${res.exitIp || ''} (${res.country || ''}${res.timezone ? ` · ${res.timezone}` : ''}) · ${res.latencyMs}ms`
          );
        }
      } else {
        notify(res.error || '代理检测失败', 'err');
      }
      return res;
    } catch (e) {
      notify(formatReadableError(e), 'err');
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
      notify(formatReadableError(e), 'err');
      return false;
    }
  };

  const handleUpdateExtScope = async (extId: string, scope: string, enabled: boolean) => {
    try {
      await api.updateExtensionScope(extId, scope, enabled);
      await refresh();
    } catch (e) {
      notify(formatReadableError(e), 'err');
    }
  };

  const handleDeleteExt = async (extId: string) => {
    try {
      await api.deleteExtension(extId);
      await refresh();
      notify('已移除扩展');
    } catch (e) {
      notify(formatReadableError(e), 'err');
    }
  };

  const collabTabs = teamLoggedIn
    ? [{ id: 'team-hub' as MainTabId, label: '团队协同', icon: MessageSquareShare }, ...COLLAB_NAV_TABS]
    : COLLAB_NAV_TABS;

  const activeHeader = TAB_HEADERS[activeTab] || TAB_HEADERS.profiles;
  const activeKernelInfo = kernels.find((k) => k.version === settings.kernelVersion);
  const needsHumanCount = runningSessions.filter((s) => s.needsHuman).length;

  const renderNavItem = (tab: { id: MainTabId; label: string; icon: typeof Monitor }) => {
    const Icon = tab.icon;
    const active = activeTab === tab.id;
    let countChip: string | number | null = null;
    if (tab.id === 'profiles') countChip = profiles.length;
    else if (tab.id === 'proxies') countChip = proxies.length;
    else if (tab.id === 'extensions') countChip = extensions.length;
    else if (tab.id === 'api') countChip = mcpToolCount > 0 ? `${mcpToolCount} MCP` : 'MCP';

    return (
      <button
        key={tab.id}
        type="button"
        onClick={() => setActiveTab(tab.id)}
        className="xiya-btn group relative w-full flex items-center justify-between gap-2 px-2.5 py-2 text-xs font-medium cursor-pointer hover:bg-[var(--bg-hover)]"
        style={{
          background: active ? 'var(--accent-soft)' : undefined,
          color: active ? 'var(--text)' : 'var(--muted)'
        }}
      >
        <span className="flex items-center gap-2 min-w-0">
          <span
            className="w-1 h-4 rounded-full shrink-0 transition-opacity"
            style={{
              background: active ? 'var(--accent)' : 'transparent',
              opacity: active ? 1 : 0
            }}
            aria-hidden="true"
          />
          <Icon
            className="w-4 h-4 shrink-0 transition-colors"
            style={{ color: active ? 'var(--accent)' : undefined }}
          />
          <span className="truncate">{tab.label}</span>
        </span>

        <span className="flex items-center gap-1.5 shrink-0">
          {tab.id === 'team' && teamLoggedIn && (
            <span
              className="xiya-status-dot-live"
              title={`已登录团队：${teamStatus?.username || teamStatus?.userId || ''}`}
            />
          )}
          {tab.id === 'team-hub' && hubPendingCount > 0 && (
            <span
              className="px-1.5 py-0.5 rounded-full text-[10px] font-mono font-semibold leading-none tabular-nums"
              style={{
                background: 'var(--warning-soft)',
                color: 'var(--warning)',
                border: '1px solid rgba(245, 158, 11, 0.38)'
              }}
              title={`当前有 ${hubPendingCount} 个待发布协同作品`}
            >
              {hubPendingCount}
            </span>
          )}
          {countChip !== null && (
            <span
              className="px-1.5 py-0.5 rounded-md text-[10px] font-mono leading-none tabular-nums"
              style={{
                background: active ? 'var(--bg-elevated)' : 'var(--bg-chip)',
                color: active ? 'var(--accent)' : 'var(--muted)',
                border: '1px solid var(--border)'
              }}
            >
              {countChip}
            </span>
          )}
        </span>
      </button>
    );
  };

  return (
    <div
      className="h-screen flex flex-col overflow-hidden"
      style={{ backgroundColor: 'var(--bg-window)', backgroundImage: 'var(--bg-glow)', color: 'var(--text)' }}
    >
      {/* Top Bar */}
      <header
        className="px-4 py-2 flex items-center justify-between gap-3 border-b border-[var(--border)] shrink-0"
        style={{ background: 'var(--bg-titlebar)', backdropFilter: 'var(--blur)' }}
      >
        <div className="flex items-center gap-2.5 min-w-0">
          <svg className="w-6 h-6 shrink-0" viewBox="0 0 24 24" fill="none">
            <rect x="2" y="2" width="20" height="20" rx="6" fill="var(--accent)" />
            <path d="M7 8l10 8M17 8l-10 8" stroke="var(--accent-fg)" strokeWidth="2.2" strokeLinecap="round" />
          </svg>
          <span className="text-sm font-semibold tracking-tight whitespace-nowrap">Xiya Browser</span>
          <span className="xiya-badge font-mono text-[11px]" title={activeKernelInfo?.installed ? '本地内核已就绪' : '内核未解压'}>
            <span
              className="xiya-status-dot"
              style={{ background: activeKernelInfo?.installed ? 'var(--success)' : 'var(--warning)' }}
            />
            内核 {settings.kernelVersion}
          </span>
          {!api.isTauri() && (
            <span
              className="xiya-badge text-[11px]"
              style={{ background: 'var(--warning-soft)', color: 'var(--warning)', borderColor: 'rgba(245, 158, 11, 0.35)' }}
            >
              Web 预览模式
            </span>
          )}
        </div>

        <div className="flex items-center gap-2 shrink-0">
          <button
            type="button"
            onClick={() => setShowNewProfile(true)}
            className="xiya-btn-primary px-2.5 py-1 text-xs"
            title="新建独立指纹环境 (Ctrl+N)"
          >
            <Plus className="w-3.5 h-3.5" aria-hidden="true" />
            <span>新建环境</span>
            <kbd className="xiya-kbd ml-0.5 hidden sm:inline-flex" style={{ background: 'rgba(0,0,0,0.22)', color: 'var(--accent-fg)', borderColor: 'rgba(255,255,255,0.2)' }}>
              Ctrl+N
            </kbd>
          </button>

          {teamStatus?.enabled && (
            <button
              type="button"
              onClick={() => setActiveTab('team')}
              className="xiya-btn-secondary px-2.5 py-1 text-xs"
              title="查看团队连接与同步状态"
            >
              <span className={teamLoggedIn ? 'xiya-status-dot-live' : 'xiya-status-dot'} style={teamLoggedIn ? undefined : { background: 'var(--warning)' }} />
              <span className="hidden md:inline">
                {teamLoggedIn ? (teamStatus.username || '团队已连接') : '团队未登录'}
              </span>
            </button>
          )}

          <button
            type="button"
            onClick={() => setActiveTab(needsHumanCount > 0 ? 'api' : 'profiles')}
            className="xiya-badge px-2.5 py-1 text-xs cursor-pointer transition hover:border-[var(--border-strong)]"
            style={{
              background: runningSessions.length > 0 ? 'var(--accent-soft)' : 'var(--bg-chip)',
              color: runningSessions.length > 0 ? 'var(--accent)' : 'var(--text-secondary)',
              borderColor: runningSessions.length > 0 ? 'var(--accent-border)' : 'var(--border)'
            }}
            title={needsHumanCount > 0 ? `${needsHumanCount} 个会话需要人工接管` : `当前 ${runningSessions.length} 个浏览器会话运行中`}
          >
            <span className={runningSessions.length > 0 ? 'xiya-status-dot-live' : 'xiya-status-dot'} />
            <span className="tabular-nums font-medium">{runningSessions.length} 运行中</span>
            {needsHumanCount > 0 && (
              <span
                className="ml-1 inline-flex items-center gap-0.5 rounded-full px-1.5 py-0.5 text-[10px] font-semibold leading-none tabular-nums"
                style={{ background: 'var(--warning-soft)', color: 'var(--warning)' }}
              >
                <AlertTriangle className="w-2.5 h-2.5" aria-hidden="true" />
                {needsHumanCount} 待接管
              </span>
            )}
          </button>

          <button
            type="button"
            data-testid="open-help-btn"
            onClick={() => setShowHelp(true)}
            className="xiya-btn-secondary px-2.5 py-1 text-xs"
            title="查看希雅指纹浏览器使用说明与作者联系邮箱"
          >
            <BookOpen className="w-3.5 h-3.5 text-[var(--accent)]" aria-hidden="true" />
            <span className="hidden sm:inline">帮助说明</span>
          </button>

          <button
            type="button"
            onClick={() => updateSettings({ ...settings, theme: settings.theme === 'darkA' ? 'lightD' : 'darkA' })}
            className="xiya-btn-secondary px-2.5 py-1 text-xs"
            title={settings.theme === 'darkA' ? '切换到浅色主题' : '切换到深色主题'}
          >
            {settings.theme === 'darkA' ? <Sun className="w-3.5 h-3.5 text-[var(--warning)]" /> : <Moon className="w-3.5 h-3.5 text-[var(--accent)]" />}
            <span className="hidden lg:inline">{settings.theme === 'darkA' ? '浅色' : '深色'}</span>
          </button>
        </div>
      </header>

      {/* Main Split: Grouped Sidebar (w-52) + Workspace */}
      <div className="flex-1 flex min-h-0">
        <aside
          className="w-56 border-r border-[var(--border)] p-2.5 flex flex-col gap-2 shrink-0 min-h-0 overflow-hidden"
          style={{ background: 'var(--bg-sidebar)', backdropFilter: 'var(--blur)' }}
        >
          <div className="flex-1 min-h-0 overflow-y-auto space-y-2">
            <div className="space-y-1">
              <div className="px-2.5 pb-1 text-[10px] font-semibold uppercase tracking-wider text-[var(--muted)]">
                核心工作台
              </div>
              {CORE_NAV_TABS.map(renderNavItem)}
            </div>

            <div className="space-y-1">
              <div className="px-2.5 pb-1 text-[10px] font-semibold uppercase tracking-wider text-[var(--muted)]">
                协同与自动化
              </div>
              {collabTabs.map(renderNavItem)}
            </div>
          </div>

          <div className="pt-2 border-t border-[var(--border)] space-y-1.5 shrink-0">
            <div className="xiya-subtle p-2.5 space-y-1.5 text-[11px]">
              <div className="flex items-center justify-between gap-1.5 min-w-0">
                <span
                  className="inline-flex items-center gap-1.5 min-w-0 font-medium text-[var(--text-secondary)] whitespace-nowrap"
                  title={dpapiProtected ? 'DPAPI 加密 · 零遥测' : api.isTauri() ? '配置加密 · 零遥测' : '零遥测 · 本地存储'}
                >
                  <ShieldCheck className="w-3.5 h-3.5 shrink-0 text-[var(--success)]" aria-hidden="true" />
                  <span className="truncate whitespace-nowrap">
                    {dpapiProtected ? 'DPAPI 加密 · 零遥测' : api.isTauri() ? '配置加密 · 零遥测' : '零遥测 · 本地存储'}
                  </span>
                </span>
              </div>
              <div className="flex items-center justify-between gap-1.5 min-w-0 text-[var(--muted)]">
                <span className="inline-flex items-center gap-1 min-w-0">
                  <Cpu className="w-3 h-3 shrink-0" aria-hidden="true" />
                  <span className="font-mono truncate">Chromium</span>
                </span>
                <span
                  className="shrink-0 whitespace-nowrap"
                  style={{ color: activeKernelInfo?.installed ? 'var(--success)' : 'var(--warning)' }}
                >
                  {activeKernelInfo?.installed ? '就绪' : '未安装'}
                </span>
              </div>
              <div className="flex items-center pl-4 min-w-0">
                <span
                  className="min-w-0 truncate font-mono text-[10px] text-[var(--muted)]"
                  title={`Chromium ${settings.kernelVersion}`}
                >
                  {settings.kernelVersion}
                </span>
              </div>
            </div>

            <button
              type="button"
              onClick={() => setActiveTab('settings')}
              className="xiya-btn relative w-full shrink-0 flex items-center justify-between gap-2 px-2.5 py-2 text-xs font-medium cursor-pointer hover:bg-[var(--bg-hover)]"
              style={{
                background: activeTab === 'settings' ? 'var(--accent-soft)' : undefined,
                color: activeTab === 'settings' ? 'var(--text)' : 'var(--muted)'
              }}
            >
              <span className="flex items-center gap-2 min-w-0">
                <span
                  className="w-1 h-4 rounded-full shrink-0"
                  style={{
                    background: activeTab === 'settings' ? 'var(--accent)' : 'transparent',
                    opacity: activeTab === 'settings' ? 1 : 0
                  }}
                  aria-hidden="true"
                />
                <Settings
                  className="w-4 h-4 shrink-0"
                  style={{ color: activeTab === 'settings' ? 'var(--accent)' : undefined }}
                />
                <span className="truncate">设置</span>
              </span>
            </button>
          </div>
        </aside>

        <main className="flex-1 overflow-y-auto p-4 sm:p-5 space-y-3.5 min-w-0">
          <div className="flex flex-wrap items-end justify-between gap-2 pb-2.5 border-b border-[var(--border)]">
            <div className="min-w-0 space-y-0.5">
              <h1 className="text-base font-semibold tracking-tight">{activeHeader.title}</h1>
              <p className="text-xs text-[var(--muted)] truncate">{activeHeader.subtitle}</p>
            </div>
            {(activeTab === 'profiles' || activeTab === 'proxies') && (
              <div className="hidden md:flex items-center gap-1.5 text-[11px] text-[var(--muted)]">
                <span>快捷搜索</span>
                <kbd className="xiya-kbd">Ctrl+K</kbd>
              </div>
            )}
          </div>

          <ViewErrorBoundary key={activeTab}>
            <Suspense fallback={<div role="status" className="text-sm text-[var(--muted)]">正在加载页面…</div>}>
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
                  notify(formatReadableError(e), 'err');
                }
              }}
              onSaveProxy={handleSaveProxy}
              onImportProxies={handleImportProxies}
              onDeleteProxy={handleDeleteProxy}
              onTestProxy={handleTestProxy}
              onTestAll={() => handleTestProxies(proxies.map((proxy) => proxy.id))}
              testingAll={testingProxies}
              onNotify={handleViewNotify}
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
                  notify(formatReadableError(e), 'err');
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
              mcpToolCount={mcpToolCount}
              onCloseProfile={handleCloseProfile}
              onTakeoverChange={handleTakeoverChange}
              initialTab={apiInitialTab}
              tabRequest={apiTabRequest}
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

          {activeTab === 'edge' && (
            <EdgeDevicesView
              proxies={proxies}
              onNotify={handleViewNotify}
              onOpenRelay={handleOpenRelay}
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
            </Suspense>
          </ViewErrorBoundary>
        </main>
      </div>

      {/* Bottom Telemetry Bar */}
      <footer
        className="px-4 py-1.5 border-t border-[var(--border)] flex flex-wrap items-center justify-between gap-2 text-[11px] font-mono text-[var(--muted)] shrink-0"
        style={{ background: 'var(--bg-titlebar)', backdropFilter: 'var(--blur)' }}
      >
        <div className="flex items-center gap-3">
          <span className="inline-flex items-center gap-1.5">
            <span className="xiya-status-dot" style={{ background: 'var(--accent)' }} />
            主题：{settings.theme === 'darkA' ? '暗夜 A · Obsidian' : '日照 D · Aura'}
          </span>
          <span className="hidden sm:inline text-[var(--border-strong)]">|</span>
          <span className="hidden sm:inline">
            内核：{settings.kernelVersion} ({activeKernelInfo?.installed ? '本地就绪' : '未安装'})
          </span>
        </div>
        <div className="flex items-center gap-3">
          <span>代理桥：按需动态分配端口</span>
          <span className="hidden sm:inline text-[var(--border-strong)]">|</span>
          <span className="hidden sm:inline">AGPL-3.0 开源版</span>
        </div>
      </footer>

      {showNewProfile && (
        <NewProfileModal
          groups={groups}
          defaultGroup={activeGroup}
          proxies={proxies}
          useSystemFontFallback={settings.useSystemFontFallback}
          teamCanShare={Boolean(
            teamLoggedIn &&
            canUploadOwnStatus(teamStatus) &&
            hasAllowedGroups(teamStatus) &&
            (isTeamAdmin(teamStatus) || teamStatus?.vaultKeySet)
          )}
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
        <HelpGuideModal onClose={() => setShowHelp(false)} mcpToolCount={mcpToolCount} />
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
          className="xiya-card-elevated xiya-modal-enter w-[calc(100%-2rem)] max-w-md p-5 text-[var(--text)] backdrop:bg-black/60 backdrop:backdrop-blur-sm"
        >
          <form onSubmit={(event) => { event.preventDefault(); void confirmDeletion(); }}>
            <h2 id="delete-confirm-title" className="text-base font-semibold break-words">{confirmation.title}</h2>
            <p id="delete-confirm-detail" className="mt-2 text-sm text-[var(--muted)] leading-relaxed">{confirmation.detail}</p>
            {confirmation.items && (
              <ul aria-label="待删除环境" className="mt-3 max-h-36 overflow-auto xiya-subtle p-2.5 ps-7 list-disc text-xs space-y-1 text-[var(--text-secondary)]">
                {confirmation.items.map((name, index) => <li key={index} className="break-words">{name}</li>)}
              </ul>
            )}
            <div className="mt-5 flex justify-end gap-2 text-xs">
              <button
                type="button"
                autoFocus
                disabled={deleting}
                onClick={() => setConfirmation(null)}
                className="xiya-btn-secondary px-4 py-2"
              >
                取消
              </button>
              <button
                type="submit"
                disabled={deleting}
                className="xiya-btn-danger px-4 py-2"
              >
                {deleting ? '删除中…' : '确认删除'}
              </button>
            </div>
          </form>
        </dialog>
      )}
      {toast && (
        <div className="pointer-events-none fixed bottom-9 right-4 z-[70] flex justify-end px-2">
          <div
            role={toast.kind === 'err' ? 'alert' : 'status'}
            className="xiya-card-elevated xiya-modal-enter pointer-events-auto max-w-md px-3.5 py-2 text-xs font-medium flex items-center gap-2.5"
            style={{
              borderColor: toast.kind === 'err' ? 'var(--danger)' : 'var(--success)',
              color: toast.kind === 'err' ? 'var(--danger)' : 'var(--success)',
              background: 'var(--bg-elevated)'
            }}
          >
            {toast.kind === 'err' ? (
              <AlertCircle className="w-4 h-4 shrink-0" aria-hidden="true" />
            ) : (
              <CheckCircle2 className="w-4 h-4 shrink-0" aria-hidden="true" />
            )}
            <span
              className="break-words text-[var(--text)]"
              title={toast.msg}
              style={{
                display: '-webkit-box',
                WebkitBoxOrient: 'vertical',
                WebkitLineClamp: 2,
                overflow: 'hidden',
                overflowWrap: 'anywhere'
              }}
            >
              {toast.msg}
            </span>
            <button
              type="button"
              onClick={() => setToast(null)}
              aria-label="关闭提示"
              className="xiya-btn-ghost ml-1 p-0.5 text-[var(--muted)] shrink-0"
            >
              <X className="w-3.5 h-3.5" aria-hidden="true" />
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
