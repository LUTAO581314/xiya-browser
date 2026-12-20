import { formatReadableError } from '../utils/readableError';
import { useCallback, useEffect, useRef, useState } from 'react';
import { METADATA_SYNC_INTERVAL_MS } from '../syncContract';
import { api } from '../api';
import type { MainTabId, TeamResourceMeta, TeamStatus, TeamSyncAllResult } from '../types';

export function useTeamSync(args: {
  notify: (msg: string, kind?: 'ok' | 'err') => void;
  refresh: () => Promise<void>;
  activeTab: MainTabId;
  setActiveTab: (tab: MainTabId) => void;
}) {
  const { notify, refresh, activeTab, setActiveTab } = args;
  const [teamStatus, setTeamStatus] = useState<TeamStatus | null>(null);
  const [teamCatalog, setTeamCatalog] = useState<{ scope: string; resources: TeamResourceMeta[] } | null>(null);
  const [hubPendingCount, setHubPendingCount] = useState<number>(0);
  const teamRefreshVersion = useRef(0);
  const prevTeamSessionRef = useRef<{
    serverUrl: string;
    userId: string;
    role: string;
    allowedGroupsJson: string;
  } | null>(null);
  const teamCatalogVersion = useRef(0);
  const activeTeamCatalogScope = useRef('');
  const activeTeamSyncScope = useRef('');
  const syncAllPromiseRef = useRef<Promise<TeamSyncAllResult | null> | null>(null);
  const teamLoggedIn = Boolean(teamStatus?.enabled && teamStatus.loggedIn);
  const teamCatalogScope = teamLoggedIn && teamStatus
    ? JSON.stringify([teamStatus.serverUrl, teamStatus.userId, teamStatus.role, teamStatus.allowedGroups])
    : '';
  const teamSyncScope = teamLoggedIn && teamStatus?.vaultKeySet
    ? JSON.stringify([teamStatus.serverUrl, teamStatus.userId, teamStatus.role, teamStatus.allowedGroups, teamStatus.vaultKeySet])
    : '';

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
        if (!silent) notify(formatReadableError(e), 'err');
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

  const refreshTeam = useCallback(async () => {
    const version = ++teamRefreshVersion.current;
    try {
      const status = await api.getTeamStatus();
      if (version !== teamRefreshVersion.current) return;
      setTeamStatus(status);
      if (status.enabled && status.loggedIn) {
        const nextSession = {
          serverUrl: status.serverUrl,
          userId: status.userId,
          role: status.role,
          allowedGroupsJson: JSON.stringify(status.allowedGroups)
        };
        const prev = prevTeamSessionRef.current;
        if (
          prev &&
          prev.serverUrl === nextSession.serverUrl &&
          prev.userId === nextSession.userId &&
          (prev.role !== nextSession.role || prev.allowedGroupsJson !== nextSession.allowedGroupsJson)
        ) {
          notify(`团队权限已实时同步更新：${status.role}`);
          void runTeamSyncAll(true);
          void refresh();
        }
        prevTeamSessionRef.current = nextSession;
      } else {
        prevTeamSessionRef.current = null;
      }
    } catch {
      // 团队服务不可达时保持上次状态，由团队页面展示错误
    }
  }, [notify, refresh, runTeamSyncAll]);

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

  // 登录且配置 Vault Key 后：激活时同步一次环境配置与团队资源，此后每 30 秒重复。
  // 不上传正在打开的 Cookie/历史快照；那些在关闭浏览器时回传，下次启动再拉取。
  useEffect(() => {
    activeTeamSyncScope.current = teamSyncScope;
    if (!teamSyncScope || !api.isTauri()) return () => { activeTeamSyncScope.current = ''; };
    void runTeamSyncAll(true);
    const timer = setInterval(() => {
      void runTeamSyncAll(true);
    }, METADATA_SYNC_INTERVAL_MS);
    return () => {
      activeTeamSyncScope.current = '';
      clearInterval(timer);
    };
  }, [teamSyncScope, runTeamSyncAll]);

  return {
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
  };
}
