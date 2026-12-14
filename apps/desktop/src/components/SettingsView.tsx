import { useEffect, useState } from 'react';
import { Check, Cpu, FolderOpen, LayoutGrid, List, Moon, ShieldCheck, Sun } from 'lucide-react';
import { AboutUpdatesView } from './AboutUpdatesView';
import { api } from '../api';
import { isWindowsDesktop } from '../utils/fingerprintOptions';
import { ACCENTS } from '../theme';
import type { AccentId, AppSettings, KernelInfo } from '../types';

type SettingsSubTab = 'appearance' | 'sound' | 'system' | 'startup' | 'network' | 'privacy' | 'advanced' | 'about';

const SUBTABS: { id: SettingsSubTab; label: string }[] = [
  { id: 'appearance', label: '外观' },
  { id: 'sound', label: '声音' },
  { id: 'system', label: '系统' },
  { id: 'startup', label: '启动' },
  { id: 'network', label: '网络' },
  { id: 'privacy', label: '隐私' },
  { id: 'advanced', label: '高级' },
  { id: 'about', label: '关于与更新' }
];

interface Props {
  settings: AppSettings;
  kernels: KernelInfo[];
  dataDir: string;
  dpapiProtected: boolean;
  onUpdateSettings: (next: AppSettings) => Promise<void>;
  onOpenDataDir: () => Promise<void>;
}

function ToggleSwitch({
  checked,
  disabled,
  onChange
}: {
  checked: boolean;
  disabled?: boolean;
  onChange: (next: boolean) => void;
}) {
  return (
    <span className="relative inline-flex items-center shrink-0">
      <input
        type="checkbox"
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.currentTarget.checked)}
        className="peer sr-only"
      />
      <span
        aria-hidden="true"
        className="w-9 h-5 rounded-full border transition-colors flex items-center px-0.5 peer-focus-visible:ring-2 peer-focus-visible:ring-[var(--accent-ring)] peer-disabled:opacity-45"
        style={{
          background: checked ? 'var(--accent)' : 'var(--bg-chip)',
          borderColor: checked ? 'var(--accent-border)' : 'var(--border-strong)'
        }}
      >
        <span
          className="w-3.5 h-3.5 rounded-full transition-transform shadow-sm"
          style={{
            background: checked ? 'var(--accent-fg)' : 'var(--muted)',
            transform: checked ? 'translateX(16px)' : 'translateX(0px)'
          }}
        />
      </span>
    </span>
  );
}

