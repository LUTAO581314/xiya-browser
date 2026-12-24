import { formatReadableError } from '../utils/readableError';
import {
  allowedShareGroups,
  canUploadOwnStatus,
  hasAllowedGroups,
  isTeamAdmin,
  ownsTeamProfile,
  teamShareBlockedReason
} from '../utils/teamPermissions';
import { useEffect, useState } from 'react';
import type { ChangeEvent } from 'react';
import {
  AlertTriangle,
  CloudUpload,
  Copy,
  Download,
  Eye,
  EyeOff,
  Play,
  RefreshCw,
  RotateCcw,
  Save,
  ShieldAlert,
  ShieldCheck,
  Square,
  Trash2,
  Upload,
  Wand2,
  X
} from 'lucide-react';
import { api } from '../api';
import { WINDOW_COLORS } from '../theme';
import type {
  ConsistencyReport,
  ExtensionItem,
  IpCheckResult,
  Profile,
  ProfileActionLedger,
  ProfileGuardrails,
  ProxyView,
  RunningSessionView,
  TeamShareResult,
  TeamStatus
} from '../types';
import { describeCookieText, profileBadgeText } from '../utils/cookieHelper';
import { DRAWER_TABS, buildFpDraft, fontFallbackLabel, useProfileFingerprintDraft } from './profileDrawerModel';
import type { AutoSaveField, DrawerTab, TextField } from './profileDrawerModel';
import {
  BRAND_OPTIONS,
  CPU_CORE_OPTIONS,
  DEFAULT_PROFILE_GUARDRAILS,
  DEVICE_SCALE_OPTIONS,
  DNT_OPTIONS,
  GEO_OPTIONS,
  OS_OPTIONS,
  RESOLUTION_PRESETS,
  SPOOF_MODULES,
  WEBGPU_OPTIONS,
  WEBRTC_OPTIONS,
  alignCrossPlatformDraft,
  generateFingerprintForProxy,
  isWindowsDesktop,
  resolveLocaleForProxy
} from '../utils/fingerprintOptions';


interface Props {
  profile: Profile;
  groups: string[];
  proxies: ProxyView[];
  extensions: ExtensionItem[];
  kernelVersion: string;
  useSystemFontFallback: boolean;
  session?: RunningSessionView;
  onCloseDrawer: () => void;
  onUpdateProfile: (id: string, updates: Partial<Profile>) => Promise<void>;
  onDeleteProfile: (id: string) => Promise<void>;
  onLaunch: (id: string, mode?: string, restartIfRunning?: boolean) => Promise<void>;
  onCloseSession: (id: string) => Promise<void>;
  onTestProxy?: (id: string) => Promise<IpCheckResult | null>;
  teamStatus?: TeamStatus | null;
  onRefresh?: () => Promise<void>;
  onShareProfiles?: (profileIds: string[], group?: string) => Promise<TeamShareResult | null>;
  onPushProfileSnapshot?: (profileId: string) => Promise<string | null>;
  onTakeoverChange?: (session: RunningSessionView, needsHuman: boolean) => void;
}

