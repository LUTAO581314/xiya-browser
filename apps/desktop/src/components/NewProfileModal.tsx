import { useState, type FormEvent } from 'react';
import { ChevronDown, ChevronRight, Eye, EyeOff, Sparkles, Wand2, X } from 'lucide-react';
import type { CreateProfileInput, IpCheckResult, ProxyView } from '../types';
import { describeCookieText } from '../utils/cookieHelper';
import {
  BRAND_OPTIONS,
  CPU_CORE_OPTIONS,
  DNT_OPTIONS,
  GEO_OPTIONS,
  OS_OPTIONS,
  RESOLUTION_PRESETS,
  SPOOF_MODULES,
  WEBRTC_OPTIONS,
  alignCrossPlatformDraft,
  generateFingerprintForProxy,
  isWindowsDesktop,
  type SpoofDisableField
} from '../utils/fingerprintOptions';

interface Props {
  groups: string[];
  defaultGroup: string;
  proxies: ProxyView[];
  useSystemFontFallback: boolean;
  onClose: () => void;
  onCreate: (input: CreateProfileInput) => Promise<void>;
  onTestProxy?: (id: string) => Promise<IpCheckResult | null>;
}

const PLATFORM_SUGGESTIONS = [
  'TikTok',
  'Facebook',
  'WhatsApp',
  'Instagram',
  'X',
  'YouTube',
  'Amazon',
  'Google',
  'Shopee'
];

