import type { AppStateResponse } from '../types';

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export function localTimestamp(): string {
  const now = new Date();
  return new Date(now.getTime() - now.getTimezoneOffset() * 60_000)
    .toISOString().slice(0, 16).replace('T', ' ');
}

// In-browser fallback state when previewing Vite without Tauri host
export const fallbackState: AppStateResponse = {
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
  dpapiProtected: false,
  // Web preview has no Tauri backend; desktop builds receive the live count from get_app_state.
  mcpToolCount: 41
};
