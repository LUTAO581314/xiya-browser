import { useEffect, useState } from 'react';
import type { Profile } from '../types';

export type DrawerTab = 'overview' | 'fingerprint' | 'network' | 'startup' | 'data' | 'security' | 'activity';
export type AutoSaveField = 'name' | 'tags' | 'note' | 'startUrl' | 'customArgs' | 'totpSecret';
export type TextField = AutoSaveField | 'platform' | 'accountUsername' | 'accountPassword' | 'cookies';

export const DRAWER_TABS: { id: DrawerTab; label: string }[] = [
  { id: 'overview', label: '概览' },
  { id: 'fingerprint', label: '指纹' },
  { id: 'network', label: '网络' },
  { id: 'startup', label: '启动' },
  { id: 'data', label: '数据' },
  { id: 'security', label: '安全' },
  { id: 'activity', label: '活动' }
];

export interface FingerprintDraft {
  seed: number;
  os: string;
  osVersion: string;
  brand: string;
  brandVersion: string;
  userAgent: string;
  autoTimezoneByIp: boolean;
  autoLangByIp: boolean;
  timezone: string;
  lang: string;
  acceptLang: string;
  geolocationMode: string;
  screenWidth: number;
  screenHeight: number;
  cpuCores: number;
  hardwareAcceleration: boolean;
  disableCanvasSpoof: boolean;
  disableWebglSpoof: boolean;
  disableAudioSpoof: boolean;
  disableClientRectsSpoof: boolean;
  disableFontSpoof: boolean;
  webrtcPolicy: string;
  doNotTrack: string;
  webgpuPolicy: string;
  deviceScaleFactor: number;
  portScanProtection: boolean;
  spoofFocusVisibility: boolean;
}

export function fontFallbackLabel(globallyEnabled: boolean, fontSpoofDisabled: boolean): string {
  if (globallyEnabled) return '全局开启 · 系统字体';
  return fontSpoofDisabled ? '系统字体' : '字体噪音伪装';
}

export function buildFpDraft(p: Profile): FingerprintDraft {
  return {
    seed: p.seed,
    os: p.os || 'windows',
    osVersion: p.osVersion || '',
    brand: p.brand || 'Chrome',
    brandVersion: p.brandVersion || '',
    userAgent: p.userAgent || '',
    autoTimezoneByIp: p.autoTimezoneByIp ?? true,
    autoLangByIp: p.autoLangByIp ?? true,
    timezone: p.timezone || 'America/New_York',
    lang: p.lang || 'en-US',
    acceptLang: p.acceptLang || 'en-US,en',
    geolocationMode: p.geolocationMode || 'prompt',
    screenWidth: p.screenWidth ?? 0,
    screenHeight: p.screenHeight ?? 0,
    cpuCores: p.cpuCores ?? 8,
    hardwareAcceleration: p.hardwareAcceleration ?? true,
    disableCanvasSpoof: Boolean(p.disableCanvasSpoof),
    disableWebglSpoof: Boolean(p.disableWebglSpoof),
    disableAudioSpoof: Boolean(p.disableAudioSpoof),
    disableClientRectsSpoof: Boolean(p.disableClientRectsSpoof),
    disableFontSpoof: Boolean(p.disableFontSpoof),
    webrtcPolicy: p.webrtcPolicy || 'disable_non_proxied_udp',
    doNotTrack: p.doNotTrack || 'default',
    webgpuPolicy: p.webgpuPolicy || 'disabled',
    deviceScaleFactor: p.deviceScaleFactor ?? 1,
    portScanProtection: p.portScanProtection ?? true,
    spoofFocusVisibility: p.spoofFocusVisibility ?? true
  };
}

export function useProfileFingerprintDraft(profile: Profile) {
  const [fp, setFp] = useState<FingerprintDraft>(() => buildFpDraft(profile));
  useEffect(() => {
    setFp(buildFpDraft(profile));
  }, [
    profile.id,
    profile.seed,
    profile.os,
    profile.osVersion,
    profile.brand,
    profile.brandVersion,
    profile.userAgent,
    profile.autoTimezoneByIp,
    profile.autoLangByIp,
    profile.timezone,
    profile.lang,
    profile.acceptLang,
    profile.geolocationMode,
    profile.screenWidth,
    profile.screenHeight,
    profile.cpuCores,
    profile.hardwareAcceleration,
    profile.disableCanvasSpoof,
    profile.disableWebglSpoof,
    profile.disableAudioSpoof,
    profile.disableClientRectsSpoof,
    profile.disableFontSpoof,
    profile.webrtcPolicy,
    profile.doNotTrack,
    profile.webgpuPolicy,
    profile.deviceScaleFactor,
    profile.portScanProtection,
    profile.spoofFocusVisibility
  ]);
  return { fp, setFp };
}
