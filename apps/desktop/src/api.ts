import { Channel, invoke } from '@tauri-apps/api/core';
import { version as packageVersion } from '../package.json';
import type {
  AppSettings,
  AppStateResponse,
  AppUpdateStatus,
  ConsistencyReport,
  CookieBotConfig,
  CookieBotStatus,
  CreateHubPostInput,
  CreateProfileInput,
  CreateProxyInput,
  CreateTeamMemberInput,
  EnvironmentHealthReport,
  ExportedCookies,
  ExtensionItem,
  HubDownloadedMedia,
  HubMediaMeta,
  HubMessage,
  HubOverview,
  HubPost,
  HubPurgeResult,
  HygieneCleanOptions,
  HygieneCleanResult,
  IpCheckResult,
  KernelInfo,
  LocalApiCheck,
  LocalApiStatus,
  LocalTeamServerConfig,
  LocalTeamServerStatus,
  NetworkAddress,
  Profile,
  ProfileGuardrails,
  ProfileGuardrailsView,
  ProxyView,
  RelayConfig,
  RelayStatus,
  RemoteConsoleConfig,
  RemoteConsoleStatus,
  RunningSessionView,
  SessionTabSummary,
  TeamAuditLog,
  TeamAuditQuery,
  TeamBatchResult,
  TeamBatchRow,
  TeamBatchSelection,
  TeamDevice,
  TeamDeviceStatus,
  TeamHealth,
  TeamInviteBundle,
  TeamLease,
  SnapshotConflict,
  TeamResourceKind,
  TeamResourceMeta,
  TeamResourceSyncResult,
  TeamShareResult,
  TeamStatus,
  TeamSyncAllResult,
  TeamUser,
  UpdateDownloadProgress,
  UpdateTeamMemberInput,
  WebhookConfig
} from './types';

function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

function localTimestamp(): string {
  const now = new Date();
  return new Date(now.getTime() - now.getTimezoneOffset() * 60_000)
    .toISOString().slice(0, 16).replace('T', ' ');
}

// In-browser fallback state when previewing Vite without Tauri host
const fallbackState: AppStateResponse = {
  groups: [],
  profiles: [],
  proxies: [],
  extensions: [],
  settings: {
    theme: 'darkA',
    accent: 'indigo',
    density: 'table',
    uiLang: 'zh-CN',
    kernelVersion: '148.0.7778.215',
    soundCaptchaAlert: true,
    soundMuteAuto: true,
    autoCloseIdle: true,
    defaultStartUrl: 'https://pingip.co/',
    autoCheckUpdate: true,
    autoStartTray: false,
    launchRequireProxy: false,
    launchSingleLock: true,
    dnsBlocklist: true,
    guardWebrtc: true,
    localEncryption: false,
    zeroTelemetry: true,
    ephemeralDefault: false,
    trashDays: 30,
    disableCanvasSpoof: false,
    useSystemFontFallback: true,
    debugLogLevel: 'info'
  },
  runningSessions: [],
  kernels: [
    {
      version: '148.0.7778.215',
      status: 'recommended',
      publishedAt: '2026-06-21T04:34:00Z',
      patchesPublic: true,
      notes: 'M0 全 12 项实测通过，默认稳定内核',
      installed: true,
      executablePath: 'kernel/148.0.7778.215/chrome.exe',
      isDefault: true
    }
  ],
  dataDir: '%LOCALAPPDATA%\\XiyaBrowser\\data',
  dpapiProtected: false
};