export function ProfileDrawer({
  profile,
  groups,
  proxies,
  extensions,
  kernelVersion,
  useSystemFontFallback,
  session,
  onCloseDrawer,
  onUpdateProfile,
  onDeleteProfile,
  onLaunch,
  onCloseSession,
  onTestProxy,
  teamStatus,
  onRefresh,
  onShareProfiles,
  onPushProfileSnapshot,
  onTakeoverChange
}: Props) {
  const [tab, setTab] = useState<DrawerTab>('overview');
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [cliPreview, setCliPreview] = useState('');
  const [generatingFp, setGeneratingFp] = useState(false);
  const [cookieAction, setCookieAction] = useState<'inject' | 'export' | null>(null);
  const [cookieActionMsg, setCookieActionMsg] = useState<{ kind: 'ok' | 'err'; text: string } | null>(null);
  const [teamSyncBusy, setTeamSyncBusy] = useState(false);
  const [teamShareGroup, setTeamShareGroup] = useState('');
  const [consistencyBusy, setConsistencyBusy] = useState(false);
  const [consistencyReport, setConsistencyReport] = useState<ConsistencyReport | null>(null);
  const [consistencyError, setConsistencyError] = useState<string | null>(null);
  const [guardrailsDraft, setGuardrailsDraft] = useState<ProfileGuardrails>(() => ({
    ...DEFAULT_PROFILE_GUARDRAILS,
    ...(profile.guardrails ?? {})
  }));
  const [actionLedger, setActionLedger] = useState<ProfileActionLedger>(() => ({
    hourBucket: '',
    hourlyActions: 0,
    hourlyByKind: {},
    dayBucket: '',
    dailyActions: 0,
    dailyLaunches: 0,
    lastActionAt: null,
    ...(profile.actionLedger ?? {})
  }));
  const [guardrailsBusy, setGuardrailsBusy] = useState(false);
  const [guardrailsNotice, setGuardrailsNotice] = useState<{ kind: 'ok' | 'err'; text: string } | null>(null);
  const [takeoverBusy, setTakeoverBusy] = useState(false);

  const [textDrafts, setTextDrafts] = useState<Partial<Record<TextField, { value: string }>>>({});
  const [showPass, setShowPass] = useState(false);

  const { fp, setFp } = useProfileFingerprintDraft(profile);

  useEffect(() => {
    setGuardrailsDraft({ ...DEFAULT_PROFILE_GUARDRAILS, ...(profile.guardrails ?? {}) });
    if (profile.actionLedger) setActionLedger(profile.actionLedger);
  }, [profile.id, profile.guardrails, profile.actionLedger]);

  useEffect(() => {
    if (tab !== 'security') return;
    let active = true;
    api.getProfileGuardrails(profile.id).then((view) => {
      if (!active) return;
      setGuardrailsDraft(view.guardrails);
      setActionLedger(view.actionLedger);
    }).catch(() => {});
    return () => { active = false; };
  }, [tab, profile.id]);

  useEffect(() => {
    if (tab !== 'startup' && tab !== 'fingerprint') return;
    let current = true;
    api.getProfileCliPreview(profile.id).then((preview) => {
      if (current) setCliPreview(preview);
    }).catch(() => {});
    return () => { current = false; };
  }, [tab, profile, kernelVersion]);

  const textValue = (field: TextField) => {
    const savedValue = field === 'tags' ? profile.tags.join(', ') : profile[field];
    return textDrafts[field]?.value ?? savedValue ?? '';
  };
  const changeText = (field: TextField, value: string) => {
    setTextDrafts((current) => ({ ...current, [field]: { value } }));
  };
  const textProps = (field: TextField) => ({
    value: textValue(field),
    onChange: (event: ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => {
      changeText(field, event.currentTarget.value);
    }
  });

  const saveUpdates = async (updates: Partial<Profile>) => {
    try {
      await onUpdateProfile(profile.id, updates);
      return true;
    } catch {
      return false;
    }
  };

  const clearSavedDrafts = (fields: TextField[]) => {
    setTextDrafts((current) => {
      const remaining = { ...current };
      for (const field of fields) {
        if (current[field] === textDrafts[field]) delete remaining[field];
      }
      return remaining;
    });
  };

  const saveText = async (fields: TextField[], updates: Partial<Profile>) => {
    if (await saveUpdates(updates)) clearSavedDrafts(fields);
  };

  const commitOnBlur = async (field: AutoSaveField) => {
    const draft = textDrafts[field]?.value;
    if (draft === undefined) return;
    const value = draft.trim();
    if (field === 'name' && !value) {
      clearSavedDrafts([field]);
    } else if (field === 'tags') {
      const tags = [...new Set(value.split(/[,，]/).map((tag) => tag.trim()).filter(Boolean))];
      await saveText([field], { tags });
    } else if (field === 'totpSecret') {
      await saveText([field], { totpSecret: value || null });
    } else {
      await saveText([field], { [field]: field === 'note' ? draft : value });
    }
  };

  const autosaveProps = (field: AutoSaveField) => ({
    ...textProps(field),
    onBlur: () => { void commitOnBlur(field); }
  });

  const boundProxy = proxies.find((px) => px.id === profile.proxyId) || null;
  const draftPlatform = textValue('platform');
  const draftUsername = textValue('accountUsername');
  const draftPassword = textValue('accountPassword');
  const draftCookies = textValue('cookies');
  const cookieSummary = describeCookieText(draftCookies);

  const accountDirty =
    draftPlatform.trim() !== (profile.platform || '') ||
    draftUsername.trim() !== (profile.accountUsername || '') ||
    draftPassword !== (profile.accountPassword || '');
  const cookiesDirty = draftCookies.trim() !== (profile.cookies || '').trim();

  const baselineFp = buildFpDraft(profile);
  const fpDirty =
    fp.seed !== baselineFp.seed ||
    fp.os !== baselineFp.os ||
    fp.osVersion.trim() !== baselineFp.osVersion ||
    fp.brand !== baselineFp.brand ||
    fp.brandVersion.trim() !== baselineFp.brandVersion ||
    fp.userAgent.trim() !== baselineFp.userAgent ||
    fp.autoTimezoneByIp !== baselineFp.autoTimezoneByIp ||
    fp.autoLangByIp !== baselineFp.autoLangByIp ||
    fp.timezone.trim() !== baselineFp.timezone ||
    fp.lang.trim() !== baselineFp.lang ||
    fp.acceptLang.trim() !== baselineFp.acceptLang ||
    fp.geolocationMode !== baselineFp.geolocationMode ||
    fp.screenWidth !== baselineFp.screenWidth ||
    fp.screenHeight !== baselineFp.screenHeight ||
    fp.cpuCores !== baselineFp.cpuCores ||
    fp.hardwareAcceleration !== baselineFp.hardwareAcceleration ||
    fp.disableCanvasSpoof !== baselineFp.disableCanvasSpoof ||
    fp.disableWebglSpoof !== baselineFp.disableWebglSpoof ||
    fp.disableAudioSpoof !== baselineFp.disableAudioSpoof ||
    fp.disableClientRectsSpoof !== baselineFp.disableClientRectsSpoof ||
    fp.disableFontSpoof !== baselineFp.disableFontSpoof ||
    fp.webrtcPolicy !== baselineFp.webrtcPolicy ||
    fp.doNotTrack !== baselineFp.doNotTrack ||
    fp.webgpuPolicy !== baselineFp.webgpuPolicy ||
    fp.deviceScaleFactor !== baselineFp.deviceScaleFactor ||
    fp.portScanProtection !== baselineFp.portScanProtection ||
    fp.spoofFocusVisibility !== baselineFp.spoofFocusVisibility;

  const toggleExt = (extId: string) => {
    const exists = profile.extensionIds.includes(extId);
    const nextIds = exists
      ? profile.extensionIds.filter((id) => id !== extId)
      : [...profile.extensionIds, extId];
    void saveUpdates({ extensionIds: nextIds });
  };

  const copyValue = async (key: string, value: string) => {
    if (!value) return;
    try {
      await navigator.clipboard.writeText(value);
    } catch {
      // ignore
    }
    setCopiedKey(key);
    setTimeout(() => setCopiedKey(null), 1500);
  };

  const saveAccountFields = async () => {
    await saveText(['platform', 'accountUsername', 'accountPassword'], {
      platform: draftPlatform.trim(),
      accountUsername: draftUsername.trim(),
      accountPassword: draftPassword
    });
  };

  const saveCookiesField = async () => {
    await saveText(['cookies'], {
      cookies: draftCookies.trim()
    });
  };

  // 只有以自动化 CDP 模式运行（有 remote-debugging-port）才能注入/导出。
  const agentSession = Boolean(session && session.mode === 'agent' && (session.cdpPort || session.wsEndpoint));

  // 团队协作状态：他人持锁时禁止启动；viewer 只读；operator 禁止导出 Cookie。
  const teamConnected = Boolean(teamStatus?.enabled && teamStatus.loggedIn);
  const teamAdmin = isTeamAdmin(teamStatus);
  const canUploadOwn = canUploadOwnStatus(teamStatus);
  const teamHasAllowedGroups = hasAllowedGroups(teamStatus);
  const teamLock = teamStatus?.locks.find((lock) => lock.profileId === profile.id) ?? null;
  const teamLockedByOther = Boolean(
    teamLock && teamStatus?.username && teamLock.holderUsername !== teamStatus.username
  );
  const teamViewer = Boolean(teamStatus?.enabled && teamStatus.role === 'viewer');
  const teamOperator = Boolean(teamStatus?.enabled && teamStatus.role === 'operator');
  const teamMeta = (teamStatus?.profiles ?? []).find((meta) => meta.profileId === profile.id) ?? null;
  const profileOwnedByMe = teamAdmin || (canUploadOwn && (!teamMeta || ownsTeamProfile(teamStatus, teamMeta)));
  const shareableGroups = allowedShareGroups(teamStatus, groups);
  const shareBlockedReason = teamShareBlockedReason(teamStatus);
  const pushSnapshotBlockedReason = !teamAdmin && canUploadOwn ? shareBlockedReason : '';
  const effectiveAdminShareGroup =
    teamAdmin && shareableGroups.includes(teamShareGroup) ? teamShareGroup : '';
  const effectiveTeamShareGroup = teamAdmin
    ? effectiveAdminShareGroup
    : (shareableGroups.includes(teamShareGroup)
        ? teamShareGroup
        : (shareableGroups.includes(profile.group) ? profile.group : (shareableGroups[0] ?? '')));
  const canShareInDrawer = Boolean(teamConnected && canUploadOwn && profileOwnedByMe && onShareProfiles);
  const canPushSnapshotInDrawer = Boolean(
    teamConnected && canUploadOwn && !teamAdmin && teamMeta && !session && onPushProfileSnapshot
  );
  const launchBlocked = teamLockedByOther || teamViewer;
  const launchBlockedText = teamLockedByOther
    ? `已被 ${teamLock?.holderUsername ?? '团队成员'} 占用（设备 ${teamLock?.deviceName ?? '未知'}）`
    : teamViewer
      ? '当前团队角色为 viewer，仅可查看，禁止启动环境'
      : '';

  const handleDrawerTeamShare = async () => {
    if (!canShareInDrawer || teamSyncBusy || shareBlockedReason) return;
    setTeamSyncBusy(true);
    try {
      const group = teamAdmin ? (effectiveAdminShareGroup || undefined) : (effectiveTeamShareGroup || undefined);
      await onShareProfiles?.([profile.id], group);
    } finally {
      setTeamSyncBusy(false);
    }
  };

  const handleDrawerPushSnapshot = async () => {
    if (!canPushSnapshotInDrawer || teamSyncBusy || pushSnapshotBlockedReason) return;
    setTeamSyncBusy(true);
    try {
      await onPushProfileSnapshot?.(profile.id);
    } finally {
      setTeamSyncBusy(false);
    }
  };

  const handleRunConsistencyCheck = async () => {
    if (consistencyBusy) return;
    setConsistencyBusy(true);
    setConsistencyError(null);
    try {
      const report = await api.checkProfileConsistency(profile.id);
      setConsistencyReport(report);
      if (report.autoFixed.length > 0) {
        await onRefresh?.();
      }
    } catch (e) {
      setConsistencyError(formatReadableError(e));
    } finally {
      setConsistencyBusy(false);
    }
  };

  const handleSaveGuardrails = async () => {
    if (guardrailsBusy) return;
    setGuardrailsBusy(true);
    setGuardrailsNotice(null);
    try {
      const saved = await api.saveProfileGuardrails(profile.id, guardrailsDraft);
      setGuardrailsDraft(saved);
      await onRefresh?.();
      setGuardrailsNotice({ kind: 'ok', text: '防风控护栏配置已保存' });
    } catch (e) {
      setGuardrailsNotice({ kind: 'err', text: formatReadableError(e) });
    } finally {
      setGuardrailsBusy(false);
    }
  };

  const handleResetCooldown = async () => {
    if (guardrailsBusy) return;
    setGuardrailsBusy(true);
    setGuardrailsNotice(null);
    try {
      const saved = await api.resetProfileCooldown(profile.id);
      setGuardrailsDraft(saved);
      setActionLedger((prev) => ({ ...prev, hourlyActions: 0, hourlyByKind: {} }));
      await onRefresh?.();
      setGuardrailsNotice({ kind: 'ok', text: '已解除限流冷却并清零本小时计数' });
    } catch (e) {
      setGuardrailsNotice({ kind: 'err', text: formatReadableError(e) });
    } finally {
      setGuardrailsBusy(false);
    }
  };

  const handleClearHumanTakeover = async () => {
    if (!session || takeoverBusy) return;
    setTakeoverBusy(true);
    setGuardrailsNotice(null);
    try {
      await api.setSessionTakeover(session, false);
      onTakeoverChange?.(session, false);
      await onRefresh?.();
      setGuardrailsNotice({ kind: 'ok', text: '已解除人工接管状态，AI/自动化可恢复操作' });
    } catch (e) {
      setGuardrailsNotice({ kind: 'err', text: formatReadableError(e) });
    } finally {
      setTakeoverBusy(false);
    }
  };

  const injectCookiesToSession = async () => {
    if (!session || cookieAction !== null) return;
    setCookieAction('inject');
    setCookieActionMsg(null);
    try {
      const count = await api.injectProfileCookies(
        profile.id,
        draftCookies.trim() || undefined,
        profile.startUrl.trim() || undefined
      );
      setCookieActionMsg({ kind: 'ok', text: `已向运行中窗口注入 ${count} 条 Cookie` });
    } catch (e) {
      setCookieActionMsg({ kind: 'err', text: formatReadableError(e) });
    } finally {
      setCookieAction(null);
    }
  };

  const exportCookiesFromSession = async () => {
    if (!session || cookieAction !== null) return;
    setCookieAction('export');
    setCookieActionMsg(null);
    try {
      const result = await api.exportProfileCookies(profile.id, false);
      changeText('cookies', result.cookiesJson);
      setCookieActionMsg({
        kind: 'ok',
        text: `已导出 ${result.count} 条 Cookie，点击「保存 Cookie」写回档案`
      });
    } catch (e) {
      setCookieActionMsg({ kind: 'err', text: formatReadableError(e) });
    } finally {
      setCookieAction(null);
    }
  };

  const handleGenerateByProxy = async () => {
    if (generatingFp) return;
    setGeneratingFp(true);
    try {
      const { fp: gen } = await generateFingerprintForProxy(boundProxy, onTestProxy);
      setFp((previous) => ({
        seed: gen.seed,
        os: gen.os,
        osVersion: gen.osVersion,
        brand: gen.brand,
        brandVersion: gen.brandVersion,
        userAgent: gen.userAgent,
        autoTimezoneByIp: gen.autoTimezoneByIp,
        autoLangByIp: gen.autoLangByIp,
        spoofFocusVisibility: gen.spoofFocusVisibility,
        timezone: gen.timezone,
        lang: gen.lang,
        acceptLang: gen.acceptLang,
        geolocationMode: gen.geolocationMode,
        screenWidth: gen.screenWidth,
        screenHeight: gen.screenHeight,
        cpuCores: gen.cpuCores,
        hardwareAcceleration: gen.hardwareAcceleration,
        disableCanvasSpoof: gen.disableCanvasSpoof,
        disableWebglSpoof: gen.disableWebglSpoof,
        disableAudioSpoof: gen.disableAudioSpoof,
        disableClientRectsSpoof: gen.disableClientRectsSpoof,
        // 全局“多语言字体兼容”开启时保持使用系统字体，不被新种子覆盖。
        disableFontSpoof: useSystemFontFallback ? previous.disableFontSpoof : gen.disableFontSpoof,
        webrtcPolicy: gen.webrtcPolicy,
        doNotTrack: gen.doNotTrack,
        webgpuPolicy: gen.webgpuPolicy,
        deviceScaleFactor: gen.deviceScaleFactor,
        portScanProtection: gen.portScanProtection
      }));
    } finally {
      setGeneratingFp(false);
    }
  };

  const saveFingerprintFields = async () => {
    await saveUpdates({
      seed: Number(fp.seed) || profile.seed,
      os: fp.os,
      osVersion: fp.osVersion.trim(),
      brand: fp.brand,
      brandVersion: fp.brandVersion.trim(),
      userAgent: fp.userAgent.trim(),
      autoTimezoneByIp: fp.autoTimezoneByIp,
      autoLangByIp: fp.autoLangByIp,
      timezone: fp.timezone.trim() || 'America/New_York',
      lang: fp.lang.trim() || 'en-US',
      acceptLang: fp.acceptLang.trim() || 'en-US,en',
      geolocationMode: fp.geolocationMode,
      screenWidth: Math.max(0, Number(fp.screenWidth) || 0),
      screenHeight: Math.max(0, Number(fp.screenHeight) || 0),
      cpuCores: Math.max(0, Number(fp.cpuCores) || 0),
      hardwareAcceleration: fp.hardwareAcceleration,
      disableCanvasSpoof: fp.disableCanvasSpoof,
      disableWebglSpoof: fp.disableWebglSpoof,
      disableAudioSpoof: fp.disableAudioSpoof,
      disableClientRectsSpoof: fp.disableClientRectsSpoof,
      disableFontSpoof: fp.disableFontSpoof,
      webrtcPolicy: fp.webrtcPolicy,
      doNotTrack: fp.doNotTrack,
      webgpuPolicy: fp.webgpuPolicy,
      deviceScaleFactor: fp.deviceScaleFactor,
      portScanProtection: fp.portScanProtection,
      spoofFocusVisibility: fp.spoofFocusVisibility
    });
  };

  const osMeta = OS_OPTIONS.find((item) => item.value === fp.os) || OS_OPTIONS[0];
  const presetMatch = RESOLUTION_PRESETS.some(
    (r) => r.width === fp.screenWidth && r.height === fp.screenHeight
  )
    ? `${fp.screenWidth}x${fp.screenHeight}`
    : 'custom';

  return (
    <aside className="xiya-card-elevated xiya-drawer-enter w-full lg:w-[400px] xl:w-[430px] shrink-0 flex flex-col overflow-hidden lg:sticky lg:top-0 lg:max-h-[calc(100vh-9.5rem)]">
      {/* Pinned Header */}
      <div className="shrink-0 p-4 pb-3 space-y-2.5 border-b border-[var(--border)] bg-[var(--bg-elevated)]">
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-2.5 min-w-0">
            <div
              className="w-8 h-8 rounded-lg flex items-center justify-center text-[11px] font-bold text-white shrink-0 shadow-sm"
              style={{ background: profile.windowColor }}
            >
              {profileBadgeText(profile.platform, profile.name, 4)}
            </div>
            <div className="min-w-0">
              <div className="text-sm font-semibold truncate">{profile.name}</div>
              <div className="flex items-center gap-1.5 text-[11px] text-[var(--muted)] font-mono tabular-nums">
                {session ? (
                  <span
                    className="xiya-badge"
                    style={{ background: 'var(--success-soft)', color: 'var(--success)' }}
                  >
                    <span className="xiya-status-dot xiya-status-dot-live" style={{ background: 'var(--success)' }} />
                    PID {session.pid}{session.cdpPort ? ` · CDP :${session.cdpPort}` : ''}
                  </span>
                ) : (
                  <span className="xiya-badge bg-[var(--bg-chip)] text-[var(--muted)]">
                    <span className="xiya-status-dot" style={{ background: 'var(--muted)' }} />
                    已停止
                  </span>
                )}
              </div>
            </div>
          </div>
          <div className="flex items-center gap-1.5 shrink-0">
            {session ? (
              <button
                type="button"
                onClick={() => onCloseSession(profile.id)}
                className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1 px-3 py-1.5 text-xs font-medium cursor-pointer"
              >
                <Square className="w-3.5 h-3.5" />
                停止
              </button>
            ) : (
              <button
                type="button"
                disabled={launchBlocked}
                onClick={() => onLaunch(profile.id)}
                className="xiya-btn xiya-btn-primary inline-flex items-center gap-1 px-3 py-1.5 text-xs font-medium cursor-pointer disabled:opacity-40 disabled:cursor-default"
                title={launchBlockedText || '启动环境'}
              >
                <Play className="w-3.5 h-3.5" />
                启动
              </button>
            )}
            <button
              type="button"
              onClick={onCloseDrawer}
              aria-label="关闭详情抽屉"
              className="xiya-btn xiya-btn-ghost p-1.5 text-[var(--muted)] hover:text-[var(--text)] cursor-pointer"
              title="关闭详情抽屉"
            >
              <X className="w-4 h-4" />
            </button>
          </div>
        </div>

        {/* Pinned Quick Bar */}
        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            disabled={launchBlocked || Boolean(session?.needsHuman)}
            className="xiya-btn xiya-btn-secondary px-2.5 py-1 text-xs cursor-pointer disabled:opacity-40"
            onClick={() => void onLaunch(profile.id, session?.mode === 'agent' ? 'manual' : 'agent', Boolean(session))}
          >
            {session?.mode === 'agent' ? '重启为人工模式' : session ? '重启为自动化模式' : '以自动化模式启动'}
          </button>
          {canShareInDrawer && (
            <>
              {shareableGroups.length > 0 && (
                <select
                  aria-label="环境共享目标分组"
                  value={teamAdmin ? effectiveAdminShareGroup : (effectiveTeamShareGroup || shareableGroups[0] || '')}
                  disabled={teamSyncBusy || Boolean(shareBlockedReason)}
                  onChange={(e) => setTeamShareGroup(e.currentTarget.value)}
                  className="xiya-select px-2 py-1 text-xs cursor-pointer disabled:opacity-40 disabled:cursor-default"
                  title={shareBlockedReason || (teamAdmin ? '可选指定共享分组；留空则使用环境原分组' : '仅可上传到账号已授权的团队分组')}
                >
                  {teamAdmin && <option value="">按环境原分组</option>}
                  {shareableGroups.map((g) => (
                    <option key={g} value={g}>{g}</option>
                  ))}
                </select>
              )}
              <button
                type="button"
                disabled={teamSyncBusy || Boolean(shareBlockedReason) || !teamHasAllowedGroups}
                onClick={() => void handleDrawerTeamShare()}
                title={shareBlockedReason || (teamOperator ? '共享/上传本人环境配置与快照到团队' : '同步到团队（含 Cookie/历史/代理/插件）')}
                className="xiya-btn inline-flex items-center gap-1 px-2.5 py-1 text-xs border border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent)] cursor-pointer disabled:opacity-50 disabled:cursor-default"
              >
                <CloudUpload className="w-3.5 h-3.5" aria-hidden="true" />
                {teamSyncBusy
                  ? '同步中…'
                  : teamAdmin
                    ? '同步到团队（含 Cookie/历史/代理/插件）'
                    : teamMeta
                      ? '上传更新'
                      : '共享到团队'}
              </button>
            </>
          )}
          {canPushSnapshotInDrawer && (
            <>
              <button
                type="button"
                disabled={teamSyncBusy || Boolean(pushSnapshotBlockedReason)}
                onClick={() => void handleDrawerPushSnapshot()}
                title={pushSnapshotBlockedReason || '仅回传最新 Cookie/历史快照，不覆盖他人环境配置'}
                className="xiya-btn inline-flex items-center gap-1 px-2.5 py-1 text-xs border border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent)] cursor-pointer disabled:opacity-50 disabled:cursor-default"
              >
                <CloudUpload className="w-3.5 h-3.5" aria-hidden="true" />
                {teamSyncBusy ? '同步中…' : '同步快照（Cookie/历史）'}
              </button>
              {pushSnapshotBlockedReason && (
                <span className="text-[11px] text-[var(--warning)]">{pushSnapshotBlockedReason}</span>
              )}
            </>
          )}
          {canShareInDrawer && shareBlockedReason && (
            <span className="text-[11px] text-[var(--warning)]">{shareBlockedReason}</span>
          )}
        </div>

        {session?.needsHuman && (
          <div
            role="alert"
            className="rounded-lg px-2.5 py-2 flex flex-wrap items-center justify-between gap-2 text-xs border"
            style={{
              background: 'var(--warning-soft)',
              borderColor: 'var(--warning)',
              color: 'var(--warning)'
            }}
          >
            <span className="inline-flex items-center gap-1.5 font-medium">
              <ShieldAlert className="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
              人工接管中 · 自动化已暂停
            </span>
            <button
              type="button"
              disabled={takeoverBusy}
              onClick={() => void handleClearHumanTakeover()}
              className="xiya-btn px-2 py-0.5 text-xs font-medium border border-[var(--warning)] bg-[var(--bg-elevated)] text-[var(--warning)] cursor-pointer disabled:opacity-50"
            >
              {takeoverBusy ? '解除中…' : '点击恢复'}
            </button>
          </div>
        )}

        {/* Pinned 7 Inspector Tabs */}
        <div className="xiya-segmented w-full overflow-x-auto no-scrollbar" role="tablist" aria-label="环境详情标签">
          {DRAWER_TABS.map((dt) => {
            const active = tab === dt.id;
            const showDot = (dt.id === 'overview' && accountDirty) || (dt.id === 'fingerprint' && fpDirty);
            return (
              <button
                key={dt.id}
                type="button"
                role="tab"
                aria-selected={active}
                data-active={active}
                onClick={() => setTab(dt.id)}
                className="xiya-segmented-item inline-flex items-center gap-1 cursor-pointer shrink-0"
              >
                <span>{dt.label}</span>
                {showDot && (
                  <span
                    className="w-1.5 h-1.5 rounded-full shrink-0"
                    style={{ background: 'var(--warning)' }}
                    title="存在未保存修改"
                  />
                )}
              </button>
            );
          })}
        </div>
      </div>

      {/* Scrollable Tab Body */}
      <div className="flex-1 overflow-y-auto p-4 space-y-3">
      {tab === 'overview' && (
        <div className="space-y-3 text-xs">
          <div className="xiya-subtle p-3 flex items-center justify-between gap-2">
            <div className="min-w-0">
              <div className="text-xs font-semibold truncate">{profile.name}</div>
              <div className="font-mono text-[11px] text-[var(--muted)]">{kernelVersion}</div>
            </div>
            <div className="text-right shrink-0 space-y-1">
              <div className="flex items-center justify-end gap-1">
                {WINDOW_COLORS.map((col) => (
                  <button
                    key={col}
                    type="button"
                    onClick={() => void saveUpdates({ windowColor: col })}
                    className="w-4 h-4 rounded cursor-pointer transition-transform hover:scale-110"
                    style={{
                      background: col,
                      border: profile.windowColor === col ? '2px solid var(--text)' : '2px solid transparent'
                    }}
                    title={`窗口区分色 ${col}`}
                  />
                ))}
              </div>
              <div className="text-[11px] text-[var(--muted)]">窗口颜色</div>
            </div>
          </div>

          <div className="xiya-subtle px-2.5 py-2 flex items-center justify-between gap-2 font-mono">
            <span className="text-[var(--muted)] truncate">ID {profile.uuid}</span>
            <button
              type="button"
              onClick={() => copyValue('uuid', profile.uuid)}
              className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1 px-2 py-0.5 text-[var(--text)] cursor-pointer shrink-0"
            >
              <Copy className="w-3 h-3" />
              {copiedKey === 'uuid' ? '已复制' : '复制'}
            </button>
          </div>

          <div className="grid grid-cols-2 gap-2">
            <label className="col-span-2 xiya-subtle p-2.5 block space-y-1">
              <span className="block text-[var(--muted)]">环境名称</span>
              <input
                type="text"
                required
                {...autosaveProps('name')}
                className="xiya-input w-full px-2.5 py-1.5 text-xs font-medium"
              />
            </label>
            <div className="xiya-subtle p-2.5 space-y-1">
              <div className="text-[var(--muted)]">所属分组</div>
              <select
                value={profile.group}
                onChange={(e) => void saveUpdates({ group: e.target.value })}
                className="xiya-select w-full px-2.5 py-1.5 text-xs font-medium cursor-pointer"
              >
                <option value="" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                  未分组
                </option>
                {groups.map((g) => (
                  <option key={g} value={g} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                    {g}
                  </option>
                ))}
              </select>
            </div>
            <div className="xiya-subtle p-2.5 space-y-1">
              <div className="text-[var(--muted)]">绑定代理</div>
              <div className="font-medium truncate pt-1">
                {boundProxy ? `${boundProxy.label} (${boundProxy.expectedCountry || boundProxy.proxyType})` : '未绑定'}
              </div>
            </div>
            <label className="xiya-subtle p-2.5 block space-y-1">
              <span className="block text-[var(--muted)]">标签</span>
              <input
                type="text"
                {...autosaveProps('tags')}
                placeholder="以逗号分隔"
                className="xiya-input w-full px-2.5 py-1.5 text-xs"
              />
            </label>
            <label className="xiya-subtle p-2.5 block space-y-1">
              <span className="block text-[var(--muted)]">备注</span>
              <input
                type="text"
                {...autosaveProps('note')}
                placeholder="输入备注..."
                className="xiya-input w-full px-2.5 py-1.5 text-xs"
              />
            </label>
          </div>

          {/* Account Credentials Card */}
          <div className="xiya-subtle p-3 space-y-2.5">
            <div className="flex items-center justify-between gap-2">
              <span className="font-semibold">账号凭据（选填，共享时随环境配置同步）</span>
              <button
                type="button"
                disabled={!accountDirty}
                onClick={saveAccountFields}
                className="xiya-btn xiya-btn-primary inline-flex items-center gap-1 px-2.5 py-1 text-xs font-medium cursor-pointer disabled:opacity-40"
              >
                <Save className="w-3 h-3" />
                {accountDirty ? '保存账号信息' : '已保存'}
              </button>
            </div>

            <div className="space-y-1.5">
              <label className="space-y-1 block">
                <span className="text-[var(--muted)]">平台 / 站点</span>
                <input
                  type="text"
                  {...textProps('platform')}
                  placeholder="选填，如站点或业务名称"
                  className="xiya-input w-full px-2.5 py-1.5 text-xs"
                />
              </label>

              <label className="space-y-1 block">
                <span className="text-[var(--muted)]">平台账号</span>
                <div className="flex items-center gap-1.5">
                  <input
                    type="text"
                    {...textProps('accountUsername')}
                    placeholder="邮箱 / 手机号 / 用户名"
                    className="xiya-input flex-1 px-2.5 py-1.5 font-mono text-xs min-w-0"
                  />
                  <button
                    type="button"
                    disabled={!draftUsername}
                    onClick={() => copyValue('username', draftUsername)}
                    className="xiya-btn xiya-btn-secondary px-2 py-1.5 cursor-pointer disabled:opacity-40 shrink-0"
                    title="复制账号"
                  >
                    {copiedKey === 'username' ? '已复制' : <Copy className="w-3 h-3" />}
                  </button>
                </div>
              </label>

              <label className="space-y-1 block">
                <span className="text-[var(--muted)]">平台密码</span>
                <div className="flex items-center gap-1.5">
                  <div className="flex-1 flex items-center rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] min-w-0">
                    <input
                      type={showPass ? 'text' : 'password'}
                      {...textProps('accountPassword')}
                      placeholder="选填密码"
                      className="flex-1 px-2.5 py-1.5 bg-transparent font-mono outline-none min-w-0"
                    />
                    <button
                      type="button"
                      onClick={() => setShowPass((v) => !v)}
                      className="px-2 text-[var(--muted)] hover:text-[var(--text)] cursor-pointer"
                      title={showPass ? '隐藏密码' : '显示密码'}
                    >
                      {showPass ? <EyeOff className="w-3.5 h-3.5" /> : <Eye className="w-3.5 h-3.5" />}
                    </button>
                  </div>
                  <button
                    type="button"
                    disabled={!draftPassword}
                    onClick={() => copyValue('password', draftPassword)}
                    className="xiya-btn xiya-btn-secondary px-2 py-1.5 cursor-pointer disabled:opacity-40 shrink-0"
                    title="复制密码"
                  >
                    {copiedKey === 'password' ? '已复制' : <Copy className="w-3 h-3" />}
                  </button>
                </div>
              </label>
            </div>

            <div className="flex items-center justify-between gap-2 pt-1.5 border-t border-[var(--border)]">
              <span className="text-[var(--muted)] font-mono truncate">
                Cookie: {cookieSummary.label}
              </span>
              <div className="flex items-center gap-1.5 shrink-0">
                <button
                  type="button"
                  disabled={cookieSummary.empty}
                  onClick={() => copyValue('cookies', draftCookies)}
                  className="xiya-btn xiya-btn-secondary px-2 py-0.5 cursor-pointer disabled:opacity-40"
                >
                  {copiedKey === 'cookies' ? '已复制' : '复制 Cookie'}
                </button>
                <button
                  type="button"
                  onClick={() => setTab('data')}
                  className="xiya-btn px-2 py-0.5 border border-[var(--accent-border)] cursor-pointer"
                  style={{ color: 'var(--accent)', background: 'var(--accent-soft)' }}
                >
                  编辑 Cookie
                </button>
              </div>
            </div>
          </div>

          <div className="space-y-1.5">
            <div className="text-[var(--muted)] font-medium">活动统计</div>
            <div className="grid grid-cols-2 gap-2">
              <div className="xiya-subtle p-2.5">
                <div className="text-[var(--muted)]">创建时间</div>
                <div className="font-medium tabular-nums">{profile.createdAt}</div>
              </div>
              <div className="xiya-subtle p-2.5">
                <div className="text-[var(--muted)]">上次启动</div>
                <div className="font-medium tabular-nums">{profile.lastLaunch || '从未启动'}</div>
              </div>
              <div className="xiya-subtle p-2.5">
                <div className="text-[var(--muted)]">总会话</div>
                <div className="font-mono font-medium tabular-nums">{profile.sessions}</div>
              </div>
              <div className="xiya-subtle p-2.5">
                <div className="text-[var(--muted)]">本地代理桥端口</div>
                <div className="font-mono font-medium tabular-nums">{session?.bridgePort ? `:${session.bridgePort}` : '待分配'}</div>
              </div>
            </div>
          </div>

          <label className="xiya-subtle p-3 flex items-start justify-between gap-2 cursor-pointer">
            <div className="space-y-0.5">
              <div className="font-semibold">关闭时清除数据</div>
              <div className="text-[var(--muted)]">
                浏览器关闭时清除 Cookie、历史记录和缓存。扩展和书签将被保留。
              </div>
            </div>
            <input
              type="checkbox"
              checked={profile.clearOnClose}
              onChange={(e) => void saveUpdates({ clearOnClose: e.target.checked })}
              className="mt-1 shrink-0"
              style={{ accentColor: 'var(--accent)' }}
            />
          </label>
        </div>
      )}

      {tab === 'fingerprint' && (
        <div className="space-y-2.5 text-xs">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-[var(--muted)]">
              {fpDirty ? '存在未保存修改 · 重启环境后生效' : '当前指纹参数已保存'}
            </span>
            <div className="flex items-center gap-1.5 shrink-0">
              <button
                type="button"
                disabled={consistencyBusy}
                onClick={() => void handleRunConsistencyCheck()}
                className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1 px-2.5 py-1 cursor-pointer disabled:opacity-50"
                title="检查跨平台 OS / UA / WebGL / 内核 148 一致性并自动对齐"
              >
                <ShieldCheck className="w-3 h-3 text-[var(--accent)]" />
                {consistencyBusy ? '体检中…' : '高熵跨平台一致性体检'}
              </button>
              <button
                type="button"
                disabled={!fpDirty}
                onClick={saveFingerprintFields}
                className="xiya-btn xiya-btn-primary inline-flex items-center gap-1 px-3 py-1 font-medium cursor-pointer disabled:opacity-40 shrink-0"
              >
                <Save className="w-3 h-3" />
                {fpDirty ? '保存指纹设置' : '已保存'}
              </button>
            </div>
          </div>

          {consistencyError && (
            <div role="alert" className="xiya-subtle p-2.5 text-[var(--danger)] break-words">
              一致性体检失败：{consistencyError}
            </div>
          )}

          {consistencyReport && (
            <div
              role="status"
              className="xiya-subtle p-2.5 space-y-1.5 border"
              style={{
                borderColor: !consistencyReport.ok
                  ? 'var(--danger)'
                  : consistencyReport.warnings.length > 0
                    ? 'var(--warning)'
                    : 'var(--success)'
              }}
            >
              <div className="flex items-center justify-between gap-2 font-medium">
                <span style={{ color: consistencyReport.ok ? 'var(--success)' : 'var(--danger)' }}>
                  {consistencyReport.ok ? '✓ 跨平台高熵指纹一致性体检通过' : '✕ 发现高熵参数冲突'}
                </span>
                <button
                  type="button"
                  onClick={() => setConsistencyReport(null)}
                  className="text-[var(--muted)] hover:text-[var(--text)] cursor-pointer"
                >
                  <X className="w-3 h-3" />
                </button>
              </div>
              {consistencyReport.autoFixed.length > 0 && (
                <ul className="list-disc ps-4 text-[var(--accent)]">
                  {consistencyReport.autoFixed.map((item, idx) => <li key={idx}>已自动对齐：{item}</li>)}
                </ul>
              )}
              {consistencyReport.warnings.length > 0 && (
                <ul className="list-disc ps-4 text-[var(--warning)]">
                  {consistencyReport.warnings.map((item, idx) => <li key={idx}>{item}</li>)}
                </ul>
              )}
              {consistencyReport.errors.length > 0 && (
                <ul className="list-disc ps-4 text-[var(--danger)]">
                  {consistencyReport.errors.map((item, idx) => <li key={idx}>{item}</li>)}
                </ul>
              )}
            </div>
          )}

          {/* Card 1: Seed & Browser Identity */}
          <div className="xiya-subtle p-3 space-y-2">
            <div className="font-semibold">1. 种子与浏览器身份</div>
            <div className="flex items-center justify-between gap-2">
              <div className="flex-1 min-w-0">
                <div className="text-[var(--muted)]">指纹种子 (--fingerprint)</div>
                <input
                  type="number"
                  value={fp.seed}
                  onChange={(e) => setFp((prev) => ({ ...prev, seed: Number(e.target.value) || prev.seed }))}
                  className="xiya-input w-full mt-0.5 px-2.5 py-1.5 font-mono font-semibold text-xs tabular-nums"
                />
              </div>
              <div className="flex items-center gap-1.5 mt-4 shrink-0">
                <button
                  type="button"
                  onClick={() =>
                    setFp((prev) => ({
                      ...prev,
                      seed: Math.floor(100000 + Math.random() * 899999)
                    }))
                  }
                  className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1 px-2 py-1.5 cursor-pointer"
                >
                  <RefreshCw className="w-3 h-3" />
                  重新随机
                </button>
                <button
                  type="button"
                  disabled={generatingFp}
                  onClick={handleGenerateByProxy}
                  className="xiya-btn inline-flex items-center gap-1 px-2 py-1.5 font-medium cursor-pointer disabled:opacity-50"
                  style={{ background: 'var(--accent-soft)', color: 'var(--accent)', border: '1px solid var(--accent-border)' }}
                >
                  <Wand2 className="w-3 h-3" />
                  {generatingFp ? '生成中...' : '按代理 IP 随机生成'}
                </button>
              </div>
            </div>

            <div className="grid grid-cols-2 gap-2">
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">系统平台</span>
                <select
                  value={fp.os}
                  onChange={(e) => {
                    const nextOs = e.target.value;
                    setFp((prev) => {
                      const { aligned } = alignCrossPlatformDraft({
                        os: nextOs,
                        brand: prev.brand,
                        osVersion: prev.osVersion,
                        disableWebglSpoof: prev.disableWebglSpoof,
                        webgpuPolicy: prev.webgpuPolicy,
                        userAgent: prev.userAgent
                      });
                      return {
                        ...prev,
                        os: aligned.os,
                        brand: aligned.brand,
                        osVersion: aligned.osVersion,
                        disableWebglSpoof: aligned.disableWebglSpoof,
                        webgpuPolicy: aligned.webgpuPolicy ?? 'disabled',
                        deviceScaleFactor: nextOs === 'macos' ? 2 : 1
                      };
                    });
                  }}
                  className="xiya-select w-full px-2 py-1 text-xs cursor-pointer"
                >
                  {OS_OPTIONS.map((item) => (
                    <option key={item.value} value={item.value} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                      {item.label}
                    </option>
                  ))}
                </select>
                {isWindowsDesktop() && fp.os !== 'windows' && (
                  <span className="block text-[var(--warning)]">在 Windows 上模拟其他系统时，将强制保持 WebGL 伪装并建议关闭系统字体兼容，或优先选择 Windows 平台。</span>
                )}
              </label>
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">系统版本（选填）</span>
                <input
                  type="text"
                  value={fp.osVersion}
                  placeholder={osMeta.versionPlaceholder}
                  onChange={(e) => setFp((prev) => ({ ...prev, osVersion: e.target.value }))}
                  className="xiya-input w-full px-2 py-1 font-mono text-xs"
                />
              </label>
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">浏览器品牌</span>
                <select
                  value={fp.brand}
                  onChange={(e) => setFp((prev) => ({ ...prev, brand: e.target.value }))}
                  className="xiya-select w-full px-2 py-1 text-xs cursor-pointer"
                >
                  {BRAND_OPTIONS.map((b) => (
                    <option
                      key={b}
                      value={b}
                      disabled={b === 'Edge' && fp.os !== 'windows'}
                      style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}
                    >
                      {b}
                      {b === 'Edge' && fp.os !== 'windows' ? '（仅 Windows）' : ''}
                    </option>
                  ))}
                </select>
              </label>
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">品牌版本（选填）</span>
                <input
                  type="text"
                  value={fp.brandVersion}
                  placeholder="留空匹配当前内核"
                  onChange={(e) => setFp((prev) => ({ ...prev, brandVersion: e.target.value }))}
                  className="xiya-input w-full px-2 py-1 font-mono text-xs"
                />
              </label>
            </div>

            <label className="space-y-0.5 block">
              <span className="text-[var(--muted)]">自定义 User-Agent（留空自动按系统与品牌生成）</span>
              <input
                type="text"
                value={fp.userAgent}
                placeholder="Mozilla/5.0 ..."
                onChange={(e) => setFp((prev) => ({ ...prev, userAgent: e.target.value }))}
                className="xiya-input w-full px-2 py-1 font-mono text-xs"
              />
            </label>
          </div>

          {/* Card 2: Timezone, Language & Geolocation */}
          <div className="xiya-subtle p-3 space-y-2">
            <div className="font-semibold">2. 时区、语言与地理位置</div>
            <label className="flex items-center justify-between gap-2 cursor-pointer">
              <span>基于代理 IP 自动同步时区</span>
              <input
                type="checkbox"
                checked={fp.autoTimezoneByIp}
                onChange={(e) => setFp((prev) => ({ ...prev, autoTimezoneByIp: e.target.checked }))}
                style={{ accentColor: 'var(--accent)' }}
              />
            </label>
            <label className="flex items-center justify-between gap-2 cursor-pointer">
              <span>基于代理 IP 自动同步语言与 Accept-Language</span>
              <input
                type="checkbox"
                checked={fp.autoLangByIp}
                onChange={(e) => setFp((prev) => ({ ...prev, autoLangByIp: e.target.checked }))}
                style={{ accentColor: 'var(--accent)' }}
              />
            </label>

            <div className="grid grid-cols-2 gap-2">
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">时区 (--timezone)</span>
                <input
                  type="text"
                  value={fp.timezone}
                  onChange={(e) => setFp((prev) => ({ ...prev, timezone: e.target.value }))}
                  className="xiya-input w-full px-2 py-1 font-mono text-xs"
                />
              </label>
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">地理位置权限</span>
                <select
                  value={fp.geolocationMode}
                  onChange={(e) => setFp((prev) => ({ ...prev, geolocationMode: e.target.value }))}
                  className="xiya-select w-full px-2 py-1 text-xs cursor-pointer"
                >
                  {GEO_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              </label>
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">界面与主语言 (--lang)</span>
                <input
                  type="text"
                  value={fp.lang}
                  onChange={(e) => setFp((prev) => ({ ...prev, lang: e.target.value }))}
                  className="xiya-input w-full px-2 py-1 font-mono text-xs"
                />
              </label>
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">多语言优先级 (--accept-lang)</span>
                <input
                  type="text"
                  value={fp.acceptLang}
                  placeholder="vi-VN,en-US,en"
                  onChange={(e) => setFp((prev) => ({ ...prev, acceptLang: e.target.value }))}
                  className="xiya-input w-full px-2 py-1 font-mono text-xs"
                />
              </label>
            </div>
          </div>

          {/* Card 3: Hardware & Resolution */}
          <div className="xiya-subtle p-3 space-y-2">
            <div className="font-semibold">3. 硬件与窗口分辨率</div>
            <div className="grid grid-cols-2 gap-2">
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">分辨率预设 (--window-size)</span>
                <select
                  value={presetMatch}
                  onChange={(e) => {
                    if (e.target.value === 'custom') return;
                    const [w, h] = e.target.value.split('x').map(Number);
                    setFp((prev) => ({ ...prev, screenWidth: w || 0, screenHeight: h || 0 }));
                  }}
                  className="xiya-select w-full px-2 py-1 text-xs cursor-pointer"
                >
                  {RESOLUTION_PRESETS.map((r) => (
                    <option
                      key={r.label}
                      value={`${r.width}x${r.height}`}
                      style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}
                    >
                      {r.label}
                    </option>
                  ))}
                  {presetMatch === 'custom' && (
                    <option value="custom" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                      自定义 ({fp.screenWidth}×{fp.screenHeight})
                    </option>
                  )}
                </select>
              </label>
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">CPU 并发核心数</span>
                <select
                  value={fp.cpuCores}
                  onChange={(e) => setFp((prev) => ({ ...prev, cpuCores: Number(e.target.value) }))}
                  className="xiya-select w-full px-2 py-1 text-xs cursor-pointer"
                >
                  {CPU_CORE_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              </label>
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">自定义宽 (0=默认)</span>
                <input
                  type="number"
                  min={0}
                  value={fp.screenWidth}
                  onChange={(e) => setFp((prev) => ({ ...prev, screenWidth: Number(e.target.value) || 0 }))}
                  className="xiya-input w-full px-2 py-1 font-mono text-xs tabular-nums"
                />
              </label>
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">自定义高 (0=默认)</span>
                <input
                  type="number"
                  min={0}
                  value={fp.screenHeight}
                  onChange={(e) => setFp((prev) => ({ ...prev, screenHeight: Number(e.target.value) || 0 }))}
                  className="xiya-input w-full px-2 py-1 font-mono text-xs tabular-nums"
                />
              </label>
            </div>
            <label className="space-y-0.5 block">
              <span className="text-[var(--muted)]">屏幕缩放系数 (DPR / --force-device-scale-factor)</span>
              <select
                value={fp.deviceScaleFactor}
                onChange={(e) => setFp((prev) => ({ ...prev, deviceScaleFactor: Number(e.target.value) }))}
                className="xiya-select w-full px-2 py-1 text-xs cursor-pointer"
              >
                {DEVICE_SCALE_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </label>
            <label className="flex items-center justify-between gap-2 cursor-pointer">
              <span>启用硬件加速（关闭则传 --disable-gpu）</span>
              <input
                type="checkbox"
                checked={fp.hardwareAcceleration}
                onChange={(e) => setFp((prev) => ({ ...prev, hardwareAcceleration: e.target.checked }))}
                style={{ accentColor: 'var(--accent)' }}
              />
            </label>
            <div className="text-[var(--muted)]">
              内存（RAM）与显卡元数据由 --fingerprint 种子在合法硬件档位内自动配对，防止参数穿帮。
            </div>
          </div>

          {/* Card 4: Granular Noise Toggles & Privacy */}
          <div className="xiya-subtle p-3 space-y-2">
            <div className="font-semibold">4. 指纹噪音开关与隐私保护</div>
            <div className="space-y-1.5">
              {SPOOF_MODULES.map((m) => {
                const isFont = m.key === 'disableFontSpoof';
                const globallyEnabled = isFont && useSystemFontFallback;
                // 字体项语义与其它噪音模块相反：勾选表示“使用系统字体枚举”，取消勾选表示继续指纹伪装。
                const checked = isFont ? globallyEnabled || fp.disableFontSpoof : !fp[m.key];
                const stateText = isFont
                  ? fontFallbackLabel(globallyEnabled, fp.disableFontSpoof)
                  : checked
                    ? '噪音伪装'
                    : '关闭/真实';
                return (
                  <label key={m.key} className="flex items-center justify-between gap-2 cursor-pointer">
                    <span>{isFont ? '系统字体枚举（可改善多语言网页显示）' : m.label}</span>
                    <span className="inline-flex items-center gap-2">
                      <span style={{ color: checked ? 'var(--success)' : 'var(--warning)' }}>
                        {stateText}
                      </span>
                      <input
                        type="checkbox"
                        checked={checked}
                        disabled={globallyEnabled}
                        title={
                          globallyEnabled
                            ? '已在「设置 › 高级 › 多语言字体兼容」全局开启，所有环境统一使用系统字体'
                            : undefined
                        }
                        onChange={(e) => {
                          const next = e.currentTarget.checked;
                          // 字体项勾选表示“使用系统字体”，其它噪音模块勾选表示“开启噪音伪装”，两者取反。
                          setFp((prev) => ({
                            ...prev,
                            [m.key]: isFont ? next : !next,
                            ...(m.key === 'disableWebglSpoof' && next ? { webgpuPolicy: 'disabled' } : {})
                          }));
                        }}
                        style={{ accentColor: 'var(--accent)' }}
                      />
                    </span>
                  </label>
                );
              })}
            </div>

            <div className="grid grid-cols-2 gap-2 pt-1.5 border-t border-[var(--border)]">
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">WebRTC 策略</span>
                <select
                  value={fp.webrtcPolicy}
                  onChange={(e) => setFp((prev) => ({ ...prev, webrtcPolicy: e.target.value }))}
                  className="xiya-select w-full px-2 py-1 text-xs cursor-pointer"
                >
                  {WEBRTC_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              </label>
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">Do Not Track</span>
                <select
                  value={fp.doNotTrack}
                  onChange={(e) => setFp((prev) => ({ ...prev, doNotTrack: e.target.value }))}
                  className="xiya-select w-full px-2 py-1 text-xs cursor-pointer"
                >
                  {DNT_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              </label>
            </div>

            <label className="space-y-0.5 block">
              <span className="text-[var(--muted)]">WebGPU 显卡接口策略</span>
              <select
                value={fp.webgpuPolicy}
                onChange={(e) => setFp((prev) => ({ ...prev, webgpuPolicy: e.target.value }))}
                className="xiya-select w-full px-2 py-1 text-xs cursor-pointer"
              >
                {WEBGPU_OPTIONS.map((opt) => (
                  <option
                    key={opt.value}
                    value={opt.value}
                    disabled={opt.value === 'passthrough' && !fp.disableWebglSpoof}
                    style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}
                  >
                    {opt.label}
                  </option>
                ))}
              </select>
            </label>

            <label className="flex items-center justify-between gap-2 cursor-pointer">
              <span>端口扫描保护（拦截网页探测本地端口）</span>
              <input
                type="checkbox"
                checked={fp.portScanProtection}
                onChange={(e) => setFp((prev) => ({ ...prev, portScanProtection: e.target.checked }))}
                style={{ accentColor: 'var(--accent)' }}
              />
            </label>
            <label className="flex items-center justify-between gap-2 cursor-pointer">
              <span>后台失焦/可见性保活欺骗 (Focus/Visibility Spoof)</span>
              <input
                type="checkbox"
                checked={fp.spoofFocusVisibility}
                onChange={(e) => setFp((prev) => ({ ...prev, spoofFocusVisibility: e.target.checked }))}
                style={{ accentColor: 'var(--accent)' }}
              />
            </label>
          </div>
        </div>
      )}

      {tab === 'network' && (
        <div className="space-y-2.5 text-xs">
          <div className="xiya-subtle p-3 space-y-1.5">
            <div className="text-[var(--muted)]">选择绑定代理（Rust 本地代理桥自动处理账密）</div>
            <select
              value={profile.proxyId || ''}
              onChange={(e) => {
                const nextId = e.target.value || null;
                const nextProxy = nextId ? proxies.find((px) => px.id === nextId) || null : null;
                const loc = resolveLocaleForProxy(nextProxy);
                const updates: Partial<Profile> = { proxyId: nextId };
                if (loc) {
                  if (profile.autoTimezoneByIp) updates.timezone = loc.timezone;
                  if (profile.autoLangByIp) {
                    updates.lang = loc.lang;
                    updates.acceptLang = loc.acceptLang;
                  }
                }
                void saveUpdates(updates);
              }}
              className="xiya-select w-full px-2 py-1 text-xs cursor-pointer"
            >
              <option value="" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                直连（无代理）
              </option>
              {proxies.map((px) => (
                <option key={px.id} value={px.id} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                  {px.label} ({px.proxyType.toUpperCase()} · {px.host}:{px.port})
                </option>
              ))}
            </select>
          </div>
          {boundProxy?.lastCheck && (
            <div className="xiya-subtle p-3 space-y-1.5 font-mono">
              <div style={{ color: boundProxy.lastCheck.ok ? 'var(--success)' : 'var(--danger)' }}>
                {boundProxy.lastCheck.ok
                  ? `● 最近校验：${boundProxy.lastCheck.exitIp || ''} (${boundProxy.lastCheck.country || ''}${boundProxy.lastCheck.timezone ? ` · ${boundProxy.lastCheck.timezone}` : ''}) · ${boundProxy.lastCheck.latencyMs}ms`
                  : `● 最近校验失败：${boundProxy.lastCheck.error || ''}`}
              </div>
              {boundProxy.lastCheck.ok && boundProxy.lastCheck.geoConflict && (
                <div style={{ color: 'var(--warning)' }} className="font-sans leading-relaxed">
                  ⚠ {boundProxy.lastCheck.geoNote}
                </div>
              )}
            </div>
          )}
        </div>
      )}

      {tab === 'startup' && (
        <div className="space-y-2.5 text-xs">
          <label className="xiya-subtle p-3 block space-y-1">
            <span className="block text-[var(--muted)]">默认启动网址</span>
            <input
              type="text"
              {...autosaveProps('startUrl')}
              placeholder="留空则使用全局默认启动页（如 https://pingip.co/）"
              className="xiya-input w-full px-2 py-1 font-mono text-xs"
            />
          </label>
          <label className="xiya-subtle p-3 block space-y-1">
            <span className="block text-[var(--muted)]">自定义启动参数</span>
            <textarea
              rows={2}
              {...autosaveProps('customArgs')}
              placeholder="--start-maximized"
              spellCheck={false}
              className="xiya-textarea w-full p-2.5 font-mono text-xs resize-y"
            />
            <span className="block text-[var(--muted)]">参数以空白分隔，含空格的值用引号括起。</span>
          </label>
          <div className="xiya-subtle p-3 space-y-2">
            <div className="text-[var(--muted)]">默认启动模式</div>
            <div className="grid grid-cols-2 gap-2">
              <button
                type="button"
                onClick={() => void saveUpdates({ defaultMode: 'manual' })}
                className="py-1.5 px-2 rounded text-xs font-medium cursor-pointer"
                style={{
                  background: profile.defaultMode === 'manual' ? 'var(--accent-soft)' : 'var(--bg-chip)',
                  color: profile.defaultMode === 'manual' ? 'var(--accent)' : 'var(--muted)',
                  border: profile.defaultMode === 'manual' ? '1px solid var(--accent)' : '1px solid var(--border)'
                }}
              >
                人工纯净模式
              </button>
              <button
                type="button"
                onClick={() => void saveUpdates({ defaultMode: 'agent' })}
                className="py-1.5 px-2 rounded text-xs font-medium cursor-pointer"
                style={{
                  background: profile.defaultMode === 'agent' ? 'var(--accent-soft)' : 'var(--bg-chip)',
                  color: profile.defaultMode === 'agent' ? 'var(--accent)' : 'var(--muted)',
                  border: profile.defaultMode === 'agent' ? '1px solid var(--accent)' : '1px solid var(--border)'
                }}
              >
                自动化 CDP 模式
              </button>
            </div>
          </div>
          <div className="xiya-subtle p-2.5 space-y-1">
            <div className="text-[var(--muted)]">实际内核启动参数预览</div>
            <pre className="max-h-48 overflow-y-auto overflow-x-auto pb-2 font-mono text-xs whitespace-pre-wrap break-all text-[var(--text)]">
              {cliPreview || '加载中...'}
            </pre>
          </div>
        </div>
      )}

      {tab === 'data' && (
        <div className="space-y-2.5 text-xs">
          {/* Cookie Storage Card */}
          <div className="xiya-subtle p-3 space-y-2">
            <div className="flex items-center justify-between gap-2">
              <span className="font-semibold">Cookie 存储（选填）</span>
              <span className="font-mono text-[var(--muted)]">{cookieSummary.label}</span>
            </div>
            <textarea
              rows={5}
              {...textProps('cookies')}
              placeholder="粘贴 JSON Cookie 数组（如插件导出格式）或 k=v; k2=v2 字符串"
              className="xiya-textarea w-full p-2.5 font-mono text-xs resize-y"
            />
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-[var(--muted)]">
                随环境本地持久化保存；以自动化 CDP 模式启动时会自动注入已存 Cookie。
              </span>
              <div className="flex items-center gap-1.5 shrink-0">
                <button
                  type="button"
                  disabled={!draftCookies}
                  onClick={() => copyValue('cookies_tab', draftCookies)}
                  className="xiya-btn xiya-btn-secondary px-2 py-1 cursor-pointer disabled:opacity-40"
                >
                  {copiedKey === 'cookies_tab' ? '已复制' : '复制'}
                </button>
                <button
                  type="button"
                  disabled={!draftCookies}
                  onClick={() => changeText('cookies', '')}
                  className="xiya-btn xiya-btn-secondary px-2 py-1 cursor-pointer disabled:opacity-40"
                >
                  清空
                </button>
                <button
                  type="button"
                  disabled={!cookiesDirty}
                  onClick={saveCookiesField}
                  className="xiya-btn xiya-btn-primary px-2.5 py-1 font-medium cursor-pointer disabled:opacity-40"
                >
                  {cookiesDirty ? '保存 Cookie' : '已保存'}
                </button>
              </div>
            </div>
            <div className="flex flex-wrap items-center gap-1.5 pt-2 border-t border-[var(--border)]">
              <button
                type="button"
                disabled={!agentSession || cookieAction !== null}
                onClick={() => void injectCookiesToSession()}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded bg-[var(--bg-chip)] border border-[var(--border)] cursor-pointer disabled:opacity-40 disabled:cursor-default"
                title={agentSession ? '把输入框中的 Cookie 注入当前运行中的窗口' : '需以自动化 CDP 模式运行'}
              >
                <Upload className="w-3 h-3" />
                {cookieAction === 'inject' ? '注入中…' : '注入到运行中窗口'}
              </button>
              <button
                type="button"
                disabled={!agentSession || cookieAction !== null || teamOperator}
                onClick={() => void exportCookiesFromSession()}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded bg-[var(--bg-chip)] border border-[var(--border)] cursor-pointer disabled:opacity-40 disabled:cursor-default"
                title={
                  teamOperator
                    ? '当前团队角色为 operator，禁止导出 Cookie'
                    : agentSession
                      ? '读取运行中窗口的 Cookie 并回填输入框'
                      : '需以自动化 CDP 模式运行'
                }
              >
                <Download className="w-3 h-3" />
                {cookieAction === 'export' ? '导出中…' : '从运行中窗口导出'}
              </button>
              {!agentSession && (
                <span className="text-[var(--muted)]">需以自动化 CDP 模式运行</span>
              )}
              {teamOperator && agentSession && (
                <span className="text-[var(--muted)]">当前团队角色为 operator，禁止导出 Cookie</span>
              )}
            </div>
            {cookieActionMsg && (
              <p
                role={cookieActionMsg.kind === 'err' ? 'alert' : 'status'}
                className="break-words"
                style={{ color: cookieActionMsg.kind === 'err' ? 'var(--danger)' : 'var(--success)' }}
              >
                {cookieActionMsg.text}
              </p>
            )}
          </div>

          <div className="xiya-subtle p-3 space-y-1.5">
            <div className="text-[var(--muted)]">独立勾选本环境额外挂载的扩展（已设全环境或所属分组自动挂载的会自动加载）</div>
            {extensions.length === 0 ? (
              <div className="text-[var(--muted)]">暂无本地扩展，请先到左侧「插件扩展」导入。</div>
            ) : (
              <div className="space-y-1.5">
                {extensions.map((ext) => {
                  const autoByScope =
                    ext.scope === 'ALL' ||
                    (Boolean(profile.group) && ext.scope === `GROUP:${profile.group}`) ||
                    (Boolean(profile.platform) &&
                      ext.scope !== 'MANUAL' &&
                      ext.scope.toLowerCase() === profile.platform.toLowerCase());
                  const checked = autoByScope || profile.extensionIds.includes(ext.id);
                  return (
                    <label key={ext.id} className="flex items-center justify-between gap-2 cursor-pointer">
                      <span className="truncate">
                        {ext.name}{' '}
                        {autoByScope
                          ? `(${ext.scope.startsWith('GROUP:') ? `分组 ${ext.scope.slice(6)}` : ext.scope} 自动)`
                          : ''}
                      </span>
                      <input
                        type="checkbox"
                        checked={checked}
                        disabled={autoByScope}
                        onChange={() => toggleExt(ext.id)}
                        style={{ accentColor: 'var(--accent)' }}
                      />
                    </label>
                  );
                })}
              </div>
            )}
          </div>
          <button
            type="button"
            onClick={() => onDeleteProfile(profile.id)}
            className="w-full xiya-btn py-2 px-3 inline-flex items-center justify-center gap-1.5 text-xs font-medium border border-[var(--border)] cursor-pointer"
            style={{ color: 'var(--danger)', background: 'var(--bg-subtle)' }}
          >
            <Trash2 className="w-3.5 h-3.5" />
            永久删除此环境与数据目录
          </button>
        </div>
      )}

      {tab === 'security' && (
        <div className="space-y-2.5 text-xs">
          <label className="xiya-subtle p-3 block space-y-1.5">
            <span className="block font-semibold">2FA 密钥（TOTP）</span>
            <input
              type="password"
              autoComplete="off"
              {...autosaveProps('totpSecret')}
              placeholder="输入 Base32 密钥（选填）"
              className="xiya-input w-full px-2 py-1 font-mono text-xs"
            />
          </label>
          <div className="xiya-subtle p-3 flex items-center justify-between gap-2">
            <span>配置文件中的凭据加密</span>
            <span className="xiya-badge" style={{
              background: (profile.diskEncrypted || (api.isTauri() && !isWindowsDesktop())) ? 'var(--success-soft)' : 'var(--bg-chip)',
              color: (profile.diskEncrypted || (api.isTauri() && !isWindowsDesktop())) ? 'var(--success)' : 'var(--muted)'
            }}>
              {profile.diskEncrypted ? 'Windows DPAPI 已启用' : api.isTauri() && !isWindowsDesktop() ? '本地配置 AES-256-GCM 已启用' : '当前不可用'}
            </span>
          </div>

          {/* AI 控号防风控护栏与配额 */}
          <div className="xiya-subtle p-3 space-y-2.5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5 font-semibold">
                <ShieldCheck className="w-3.5 h-3.5 text-[var(--accent)]" />
                <span>AI 控号防风控护栏与配额</span>
              </div>
              <label className="inline-flex items-center gap-1.5 cursor-pointer">
                <input
                  type="checkbox"
                  checked={guardrailsDraft.enabled}
                  disabled={guardrailsBusy}
                  onChange={(e) => setGuardrailsDraft((prev) => ({ ...prev, enabled: e.currentTarget.checked }))}
                  style={{ accentColor: 'var(--accent)' }}
                />
                <span>启用护栏</span>
              </label>
            </div>

            {session?.needsHuman && (
              <div
                role="alert"
                className="p-2.5 rounded-lg border flex flex-wrap items-center justify-between gap-2"
                style={{ borderColor: 'var(--warning)', background: 'var(--warning-soft)', color: 'var(--warning)' }}
              >
                <span className="inline-flex items-center gap-1.5 font-medium">
                  <AlertTriangle className="w-3.5 h-3.5 shrink-0" />
                  NEEDS_HUMAN_TAKEOVER：已拦截 AI 自动操作，等待人工处理验证码/风控
                </span>
                <button
                  type="button"
                  disabled={takeoverBusy}
                  onClick={() => void handleClearHumanTakeover()}
                  className="xiya-btn px-2.5 py-1 border border-[var(--warning)] bg-[var(--bg-elevated)] cursor-pointer disabled:opacity-50"
                >
                  {takeoverBusy ? '解除中…' : '解除人工接管'}
                </button>
              </div>
            )}

            {guardrailsDraft.cooldownUntil && (
              <div
                role="alert"
                className="p-2.5 rounded-lg border flex flex-wrap items-center justify-between gap-2"
                style={{ borderColor: 'var(--danger)', background: 'var(--danger-soft)', color: 'var(--danger)' }}
              >
                <span className="tabular-nums">冷却中直至：{new Date(guardrailsDraft.cooldownUntil).toLocaleString('zh-CN', { hour12: false })}</span>
                <button
                  type="button"
                  disabled={guardrailsBusy}
                  onClick={() => void handleResetCooldown()}
                  className="xiya-btn inline-flex items-center gap-1 px-2.5 py-1 border border-[var(--danger)] bg-[var(--bg-elevated)] cursor-pointer disabled:opacity-50"
                >
                  <RotateCcw className="w-3 h-3" />
                  重置冷却
                </button>
              </div>
            )}

            {/* Live Action Ledger with Quota Progress Bars */}
            <div className="space-y-2.5 p-2.5 rounded-lg border border-[var(--border)] bg-[var(--bg-surface)]">
              <div className="flex items-center justify-between text-[var(--muted)]">
                <span className="font-medium text-[var(--text-secondary)]">实时配额消耗台账</span>
                <span className="font-mono tabular-nums text-[11px]">
                  {actionLedger.lastActionAt
                    ? `最近动作 ${new Date(actionLedger.lastActionAt).toLocaleTimeString('zh-CN', { hour12: false })}`
                    : '暂无自动化动作'}
                </span>
              </div>
              <div className="space-y-2">
                {[
                  {
                    label: '小时动作配额',
                    used: actionLedger.hourlyActions,
                    limit: Math.max(1, guardrailsDraft.maxActionsPerHour)
                  },
                  {
                    label: '今日动作配额',
                    used: actionLedger.dailyActions,
                    limit: Math.max(1, guardrailsDraft.maxActionsPerDay)
                  },
                  {
                    label: '今日启动配额',
                    used: actionLedger.dailyLaunches,
                    limit: Math.max(1, guardrailsDraft.maxLaunchesPerDay)
                  }
                ].map((q) => {
                  const pct = Math.min(100, Math.round((q.used / q.limit) * 100));
                  const barColor =
                    pct >= 90 ? 'var(--danger)' : pct >= 70 ? 'var(--warning)' : 'var(--success)';
                  return (
                    <div key={q.label} className="space-y-1">
                      <div className="flex items-center justify-between text-[11px]">
                        <span className="text-[var(--muted)]">{q.label}</span>
                        <span className="font-mono tabular-nums font-medium">
                          {q.used} / {q.limit} <span className="text-[var(--muted)]">({pct}%)</span>
                        </span>
                      </div>
                      <div className="h-1.5 w-full rounded-full bg-[var(--bg-chip)] overflow-hidden">
                        <div
                          className="h-full rounded-full transition-all duration-300"
                          style={{ width: `${pct}%`, background: barColor }}
                        />
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>

            <div className="grid grid-cols-2 gap-2">
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">每小时动作上限</span>
                <input
                  type="number"
                  min={1}
                  value={guardrailsDraft.maxActionsPerHour}
                  disabled={guardrailsBusy}
                  onChange={(e) => setGuardrailsDraft((p) => ({ ...p, maxActionsPerHour: Math.max(1, Number(e.target.value) || 1) }))}
                  className="xiya-input w-full px-2 py-1 font-mono text-xs tabular-nums"
                />
              </label>
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">每日动作上限</span>
                <input
                  type="number"
                  min={1}
                  value={guardrailsDraft.maxActionsPerDay}
                  disabled={guardrailsBusy}
                  onChange={(e) => setGuardrailsDraft((p) => ({ ...p, maxActionsPerDay: Math.max(1, Number(e.target.value) || 1) }))}
                  className="xiya-input w-full px-2 py-1 font-mono text-xs tabular-nums"
                />
              </label>
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">每日启动上限</span>
                <input
                  type="number"
                  min={1}
                  value={guardrailsDraft.maxLaunchesPerDay}
                  disabled={guardrailsBusy}
                  onChange={(e) => setGuardrailsDraft((p) => ({ ...p, maxLaunchesPerDay: Math.max(1, Number(e.target.value) || 1) }))}
                  className="xiya-input w-full px-2 py-1 font-mono text-xs tabular-nums"
                />
              </label>
              <label className="space-y-0.5 block">
                <span className="text-[var(--muted)]">超限冷却分钟</span>
                <input
                  type="number"
                  min={1}
                  value={guardrailsDraft.cooldownMinutesOnLimit}
                  disabled={guardrailsBusy}
                  onChange={(e) => setGuardrailsDraft((p) => ({ ...p, cooldownMinutesOnLimit: Math.max(1, Number(e.target.value) || 1) }))}
                  className="xiya-input w-full px-2 py-1 font-mono text-xs tabular-nums"
                />
              </label>
            </div>

            <div className="space-y-1.5 pt-1 border-t border-[var(--border)]">
              <label className="flex items-center justify-between gap-2 cursor-pointer">
                <span>启用活跃时段门禁（按环境时区静默休息）</span>
                <input
                  type="checkbox"
                  checked={guardrailsDraft.quietHoursEnabled}
                  disabled={guardrailsBusy}
                  onChange={(e) => setGuardrailsDraft((p) => ({ ...p, quietHoursEnabled: e.currentTarget.checked }))}
                  style={{ accentColor: 'var(--accent)' }}
                />
              </label>
              {guardrailsDraft.quietHoursEnabled && (
                <div className="grid grid-cols-2 gap-2">
                  <label className="space-y-0.5 block">
                    <span className="text-[var(--muted)]">活跃起始小时 (0-23)</span>
                    <input
                      type="number"
                      min={0}
                      max={23}
                      value={guardrailsDraft.activeHourStart}
                      disabled={guardrailsBusy}
                      onChange={(e) => setGuardrailsDraft((p) => ({ ...p, activeHourStart: Math.min(23, Math.max(0, Number(e.target.value) || 0)) }))}
                      className="xiya-input w-full px-2 py-1 font-mono text-xs tabular-nums"
                    />
                  </label>
                  <label className="space-y-0.5 block">
                    <span className="text-[var(--muted)]">活跃结束小时 (1-24)</span>
                    <input
                      type="number"
                      min={1}
                      max={24}
                      value={guardrailsDraft.activeHourEnd}
                      disabled={guardrailsBusy}
                      onChange={(e) => setGuardrailsDraft((p) => ({ ...p, activeHourEnd: Math.min(24, Math.max(1, Number(e.target.value) || 1)) }))}
                      className="xiya-input w-full px-2 py-1 font-mono text-xs tabular-nums"
                    />
                  </label>
                </div>
              )}
            </div>

            {guardrailsNotice && (
              <p
                role={guardrailsNotice.kind === 'err' ? 'alert' : 'status'}
                style={{ color: guardrailsNotice.kind === 'err' ? 'var(--danger)' : 'var(--success)' }}
              >
                {guardrailsNotice.text}
              </p>
            )}

            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={guardrailsBusy}
                onClick={() => void handleSaveGuardrails()}
                className="xiya-btn xiya-btn-primary inline-flex items-center gap-1 px-3 py-1 font-medium cursor-pointer disabled:opacity-50"
              >
                <Save className="w-3 h-3" />
                保存护栏配置
              </button>
              <button
                type="button"
                disabled={guardrailsBusy}
                onClick={() => void handleResetCooldown()}
                className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1 px-2.5 py-1 cursor-pointer disabled:opacity-50"
              >
                <RotateCcw className="w-3 h-3" />
                重置小时配额/冷却
              </button>
            </div>
          </div>
        </div>
      )}

      {tab === 'activity' && (
        <div className="space-y-2 text-xs">
          {profile.recentEvents.length === 0 ? (
            <div className="xiya-subtle p-3 text-[var(--muted)]">暂无活动日志</div>
          ) : (
            profile.recentEvents.map((ev, i) => (
              <div key={i} className="xiya-subtle p-2.5 font-mono">
                {ev}
              </div>
            ))
          )}
        </div>
      )}
      </div>
    </aside>
  );
}