export function NewProfileModal({ groups, defaultGroup, proxies, useSystemFontFallback, onClose, onCreate, onTestProxy }: Props) {
  const [name, setName] = useState('');
  const [group, setGroup] = useState(defaultGroup !== 'ALL' ? defaultGroup : '');
  const [platform, setPlatform] = useState('');
  const [proxyId, setProxyId] = useState(proxies[0]?.id || '');
  const [generatingFp, setGeneratingFp] = useState(false);
  const [generatedBanner, setGeneratedBanner] = useState<string | null>(null);
  const [seed, setSeed] = useState(() => String(Math.floor(100000 + Math.random() * 899999)));

  const [os, setOs] = useState('windows');
  const [osVersion, setOsVersion] = useState('');
  const [brand, setBrand] = useState('Chrome');
  const [brandVersion, setBrandVersion] = useState('');
  const [userAgent, setUserAgent] = useState('');
  const [cpuCores, setCpuCores] = useState(8);
  const [screenWidth, setScreenWidth] = useState(0);
  const [screenHeight, setScreenHeight] = useState(0);

  const [autoTimezoneByIp, setAutoTimezoneByIp] = useState(true);
  const [autoLangByIp, setAutoLangByIp] = useState(true);
  const [spoofFocusVisibility, setSpoofFocusVisibility] = useState(true);
  const [lang, setLang] = useState('en-US');
  const [acceptLang, setAcceptLang] = useState('en-US,en');
  const [timezone, setTimezone] = useState('America/New_York');

  const [showAdvanced, setShowAdvanced] = useState(false);
  const [webrtcPolicy, setWebrtcPolicy] = useState('disable_non_proxied_udp');
  const [geolocationMode, setGeolocationMode] = useState('prompt');
  const [doNotTrack, setDoNotTrack] = useState('default');
  const [hardwareAcceleration, setHardwareAcceleration] = useState(true);
  const [portScanProtection, setPortScanProtection] = useState(true);
  const [spoofDisabled, setSpoofDisabled] = useState<Record<SpoofDisableField, boolean>>({
    disableCanvasSpoof: false,
    disableWebglSpoof: false,
    disableAudioSpoof: false,
    disableClientRectsSpoof: false,
    disableFontSpoof: true
  });

  const [startUrl, setStartUrl] = useState('');
  const [defaultMode, setDefaultMode] = useState('manual');
  const [accountUsername, setAccountUsername] = useState('');
  const [accountPassword, setAccountPassword] = useState('');
  const [showPassword, setShowPassword] = useState(false);
  const [cookies, setCookies] = useState('');
  const [note, setNote] = useState('');
  const [submitting, setSubmitting] = useState(false);

  const cookieSummary = describeCookieText(cookies);
  const osMeta = OS_OPTIONS.find((item) => item.value === os) || OS_OPTIONS[0];
  const resolutionValue = `${screenWidth}x${screenHeight}`;
  const selectedProxy = proxies.find((px) => px.id === proxyId) || null;

  const handleResolutionPreset = (val: string) => {
    const [w, h] = val.split('x').map(Number);
    setScreenWidth(Number.isFinite(w) ? w : 0);
    setScreenHeight(Number.isFinite(h) ? h : 0);
  };

  const handleGenerateByProxyIp = async () => {
    if (generatingFp) return;
    setGeneratingFp(true);
    try {
      const { fp, sourceLabel } = await generateFingerprintForProxy(selectedProxy, onTestProxy);
      setSeed(String(fp.seed));
      setOs(fp.os);
      setOsVersion(fp.osVersion);
      setBrand(fp.brand);
      setBrandVersion(fp.brandVersion);
      setUserAgent(fp.userAgent);
      setCpuCores(fp.cpuCores);
      setScreenWidth(fp.screenWidth);
      setScreenHeight(fp.screenHeight);
      setLang(fp.lang);
      setAcceptLang(fp.acceptLang);
      setTimezone(fp.timezone);
      setAutoTimezoneByIp(fp.autoTimezoneByIp);
      setAutoLangByIp(fp.autoLangByIp);
      setSpoofFocusVisibility(fp.spoofFocusVisibility);
      setGeolocationMode(fp.geolocationMode);
      setHardwareAcceleration(fp.hardwareAcceleration);
      setWebrtcPolicy(fp.webrtcPolicy);
      setDoNotTrack(fp.doNotTrack);
      setPortScanProtection(fp.portScanProtection);
      setSpoofDisabled((previous) => ({
        disableCanvasSpoof: fp.disableCanvasSpoof,
        disableWebglSpoof: fp.disableWebglSpoof,
        disableAudioSpoof: fp.disableAudioSpoof,
        disableClientRectsSpoof: fp.disableClientRectsSpoof,
        disableFontSpoof: useSystemFontFallback ? previous.disableFontSpoof : fp.disableFontSpoof
      }));
      const osLabel = fp.os === 'macos' ? 'macOS' : 'Windows';
      setGeneratedBanner(
        `已按${sourceLabel}生成：${osLabel} / ${fp.brand} · ${fp.cpuCores} 核 · ${fp.screenWidth}×${fp.screenHeight} · ${fp.lang} · 种子 #${fp.seed}`
      );
    } finally {
      setGeneratingFp(false);
    }
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    setSubmitting(true);
    try {
      await onCreate({
        name: name.trim(),
        group,
        platform: platform.trim(),
        proxyId: proxyId || null,
        seed: Number(seed) || undefined,
        os,
        osVersion: osVersion.trim(),
        brand,
        brandVersion: brandVersion.trim(),
        userAgent: userAgent.trim(),
        cpuCores,
        screenWidth,
        screenHeight,
        hardwareAcceleration,
        lang: lang.trim() || 'en-US',
        acceptLang: acceptLang.trim() || 'en-US,en',
        timezone: timezone.trim() || 'America/New_York',
        autoTimezoneByIp,
        autoLangByIp,
        geolocationMode,
        webrtcPolicy,
        doNotTrack,
        portScanProtection,
        spoofFocusVisibility,
        ...spoofDisabled,
        startUrl: startUrl.trim(),
        defaultMode,
        accountUsername: accountUsername.trim(),
        accountPassword,
        cookies: cookies.trim(),
        note
      });
      onClose();
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center p-4" style={{ background: 'rgba(0,0,0,0.6)' }}>
      <div className="xiya-card w-full max-w-2xl max-h-[90vh] overflow-y-auto p-5 space-y-4">
        <div className="flex items-center justify-between">
          <div>
            <h3 className="text-base font-semibold">新建独立指纹环境</h3>
            <p className="text-xs text-[var(--muted)]">绑定固定 --fingerprint 种子与隔离目录，账号与分组完全由你自定义</p>
          </div>
          <button type="button" onClick={onClose} className="p-1 text-[var(--muted)] hover:text-[var(--text)] cursor-pointer">
            <X className="w-4 h-4" />
          </button>
        </div>

        <form onSubmit={handleSubmit} className="space-y-3 text-xs">
          <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">环境名称 *</span>
              <input
                required
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder="例如：主号-01 或 店铺运营环境"
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
              />
            </label>

            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">所属环境分组（选填）</span>
              <select
                value={group}
                onChange={(e) => setGroup(e.target.value)}
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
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
            </label>

            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">平台 / 站点（选填）</span>
              <input
                list="xiya-platform-suggestions"
                value={platform}
                onChange={(e) => setPlatform(e.target.value)}
                placeholder="选填，如网站或平台名，留空亦可"
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
              />
              <datalist id="xiya-platform-suggestions">
                {PLATFORM_SUGGESTIONS.map((s) => (
                  <option key={s} value={s} />
                ))}
              </datalist>
            </label>

            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">绑定代理</span>
              <select
                value={proxyId}
                onChange={(e) => setProxyId(e.target.value)}
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
              >
                <option value="" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                  暂不绑定（直连）
                </option>
                {proxies.map((px) => (
                  <option key={px.id} value={px.id} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                    {px.label} ({px.proxyType.toUpperCase()})
                  </option>
                ))}
              </select>
            </label>

            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">指纹种子 (--fingerprint)</span>
              <div className="flex gap-1.5">
                <input
                  value={seed}
                  onChange={(e) => setSeed(e.target.value)}
                  className="flex-1 px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] font-mono outline-none"
                />
                <button
                  type="button"
                  onClick={() => setSeed(String(Math.floor(100000 + Math.random() * 899999)))}
                  className="px-2.5 rounded-lg bg-[var(--bg-chip)] border border-[var(--border)] cursor-pointer"
                >
                  随机
                </button>
              </div>
            </label>

            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">浏览器品牌 / 系统</span>
              <div className="grid grid-cols-2 gap-1.5">
                <select
                  value={brand}
                  onChange={(e) => setBrand(e.target.value)}
                  className="px-2.5 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
                >
                  {BRAND_OPTIONS.map((b) => (
                    <option key={b} value={b} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                      {b}
                    </option>
                  ))}
                </select>
                <select
                  value={os}
                  onChange={(e) => {
                    const nextOs = e.target.value;
                    const { aligned } = alignCrossPlatformDraft({
                      os: nextOs,
                      brand,
                      osVersion,
                      disableWebglSpoof: spoofDisabled.disableWebglSpoof,
                      userAgent
                    });
                    setOs(aligned.os);
                    setBrand(aligned.brand);
                    setOsVersion(aligned.osVersion);
                    if (aligned.disableWebglSpoof !== spoofDisabled.disableWebglSpoof) {
                      setSpoofDisabled((prev) => ({ ...prev, disableWebglSpoof: aligned.disableWebglSpoof }));
                    }
                  }}
                  className="px-2.5 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
                >
                  {OS_OPTIONS.map((item) => (
                    <option key={item.value} value={item.value} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                      {item.label}
                    </option>
                  ))}
                </select>
              </div>
              {isWindowsDesktop() && os !== 'windows' && (
                <span className="block text-[var(--muted)]">在 Windows 上选择其他平台可能缺少对应字体。</span>
              )}
            </label>

            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">系统版本（选填）</span>
              <input
                value={osVersion}
                onChange={(e) => setOsVersion(e.target.value)}
                placeholder={osMeta.versionPlaceholder}
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] font-mono outline-none"
              />
            </label>

            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">CPU 核数 / 窗口分辨率</span>
              <div className="grid grid-cols-2 gap-1.5">
                <select
                  value={cpuCores}
                  onChange={(e) => setCpuCores(Number(e.target.value))}
                  className="px-2.5 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
                >
                  {CPU_CORE_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                      {opt.label}
                    </option>
                  ))}
                </select>
                <select
                  value={
                    RESOLUTION_PRESETS.some((r) => `${r.width}x${r.height}` === resolutionValue)
                      ? resolutionValue
                      : '0x0'
                  }
                  onChange={(e) => handleResolutionPreset(e.target.value)}
                  className="px-2.5 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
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
                </select>
              </div>
            </label>
          </div>

          {/* One-Click Proxy-IP-Based Fingerprint Generator Bar */}
          <div className="p-3 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] space-y-2">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="space-y-0.5 min-w-0">
                <div className="font-semibold inline-flex items-center gap-1.5">
                  <Sparkles className="w-3.5 h-3.5" style={{ color: 'var(--accent)' }} />
                  <span>基于绑定代理 IP 随机生成指纹</span>
                </div>
                <div className="font-mono text-[var(--muted)] truncate">
                  {selectedProxy
                    ? selectedProxy.lastCheck?.ok
                      ? `已测活出口：${selectedProxy.lastCheck.exitIp || '-'} · ${selectedProxy.lastCheck.country || '-'} · ${selectedProxy.lastCheck.timezone || '-'}`
                      : `节点「${selectedProxy.label}」未测活（点击生成时自动检测出口 IP 与时区）`
                    : '当前未绑定代理（将按主流真实设备随机生成配套指纹）'}
                </div>
              </div>
              <button
                type="button"
                disabled={generatingFp}
                onClick={handleGenerateByProxyIp}
                className="xiya-btn inline-flex items-center gap-1.5 px-3 py-1.5 font-medium bg-[var(--accent)] text-[var(--accent-fg)] cursor-pointer disabled:opacity-50 shrink-0"
              >
                <Wand2 className="w-3.5 h-3.5" />
                {generatingFp
                  ? '检测代理 IP 并生成中...'
                  : selectedProxy
                    ? '基于代理 IP 随机生成指纹'
                    : '一键随机生成指纹'}
              </button>
            </div>
            {generatedBanner && (
              <div
                className="px-2.5 py-1.5 rounded text-xs font-mono"
                style={{ background: 'var(--accent-soft)', color: 'var(--success)' }}
              >
                ✓ {generatedBanner}
              </div>
            )}
          </div>

          {/* Language & Timezone + IP Auto-Sync */}
          <div className="p-3 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] space-y-2.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="font-semibold">时区与语言设置</span>
              <div className="flex flex-wrap items-center gap-4">
                <label className="inline-flex items-center gap-1.5 cursor-pointer select-none">
                  <input
                    type="checkbox"
                    checked={autoTimezoneByIp}
                    onChange={(e) => setAutoTimezoneByIp(e.target.checked)}
                    style={{ accentColor: 'var(--accent)' }}
                  />
                  <span>基于代理 IP 自动同步时区</span>
                </label>
                <label className="inline-flex items-center gap-1.5 cursor-pointer select-none">
                  <input
                    type="checkbox"
                    checked={autoLangByIp}
                    onChange={(e) => setAutoLangByIp(e.target.checked)}
                    style={{ accentColor: 'var(--accent)' }}
                  />
                  <span>基于代理 IP 自动同步语言</span>
                </label>
              </div>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5">
              <label className="space-y-1 block">
                <span className="text-[var(--muted)]">界面与主语言 (--lang)</span>
                <input
                  value={lang}
                  onChange={(e) => setLang(e.target.value)}
                  placeholder="en-US"
                  className="w-full px-3 py-1.5 rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] font-mono outline-none"
                />
              </label>
              <label className="space-y-1 block">
                <span className="text-[var(--muted)]">Accept-Language 优先级</span>
                <input
                  value={acceptLang}
                  onChange={(e) => setAcceptLang(e.target.value)}
                  placeholder="vi-VN,en-US,en"
                  className="w-full px-3 py-1.5 rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] font-mono outline-none"
                />
              </label>
              <label className="space-y-1 block">
                <span className="text-[var(--muted)]">备用/手动时区 (--timezone)</span>
                <input
                  value={timezone}
                  onChange={(e) => setTimezone(e.target.value)}
                  placeholder="America/New_York"
                  className="w-full px-3 py-1.5 rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] font-mono outline-none"
                />
              </label>
            </div>
          </div>

          <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">默认启动网址</span>
              <input
                value={startUrl}
                onChange={(e) => setStartUrl(e.target.value)}
                placeholder="留空则使用全局默认启动页（如 https://pingip.co/）"
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] font-mono outline-none"
              />
            </label>
            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">启动模式</span>
              <select
                value={defaultMode}
                onChange={(e) => setDefaultMode(e.target.value)}
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
              >
                <option value="manual" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>人工纯净模式（无 CDP 调试端口）</option>
                <option value="agent" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>自动化 CDP 模式（开放远程调试）</option>
              </select>
            </label>
          </div>

          {/* Collapsible Advanced Fingerprint & Privacy Section */}
          <div className="rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)]">
            <button
              type="button"
              onClick={() => setShowAdvanced((v) => !v)}
              className="w-full px-3 py-2.5 flex items-center justify-between text-left font-semibold cursor-pointer"
            >
              <span className="inline-flex items-center gap-1.5">
                {showAdvanced ? <ChevronDown className="w-3.5 h-3.5" /> : <ChevronRight className="w-3.5 h-3.5" />}
                高级指纹与隐私选项（默认已开启全套伪装）
              </span>
              <span className="text-[var(--muted)] font-normal">
                UA / WebRTC / DNT / 噪音分项开关
              </span>
            </button>

            {showAdvanced && (
              <div className="px-3 pb-3 pt-1 space-y-3 border-t border-[var(--border)]">
                <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5 pt-2">
                  <label className="space-y-1 block">
                    <span className="text-[var(--muted)]">品牌版本号（选填）</span>
                    <input
                      value={brandVersion}
                      onChange={(e) => setBrandVersion(e.target.value)}
                      placeholder="如 148.0.7778.215"
                      className="w-full px-2.5 py-1.5 rounded border border-[var(--border)] bg-[var(--bg-surface)] font-mono outline-none"
                    />
                  </label>
                  <label className="space-y-1 block sm:col-span-2">
                    <span className="text-[var(--muted)]">自定义 User-Agent（留空则自动匹配内核与系统）</span>
                    <input
                      value={userAgent}
                      onChange={(e) => setUserAgent(e.target.value)}
                      placeholder="留空推荐：自动成套生成与 Sec-Ch-Ua 一致的 UA"
                      className="w-full px-2.5 py-1.5 rounded border border-[var(--border)] bg-[var(--bg-surface)] font-mono outline-none"
                    />
                  </label>
                </div>

                <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5">
                  <label className="space-y-1 block">
                    <span className="text-[var(--muted)]">WebRTC 策略</span>
                    <select
                      value={webrtcPolicy}
                      onChange={(e) => setWebrtcPolicy(e.target.value)}
                      className="w-full px-2.5 py-1.5 rounded border border-[var(--border)] bg-[var(--bg-surface)] outline-none"
                    >
                      {WEBRTC_OPTIONS.map((opt) => (
                        <option key={opt.value} value={opt.value} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                          {opt.label}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label className="space-y-1 block">
                    <span className="text-[var(--muted)]">地理位置权限</span>
                    <select
                      value={geolocationMode}
                      onChange={(e) => setGeolocationMode(e.target.value)}
                      className="w-full px-2.5 py-1.5 rounded border border-[var(--border)] bg-[var(--bg-surface)] outline-none"
                    >
                      {GEO_OPTIONS.map((opt) => (
                        <option key={opt.value} value={opt.value} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                          {opt.label}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label className="space-y-1 block">
                    <span className="text-[var(--muted)]">Do Not Track</span>
                    <select
                      value={doNotTrack}
                      onChange={(e) => setDoNotTrack(e.target.value)}
                      className="w-full px-2.5 py-1.5 rounded border border-[var(--border)] bg-[var(--bg-surface)] outline-none"
                    >
                      {DNT_OPTIONS.map((opt) => (
                        <option key={opt.value} value={opt.value} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                          {opt.label}
                        </option>
                      ))}
                    </select>
                  </label>
                </div>

                <div className="flex flex-wrap items-center gap-5">
                  <label className="inline-flex items-center gap-1.5 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={hardwareAcceleration}
                      onChange={(e) => setHardwareAcceleration(e.target.checked)}
                      style={{ accentColor: 'var(--accent)' }}
                    />
                    <span>启用硬件加速（关闭则传 --disable-gpu）</span>
                  </label>
                  <label className="inline-flex items-center gap-1.5 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={portScanProtection}
                      onChange={(e) => setPortScanProtection(e.target.checked)}
                      style={{ accentColor: 'var(--accent)' }}
                    />
                    <span>端口扫描保护（Private Network Access）</span>
                  </label>
                  <label className="inline-flex items-center gap-1.5 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={spoofFocusVisibility}
                      onChange={(e) => setSpoofFocusVisibility(e.target.checked)}
                      style={{ accentColor: 'var(--accent)' }}
                    />
                    <span>后台失焦/可见性保活欺骗 (Focus/Visibility Spoof)</span>
                  </label>
                </div>

                <div className="space-y-1.5">
                  <div className="text-[var(--muted)]">指纹噪音与字体兼容</div>
                  <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
                    {SPOOF_MODULES.map((m) => {
                      const isFont = m.key === 'disableFontSpoof';
                      const globallyEnabled = isFont && useSystemFontFallback;
                      const checked = isFont ? globallyEnabled || spoofDisabled[m.key] : !spoofDisabled[m.key];
                      return (
                        <label
                          key={m.key}
                          className={`flex items-center justify-between gap-2 px-2.5 py-1.5 rounded border border-[var(--border)] bg-[var(--bg-surface)] ${globallyEnabled ? '' : 'cursor-pointer'}`}
                        >
                          <span>
                            {isFont ? '使用系统字体' : m.label}
                            {isFont && (
                              <span className="block text-[var(--muted)]">
                                {globallyEnabled ? '已由「高级 → 多语言字体兼容」开启。' : '开启可改善多语言网页的文字显示。'}
                              </span>
                            )}
                          </span>
                          <span className="inline-flex items-center gap-1.5 shrink-0">
                            {!isFont && (
                              <span style={{ color: checked ? 'var(--success)' : 'var(--warning)' }}>
                                {checked ? '噪音伪装' : '真实(已关)'}
                              </span>
                            )}
                            <input
                              type="checkbox"
                              checked={checked}
                              disabled={globallyEnabled}
                              onChange={(e) => {
                                const next = e.currentTarget.checked;
                                setSpoofDisabled((prev) => ({
                                  ...prev,
                                  [m.key]: isFont ? next : !next
                                }));
                              }}
                              style={{ accentColor: 'var(--accent)' }}
                            />
                          </span>
                        </label>
                      );
                    })}
                  </div>
                </div>
              </div>
            )}
          </div>

          {/* Account Credentials & Cookie Section */}
          <div className="p-3 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] space-y-2.5">
            <div className="flex items-center justify-between">
              <span className="font-semibold">账号信息与 Cookie（选填，仅存本地）</span>
              <span
                className="px-2 py-0.5 rounded font-mono text-[var(--muted)]"
                style={{ background: cookieSummary.empty ? 'var(--bg-chip)' : 'var(--accent-soft)', color: cookieSummary.empty ? 'var(--muted)' : 'var(--accent)' }}
              >
                {cookieSummary.label}
              </span>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
              <label className="space-y-1 block">
                <span className="text-[var(--muted)]">平台账号</span>
                <input
                  value={accountUsername}
                  onChange={(e) => setAccountUsername(e.target.value)}
                  placeholder="邮箱 / 手机号 / 用户名"
                  className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] font-mono outline-none"
                />
              </label>
              <label className="space-y-1 block">
                <span className="text-[var(--muted)]">平台密码</span>
                <div className="flex items-center rounded-lg border border-[var(--border)] bg-[var(--bg-surface)]">
                  <input
                    type={showPassword ? 'text' : 'password'}
                    value={accountPassword}
                    onChange={(e) => setAccountPassword(e.target.value)}
                    placeholder="选填密码"
                    className="flex-1 px-3 py-2 bg-transparent font-mono outline-none min-w-0"
                  />
                  <button
                    type="button"
                    onClick={() => setShowPassword((v) => !v)}
                    className="px-2.5 py-2 text-[var(--muted)] hover:text-[var(--text)] cursor-pointer"
                    title={showPassword ? '隐藏密码' : '显示密码'}
                  >
                    {showPassword ? <EyeOff className="w-3.5 h-3.5" /> : <Eye className="w-3.5 h-3.5" />}
                  </button>
                </div>
              </label>
            </div>

            <label className="space-y-1 block">
              <span className="text-[var(--muted)]">Cookie</span>
              <textarea
                rows={3}
                value={cookies}
                onChange={(e) => setCookies(e.target.value)}
                placeholder="选填：粘贴 JSON 数组或 Header Cookie (k=v; k2=v2) 随环境保存"
                className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] font-mono outline-none resize-y"
              />
            </label>
          </div>

          <label className="space-y-1 block">
            <span className="text-[var(--muted)]">备注</span>
            <input
              value={note}
              onChange={(e) => setNote(e.target.value)}
              placeholder="账号用途或排期备注"
              className="w-full px-3 py-2 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] outline-none"
            />
          </label>

          <div className="flex justify-end gap-2 pt-2">
            <button type="button" onClick={onClose} className="xiya-btn px-4 py-2 bg-[var(--bg-chip)] border border-[var(--border)] cursor-pointer">
              取消
            </button>
            <button
              type="submit"
              disabled={submitting}
              className="xiya-btn px-4 py-2 font-medium bg-[var(--accent)] text-[var(--accent-fg)] cursor-pointer"
            >
              {submitting ? '创建中...' : '创建环境'}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
