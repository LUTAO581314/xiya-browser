import { api } from '../api';
import type { IpCheckResult, ProfileGuardrails, ProxyView } from '../types';
import { inferProxyCountry, normalizeCountryCode } from './proxyParser';

export const BRAND_OPTIONS = ['Chrome', 'Edge'] as const;

export const DEFAULT_PROFILE_GUARDRAILS: ProfileGuardrails = {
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

export const OS_OPTIONS: Array<{ value: string; label: string; versionPlaceholder: string }> = [
  { value: 'windows', label: 'Windows', versionPlaceholder: '如 10.0.0 / 15.0.0 / 19.0.0（留空随种子自动）' },
  { value: 'macos', label: 'macOS', versionPlaceholder: '如 15.2.0（留空自动）' },
  { value: 'linux', label: 'Linux', versionPlaceholder: '留空自动' }
];

export const CPU_CORE_OPTIONS: Array<{ value: number; label: string }> = [
  { value: 0, label: '跟随种子自动' },
  { value: 2, label: '2 核' },
  { value: 4, label: '4 核' },
  { value: 6, label: '6 核' },
  { value: 8, label: '8 核' },
  { value: 12, label: '12 核' },
  { value: 16, label: '16 核' }
];

export const RESOLUTION_PRESETS: Array<{ label: string; width: number; height: number }> = [
  { label: '默认窗口尺寸', width: 0, height: 0 },
  { label: '1920 × 1080 (FHD)', width: 1920, height: 1080 },
  { label: '1440 × 900', width: 1440, height: 900 },
  { label: '1366 × 768', width: 1366, height: 768 },
  { label: '1280 × 800', width: 1280, height: 800 },
  { label: '2560 × 1440 (2K)', width: 2560, height: 1440 }
];

export const WEBRTC_OPTIONS: Array<{ value: string; label: string }> = [
  { value: 'disable_non_proxied_udp', label: '防泄露（禁用非代理 UDP）' },
  { value: 'proxy_only', label: '仅代理严格模式' },
  { value: 'default', label: '跟随全局 / 默认' }
];

export const GEO_OPTIONS: Array<{ value: string; label: string }> = [
  { value: 'prompt', label: '询问' },
  { value: 'block', label: '禁止' },
  { value: 'allow', label: '允许' }
];

export const DNT_OPTIONS: Array<{ value: string; label: string }> = [
  { value: 'default', label: '默认' },
  { value: 'on', label: '开启' },
  { value: 'off', label: '关闭' }
];

export const WEBGPU_OPTIONS: Array<{ value: string; label: string }> = [
  { value: 'disabled', label: '拦截真实适配器（推荐，防显卡与 WebGL 矛盾）' },
  { value: 'passthrough', label: '透传物理 GPU（仅当关闭 WebGL 伪装时可选）' }
];

export const DEVICE_SCALE_OPTIONS: Array<{ value: number; label: string }> = [
  { value: 1, label: '1.0x（标准 100%，推荐）' },
  { value: 1.25, label: '1.25x（常见笔记本缩放）' },
  { value: 1.5, label: '1.5x（高清笔记本缩放）' },
  { value: 2, label: '2.0x（Retina / 4K 高分屏）' },
  { value: 0, label: '跟随系统当前缩放（谨慎）' }
];

export type SpoofDisableField =
  | 'disableCanvasSpoof'
  | 'disableWebglSpoof'
  | 'disableAudioSpoof'
  | 'disableClientRectsSpoof'
  | 'disableFontSpoof';

export const SPOOF_MODULES: Array<{ key: SpoofDisableField; label: string; cliToken: string }> = [
  { key: 'disableCanvasSpoof', label: 'Canvas 指纹', cliToken: 'canvas' },
  { key: 'disableWebglSpoof', label: 'WebGL 图像与元数据', cliToken: 'gpu' },
  { key: 'disableAudioSpoof', label: 'AudioContext 音频', cliToken: 'audio' },
  { key: 'disableClientRectsSpoof', label: 'ClientRects 矩形', cliToken: 'clientrects' },
  { key: 'disableFontSpoof', label: '系统字体枚举', cliToken: 'font' }
];

export const COUNTRY_LOCALE_MAP: Record<
  string,
  { lang: string; acceptLang: string; fallbackTimezone: string }
> = {
  US: { lang: 'en-US', acceptLang: 'en-US,en', fallbackTimezone: 'America/New_York' },
  GB: { lang: 'en-GB', acceptLang: 'en-GB,en-US,en', fallbackTimezone: 'Europe/London' },
  CA: { lang: 'en-CA', acceptLang: 'en-CA,en-US,en', fallbackTimezone: 'America/Toronto' },
  AU: { lang: 'en-AU', acceptLang: 'en-AU,en-US,en', fallbackTimezone: 'Australia/Sydney' },
  NZ: { lang: 'en-NZ', acceptLang: 'en-NZ,en-US,en', fallbackTimezone: 'Pacific/Auckland' },
  JP: { lang: 'ja-JP', acceptLang: 'ja-JP,ja,en-US,en', fallbackTimezone: 'Asia/Tokyo' },
  KR: { lang: 'ko-KR', acceptLang: 'ko-KR,ko,en-US,en', fallbackTimezone: 'Asia/Seoul' },
  VN: { lang: 'vi-VN', acceptLang: 'vi-VN,vi,en-US,en', fallbackTimezone: 'Asia/Ho_Chi_Minh' },
  TH: { lang: 'th-TH', acceptLang: 'th-TH,th,en-US,en', fallbackTimezone: 'Asia/Bangkok' },
  ID: { lang: 'id-ID', acceptLang: 'id-ID,id,en-US,en', fallbackTimezone: 'Asia/Jakarta' },
  MY: { lang: 'ms-MY', acceptLang: 'ms-MY,ms,en-US,en', fallbackTimezone: 'Asia/Kuala_Lumpur' },
  SG: { lang: 'en-SG', acceptLang: 'en-SG,en-US,en,zh-CN', fallbackTimezone: 'Asia/Singapore' },
  PH: { lang: 'en-PH', acceptLang: 'en-PH,en-US,en', fallbackTimezone: 'Asia/Manila' },
  KH: { lang: 'km-KH', acceptLang: 'km-KH,km,en-US,en', fallbackTimezone: 'Asia/Phnom_Penh' },
  MM: { lang: 'my-MM', acceptLang: 'my-MM,my,en-US,en', fallbackTimezone: 'Asia/Yangon' },
  LA: { lang: 'lo-LA', acceptLang: 'lo-LA,lo,en-US,en', fallbackTimezone: 'Asia/Vientiane' },
  TW: { lang: 'zh-TW', acceptLang: 'zh-TW,zh,en-US,en', fallbackTimezone: 'Asia/Taipei' },
  HK: { lang: 'zh-HK', acceptLang: 'zh-HK,zh,en-US,en', fallbackTimezone: 'Asia/Hong_Kong' },
  MO: { lang: 'zh-MO', acceptLang: 'zh-MO,zh-TW,zh,en-US,en', fallbackTimezone: 'Asia/Macau' },
  CN: { lang: 'zh-CN', acceptLang: 'zh-CN,zh,en-US,en', fallbackTimezone: 'Asia/Shanghai' },
  IN: { lang: 'en-IN', acceptLang: 'en-IN,hi-IN,en-US,en', fallbackTimezone: 'Asia/Kolkata' },
  PK: { lang: 'en-PK', acceptLang: 'en-PK,ur-PK,en-US,en', fallbackTimezone: 'Asia/Karachi' },
  BD: { lang: 'bn-BD', acceptLang: 'bn-BD,bn,en-US,en', fallbackTimezone: 'Asia/Dhaka' },
  LK: { lang: 'si-LK', acceptLang: 'si-LK,ta-LK,en-US,en', fallbackTimezone: 'Asia/Colombo' },
  NP: { lang: 'ne-NP', acceptLang: 'ne-NP,ne,en-US,en', fallbackTimezone: 'Asia/Kathmandu' },
  KZ: { lang: 'ru-KZ', acceptLang: 'ru-KZ,kk-KZ,en-US,en', fallbackTimezone: 'Asia/Almaty' },
  DE: { lang: 'de-DE', acceptLang: 'de-DE,de,en-US,en', fallbackTimezone: 'Europe/Berlin' },
  FR: { lang: 'fr-FR', acceptLang: 'fr-FR,fr,en-US,en', fallbackTimezone: 'Europe/Paris' },
  ES: { lang: 'es-ES', acceptLang: 'es-ES,es,en-US,en', fallbackTimezone: 'Europe/Madrid' },
  IT: { lang: 'it-IT', acceptLang: 'it-IT,it,en-US,en', fallbackTimezone: 'Europe/Rome' },
  NL: { lang: 'nl-NL', acceptLang: 'nl-NL,nl,en-US,en', fallbackTimezone: 'Europe/Amsterdam' },
  BE: { lang: 'nl-BE', acceptLang: 'nl-BE,fr-BE,en-US,en', fallbackTimezone: 'Europe/Brussels' },
  CH: { lang: 'de-CH', acceptLang: 'de-CH,fr-CH,en-US,en', fallbackTimezone: 'Europe/Zurich' },
  AT: { lang: 'de-AT', acceptLang: 'de-AT,de,en-US,en', fallbackTimezone: 'Europe/Vienna' },
  SE: { lang: 'sv-SE', acceptLang: 'sv-SE,sv,en-US,en', fallbackTimezone: 'Europe/Stockholm' },
  NO: { lang: 'nb-NO', acceptLang: 'nb-NO,no,en-US,en', fallbackTimezone: 'Europe/Oslo' },
  DK: { lang: 'da-DK', acceptLang: 'da-DK,da,en-US,en', fallbackTimezone: 'Europe/Copenhagen' },
  FI: { lang: 'fi-FI', acceptLang: 'fi-FI,fi,en-US,en', fallbackTimezone: 'Europe/Helsinki' },
  IE: { lang: 'en-IE', acceptLang: 'en-IE,en-GB,en-US,en', fallbackTimezone: 'Europe/Dublin' },
  PT: { lang: 'pt-PT', acceptLang: 'pt-PT,pt,en-US,en', fallbackTimezone: 'Europe/Lisbon' },
  GR: { lang: 'el-GR', acceptLang: 'el-GR,el,en-US,en', fallbackTimezone: 'Europe/Athens' },
  CZ: { lang: 'cs-CZ', acceptLang: 'cs-CZ,cs,en-US,en', fallbackTimezone: 'Europe/Prague' },
  HU: { lang: 'hu-HU', acceptLang: 'hu-HU,hu,en-US,en', fallbackTimezone: 'Europe/Budapest' },
  RO: { lang: 'ro-RO', acceptLang: 'ro-RO,ro,en-US,en', fallbackTimezone: 'Europe/Bucharest' },
  BG: { lang: 'bg-BG', acceptLang: 'bg-BG,bg,en-US,en', fallbackTimezone: 'Europe/Sofia' },
  SK: { lang: 'sk-SK', acceptLang: 'sk-SK,sk,en-US,en', fallbackTimezone: 'Europe/Bratislava' },
  RS: { lang: 'sr-RS', acceptLang: 'sr-RS,sr,en-US,en', fallbackTimezone: 'Europe/Belgrade' },
  LT: { lang: 'lt-LT', acceptLang: 'lt-LT,lt,en-US,en', fallbackTimezone: 'Europe/Vilnius' },
  LV: { lang: 'lv-LV', acceptLang: 'lv-LV,lv,en-US,en', fallbackTimezone: 'Europe/Riga' },
  LU: { lang: 'fr-LU', acceptLang: 'fr-LU,de-LU,en-US,en', fallbackTimezone: 'Europe/Luxembourg' },
  PL: { lang: 'pl-PL', acceptLang: 'pl-PL,pl,en-US,en', fallbackTimezone: 'Europe/Warsaw' },
  UA: { lang: 'uk-UA', acceptLang: 'uk-UA,uk,en-US,en', fallbackTimezone: 'Europe/Kyiv' },
  RU: { lang: 'ru-RU', acceptLang: 'ru-RU,ru,en-US,en', fallbackTimezone: 'Europe/Moscow' },
  TR: { lang: 'tr-TR', acceptLang: 'tr-TR,tr,en-US,en', fallbackTimezone: 'Europe/Istanbul' },
  IL: { lang: 'he-IL', acceptLang: 'he-IL,he,en-US,en', fallbackTimezone: 'Asia/Jerusalem' },
  AE: { lang: 'ar-AE', acceptLang: 'ar-AE,ar,en-US,en', fallbackTimezone: 'Asia/Dubai' },
  SA: { lang: 'ar-SA', acceptLang: 'ar-SA,ar,en-US,en', fallbackTimezone: 'Asia/Riyadh' },
  QA: { lang: 'ar-QA', acceptLang: 'ar-QA,ar,en-US,en', fallbackTimezone: 'Asia/Qatar' },
  KW: { lang: 'ar-KW', acceptLang: 'ar-KW,ar,en-US,en', fallbackTimezone: 'Asia/Kuwait' },
  EG: { lang: 'ar-EG', acceptLang: 'ar-EG,ar,en-US,en', fallbackTimezone: 'Africa/Cairo' },
  MA: { lang: 'ar-MA', acceptLang: 'ar-MA,fr-MA,ar,en-US,en', fallbackTimezone: 'Africa/Casablanca' },
  ZA: { lang: 'en-ZA', acceptLang: 'en-ZA,en-GB,en-US,en', fallbackTimezone: 'Africa/Johannesburg' },
  NG: { lang: 'en-NG', acceptLang: 'en-NG,en-GB,en-US,en', fallbackTimezone: 'Africa/Lagos' },
  KE: { lang: 'en-KE', acceptLang: 'en-KE,sw-KE,en-US,en', fallbackTimezone: 'Africa/Nairobi' },
  BR: { lang: 'pt-BR', acceptLang: 'pt-BR,pt,en-US,en', fallbackTimezone: 'America/Sao_Paulo' },
  MX: { lang: 'es-MX', acceptLang: 'es-MX,es,en-US,en', fallbackTimezone: 'America/Mexico_City' },
  CL: { lang: 'es-CL', acceptLang: 'es-CL,es,en-US,en', fallbackTimezone: 'America/Santiago' },
  AR: { lang: 'es-AR', acceptLang: 'es-AR,es,en-US,en', fallbackTimezone: 'America/Argentina/Buenos_Aires' },
  CO: { lang: 'es-CO', acceptLang: 'es-CO,es,en-US,en', fallbackTimezone: 'America/Bogota' },
  PE: { lang: 'es-PE', acceptLang: 'es-PE,es,en-US,en', fallbackTimezone: 'America/Lima' }
};

const LABEL_CHINESE_COUNTRY_KEYWORDS: ReadonlyArray<readonly [string, string]> = [
  ['印度尼西亚', 'ID'],
  ['泰国', 'TH'],
  ['越南', 'VN'],
  ['印度', 'IN'],
  ['日本', 'JP'],
  ['韩国', 'KR'],
  ['美国', 'US'],
  ['英国', 'GB'],
  ['德国', 'DE'],
  ['法国', 'FR'],
  ['新加坡', 'SG'],
  ['马来西亚', 'MY'],
  ['印尼', 'ID'],
  ['菲律宾', 'PH'],
  ['台湾', 'TW'],
  ['香港', 'HK'],
  ['巴西', 'BR'],
  ['墨西哥', 'MX']
];

function normalizeTimezone(raw?: string | null): string {
  const tz = (raw || '').trim();
  if (!tz) return '';
  if (tz === 'Asia/Saigon') return 'Asia/Ho_Chi_Minh';
  if (tz === 'Asia/Calcutta') return 'Asia/Kolkata';
  return tz;
}

export function inferProxyCountryFromView(proxy: ProxyView | null | undefined): string {
  if (!proxy) return '';

  if (proxy.lastCheck?.ok) {
    const checkedCountry = normalizeCountryCode(proxy.lastCheck.country);
    if (checkedCountry) return checkedCountry;
  }

  const expected = normalizeCountryCode(proxy.expectedCountry);
  if (expected) return expected;

  const label = (proxy.label || '').trim();
  if (label) {
    const prefixMatch =
      label.match(/^([A-Za-z]{2})(?=[\s_\-.|])/) ?? label.match(/^\[([A-Za-z]{2})\]/);
    if (prefixMatch) {
      const candidate = prefixMatch[1].toUpperCase();
      if (COUNTRY_LOCALE_MAP[candidate]) return candidate;
    }
  }

  const parsedCountry = inferProxyCountry({ host: proxy.host, username: proxy.username });
  if (parsedCountry) return parsedCountry;

  if (label) {
    for (const [keyword, cc] of LABEL_CHINESE_COUNTRY_KEYWORDS) {
      if (label.includes(keyword)) return cc;
    }
  }

  return '';
}

export function resolveLocaleForProxy(proxy: ProxyView | null | undefined): {
  country: string;
  timezone: string;
  lang: string;
  acceptLang: string;
} | null {
  if (!proxy) return null;
  const country = inferProxyCountryFromView(proxy);
  const checkTz = proxy.lastCheck?.ok ? normalizeTimezone(proxy.lastCheck.timezone) : '';
  const locale = country ? COUNTRY_LOCALE_MAP[country] : undefined;

  if (!locale && !checkTz) return null;

  return {
    country,
    timezone: checkTz || locale?.fallbackTimezone || 'America/New_York',
    lang: locale?.lang || 'en-US',
    acceptLang: locale?.acceptLang || 'en-US,en'
  };
}

export interface GeneratedFingerprint {
  seed: number;
  os: string;
  osVersion: string;
  brand: string;
  brandVersion: string;
  userAgent: string;
  cpuCores: number;
  screenWidth: number;
  screenHeight: number;
  lang: string;
  acceptLang: string;
  timezone: string;
  autoTimezoneByIp: boolean;
  autoLangByIp: boolean;
  spoofFocusVisibility: boolean;
  geolocationMode: string;
  hardwareAcceleration: boolean;
  webrtcPolicy: string;
  doNotTrack: string;
  webgpuPolicy: string;
  deviceScaleFactor: number;
  portScanProtection: boolean;
  disableCanvasSpoof: boolean;
  disableWebglSpoof: boolean;
  disableAudioSpoof: boolean;
  disableClientRectsSpoof: boolean;
  disableFontSpoof: boolean;
}

function pickRandom<T>(items: readonly T[]): T {
  return items[Math.floor(Math.random() * items.length)];
}

export function isWindowsDesktop(): boolean {
  return api.isTauri() && /\bWindows\b/i.test(window.navigator.userAgent);
}

/**
 * Validates and aligns Windows/macOS cross-platform options for UI hints & pre-save normalization.
 */
export function alignCrossPlatformDraft<
  T extends {
    os: string;
    brand: string;
    osVersion: string;
    disableWebglSpoof: boolean;
    webgpuPolicy?: string;
    userAgent: string;
  }
>(draft: T): { aligned: T; warnings: string[] } {
  const warnings: string[] = [];
  const next = { ...draft };

  if (next.os === 'macos') {
    if (next.brand === 'Edge') {
      next.brand = 'Chrome';
      warnings.push('macOS 平台已自动对齐浏览器品牌为 Chrome');
    }
    if (isWindowsDesktop() && next.disableWebglSpoof) {
      next.disableWebglSpoof = false;
      warnings.push('Windows 宿主模拟 macOS 时必须保持 WebGL 伪装开启，以防暴露 Direct3D 渲染器');
    }
    if (!next.osVersion.trim()) {
      next.osVersion = '15.2.0';
    }
  } else if (next.os === 'windows') {
    const trimmedVer = next.osVersion.trim();
    if (/^1[345]\.\d+\.\d+$/.test(trimmedVer)) {
      next.osVersion = '';
      warnings.push('已清理不匹配的 macOS 版本号，恢复 Windows 默认系统版本');
    } else if (trimmedVer === '10') {
      next.osVersion = '10.0.0';
      warnings.push('已将 Windows 版本号规范化为 10.0.0（对齐 Sec-CH-UA-Platform-Version）');
    } else if (trimmedVer === '11') {
      next.osVersion = '15.0.0';
      warnings.push('已将 Windows 11 版本号规范化为 15.0.0（对齐 Sec-CH-UA-Platform-Version）');
    }
  }

  if (!next.disableWebglSpoof && next.webgpuPolicy === 'passthrough') {
    next.webgpuPolicy = 'disabled';
    warnings.push('WebGL 噪音伪装开启时，WebGPU 自动保持拦截模式以防物理显卡型号穿帮');
  }

  const ua = next.userAgent.trim();
  if (ua) {
    if (next.os === 'windows' && /\b(Macintosh|Mac OS X|Linux)\b/i.test(ua)) {
      warnings.push('自定义 User-Agent 与当前所选 Windows 平台冲突，保存时将被拦截');
    } else if (next.os === 'macos' && /\bWindows NT\b/i.test(ua)) {
      warnings.push('自定义 User-Agent 与当前所选 macOS 平台冲突，保存时将被拦截');
    }
  }

  return { aligned: next, warnings };
}

export function generateFingerprintFromIp(ipInfo?: {
  exitIp?: string | null;
  country?: string | null;
  timezone?: string | null;
  expectedCountry?: string | null;
}): GeneratedFingerprint {
  const seed = Math.floor(100000 + Math.random() * 899999);
  const isMac = !isWindowsDesktop() && Math.random() < 0.25;

  const os = isMac ? 'macos' : 'windows';
  const osVersion = isMac
    ? pickRandom(['14.6.1', '15.2.0', '15.3.1'])
    : pickRandom(['10.0.0', '15.0.0', '19.0.0']);
  const brand = isMac ? 'Chrome' : Math.random() < 0.8 ? 'Chrome' : 'Edge';
  const res = isMac
    ? pickRandom([
        { width: 1440, height: 900 },
        { width: 1920, height: 1080 },
        { width: 2560, height: 1440 }
      ])
    : pickRandom([
        { width: 1920, height: 1080 },
        { width: 1366, height: 768 },
        { width: 1440, height: 900 },
        { width: 2560, height: 1440 }
      ]);

  const cpuCores = pickRandom([4, 8, 8, 12, 16]);
  const country = (ipInfo?.country || ipInfo?.expectedCountry || '').trim().toUpperCase();
  const locale = country ? COUNTRY_LOCALE_MAP[country] : undefined;

  const lang = locale?.lang || 'en-US';
  const acceptLang = locale?.acceptLang || 'en-US,en';
  const timezone =
    normalizeTimezone(ipInfo?.timezone) || locale?.fallbackTimezone || 'America/New_York';

  return {
    seed,
    os,
    osVersion,
    brand,
    brandVersion: '',
    userAgent: '',
    cpuCores,
    screenWidth: res.width,
    screenHeight: res.height,
    lang,
    acceptLang,
    timezone,
    autoTimezoneByIp: true,
    autoLangByIp: true,
    spoofFocusVisibility: true,
    geolocationMode: 'prompt',
    hardwareAcceleration: true,
    webrtcPolicy: 'disable_non_proxied_udp',
    doNotTrack: 'default',
    webgpuPolicy: 'disabled',
    deviceScaleFactor: isMac ? 2 : 1,
    portScanProtection: true,
    disableCanvasSpoof: false,
    disableWebglSpoof: false,
    disableAudioSpoof: false,
    disableClientRectsSpoof: false,
    disableFontSpoof: false
  };
}

export async function generateFingerprintForProxy(
  proxy: ProxyView | null,
  onTestProxy?: (id: string) => Promise<IpCheckResult | null>
): Promise<{
  fp: GeneratedFingerprint;
  sourceLabel: string;
}> {
  if (!proxy) {
    const fp = generateFingerprintFromIp();
    return {
      fp,
      sourceLabel: '未绑定代理 · 已按主流真实设备随机生成'
    };
  }

  let check = proxy.lastCheck ?? null;
  const needsLiveCheck =
    !check || !check.ok || (!check.country?.trim() && !check.timezone?.trim());

  if (needsLiveCheck && onTestProxy) {
    const fresh = await onTestProxy(proxy.id);
    if (fresh) check = fresh;
  }

  const inferredCountry = inferProxyCountryFromView(proxy) || proxy.expectedCountry;
  const fp = generateFingerprintFromIp({
    exitIp: check?.ok ? check.exitIp : null,
    country: check?.ok ? check.country : null,
    timezone: check?.ok ? check.timezone : null,
    expectedCountry: inferredCountry
  });

  const resolvedCountry = (check?.ok ? check.country : null) || inferredCountry;
  const ipLabel =
    check?.ok && check.exitIp
      ? `代理 ${check.exitIp} (${check.country || resolvedCountry || '?'} · ${fp.timezone})`
      : resolvedCountry
        ? `节点国家 ${resolvedCountry} (${fp.timezone})`
        : `节点 ${proxy.label}（未获取到出口地理，已随机生成）`;

  return { fp, sourceLabel: ipLabel };
}