function DefaultStartPage({ value, onSave }: { value: string; onSave: (url: string) => void }) {
  const [draft, setDraft] = useState(value);
  const [error, setError] = useState('');

  useEffect(() => { setDraft(value); }, [value]);

  function save(input: string) {
    const url = input.trim();
    if (url && (!/^https?:\/\//i.test(url) || !URL.canParse(url))) {
      setError('请输入完整的 HTTP 或 HTTPS 网址，或将启动页留空。');
      return;
    }
    setDraft(url);
    setError('');
    if (url !== value) onSave(url);
  }

  return (
    <form className="space-y-2.5 border-t border-[var(--border)] pt-3.5" onSubmit={(event) => {
      event.preventDefault();
      save(draft);
    }}>
      <div className="space-y-0.5">
        <label htmlFor="default-start-page" className="font-medium text-[var(--text)] block">全局默认启动页</label>
        <p className="text-[var(--muted)]">环境未设置启动页时使用此网址。清空后打开空白页。</p>
      </div>
      <div className="flex flex-wrap gap-2">
        <input
          id="default-start-page"
          className="xiya-input min-w-0 grow px-3 py-1.5 font-mono"
          inputMode="url"
          value={draft}
          placeholder="https://pingip.co/"
          aria-invalid={Boolean(error)}
          aria-describedby={error ? 'default-start-page-error' : undefined}
          onChange={(event) => { setDraft(event.currentTarget.value); setError(''); }}
        />
        <button type="submit" className="xiya-btn-primary px-3 py-1.5" disabled={draft.trim() === value}>
          保存启动页
        </button>
      </div>
      {error && <p id="default-start-page-error" role="alert" className="text-[var(--danger)]">{error}</p>}
      <div className="flex flex-wrap gap-1.5">
        {['https://pingip.co/', 'https://cleanip.io/', 'https://browserleaks.com/'].map((url) => (
          <button type="button" className="xiya-btn-secondary px-2.5 py-1 text-[11px] font-mono" key={url} onClick={() => save(url)}>
            {new URL(url).hostname}
          </button>
        ))}
        <button type="button" className="xiya-btn-ghost px-2.5 py-1 text-[11px]" onClick={() => save('')}>
          清空（空白页）
        </button>
      </div>
    </form>
  );
}

export function SettingsView({ settings, kernels, dataDir, dpapiProtected, onUpdateSettings, onOpenDataDir }: Props) {
  const unixStateProtected = api.isTauri() && !isWindowsDesktop() && !dpapiProtected;
  const stateProtected = dpapiProtected || unixStateProtected;
  const nativeCanvasRequired = api.isTauri()
    && /\b(?:Linux|Macintosh|Mac OS X)\b/i.test(navigator.userAgent)
    && /^148(?:\.|$)/.test(settings.kernelVersion);
  const [subTab, setSubTab] = useState<SettingsSubTab>('appearance');

  const patch = (partial: Partial<AppSettings>) => {
    onUpdateSettings({ ...settings, ...partial });
  };

  return (
    <div className="space-y-4 text-xs">
      <div className="overflow-x-auto no-scrollbar pb-0.5">
        <div className="xiya-segmented" role="tablist" aria-label="设置分类">
          {SUBTABS.map((sb) => {
            const active = subTab === sb.id;
            return (
              <button
                key={sb.id}
                type="button"
                role="tab"
                aria-selected={active}
                aria-pressed={active}
                data-active={active}
                onClick={() => setSubTab(sb.id)}
                className="xiya-segmented-item"
              >
                {sb.label}
              </button>
            );
          })}
        </div>
      </div>

      {subTab === 'appearance' && (
        <div className="grid grid-cols-1 lg:grid-cols-2 gap-3.5">
          <div className="xiya-card p-4 space-y-3.5">
            <div className="flex items-center justify-between gap-2">
              <div className="font-semibold text-sm">主题模式与品牌主色</div>
              <span className="xiya-badge">{settings.theme === 'darkA' ? '暗夜 A' : '日照 D'}</span>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
              {/* Dark A Mini Window Preview Card */}
              <button
                type="button"
                onClick={() => patch({ theme: 'darkA' })}
                className="xiya-card-interactive p-3 text-left cursor-pointer space-y-2.5"
                style={{
                  borderColor: settings.theme === 'darkA' ? 'var(--accent)' : 'var(--border)',
                  background: settings.theme === 'darkA' ? 'var(--accent-soft)' : 'var(--bg-subtle)',
                  boxShadow: settings.theme === 'darkA' ? '0 0 0 2px var(--accent-ring)' : undefined
                }}
              >
                <div className="rounded-lg border border-[#252B3B] bg-[#0B0D12] p-2 space-y-1.5">
                  <div className="flex items-center justify-between">
                    <div className="flex items-center gap-1">
                      <span className="w-1.5 h-1.5 rounded-full bg-[#EF4444]" />
                      <span className="w-1.5 h-1.5 rounded-full bg-[#F59E0B]" />
                      <span className="w-1.5 h-1.5 rounded-full bg-[#22C55E]" />
                    </div>
                    <span className="h-1.5 w-8 rounded-full" style={{ background: 'var(--accent)' }} />
                  </div>
                  <div className="grid grid-cols-4 gap-1.5">
                    <div className="col-span-1 h-8 rounded bg-[#10131B] border border-[#252B3B]" />
                    <div className="col-span-3 h-8 rounded bg-[#141822] border border-[#252B3B] p-1 space-y-1">
                      <div className="h-1.5 w-2/3 rounded bg-[#252B3B]" />
                      <div className="h-1.5 w-1/2 rounded bg-[#1C2230]" />
                    </div>
                  </div>
                </div>
                <div className="flex items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-1.5 font-semibold text-[var(--text)]">
                    <Moon className="w-3.5 h-3.5 text-[var(--accent)]" />
                    暗夜 A
                  </span>
                  <span className="text-[11px] text-[var(--muted)]">Obsidian Precision</span>
                </div>
              </button>

              {/* Light D Mini Window Preview Card */}
              <button
                type="button"
                onClick={() => patch({ theme: 'lightD' })}
                className="xiya-card-interactive p-3 text-left cursor-pointer space-y-2.5"
                style={{
                  borderColor: settings.theme === 'lightD' ? 'var(--accent)' : 'var(--border)',
                  background: settings.theme === 'lightD' ? 'var(--accent-soft)' : 'var(--bg-subtle)',
                  boxShadow: settings.theme === 'lightD' ? '0 0 0 2px var(--accent-ring)' : undefined
                }}
              >
                <div className="rounded-lg border border-[#CBD5E1] bg-[#F4F6FB] p-2 space-y-1.5">
                  <div className="flex items-center justify-between">
                    <div className="flex items-center gap-1">
                      <span className="w-1.5 h-1.5 rounded-full bg-[#EF4444]" />
                      <span className="w-1.5 h-1.5 rounded-full bg-[#F59E0B]" />
                      <span className="w-1.5 h-1.5 rounded-full bg-[#22C55E]" />
                    </div>
                    <span className="h-1.5 w-8 rounded-full" style={{ background: 'var(--accent)' }} />
                  </div>
                  <div className="grid grid-cols-4 gap-1.5">
                    <div className="col-span-1 h-8 rounded bg-white/90 border border-[#E3E8F2]" />
                    <div className="col-span-3 h-8 rounded bg-white border border-[#E3E8F2] p-1 space-y-1">
                      <div className="h-1.5 w-2/3 rounded bg-[#CBD5E1]" />
                      <div className="h-1.5 w-1/2 rounded bg-[#E9EEF7]" />
                    </div>
                  </div>
                </div>
                <div className="flex items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-1.5 font-semibold text-[var(--text)]">
                    <Sun className="w-3.5 h-3.5 text-[var(--warning)]" />
                    日照 D
                  </span>
                  <span className="text-[11px] text-[var(--muted)]">Frosted Aura</span>
                </div>
              </button>
            </div>

            <div className="space-y-1.5 pt-1">
              <div className="text-[var(--muted)] font-medium">品牌主色</div>
              <div className="flex flex-wrap gap-2">
                {(Object.keys(ACCENTS) as AccentId[]).map((id) => {
                  const ac = ACCENTS[id];
                  const act = settings.accent === id;
                  return (
                    <button
                      key={id}
                      type="button"
                      onClick={() => patch({ accent: id })}
                      className="xiya-btn inline-flex items-center gap-1.5 px-2.5 py-1.5 border cursor-pointer"
                      style={{
                        background: act ? 'var(--bg-elevated)' : 'var(--bg-subtle)',
                        borderColor: act ? ac.hex : 'var(--border)',
                        boxShadow: act ? `0 0 0 2px ${ac.ring}` : undefined
                      }}
                    >
                      <span className="w-3 h-3 rounded-full flex items-center justify-center" style={{ background: ac.hex }}>
                        {act && <Check className="w-2 h-2" style={{ color: ac.fg }} />}
                      </span>
                      <span className="font-medium">{ac.name}</span>
                    </button>
                  );
                })}
              </div>
            </div>
          </div>

          <div className="xiya-card p-4 space-y-3.5">
            <div className="flex items-center justify-between gap-2">
              <div className="font-semibold text-sm">默认列表密度与界面语言</div>
              <span className="xiya-badge">{settings.density === 'table' ? '紧凑表格' : '可视化卡片'}</span>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
              {/* Table Density Preview */}
              <button
                type="button"
                onClick={() => patch({ density: 'table' })}
                className="xiya-card-interactive p-3 text-left cursor-pointer space-y-2.5"
                style={{
                  borderColor: settings.density === 'table' ? 'var(--accent)' : 'var(--border)',
                  background: settings.density === 'table' ? 'var(--accent-soft)' : 'var(--bg-subtle)',
                  boxShadow: settings.density === 'table' ? '0 0 0 2px var(--accent-ring)' : undefined
                }}
              >
                <div className="rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] p-2 space-y-1.5">
                  <div className="h-2 w-full rounded bg-[var(--bg-chip)]" />
                  <div className="h-1.5 w-full rounded bg-[var(--border)]" />
                  <div className="h-1.5 w-full rounded bg-[var(--border)]" />
                  <div className="h-1.5 w-5/6 rounded bg-[var(--border)]" />
                </div>
                <div className="flex items-center justify-between">
                  <span className="inline-flex items-center gap-1.5 font-semibold text-[var(--text)]">
                    <List className="w-3.5 h-3.5 text-[var(--accent)]" />
                    紧凑表格
                  </span>
                  <span className="text-[11px] text-[var(--muted)]">高信息密度</span>
                </div>
              </button>

              {/* Card Density Preview */}
              <button
                type="button"
                onClick={() => patch({ density: 'card' })}
                className="xiya-card-interactive p-3 text-left cursor-pointer space-y-2.5"
                style={{
                  borderColor: settings.density === 'card' ? 'var(--accent)' : 'var(--border)',
                  background: settings.density === 'card' ? 'var(--accent-soft)' : 'var(--bg-subtle)',
                  boxShadow: settings.density === 'card' ? '0 0 0 2px var(--accent-ring)' : undefined
                }}
              >
                <div className="grid grid-cols-2 gap-1.5 rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] p-2">
                  <div className="h-5 rounded bg-[var(--bg-chip)] border border-[var(--border)]" />
                  <div className="h-5 rounded bg-[var(--bg-chip)] border border-[var(--border)]" />
                  <div className="h-5 rounded bg-[var(--bg-chip)] border border-[var(--border)]" />
                  <div className="h-5 rounded bg-[var(--bg-chip)] border border-[var(--border)]" />
                </div>
                <div className="flex items-center justify-between">
                  <span className="inline-flex items-center gap-1.5 font-semibold text-[var(--text)]">
                    <LayoutGrid className="w-3.5 h-3.5 text-[var(--accent)]" />
                    可视化卡片
                  </span>
                  <span className="text-[11px] text-[var(--muted)]">分组平铺浏览</span>
                </div>
              </button>
            </div>

            <div className="flex items-center justify-between gap-2 pt-2 border-t border-[var(--border)]">
              <span className="text-[var(--muted)] font-medium">界面语言</span>
              <div className="flex items-center gap-2">
                <span
                  className="xiya-badge"
                  style={{ background: 'var(--accent-soft)', color: 'var(--accent)', borderColor: 'var(--accent-border)' }}
                >
                  简体中文
                </span>
                <button type="button" disabled className="xiya-btn-secondary px-2.5 py-1 text-[11px]">
                  English · 待接入
                </button>
              </div>
            </div>
          </div>
        </div>
      )}

      {subTab === 'sound' && (
        <div className="xiya-card p-4 space-y-3.5">
          <div className="font-semibold text-sm">提示音与子智能体静音控制</div>
          <label className="flex items-start justify-between gap-4 cursor-pointer">
            <div className="space-y-0.5">
              <div className="font-medium text-[var(--text)]">遇验证码 / 2FA 暂停时播放提示音</div>
              <div className="text-[var(--muted)]">多号自动化运行遇到人机验证弹窗时第一时间提醒人工接管</div>
            </div>
            <ToggleSwitch
              checked={settings.soundCaptchaAlert}
              onChange={(checked) => patch({ soundCaptchaAlert: checked })}
            />
          </label>
          <label className="flex items-start justify-between gap-4 pt-3 border-t border-[var(--border)] cursor-pointer">
            <div className="space-y-0.5">
              <div className="font-medium text-[var(--text)]">自动化窗口默认静音</div>
              <div className="text-[var(--muted)]">以自动化模式启动的浏览器窗口默认静音。</div>
            </div>
            <ToggleSwitch
              checked={settings.soundMuteAuto}
              onChange={(checked) => patch({ soundMuteAuto: checked })}
            />
          </label>
        </div>
      )}

      {subTab === 'system' && (
        <div className="space-y-3.5">
          <div className="xiya-card p-4 space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="font-semibold text-sm inline-flex items-center gap-2">
                <Cpu className="w-4 h-4 text-[var(--accent)]" aria-hidden="true" />
                FingerprintChromium 内核管理
              </span>
              <span className="xiya-badge font-mono" style={{ background: 'var(--accent-soft)', color: 'var(--accent)', borderColor: 'var(--accent-border)' }}>
                当前：{settings.kernelVersion}
              </span>
            </div>
            <div className="grid grid-cols-1 md:grid-cols-2 gap-2.5">
              {kernels.map((k) => {
                const selected = settings.kernelVersion === k.version;
                return (
                  <button
                    key={k.version}
                    type="button"
                    onClick={() => patch({ kernelVersion: k.version })}
                    className="xiya-card-interactive text-left p-3.5 cursor-pointer space-y-1.5"
                    style={{
                      background: selected ? 'var(--accent-soft)' : 'var(--bg-subtle)',
                      borderColor: selected ? 'var(--accent)' : 'var(--border)'
                    }}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-mono font-semibold text-sm">{k.version}</span>
                      <span
                        className="xiya-badge"
                        style={{
                          background: k.installed ? 'var(--success-soft)' : 'var(--warning-soft)',
                          color: k.installed ? 'var(--success)' : 'var(--warning)',
                          borderColor: 'transparent'
                        }}
                      >
                        <span
                          className="xiya-status-dot"
                          style={{ background: k.installed ? 'var(--success)' : 'var(--warning)' }}
                        />
                        {k.installed ? (selected ? '已选中且就绪' : '已就绪') : '未解压'}
                      </span>
                    </div>
                    <div className="text-[var(--muted)] leading-relaxed">{k.notes}</div>
                  </button>
                );
              })}
            </div>
          </div>

          <div className="xiya-card p-4 space-y-3">
            <div className="font-semibold text-sm">本地数据目录与进程回收</div>
            <div className="flex flex-wrap items-center justify-between gap-2 xiya-subtle px-3 py-2 font-mono">
              <span className="truncate text-[var(--text-secondary)]">{dataDir}</span>
              <button
                type="button"
                onClick={onOpenDataDir}
                className="xiya-btn-secondary px-2.5 py-1 text-xs shrink-0"
              >
                <FolderOpen className="w-3.5 h-3.5 text-[var(--accent)]" />
                打开目录
              </button>
            </div>
            <label className="flex items-center justify-between gap-4 cursor-pointer pt-1">
              <span className="text-[var(--text)]">退出客户端时自动结束全部已启动浏览器进程与本地代理桥</span>
              <ToggleSwitch
                checked={settings.autoCloseIdle}
                onChange={(checked) => patch({ autoCloseIdle: checked })}
              />
            </label>
          </div>
        </div>
      )}

      {subTab === 'startup' && (
        <div className="xiya-card p-4 space-y-3.5">
          <div className="font-semibold text-sm">启动行为与安全门禁</div>
          <label className="flex items-start justify-between gap-4 cursor-pointer">
            <div className="space-y-0.5">
              <div className="font-medium text-[var(--text)]">无有效代理时禁止启动环境</div>
              <div className="text-[var(--muted)]">确保启用了此限制的环境通过已配置的代理连接。</div>
            </div>
            <ToggleSwitch
              checked={settings.launchRequireProxy}
              onChange={(checked) => patch({ launchRequireProxy: checked })}
            />
          </label>
          <p className="pt-3 border-t border-[var(--border)] text-[var(--muted)]">
            每个环境只运行一个实例。在环境列表或详情中可以重启并切换模式。
          </p>
          <label className="flex items-center justify-between gap-4 pt-3 border-t border-[var(--border)] text-[var(--muted)]">
            <span>开机静默启动并最小化到托盘 · 待接入</span>
            <ToggleSwitch checked={false} disabled onChange={() => {}} />
          </label>
          <DefaultStartPage value={settings.defaultStartUrl} onSave={(defaultStartUrl) => patch({ defaultStartUrl })} />
        </div>
      )}

      {subTab === 'network' && (
        <div className="xiya-card p-4 space-y-3.5">
          <div className="font-semibold text-sm">网络策略、DNS 拦截与代理桥</div>
          <label className="flex items-center justify-between gap-4 text-[var(--muted)]">
            <span>每环境独立 DNS 广告与追踪域屏蔽 · 待接入</span>
            <ToggleSwitch checked={false} disabled onChange={() => {}} />
          </label>
          <label className="flex items-start justify-between gap-4 pt-3 border-t border-[var(--border)] cursor-pointer">
            <div className="space-y-0.5">
              <div className="font-medium text-[var(--text)]">WebRTC 强制禁非代理 UDP（--disable-non-proxied-udp）</div>
              <div className="text-[var(--muted)]">已实测在 148 内核实现 0 本地内网 IP 候选泄露</div>
            </div>
            <ToggleSwitch
              checked={settings.guardWebrtc}
              onChange={(checked) => patch({ guardWebrtc: checked })}
            />
          </label>
        </div>
      )}

      {subTab === 'privacy' && (
        <div className="xiya-card p-4 space-y-3.5">
          <div className="font-semibold text-sm inline-flex items-center gap-2">
            <ShieldCheck className="w-4 h-4 text-[var(--accent)]" aria-hidden="true" />
            本地隐私与数据归属
          </div>
          <div className="flex items-start justify-between gap-4">
            <div className="space-y-0.5">
              <div className="font-medium text-[var(--text)]">本地配置加密（{dpapiProtected ? 'Windows DPAPI' : unixStateProtected ? 'AES-256-GCM' : '不可用'}）</div>
              <div className="text-[var(--muted)]">保护应用配置中的代理密码、账号密码、Cookie 和 2FA 密钥。{unixStateProtected && ' 请将数据目录中的 state.key 与 state.json 一同安全备份；丢失密钥将无法解密配置。浏览器自身的数据由浏览器管理。'}</div>
            </div>
            <span
              className="xiya-badge shrink-0"
              style={{
                background: stateProtected ? 'var(--success-soft)' : 'var(--bg-chip)',
                color: stateProtected ? 'var(--success)' : 'var(--muted)',
                borderColor: 'transparent'
              }}
            >
              <span className="xiya-status-dot" style={{ background: stateProtected ? 'var(--success)' : 'var(--muted)' }} />
              {stateProtected ? '已启用' : '当前不可用'}
            </span>
          </div>
          <div className="flex items-start justify-between gap-4 pt-3 border-t border-[var(--border)]">
            <div className="space-y-0.5">
              <div className="font-medium text-[var(--text)]">零遥测（不向任何外部服务器上报使用记录）</div>
              <div className="text-[var(--muted)]">纯本地离线可控，无强制云账号与任何遥测上报</div>
            </div>
            <span
              className="xiya-badge border shrink-0 font-medium"
              style={{
                background: 'var(--success-soft)',
                color: 'var(--success)',
                borderColor: 'transparent'
              }}
            >
              <span className="xiya-status-dot" style={{ background: 'var(--success)' }} />
              始终启用
            </span>
          </div>
          <label className="flex items-start justify-between gap-4 pt-3 border-t border-[var(--border)] cursor-pointer">
            <div className="space-y-0.5">
              <div className="font-medium text-[var(--text)]">新建环境默认开启「关闭时清除 Cookie 与缓存」</div>
              <div className="text-[var(--muted)]">适合临时一次性环境</div>
            </div>
            <ToggleSwitch
              checked={settings.ephemeralDefault}
              onChange={(checked) => patch({ ephemeralDefault: checked })}
            />
          </label>
        </div>
      )}

      {subTab === 'advanced' && (
        <div className="xiya-card p-4 space-y-3.5">
          <div className="font-semibold text-sm">内核高级兼容开关与日志</div>
          <label className="flex items-start justify-between gap-4 cursor-pointer">
            <div className="space-y-0.5">
              <div className="font-medium text-[var(--text)]">多语言字体兼容（全局禁用按种子字体伪装）</div>
              <div className="text-[var(--muted)]">开启后所有环境改用本机真实系统字体枚举；默认关闭并启用按种子独立扰动的字体集合以防跨号关联，内核已内置中日韩泰等兜底字形渲染。</div>
            </div>
            <ToggleSwitch
              checked={settings.useSystemFontFallback}
              onChange={(checked) => patch({ useSystemFontFallback: checked })}
            />
          </label>
          <label className={`flex items-start justify-between gap-4 pt-3 border-t border-[var(--border)] ${nativeCanvasRequired ? '' : 'cursor-pointer'}`}>
            <div className="space-y-0.5">
              <div className="font-medium text-[var(--text)]">全局开启 Canvas 兼容兜底（--disable-spoofing=canvas）</div>
              <div className="text-[var(--muted)]">{nativeCanvasRequired ? 'Linux 和 macOS 桌面端的 148 内核始终使用原生 Canvas 渲染，以兼容文本宽度。' : '仅切换 150 实验内核遇 WebGL readPixels 阻塞时需要；默认 148 稳定版保持关闭'}</div>
            </div>
            {nativeCanvasRequired ? <span className="xiya-badge shrink-0">已启用（固定）</span> : <ToggleSwitch
              checked={settings.disableCanvasSpoof}
              onChange={(checked) => patch({ disableCanvasSpoof: checked })}
            />}
          </label>
          <div className="flex items-center justify-between gap-2 pt-3 border-t border-[var(--border)]">
            <span className="text-[var(--muted)] font-medium">日志级别</span>
            <div className="xiya-segmented">
              {['info', 'debug'].map((lvl) => {
                const active = settings.debugLogLevel === lvl;
                return (
                  <button
                    key={lvl}
                    type="button"
                    data-active={active}
                    onClick={() => patch({ debugLogLevel: lvl })}
                    className="xiya-segmented-item font-mono"
                  >
                    {lvl}
                  </button>
                );
              })}
            </div>
          </div>
        </div>
      )}

      {subTab === 'about' && <AboutUpdatesView />}
    </div>
  );
}
