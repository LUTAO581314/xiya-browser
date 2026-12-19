import { invoke } from '@tauri-apps/api/core';
import type {
  ConsistencyReport,
  CookieBotConfig,
  CookieBotStatus,
  CreateProfileInput,
  ExportedCookies,
  Profile,
  ProfileGuardrails,
  ProfileGuardrailsView,
  RunningSessionView,
  SessionTabSummary
} from '../types';
import { fallbackState, isTauriRuntime, localTimestamp } from './shared';

export async function setSessionTakeover(session: RunningSessionView, needsHuman: boolean): Promise<void> {
  return invoke('set_session_takeover', { profileId: session.profileId, pid: session.pid, needsHuman });
}

export async function listSessionTabs(profileId: string, pid: number): Promise<SessionTabSummary[]> {
  return invoke<SessionTabSummary[]>('list_session_tabs', { profileId, pid });
}

export async function injectProfileCookies(profileId: string, cookies?: string, url?: string): Promise<number> {
  if (!isTauriRuntime()) throw new Error('Cookie 注入需要在 Tauri 桌面端中执行');
  return invoke<number>('inject_profile_cookies', {
    profileId,
    cookies: cookies?.trim() ? cookies : null,
    url: url?.trim() ? url : null
  });
}

export async function exportProfileCookies(profileId: string, save = false): Promise<ExportedCookies> {
  if (!isTauriRuntime()) throw new Error('Cookie 导出需要在 Tauri 桌面端中执行');
  return invoke<ExportedCookies>('export_profile_cookies', { profileId, save });
}

export async function startCookieBot(config: CookieBotConfig): Promise<CookieBotStatus> {
  if (!isTauriRuntime()) throw new Error('Cookie Bot 需要在 Tauri 桌面端中运行');
  return invoke<CookieBotStatus>('start_cookie_bot', { config });
}

export async function getCookieBotStatus(): Promise<CookieBotStatus> {
  if (!isTauriRuntime()) {
    return { running: false, mode: '', startedAt: null, current: null, cancelRequested: false, targets: [], logs: [] };
  }
  return invoke<CookieBotStatus>('get_cookie_bot_status');
}

export async function stopCookieBot(): Promise<CookieBotStatus> {
  if (!isTauriRuntime()) throw new Error('Cookie Bot 需要在 Tauri 桌面端中运行');
  return invoke<CookieBotStatus>('stop_cookie_bot');
}

export async function createGroup(name: string): Promise<string[]> {
  if (!isTauriRuntime()) {
    if (!fallbackState.groups.includes(name)) fallbackState.groups.push(name);
    return [...fallbackState.groups];
  }
  return invoke<string[]>('create_group', { name });
}

export async function deleteGroup(name: string): Promise<string[]> {
  if (!isTauriRuntime()) {
    fallbackState.groups = fallbackState.groups.filter((g) => g !== name);
    fallbackState.profiles = fallbackState.profiles.map((p) =>
      p.group === name ? { ...p, group: '' } : p
    );
    return [...fallbackState.groups];
  }
  return invoke<string[]>('delete_group', { name });
}

export async function createProfile(input: CreateProfileInput): Promise<Profile> {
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
}

export async function updateProfile(profileId: string, updates: Partial<Profile>): Promise<Profile> {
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
}

export async function cloneProfile(profileId: string): Promise<Profile> {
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
}

export async function deleteProfile(profileId: string): Promise<void> {
  if (!isTauriRuntime()) {
    fallbackState.profiles = fallbackState.profiles.filter((p) => p.id !== profileId);
    return;
  }
  return invoke<void>('delete_profile', { profileId });
}

export async function deleteProfiles(profileIds: string[]): Promise<void> {
  if (!isTauriRuntime()) {
    const ids = new Set(profileIds);
    fallbackState.profiles = fallbackState.profiles.filter((profile) => !ids.has(profile.id));
    return;
  }
  return invoke<void>('delete_profiles', { profileIds });
}

export async function launchProfile(profileId: string, mode?: string, restartIfRunning = false): Promise<RunningSessionView> {
  if (!isTauriRuntime()) {
    throw new Error('请通过 pnpm tauri dev 或 Xiya Browser 桌面端启动真实内核进程');
  }
  return invoke<RunningSessionView>('launch_profile', { profileId, mode: mode ?? null, restartIfRunning });
}

export async function closeProfile(profileId: string): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  return invoke<boolean>('close_profile', { profileId });
}

export async function listRunning(): Promise<RunningSessionView[]> {
  if (!isTauriRuntime()) return [];
  return invoke<RunningSessionView[]>('list_running');
}

export async function getProfileCliPreview(profileId: string): Promise<string> {
  if (!isTauriRuntime()) return 'chrome.exe --fingerprint=...';
  return invoke<string>('get_profile_cli_preview', { profileId });
}

export async function checkProfileConsistency(profileId: string): Promise<ConsistencyReport> {
  if (!isTauriRuntime()) {
    return { ok: true, warnings: [], autoFixed: [], errors: [] };
  }
  return invoke<ConsistencyReport>('check_profile_consistency', { profileId });
}

export async function getProfileGuardrails(profileId: string): Promise<ProfileGuardrailsView> {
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
}

export async function saveProfileGuardrails(profileId: string, guardrails: ProfileGuardrails): Promise<ProfileGuardrails> {
  if (!isTauriRuntime()) {
    const profile = fallbackState.profiles.find((item) => item.id === profileId);
    if (profile) profile.guardrails = guardrails;
    return guardrails;
  }
  return invoke<ProfileGuardrails>('save_profile_guardrails', { profileId, guardrails });
}

export async function resetProfileCooldown(profileId: string): Promise<ProfileGuardrails> {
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
}