export const api = {
  isTauri: isTauriRuntime,

  async getAppVersion(): Promise<string> {
    return isTauriRuntime() ? invoke<string>('get_app_version') : packageVersion;
  },

  async checkAppUpdate(): Promise<AppUpdateStatus> {
    return invoke<AppUpdateStatus>('check_app_update');
  },

  async installAppUpdate(version: string, onProgress: (progress: UpdateDownloadProgress) => void): Promise<string> {
    const progress = new Channel<UpdateDownloadProgress>();
    progress.onmessage = onProgress;
    return invoke<string>('install_app_update', { version, progress });
  },

  async openAppRelease(version?: string): Promise<void> {
    if (!isTauriRuntime()) {
      window.open('https://github.com/LUTAO581314/xiya-browser/releases/latest', '_blank', 'noopener,noreferrer');
      return;
    }
    return invoke<void>('open_app_release', { version: version ?? null });
  },

  async localApiStatus(): Promise<LocalApiStatus> {
    return invoke<LocalApiStatus>('get_local_api');
  },

  async configureLocalApi(enabled: boolean, port: number, allowProxyHosts: string[], allowProxyOrigins: string[]): Promise<LocalApiStatus> {
    return invoke<LocalApiStatus>('configure_local_api', { enabled, port, allowProxyHosts, allowProxyOrigins });
  },

  async rotateLocalApiToken(): Promise<LocalApiStatus> {
    return invoke<LocalApiStatus>('rotate_local_api_token');
  },

  async checkLocalApi(): Promise<LocalApiCheck> {
    return invoke<LocalApiCheck>('check_local_api');
  },

  async setSessionTakeover(session: RunningSessionView, needsHuman: boolean): Promise<void> {
    return invoke('set_session_takeover', { profileId: session.profileId, pid: session.pid, needsHuman });
  },

  async listSessionTabs(profileId: string, pid: number): Promise<SessionTabSummary[]> {
    return invoke<SessionTabSummary[]>('list_session_tabs', { profileId, pid });
  },

  async injectProfileCookies(profileId: string, cookies?: string, url?: string): Promise<number> {
    if (!isTauriRuntime()) throw new Error('Cookie 注入需要在 Tauri 桌面端中执行');
    return invoke<number>('inject_profile_cookies', {
      profileId,
      cookies: cookies?.trim() ? cookies : null,
      url: url?.trim() ? url : null
    });
  },

  async exportProfileCookies(profileId: string, save = false): Promise<ExportedCookies> {
    if (!isTauriRuntime()) throw new Error('Cookie 导出需要在 Tauri 桌面端中执行');
    return invoke<ExportedCookies>('export_profile_cookies', { profileId, save });
  },

  async startCookieBot(config: CookieBotConfig): Promise<CookieBotStatus> {
    if (!isTauriRuntime()) throw new Error('Cookie Bot 需要在 Tauri 桌面端中运行');
    return invoke<CookieBotStatus>('start_cookie_bot', { config });
  },

  async getCookieBotStatus(): Promise<CookieBotStatus> {
    if (!isTauriRuntime()) {
      return { running: false, mode: '', startedAt: null, current: null, cancelRequested: false, targets: [], logs: [] };
    }
    return invoke<CookieBotStatus>('get_cookie_bot_status');
  },

  async stopCookieBot(): Promise<CookieBotStatus> {
    if (!isTauriRuntime()) throw new Error('Cookie Bot 需要在 Tauri 桌面端中运行');
    return invoke<CookieBotStatus>('stop_cookie_bot');
  },

  async getAppState(): Promise<AppStateResponse> {
    if (!isTauriRuntime()) return structuredClone(fallbackState);
    return invoke<AppStateResponse>('get_app_state');
  },

  async saveSettings(settings: AppSettings): Promise<AppSettings> {
    if (!isTauriRuntime()) {
      fallbackState.settings = settings;
      return settings;
    }
    return invoke<AppSettings>('save_settings', { settings });
  },

  async createGroup(name: string): Promise<string[]> {
    if (!isTauriRuntime()) {
      if (!fallbackState.groups.includes(name)) fallbackState.groups.push(name);
      return [...fallbackState.groups];
    }
    return invoke<string[]>('create_group', { name });
  },

  async deleteGroup(name: string): Promise<string[]> {
    if (!isTauriRuntime()) {
      fallbackState.groups = fallbackState.groups.filter((g) => g !== name);
      fallbackState.profiles = fallbackState.profiles.map((p) =>
        p.group === name ? { ...p, group: '' } : p
      );
      return [...fallbackState.groups];
    }
    return invoke<string[]>('delete_group', { name });
  },

  async createProfile(input: CreateProfileInput): Promise<Profile> {
    if (!isTauriRuntime()) {
      const p: Profile = {
        id: 'prof-' + Math.random().toString(36).slice(2, 10),
        uuid: crypto.randomUUID(),
        name: input.name,
        group: input.group || '',
        platform: input.platform || '',
        windowColor: input.windowColor || '#4F46E5',
        tags: input.tags || [],
        note: input.note || '',
        accountUsername: input.accountUsername || '',
        accountPassword: input.accountPassword || '',
        cookies: input.cookies || '',
        seed: input.seed || 100001,
        os: input.os || 'windows',
        osVersion: input.osVersion || '',
        brand: input.brand || 'Chrome',
        brandVersion: input.brandVersion || '',
        userAgent: input.userAgent || '',
        cpuCores: input.cpuCores ?? 8,
        deviceMemory: input.deviceMemory || 16,
        lang: input.lang || 'en-US',
        acceptLang: input.acceptLang || 'en-US,en',
        timezone: input.timezone || 'America/New_York',
        autoTimezoneByIp: input.autoTimezoneByIp ?? true,
        autoLangByIp: input.autoLangByIp ?? true,
        geolocationMode: input.geolocationMode || 'prompt',
        screenWidth: input.screenWidth ?? 0,
        screenHeight: input.screenHeight ?? 0,
        hardwareAcceleration: input.hardwareAcceleration ?? true,
        proxyId: input.proxyId || null,
        extensionIds: input.extensionIds || [],
        startUrl: input.startUrl || '',
        defaultMode: input.defaultMode || 'manual',
        clearOnClose: Boolean(input.clearOnClose),
        disableCanvasSpoof: Boolean(input.disableCanvasSpoof),
        disableWebglSpoof: Boolean(input.disableWebglSpoof),
        disableAudioSpoof: Boolean(input.disableAudioSpoof),
        disableClientRectsSpoof: Boolean(input.disableClientRectsSpoof),
        disableFontSpoof: Boolean(input.disableFontSpoof),
        webrtcPolicy: input.webrtcPolicy || 'disable_non_proxied_udp',
        doNotTrack: input.doNotTrack || 'default',
        webgpuPolicy: input.webgpuPolicy || 'disabled',
        deviceScaleFactor: input.deviceScaleFactor ?? 1,
        portScanProtection: input.portScanProtection ?? true,
        diskEncrypted: false,
        totpSecret: input.totpSecret || null,
        customArgs: '',
        spoofFocusVisibility: input.spoofFocusVisibility ?? true,
        guardrails: {
          enabled: true,
          maxActionsPerHour: 120,
          maxActionsPerDay: 600,
          maxLaunchesPerDay: 24,
          quietHoursEnabled: false,
          activeHourStart: 8,
          activeHourEnd: 23,
          cooldownMinutesOnLimit: 30,
          cooldownUntil: null
        },
        actionLedger: {
          hourBucket: '',
          hourlyActions: 0,
          hourlyByKind: {},
          dayBucket: '',
          dailyActions: 0,
          dailyLaunches: 0,
          lastActionAt: null
        },
        createdAt: localTimestamp(),
        lastLaunch: null,
        sessions: 0,
        runtimeMin: 0,
        recentEvents: ['浏览器预览模式创建']
      };
      fallbackState.profiles.unshift(p);
      return p;
    }
    return invoke<Profile>('create_profile', { input });
  },

  async updateProfile(profileId: string, updates: Partial<Profile>): Promise<Profile> {
    if (!isTauriRuntime()) {
      const index = fallbackState.profiles.findIndex((p) => p.id === profileId);
      if (index < 0) throw new Error('找不到环境');
      const profile = { ...fallbackState.profiles[index], ...updates };
      profile.name = profile.name.trim();
      if (!profile.name) throw new Error('环境名称不能为空');
      fallbackState.profiles[index] = profile;
      return structuredClone(profile);
    }
    return invoke<Profile>('update_profile', { profileId, updates });
  },

  async cloneProfile(profileId: string): Promise<Profile> {
    if (isTauriRuntime()) return invoke<Profile>('clone_profile', { profileId });
    const original = fallbackState.profiles.find((p) => p.id === profileId);
    if (!original) throw new Error('找不到环境');
    const uuid = crypto.randomUUID();
    const names = new Set(fallbackState.profiles.map((p) => p.name));
    const seeds = new Set(fallbackState.profiles.map((p) => p.seed));
    const baseName = `${original.name} - 副本`;
    let name = baseName;
    for (let copy = 2; names.has(name); copy += 1) name = `${baseName} ${copy}`;
    let seed = 100_000 + Math.floor(Math.random() * 900_000);
    for (let attempts = 0; seeds.has(seed); attempts += 1) {
      if (attempts === 900_000) throw new Error('可用环境种子已用完');
      seed = seed === 999_999 ? 100_000 : seed + 1;
    }
    const createdAt = localTimestamp();
    const profile = {
      ...structuredClone(original), id: `prof-${uuid}`, uuid, name, seed, cookies: '',
      createdAt, lastLaunch: null, sessions: 0, runtimeMin: 0,
      recentEvents: [`${createdAt} 克隆环境配置`]
    };
    fallbackState.profiles.unshift(profile);
    return structuredClone(profile);
  },

  async deleteProfile(profileId: string): Promise<void> {
    if (!isTauriRuntime()) {
      fallbackState.profiles = fallbackState.profiles.filter((p) => p.id !== profileId);
      return;
    }
    return invoke<void>('delete_profile', { profileId });
  },

  async deleteProfiles(profileIds: string[]): Promise<void> {
    if (!isTauriRuntime()) {
      const ids = new Set(profileIds);
      fallbackState.profiles = fallbackState.profiles.filter((profile) => !ids.has(profile.id));
      return;
    }
    return invoke<void>('delete_profiles', { profileIds });
  },

  async launchProfile(profileId: string, mode?: string, restartIfRunning = false): Promise<RunningSessionView> {
    if (!isTauriRuntime()) {
      throw new Error('请通过 pnpm tauri dev 或 Xiya Browser 桌面端启动真实内核进程');
    }
    return invoke<RunningSessionView>('launch_profile', { profileId, mode: mode ?? null, restartIfRunning });
  },

  async closeProfile(profileId: string): Promise<boolean> {
    if (!isTauriRuntime()) return false;
    return invoke<boolean>('close_profile', { profileId });
  },

  async listRunning(): Promise<RunningSessionView[]> {
    if (!isTauriRuntime()) return [];
    return invoke<RunningSessionView[]>('list_running');
  },

  async getProfileCliPreview(profileId: string): Promise<string> {
    if (!isTauriRuntime()) return 'chrome.exe --fingerprint=...';
    return invoke<string>('get_profile_cli_preview', { profileId });
  },

  async checkProfileConsistency(profileId: string): Promise<ConsistencyReport> {
    if (!isTauriRuntime()) {
      return { ok: true, warnings: [], autoFixed: [], errors: [] };
    }
    return invoke<ConsistencyReport>('check_profile_consistency', { profileId });
  },

  async getProfileGuardrails(profileId: string): Promise<ProfileGuardrailsView> {
    if (!isTauriRuntime()) {
      const profile = fallbackState.profiles.find((item) => item.id === profileId);
      return {
        profileId,
        guardrails: profile?.guardrails ?? {
          enabled: true,
          maxActionsPerHour: 120,
          maxActionsPerDay: 600,
          maxLaunchesPerDay: 24,
          quietHoursEnabled: false,
          activeHourStart: 8,
          activeHourEnd: 23,
          cooldownMinutesOnLimit: 30,
          cooldownUntil: null
        },
        actionLedger: profile?.actionLedger ?? {
          hourBucket: '',
          hourlyActions: 0,
          hourlyByKind: {},
          dayBucket: '',
          dailyActions: 0,
          dailyLaunches: 0,
          lastActionAt: null
        }
      };
    }
    return invoke<ProfileGuardrailsView>('get_profile_guardrails', { profileId });
  },

  async saveProfileGuardrails(profileId: string, guardrails: ProfileGuardrails): Promise<ProfileGuardrails> {
    if (!isTauriRuntime()) {
      const profile = fallbackState.profiles.find((item) => item.id === profileId);
      if (profile) profile.guardrails = guardrails;
      return guardrails;
    }
    return invoke<ProfileGuardrails>('save_profile_guardrails', { profileId, guardrails });
  },

  async resetProfileCooldown(profileId: string): Promise<ProfileGuardrails> {
    if (!isTauriRuntime()) {
      const profile = fallbackState.profiles.find((item) => item.id === profileId);
      if (profile?.guardrails) profile.guardrails.cooldownUntil = null;
      if (profile?.actionLedger) {
        profile.actionLedger.hourlyActions = 0;
        profile.actionLedger.hourlyByKind = {};
      }
      return profile?.guardrails ?? {
        enabled: true,
        maxActionsPerHour: 120,
        maxActionsPerDay: 600,
        maxLaunchesPerDay: 24,
        quietHoursEnabled: false,
        activeHourStart: 8,
        activeHourEnd: 23,
        cooldownMinutesOnLimit: 30,
        cooldownUntil: null
      };
    }
    return invoke<ProfileGuardrails>('reset_profile_cooldown', { profileId });
  },

  async createProxy(input: CreateProxyInput): Promise<ProxyView> {
    if (!isTauriRuntime()) {
      const px: ProxyView = {
        id: 'px-' + Math.random().toString(36).slice(2, 10),
        label: input.label,
        proxyType: input.proxyType,
        host: input.host,
        port: input.port,
        username: input.username || '',
        hasPassword: Boolean(input.password),
        expectedCountry: (input.expectedCountry || '').toUpperCase(),
        lastCheck: null
      };
      fallbackState.proxies.push(px);
      return px;
    }
    return invoke<ProxyView>('create_proxy', { input });
  },

  async deleteProxy(proxyId: string): Promise<void> {
    if (!isTauriRuntime()) {
      fallbackState.proxies = fallbackState.proxies.filter((p) => p.id !== proxyId);
      fallbackState.profiles = fallbackState.profiles.map((p) =>
        p.proxyId === proxyId ? { ...p, proxyId: null } : p
      );
      return;
    }
    return invoke<void>('delete_proxy', { proxyId });
  },

  async updateProxy(proxyId: string, input: CreateProxyInput): Promise<ProxyView> {
    if (isTauriRuntime()) return invoke<ProxyView>('update_proxy', { proxyId, input });
    const index = fallbackState.proxies.findIndex((proxy) => proxy.id === proxyId);
    if (index < 0) throw new Error('找不到代理');
    const previous = fallbackState.proxies[index];
    const updated: ProxyView = {
      ...previous,
      label: input.label,
      proxyType: input.proxyType,
      host: input.host,
      port: input.port,
      username: input.username || '',
      hasPassword: input.password === undefined ? previous.hasPassword : Boolean(input.password),
      expectedCountry: (input.expectedCountry || '').toUpperCase(),
      lastCheck: null
    };
    fallbackState.proxies[index] = updated;
    return structuredClone(updated);
  },

  async testProxy(proxyId: string): Promise<IpCheckResult> {
    if (!isTauriRuntime()) {
      throw new Error('代理连通性检测需要在 Tauri 桌面端中执行');
    }
    return invoke<IpCheckResult>('test_proxy', { proxyId });
  },

  async listExtensions(): Promise<ExtensionItem[]> {
    if (!isTauriRuntime()) return [...fallbackState.extensions];
    return invoke<ExtensionItem[]>('list_extensions');
  },

  async chooseExtensionFolder(): Promise<string | null> {
    return invoke<string | null>('choose_extension_folder');
  },

  async importExtensionDir(dirPath: string, scope?: string): Promise<ExtensionItem> {
    if (!isTauriRuntime()) {
      throw new Error('本地目录导入需要在 Tauri 桌面端中执行');
    }
    return invoke<ExtensionItem>('import_extension_dir', { dirPath, scope: scope ?? null });
  },

  async updateExtensionScope(extId: string, scope: string, enabled: boolean): Promise<ExtensionItem> {
    if (!isTauriRuntime()) {
      const ext = fallbackState.extensions.find((e) => e.id === extId);
      if (!ext) throw new Error('Not found');
      ext.scope = scope;
      ext.enabled = enabled;
      return ext;
    }
    return invoke<ExtensionItem>('update_extension_scope', { extId, scope, enabled });
  },

  async deleteExtension(extId: string): Promise<void> {
    if (!isTauriRuntime()) {
      fallbackState.extensions = fallbackState.extensions.filter((e) => e.id !== extId);
      return;
    }
    return invoke<void>('delete_extension', { extId });
  },

  async listKernels(): Promise<KernelInfo[]> {
    if (!isTauriRuntime()) return [...fallbackState.kernels];
    return invoke<KernelInfo[]>('list_kernels');
  },

  async openDataDir(): Promise<void> {
    if (!isTauriRuntime()) return;
    return invoke<void>('open_data_dir');
  },

  // ---- M3 团队协作（Team Server）----

  async getTeamStatus(): Promise<TeamStatus> {
    if (!isTauriRuntime()) {
      return {
        enabled: false,
        loggedIn: false,
        serverUrl: '',
        username: '',
        userId: '',
        role: '',
        allowedGroups: [],
        deviceName: '',
        vaultKeySet: false,
        health: null,
        locks: [],
        profiles: [],
        events: [],
        lastError: '浏览器预览模式不会连接 Team Server，请使用 Tauri 桌面端'
      };
    }
    return invoke<TeamStatus>('get_team_status');
  },

  async teamBootstrap(serverUrl: string, username: string, password: string): Promise<TeamStatus> {
    return invoke<TeamStatus>('team_bootstrap', { serverUrl, username, password });
  },

  /** 检测输入框中的 Team Server 地址（不写入持久化配置）。 */
  async teamProbeServer(serverUrl: string): Promise<TeamHealth> {
    if (!isTauriRuntime()) {
      throw new Error('浏览器预览模式不会连接 Team Server，请使用 Tauri 桌面端。');
    }
    return invoke<TeamHealth>('team_probe_server', { serverUrl });
  },

  async teamLogin(serverUrl: string, username: string, password: string): Promise<TeamStatus> {
    return invoke<TeamStatus>('team_login', { serverUrl, username, password });
  },

  async teamLogout(): Promise<TeamStatus> {
    return invoke<TeamStatus>('team_logout');
  },

  async teamGenerateVaultKey(): Promise<string> {
    return invoke<string>('team_generate_vault_key');
  },

  async teamSetVaultKey(vaultKey: string): Promise<TeamStatus> {
    return invoke<TeamStatus>('team_set_vault_key', { vaultKey });
  },

  async teamSyncPull(): Promise<TeamStatus> {
    return invoke<TeamStatus>('team_sync_pull');
  },

  async teamSyncAll(): Promise<TeamSyncAllResult> {
    return invoke<TeamSyncAllResult>('team_sync_all');
  },

  async teamCreateInviteCode(options?: {
    username?: string;
    password?: string;
    serverUrlOverride?: string;
  }): Promise<TeamInviteBundle> {
    return invoke<TeamInviteBundle>('team_create_invite_code', {
      username: options?.username?.trim() ? options.username.trim() : null,
      password: options?.password ?? null,
      serverUrlOverride: options?.serverUrlOverride?.trim() ? options.serverUrlOverride.trim() : null
    });
  },

  async teamAcceptInviteCode(
    inviteCode: string,
    options?: { usernameOverride?: string; passwordOverride?: string }
  ): Promise<TeamSyncAllResult> {
    return invoke<TeamSyncAllResult>('team_accept_invite_code', {
      inviteCode,
      usernameOverride: options?.usernameOverride?.trim() ? options.usernameOverride.trim() : null,
      passwordOverride: options?.passwordOverride ?? null
    });
  },

  async teamShareProfiles(profileIds: string[], group?: string): Promise<TeamShareResult> {
    return invoke<TeamShareResult>('team_share_profiles', {
      profileIds,
      group: group?.trim() ? group.trim() : null
    });
  },

  async teamUnshareResource(
    kind: TeamResourceKind | 'stateful_profile',
    resourceId: string
  ): Promise<void> {
    return invoke<void>('team_unshare_resource', { kind, resourceId });
  },

  async teamPushProfile(profileId: string): Promise<string> {
    return invoke<string>('team_push_profile', { profileId });
  },

  async listTeamResources(): Promise<TeamResourceMeta[]> {
    return invoke<TeamResourceMeta[]>('team_list_resources');
  },

  async publishTeamResource(kind: TeamResourceKind, resourceId: string, group: string): Promise<TeamResourceMeta> {
    return invoke<TeamResourceMeta>('team_publish_resource', { kind, resourceId, group });
  },

  async syncTeamResources(): Promise<TeamResourceSyncResult> {
    return invoke<TeamResourceSyncResult>('team_sync_resources');
  },

  async getOwnTeamDevice(): Promise<TeamDeviceStatus | null> {
    return invoke<TeamDeviceStatus | null>('team_get_own_device');
  },

  async requestTeamDevice(): Promise<TeamDeviceStatus> {
    return invoke<TeamDeviceStatus>('team_request_device');
  },

  async listTeamDevices(): Promise<TeamDevice[]> {
    return invoke<TeamDevice[]>('team_list_devices');
  },

  async approveTeamDevice(deviceId: string, expectedRevision: number, pairingCode: string): Promise<TeamDevice> {
    return invoke<TeamDevice>('team_approve_device', { deviceId, expectedRevision, pairingCode });
  },

  async previewTeamBatch(group: string): Promise<TeamBatchRow[]> {
    return invoke<TeamBatchRow[]>('team_preview_batch', { group });
  },

  async republishTeamGroup(group: string, selected: TeamBatchSelection[]): Promise<TeamBatchResult> {
    return invoke<TeamBatchResult>('team_republish_group', { group, selected });
  },

  async teamListMembers(): Promise<TeamUser[]> {
    return invoke<TeamUser[]>('team_list_members');
  },

  async teamCreateMember(input: CreateTeamMemberInput): Promise<TeamUser[]> {
    return invoke<TeamUser[]>('team_create_member', { input });
  },

  async teamUpdateMember(memberId: string, input: UpdateTeamMemberInput): Promise<TeamUser[]> {
    return invoke<TeamUser[]>('team_update_member', { memberId, input });
  },

  async teamListLocks(): Promise<TeamLease[]> {
    return invoke<TeamLease[]>('team_list_locks');
  },

  async teamSnapshotConflicts(): Promise<SnapshotConflict[]> {
    return invoke<SnapshotConflict[]>('team_snapshot_conflicts');
  },

  async teamResolveSnapshotConflict(profileId: string, strategy: 'use_team' | 'keep_local'): Promise<string> {
    return invoke<string>('team_resolve_snapshot_conflict', { profileId, strategy });
  },

  async teamForceUnlock(profileId: string): Promise<TeamLease[]> {
    return invoke<TeamLease[]>('team_force_unlock', { profileId });
  },

  async teamListAuditLogs(query?: TeamAuditQuery): Promise<TeamAuditLog[]> {
    return invoke<TeamAuditLog[]>('team_list_audit_logs', {
      action: query?.action ?? null,
      targetId: query?.targetId ?? null,
      actor: query?.actor ?? null,
      limit: query?.limit ?? null
    });
  },

  // ---- M4 远程监工与手机告警推送（Webhook）----

  async getRemoteConsole(): Promise<RemoteConsoleStatus> {
    if (!isTauriRuntime()) {
      return {
        enabled: false,
        bindHost: '127.0.0.1',
        port: 18950,
        accessToken: '',
        publicBaseUrl: '',
        allowCredentialCopy: false,
        running: false,
        online: 0,
        accessUrl: null,
        accessUrls: [],
        error: '浏览器预览模式不会启动远程监工服务，请使用 Tauri 桌面端',
        networkAddresses: []
      };
    }
    return invoke<RemoteConsoleStatus>('get_remote_console');
  },

  async saveRemoteConsole(config: RemoteConsoleConfig): Promise<RemoteConsoleStatus> {
    if (!isTauriRuntime()) throw new Error('远程监工需要在 Tauri 桌面端中配置');
    return invoke<RemoteConsoleStatus>('save_remote_console', { config });
  },

  async rotateRemoteConsoleToken(): Promise<RemoteConsoleStatus> {
    if (!isTauriRuntime()) throw new Error('远程监工需要在 Tauri 桌面端中配置');
    return invoke<RemoteConsoleStatus>('rotate_remote_console_token');
  },

  async listNetworkAddresses(): Promise<NetworkAddress[]> {
    if (!isTauriRuntime()) return [];
    return invoke<NetworkAddress[]>('list_network_addresses');
  },

  // ---- 经 Team Server 反向中继 ----

  async getRelayStatus(): Promise<RelayStatus> {
    if (!isTauriRuntime()) {
      return {
        enabled: false,
        hostId: '',
        running: false,
        connected: false,
        reconnects: 0,
        lastError: '浏览器预览模式不会连接 Team Server 中继，请使用 Tauri 桌面端',
        relayUrl: null
      };
    }
    return invoke<RelayStatus>('get_relay_status');
  },

  async saveRelayConfig(config: RelayConfig): Promise<RelayStatus> {
    if (!isTauriRuntime()) throw new Error('反向中继需要在 Tauri 桌面端中配置');
    return invoke<RelayStatus>('save_relay_config', { config });
  },

  async getWebhookConfig(): Promise<WebhookConfig> {
    if (!isTauriRuntime()) {
      return { enabled: false, provider: 'feishu', url: '', chatId: '', secret: '' };
    }
    return invoke<WebhookConfig>('get_webhook_config');
  },

  async saveWebhookConfig(config: WebhookConfig): Promise<WebhookConfig> {
    if (!isTauriRuntime()) throw new Error('手机告警推送需要在 Tauri 桌面端中配置');
    return invoke<WebhookConfig>('save_webhook_config', { config });
  },

  async testWebhook(): Promise<string> {
    if (!isTauriRuntime()) throw new Error('手机告警推送需要在 Tauri 桌面端中配置');
    return invoke<string>('test_webhook');
  },

  // ---- 本机内嵌 Team Server ----

  async getLocalTeamServer(): Promise<LocalTeamServerStatus> {
    if (!isTauriRuntime()) {
      return {
        enabled: false,
        running: false,
        bindHost: '0.0.0.0',
        port: 18900,
        version: '0.7.0',
        localUrl: 'http://127.0.0.1:18900',
        lanUrls: [],
        dataDir: '%LOCALAPPDATA%\\XiyaBrowser\\data\\team-server',
        error: null,
        networkAddresses: []
      };
    }
    return invoke<LocalTeamServerStatus>('get_local_team_server');
  },

  async saveLocalTeamServer(config: LocalTeamServerConfig): Promise<LocalTeamServerStatus> {
    if (!isTauriRuntime()) {
      throw new Error('本机运行 Team 服务需要在 Tauri 桌面端中执行');
    }
    return invoke<LocalTeamServerStatus>('save_local_team_server', { config });
  },

  // ---- 环境清洗与自检 ----

  async inspectEnvironmentHealth(): Promise<EnvironmentHealthReport> {
    if (!isTauriRuntime()) {
      return {
        checkedAt: localTimestamp(),
        overall: 'ok',
        totalProfiles: fallbackState.profiles.length,
        runningProfiles: 0,
        reclaimableBytes: 0,
        duplicateSeedCount: 0,
        staleLockCount: 0,
        orphanDirCount: 0,
        brokenRefCount: 0,
        items: [
          {
            id: 'kernel',
            title: '指纹内核与防泄露门禁',
            level: 'ok',
            summary: 'FingerprintChromium 148.0.7778.215 就绪',
            details: ['WebRTC 防泄露已开启（--disable-non-proxied-udp）']
          }
        ]
      };
    }
    return invoke<EnvironmentHealthReport>('inspect_environment_health');
  },

  async cleanEnvironmentHygiene(options: HygieneCleanOptions): Promise<HygieneCleanResult> {
    if (!isTauriRuntime()) {
      throw new Error('环境清洗需要在 Tauri 桌面端中执行');
    }
    return invoke<HygieneCleanResult>('clean_environment_hygiene', { options });
  },

  // ---- 团队协同中心（频道沟通 & 待发作品/视频派单池）----

  async chooseMediaFiles(): Promise<string[]> {
    if (!isTauriRuntime()) return [];
    return invoke<string[]>('choose_media_files');
  },

  async teamHubOverview(options?: {
    group?: string | null;
    status?: string | null;
    sinceMessageId?: number | null;
  }): Promise<HubOverview> {
    if (!isTauriRuntime()) {
      return {
        messages: [],
        posts: [],
        stats: {
          activeMediaBytes: 0,
          activeMediaCount: 0,
          pendingMediaBytes: 0,
          publishedMediaBytes: 0,
          purgedMediaCount: 0,
          mediaPoolMaxBytes: 5 * 1024 * 1024 * 1024,
          maxMediaBytes: 250 * 1024 * 1024,
          mediaRetentionHours: 72,
          pendingPostCount: 0,
          claimedPostCount: 0,
          publishedPostCount: 0,
          needsReviewPostCount: 0
        }
      };
    }
    return invoke<HubOverview>('team_hub_overview', {
      group: options?.group?.trim() ? options.group.trim() : null,
      status: options?.status?.trim() ? options.status.trim() : null,
      sinceMessageId: options?.sinceMessageId ?? null
    });
  },

  async teamSendHubMessage(
    channelGroup: string,
    body: string,
    postId?: string | null
  ): Promise<HubMessage> {
    if (!isTauriRuntime()) {
      throw new Error('团队频道消息需要在 Tauri 桌面端中发送');
    }
    return invoke<HubMessage>('team_send_hub_message', {
      channelGroup,
      body,
      postId: postId?.trim() ? postId.trim() : null
    });
  },

  async teamUploadHubMedia(filePath: string, group: string): Promise<HubMediaMeta> {
    if (!isTauriRuntime()) {
      throw new Error('流式媒体上传需要在 Tauri 桌面端中执行');
    }
    return invoke<HubMediaMeta>('team_upload_hub_media', { filePath, group });
  },

  async teamCreateHubPost(input: CreateHubPostInput): Promise<HubPost> {
    if (!isTauriRuntime()) {
      throw new Error('发布待发作品需要在 Tauri 桌面端中执行');
    }
    return invoke<HubPost>('team_create_hub_post', { input });
  },

  async teamUpdateHubPostStatus(
    postId: string,
    status: string,
    options?: {
      profileId?: string | null;
      publishedUrl?: string | null;
      note?: string | null;
    }
  ): Promise<HubPost> {
    if (!isTauriRuntime()) {
      throw new Error('更新作品状态需要在 Tauri 桌面端中执行');
    }
    return invoke<HubPost>('team_update_hub_post_status', {
      postId,
      status,
      profileId: options?.profileId?.trim() ? options.profileId.trim() : null,
      publishedUrl: options?.publishedUrl?.trim() ? options.publishedUrl.trim() : null,
      note: options?.note?.trim() ? options.note.trim() : null
    });
  },

  async teamDeleteHubPost(postId: string): Promise<void> {
    if (!isTauriRuntime()) {
      throw new Error('删除协同作品需要在 Tauri 桌面端中执行');
    }
    return invoke<void>('team_delete_hub_post', { postId });
  },

  async teamDownloadHubMedia(
    mediaId: string,
    options?: {
      postId?: string | null;
      claimForProfileId?: string | null;
      saveAsPath?: string | null;
    }
  ): Promise<HubDownloadedMedia> {
    if (!isTauriRuntime()) {
      throw new Error('下载团队媒体文件需要在 Tauri 桌面端中执行');
    }
    return invoke<HubDownloadedMedia>('team_download_hub_media', {
      postId: options?.postId?.trim() ? options.postId.trim() : null,
      mediaId,
      claimForProfileId: options?.claimForProfileId?.trim() ? options.claimForProfileId.trim() : null,
      saveAsPath: options?.saveAsPath?.trim() ? options.saveAsPath.trim() : null
    });
  },

  async teamPurgePublishedMedia(): Promise<HubPurgeResult> {
    if (!isTauriRuntime()) {
      throw new Error('清理已发布媒体空间需要在 Tauri 桌面端中执行');
    }
    return invoke<HubPurgeResult>('team_purge_published_media');
  },

  // VMOS Edge K30 边缘实机管理接口
  async k30ListHosts(): Promise<import('./components/k30/edgeUtils').K30HostConfig[]> {
    if (!isTauriRuntime()) return [];
    return invoke('k30_list_hosts');
  },

  async k30SaveHost(
    input: import('./components/k30/edgeUtils').K30HostConfig
  ): Promise<import('./components/k30/edgeUtils').K30HostConfig[]> {
    if (!isTauriRuntime()) throw new Error('管理 K30 宿主机需要在 Tauri 桌面端中执行');
    return invoke('k30_save_host', { input });
  },

  async k30DeleteHost(
    hostId: string
  ): Promise<import('./components/k30/edgeUtils').K30HostConfig[]> {
    if (!isTauriRuntime()) throw new Error('管理 K30 宿主机需要在 Tauri 桌面端中执行');
    return invoke('k30_delete_host', { hostId });
  },

  async k30HostOverview(
    hostId?: string | null
  ): Promise<import('./components/k30/edgeUtils').K30HostOverview> {
    if (!isTauriRuntime()) throw new Error('查询 K30 状态需要在 Tauri 桌面端中执行');
    return invoke('k30_host_overview', { hostId: hostId ?? null });
  },

  async k30ListImages(hostId?: string | null): Promise<unknown[]> {
    if (!isTauriRuntime()) return [];
    return invoke('k30_list_images', { hostId: hostId ?? null });
  },

  async k30ListAdi(hostId?: string | null): Promise<unknown[]> {
    if (!isTauriRuntime()) return [];
    return invoke('k30_list_adi', { hostId: hostId ?? null });
  },

  async k30ListInstances(hostId?: string | null): Promise<Record<string, unknown>[]> {
    if (!isTauriRuntime()) return [];
    return invoke('k30_list_instances', { hostId: hostId ?? null });
  },

  async k30CreateInstance(
    hostId: string | null | undefined,
    input: import('./components/k30/edgeUtils').K30CreateInstanceInput
  ): Promise<Record<string, unknown>> {
    if (!isTauriRuntime()) throw new Error('创建 K30 云机需要在 Tauri 桌面端中执行');
    return invoke('k30_create_instance', { hostId: hostId ?? null, input });
  },

  async k30CloneInstance(
    hostId: string | null | undefined,
    input: { dbId: string; userName: string; count: number; updateProp?: boolean }
  ): Promise<Record<string, unknown>> {
    if (!isTauriRuntime()) throw new Error('克隆 K30 云机需要在 Tauri 桌面端中执行');
    return invoke('k30_clone_instance', { hostId: hostId ?? null, input });
  },

  async k30InstanceAction(
    hostId: string | null | undefined,
    action: import('./components/k30/edgeUtils').K30InstanceAction,
    dbIds: string[]
  ): Promise<Record<string, unknown>> {
    if (!isTauriRuntime()) throw new Error('操作 K30 云机需要在 Tauri 桌面端中执行');
    return invoke('k30_instance_action', { hostId: hostId ?? null, action, dbIds });
  },

  async k30AdbInfo(hostId: string | null | undefined, dbId: string): Promise<Record<string, unknown>> {
    if (!isTauriRuntime()) throw new Error('获取 ADB 信息需要在 Tauri 桌面端中执行');
    return invoke('k30_adb_info', { hostId: hostId ?? null, dbId });
  },

  async k30Screenshot(
    hostId: string | null | undefined,
    dbId: string
  ): Promise<Record<string, unknown>> {
    if (!isTauriRuntime()) throw new Error('获取 K30 截图需要在 Tauri 桌面端中执行');
    return invoke('k30_screenshot', { hostId: hostId ?? null, dbId });
  },

  async k30ProxyGet(hostId: string | null | undefined, dbId: string): Promise<Record<string, unknown>> {
    if (!isTauriRuntime()) throw new Error('查询 K30 代理需要在 Tauri 桌面端中执行');
    return invoke('k30_proxy_get', { hostId: hostId ?? null, dbId });
  },

  async k30ProxyProbeEgress(
    hostId: string | null | undefined,
    dbId: string
  ): Promise<import('./components/k30/edgeUtils').K30ProxyProbeResult> {
    if (!isTauriRuntime()) throw new Error('出网拨测需要在 Tauri 桌面端中执行');
    return invoke('k30_proxy_probe_egress', { hostId: hostId ?? null, dbId });
  },

  async k30ProxySet(
    hostId: string | null | undefined,
    dbId: string,
    request: import('./components/k30/edgeUtils').K30ProxyRequest
  ): Promise<Record<string, unknown>> {
    if (!isTauriRuntime()) throw new Error('设置 K30 代理需要在 Tauri 桌面端中执行');
    return invoke('k30_proxy_set', { hostId: hostId ?? null, dbId, request });
  },

  async k30ProxySetFromXiya(
    hostId: string | null | undefined,
    dbId: string,
    proxyId: string,
    transitProxyId?: string | null,
    bypassIpList?: string[],
    bypassDomainList?: string[]
  ): Promise<Record<string, unknown>> {
    if (!isTauriRuntime()) throw new Error('从 Xiya 代理库绑定需要在 Tauri 桌面端中执行');
    return invoke('k30_proxy_set_from_xiya', {
      hostId: hostId ?? null,
      dbId,
      proxyId,
      transitProxyId: transitProxyId ?? null,
      bypassIpList: bypassIpList ?? [],
      bypassDomainList: bypassDomainList ?? []
    });
  },

  async k30ProxyStop(
    hostId: string | null | undefined,
    dbId: string,
    legacy = false
  ): Promise<Record<string, unknown>> {
    if (!isTauriRuntime()) throw new Error('停止 K30 代理需要在 Tauri 桌面端中执行');
    return invoke('k30_proxy_stop', { hostId: hostId ?? null, dbId, legacy });
  },

  async k30ProxySwitchFromLegacy(
    hostId: string | null | undefined,
    dbId: string,
    request: import('./components/k30/edgeUtils').K30ProxyRequest
  ): Promise<Record<string, unknown>> {
    if (!isTauriRuntime()) throw new Error('切换 K30 代理引擎需要在 Tauri 桌面端中执行');
    return invoke('k30_proxy_switch_from_legacy', { hostId: hostId ?? null, dbId, request });
  },

  async k30ControlForward(
    hostId: string | null | undefined,
    dbId: string,
    method: string,
    apiPath: string,
    body?: Record<string, unknown> | null
  ): Promise<Record<string, unknown>> {
    if (!isTauriRuntime()) throw new Error('调用 K30 Control API 需要在 Tauri 桌面端中执行');
    return invoke('k30_control_forward', {
      hostId: hostId ?? null,
      dbId,
      method,
      apiPath,
      body: body ?? null
    });
  },

  async k30FetchSubscription(url: string): Promise<string> {
    if (!isTauriRuntime()) throw new Error('拉取 VPN 订阅需要在 Tauri 桌面端中执行');
    return invoke<string>('k30_fetch_subscription', { url });
  },

  async k30FetchSubscriptionMeta(
    url: string
  ): Promise<import('./utils/vpnParser').SubscriptionFetchMeta> {
    if (!isTauriRuntime()) throw new Error('拉取 VPN 订阅需要在 Tauri 桌面端中执行');
    return invoke('k30_fetch_subscription_meta', { url });
  },

  async k30ListVpnNodes(): Promise<import('./utils/vpnParser').K30VpnNode[]> {
    if (!isTauriRuntime()) return [];
    return invoke('k30_list_vpn_nodes');
  },

  async k30SaveVpnNodes(
    nodes: import('./utils/vpnParser').K30VpnNode[]
  ): Promise<import('./utils/vpnParser').K30VpnNode[]> {
    if (!isTauriRuntime()) throw new Error('保存 VPN 节点需要在 Tauri 桌面端中执行');
    return invoke('k30_save_vpn_nodes', { nodes });
  },

  async k30DeleteVpnNode(
    nodeId: string
  ): Promise<import('./utils/vpnParser').K30VpnNode[]> {
    if (!isTauriRuntime()) throw new Error('删除 VPN 节点需要在 Tauri 桌面端中执行');
    return invoke('k30_delete_vpn_node', { nodeId });
  },

  async k30ListVpnSubscriptions(): Promise<import('./utils/vpnParser').K30VpnSubscription[]> {
    if (!isTauriRuntime()) return [];
    return invoke('k30_list_vpn_subscriptions');
  },

  async k30SaveVpnSubscription(
    subscription: import('./utils/vpnParser').K30VpnSubscription,
    nodes: import('./utils/vpnParser').K30VpnNode[]
  ): Promise<{
    subscriptions: import('./utils/vpnParser').K30VpnSubscription[];
    nodes: import('./utils/vpnParser').K30VpnNode[];
  }> {
    if (!isTauriRuntime()) throw new Error('保存 VPN 订阅需要在 Tauri 桌面端中执行');
    return invoke('k30_save_vpn_subscription', { subscription, nodes });
  },

  async k30DeleteVpnSubscription(subscriptionId: string): Promise<{
    subscriptions: import('./utils/vpnParser').K30VpnSubscription[];
    nodes: import('./utils/vpnParser').K30VpnNode[];
  }> {
    if (!isTauriRuntime()) throw new Error('删除 VPN 订阅需要在 Tauri 桌面端中执行');
    return invoke('k30_delete_vpn_subscription', { subscriptionId });
  },

  async k30TestVpnNodes(
    nodeIds?: string[]
  ): Promise<import('./utils/vpnParser').K30VpnNode[]> {
    if (!isTauriRuntime()) throw new Error('节点测速需要在 Tauri 桌面端中执行');
    return invoke('k30_test_vpn_nodes', { nodeIds: nodeIds ?? null });
  },

  async k30GetGlobalDefaultProxy(): Promise<
    import('./utils/vpnParser').K30GlobalDefaultProxy | null
  > {
    if (!isTauriRuntime()) return null;
    return invoke('k30_get_global_default_proxy');
  },

  async k30SetGlobalDefaultProxy(
    defaultProxy: import('./utils/vpnParser').K30GlobalDefaultProxy | null
  ): Promise<import('./utils/vpnParser').K30GlobalDefaultProxy | null> {
    if (!isTauriRuntime()) throw new Error('设置全局默认节点需要在 Tauri 桌面端中执行');
    return invoke('k30_set_global_default_proxy', { defaultProxy });
  },

  async k30ExecShell(hostId: string | undefined, dbId: string, cmd: string): Promise<unknown> {
    if (!isTauriRuntime()) throw new Error('执行命令需要在 Tauri 桌面端中执行');
    return invoke('k30_exec_shell', { hostId: hostId ?? null, dbId, cmd });
  },

  async k30GpsInject(
    hostId: string | undefined,
    dbId: string,
    payload: {
      latitude: number;
      longitude: number;
      altitude?: number;
      speed?: number;
      bearing?: number;
      horizontalAccuracyMeters?: number;
    }
  ): Promise<unknown> {
    if (!isTauriRuntime()) throw new Error('修改位置需要在 Tauri 桌面端中执行');
    return invoke('k30_gps_inject', { hostId: hostId ?? null, dbId, payload });
  },

  async k30InstallApkBatch(
    hostId: string | undefined,
    dbIds: string[],
    url: string
  ): Promise<unknown> {
    if (!isTauriRuntime()) throw new Error('批量安装 APK 需要在 Tauri 桌面端中执行');
    return invoke('k30_install_apk_batch', { hostId: hostId ?? null, dbIds, url });
  },

  async k30UploadFileBatch(
    hostId: string | undefined,
    dbIds: string[],
    url: string,
    path?: string
  ): Promise<unknown> {
    if (!isTauriRuntime()) throw new Error('批量上传文件需要在 Tauri 桌面端中执行');
    return invoke('k30_upload_file_batch', {
      hostId: hostId ?? null,
      dbIds,
      url,
      path: path ?? null
    });
  },

  async k30UpdateUserProp(
    hostId: string | undefined,
    dbIds: string[],
    userProp: Record<string, unknown> | string,
    isRestart?: boolean
  ): Promise<unknown> {
    if (!isTauriRuntime()) throw new Error('修改系统属性需要在 Tauri 桌面端中执行');
    return invoke('k30_update_user_prop', {
      hostId: hostId ?? null,
      dbIds,
      userProp,
      isRestart: Boolean(isRestart)
    });
  },

  async k30OpenStreamSession(
    hostId: string | null | undefined,
    dbId: string,
    touchOnly = false
  ): Promise<import('./components/k30/edgeUtils').K30StreamSessionInfo> {
    if (!isTauriRuntime()) throw new Error('建立 K30 实时投屏会话需要在 Tauri 桌面端中执行');
    return invoke('k30_open_stream_session', {
      hostId: hostId ?? null,
      dbId,
      touchOnly
    });
  },

  async k30CloseStreamSession(sessionId: string): Promise<boolean> {
    if (!isTauriRuntime()) return false;
    return invoke('k30_close_stream_session', { sessionId });
  },

  async k30ListStreamSessions(): Promise<
    import('./components/k30/edgeUtils').K30StreamSessionInfo[]
  > {
    if (!isTauriRuntime()) return [];
    return invoke('k30_list_stream_sessions');
  }
};
