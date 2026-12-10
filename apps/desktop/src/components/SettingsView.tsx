import { useEffect, useState } from 'react';
import { FolderOpen } from 'lucide-react';
import { AboutUpdatesView } from './AboutUpdatesView';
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

  const inputClass = 'xiya-subtle min-w-0 grow px-2.5 py-1.5';
  const buttonClass = 'xiya-btn border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 disabled:opacity-50';

  return (
    <form className="space-y-2 border-t border-[var(--border)] pt-3" onSubmit={(event) => {
      event.preventDefault();
      save(draft);
    }}>
      <label htmlFor="default-start-page" className="font-medium">全局默认启动页</label>
      <p className="text-[var(--muted)]">环境未设置启动页时使用此网址。清空后打开空白页。</p>
      <div className="flex flex-wrap gap-2">
        <input
          id="default-start-page"
          className={inputClass}
          inputMode="url"
          value={draft}
          placeholder="https://pingip.co/"
          aria-invalid={Boolean(error)}
          aria-describedby={error ? 'default-start-page-error' : undefined}
          onChange={(event) => { setDraft(event.currentTarget.value); setError(''); }}
        />
        <button type="submit" className={buttonClass} disabled={draft.trim() === value}>保存启动页</button>
      </div>
      {error && <p id="default-start-page-error" role="alert" className="text-[var(--danger)]">{error}</p>}
      <div className="flex flex-wrap gap-2">
        {['https://pingip.co/', 'https://cleanip.io/', 'https://browserleaks.com/'].map((url) => (
          <button type="button" className={buttonClass} key={url} onClick={() => save(url)}>{new URL(url).hostname}</button>
        ))}
        <button type="button" className={buttonClass} onClick={() => save('')}>清空（空白页）</button>
      </div>
    </form>
  );
}

export function SettingsView({ settings, kernels, dataDir, dpapiProtected, onUpdateSettings, onOpenDataDir }: Props) {
  const [subTab, setSubTab] = useState<SettingsSubTab>('appearance');

  const patch = (partial: Partial<AppSettings>) => {
    onUpdateSettings({ ...settings, ...partial });
  };

  return (
    <div className="space-y-3 text-xs">
      <div className="flex items-center gap-1.5 overflow-x-auto whitespace-nowrap no-scrollbar pb-2.5 border-b border-[var(--border)]">
        {SUBTABS.map((sb) => {
          const active = subTab === sb.id;
          return (
            <button
              key={sb.id}
              type="button"
              aria-pressed={active}
              onClick={() => setSubTab(sb.id)}
              className="px-3 py-1.5 rounded-full text-xs font-medium cursor-pointer transition shrink-0"
              style={{
                background: active ? 'var(--bg-chip)' : 'transparent',
                color: active ? 'var(--text)' : 'var(--muted)',
                border: active ? '1px solid var(--border)' : '1px solid transparent'
              }}
            >
              {sb.label}
            </button>
          );
        })}
      </div>

      {subTab === 'appearance' && (
        <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
          <div className="xiya-card p-4 space-y-3">
            <div className="font-semibold text-sm">主题模式与品牌主色</div>
            <div className="flex flex-wrap gap-2">
              <button
                type="button"
                onClick={() => patch({ theme: 'darkA' })}
                className="xiya-btn px-3 py-1.5 cursor-pointer"
                style={{
                  background: settings.theme === 'darkA' ? 'var(--accent-soft)' : 'var(--bg-subtle)',
                  color: settings.theme === 'darkA' ? 'var(--accent)' : 'var(--muted)',
                  border: settings.theme === 'darkA' ? '1px solid var(--accent)' : '1px solid var(--border)'
                }}
              >
                暗夜 A（Obsidian Precision）
              </button>
              <button
                type="button"
                onClick={() => patch({ theme: 'lightD' })}
                className="xiya-btn px-3 py-1.5 cursor-pointer"
                style={{
                  background: settings.theme === 'lightD' ? 'var(--accent-soft)' : 'var(--bg-subtle)',
                  color: settings.theme === 'lightD' ? 'var(--accent)' : 'var(--muted)',
                  border: settings.theme === 'lightD' ? '1px solid var(--accent)' : '1px solid var(--border)'
                }}
              >
                日照 D（Frosted Aura）
              </button>
            </div>
            <div className="flex flex-wrap gap-2 pt-1">
              {(Object.keys(ACCENTS) as AccentId[]).map((id) => {
                const ac = ACCENTS[id];
                const act = settings.accent === id;
                return (
                  <button
                    key={id}
                    type="button"
                    onClick={() => patch({ accent: id })}
                    className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg border cursor-pointer"
                    style={{
                      background: 'var(--bg-subtle)',
                      borderColor: act ? ac.hex : 'var(--border)'
                    }}
                  >
                    <span className="w-3 h-3 rounded-full" style={{ background: ac.hex }} />
                    <span>{ac.name}</span>
                  </button>
                );
              })}
            </div>
          </div>

          <div className="xiya-card p-4 space-y-3">
            <div className="font-semibold text-sm">默认列表密度与界面语言</div>
            <div className="flex flex-wrap gap-2">
              <button
                type="button"
                onClick={() => patch({ density: 'table' })}
                className="xiya-btn px-3 py-1.5 cursor-pointer"
                style={{
                  background: settings.density === 'table' ? 'var(--accent-soft)' : 'var(--bg-subtle)',
                  color: settings.density === 'table' ? 'var(--accent)' : 'var(--muted)',
                  border: settings.density === 'table' ? '1px solid var(--accent)' : '1px solid var(--border)'
                }}
              >
                紧凑表格
              </button>
              <button
                type="button"
                onClick={() => patch({ density: 'card' })}
                className="xiya-btn px-3 py-1.5 cursor-pointer"
                style={{
                  background: settings.density === 'card' ? 'var(--accent-soft)' : 'var(--bg-subtle)',
                  color: settings.density === 'card' ? 'var(--accent)' : 'var(--muted)',
                  border: settings.density === 'card' ? '1px solid var(--accent)' : '1px solid var(--border)'
                }}
              >
                可视化卡片
              </button>
            </div>
            <div className="flex items-center gap-2 pt-1">
              <span className="text-[var(--muted)]">界面语言</span>
              <span className="px-2.5 py-1 rounded bg-[var(--accent-soft)] text-[var(--accent)]">
                简体中文
              </span>
              <button
                type="button"
                disabled
                className="px-2.5 py-1 rounded bg-[var(--bg-subtle)] text-[var(--muted)]"
              >
                English · 待接入
              </button>
            </div>
          </div>
        </div>
      )}

      {subTab === 'sound' && (
        <div className="xiya-card p-4 space-y-3">
          <div className="font-semibold text-sm">提示音与子智能体静音控制</div>
          <label className="flex items-start justify-between gap-3 cursor-pointer">
            <div>
              <div className="font-medium">遇验证码 / 2FA 暂停时播放提示音</div>
              <div className="text-[var(--muted)]">多号自动化运行遇到人机验证弹窗时第一时间提醒人工接管</div>
            </div>
            <input
              type="checkbox"
              checked={settings.soundCaptchaAlert}
              onChange={(e) => patch({ soundCaptchaAlert: e.target.checked })}
              style={{ accentColor: 'var(--accent)' }}
            />
          </label>
          <label className="flex items-start justify-between gap-3 pt-2 border-t border-[var(--border)] cursor-pointer">
            <div>
              <div className="font-medium">自动化窗口默认静音</div>
              <div className="text-[var(--muted)]">以自动化模式启动的浏览器窗口默认静音。</div>
            </div>
            <input
              type="checkbox"
              checked={settings.soundMuteAuto}
              onChange={(e) => patch({ soundMuteAuto: e.target.checked })}
              style={{ accentColor: 'var(--accent)' }}
            />
          </label>
        </div>
      )}

      {subTab === 'system' && (
        <div className="space-y-3">
          <div className="xiya-card p-4 space-y-2.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="font-semibold text-sm">FingerprintChromium 内核管理</span>
              <span className="font-mono text-[var(--accent)]">当前：{settings.kernelVersion}</span>
            </div>
            <div className="grid grid-cols-1 md:grid-cols-2 gap-2.5">
              {kernels.map((k) => {
                const selected = settings.kernelVersion === k.version;
                return (
                  <button
                    key={k.version}
                    type="button"
                    onClick={() => patch({ kernelVersion: k.version })}
                    className="text-left p-3 rounded-lg border cursor-pointer transition"
                    style={{
                      background: 'var(--bg-subtle)',
                      borderColor: selected ? 'var(--accent)' : 'var(--border)'
                    }}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-mono font-semibold">{k.version}</span>
                      <span style={{ color: k.installed ? 'var(--success)' : 'var(--warning)' }}>
                        {k.installed ? (selected ? '● 已选中且就绪' : '● 已就绪') : '○ 未解压'}
                      </span>
                    </div>
                    <div className="text-[var(--muted)] mt-1">{k.notes}</div>
                  </button>
                );
              })}
            </div>
          </div>

          <div className="xiya-card p-4 space-y-2.5">
            <div className="font-semibold text-sm">本地数据目录与进程回收</div>
            <div className="flex flex-wrap items-center justify-between gap-2 xiya-subtle px-3 py-2 font-mono">
              <span className="truncate text-[var(--muted)]">{dataDir}</span>
              <button
                type="button"
                onClick={onOpenDataDir}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded bg-[var(--bg-chip)] border border-[var(--border)] cursor-pointer shrink-0"
              >
                <FolderOpen className="w-3.5 h-3.5" />
                打开目录
              </button>
            </div>
            <label className="flex items-center justify-between gap-2 cursor-pointer">
              <span>退出客户端时自动结束全部已启动浏览器进程与本地代理桥</span>
              <input
                type="checkbox"
                checked={settings.autoCloseIdle}
                onChange={(e) => patch({ autoCloseIdle: e.target.checked })}
                style={{ accentColor: 'var(--accent)' }}
              />
            </label>
          </div>
        </div>
      )}

      {subTab === 'startup' && (
        <div className="xiya-card p-4 space-y-3">
          <div className="font-semibold text-sm">启动行为与安全门禁</div>
          <label className="flex items-start justify-between gap-3 cursor-pointer">
            <div>
              <div className="font-medium">无有效代理时禁止启动环境</div>
              <div className="text-[var(--muted)]">确保启用了此限制的环境通过已配置的代理连接。</div>
            </div>
            <input
              type="checkbox"
              checked={settings.launchRequireProxy}
              onChange={(e) => patch({ launchRequireProxy: e.target.checked })}
              style={{ accentColor: 'var(--accent)' }}
            />
          </label>
          <label className="flex items-start justify-between gap-3 pt-2 border-t border-[var(--border)] cursor-pointer">
            <div>
              <div className="font-medium">强制同环境单实例目录锁</div>
              <div className="text-[var(--muted)]">禁止重复启动同一用户目录，彻底杜绝多进程抢占报错</div>
            </div>
            <input
              type="checkbox"
              checked={settings.launchSingleLock}
              onChange={(e) => patch({ launchSingleLock: e.target.checked })}
              style={{ accentColor: 'var(--accent)' }}
            />
          </label>
          <label className="flex items-center justify-between gap-3 pt-2 border-t border-[var(--border)] text-[var(--muted)]">
            <span>开机静默启动并最小化到托盘 · 待接入</span>
            <input type="checkbox" disabled />
          </label>
          <DefaultStartPage value={settings.defaultStartUrl} onSave={(defaultStartUrl) => patch({ defaultStartUrl })} />
        </div>
      )}

      {subTab === 'network' && (
        <div className="xiya-card p-4 space-y-3">
          <div className="font-semibold text-sm">网络策略、DNS 拦截与代理桥</div>
          <label className="flex items-center justify-between gap-3 text-[var(--muted)]">
            <span>每环境独立 DNS 广告与追踪域屏蔽 · 待接入</span>
            <input type="checkbox" disabled />
          </label>
          <label className="flex items-start justify-between gap-3 pt-2 border-t border-[var(--border)] cursor-pointer">
            <div>
              <div className="font-medium">WebRTC 强制禁非代理 UDP（--disable-non-proxied-udp）</div>
              <div className="text-[var(--muted)]">已实测在 148 内核实现 0 本地内网 IP 候选泄露</div>
            </div>
            <input
              type="checkbox"
              checked={settings.guardWebrtc}
              onChange={(e) => patch({ guardWebrtc: e.target.checked })}
              style={{ accentColor: 'var(--accent)' }}
            />
          </label>
        </div>
      )}

      {subTab === 'privacy' && (
        <div className="xiya-card p-4 space-y-3">
          <div className="font-semibold text-sm">本地隐私与数据归属</div>
          <div className="flex items-start justify-between gap-3">
            <div>
              <div className="font-medium">本地凭据加密（Windows DPAPI）</div>
              <div className="text-[var(--muted)]">保护配置文件中的代理密码、账号密码、Cookie 和 2FA 密钥。</div>
            </div>
            <span className="shrink-0" style={{ color: dpapiProtected ? 'var(--success)' : 'var(--muted)' }}>
              {dpapiProtected ? '已启用' : '当前不可用'}
            </span>
          </div>
          <label className="flex items-start justify-between gap-3 pt-2 border-t border-[var(--border)] cursor-pointer">
            <div>
              <div className="font-medium">零遥测（不向任何外部服务器上报使用记录）</div>
              <div className="text-[var(--muted)]">纯本地离线可控，无强制云账号</div>
            </div>
            <input
              type="checkbox"
              checked={settings.zeroTelemetry}
              onChange={(e) => patch({ zeroTelemetry: e.target.checked })}
              style={{ accentColor: 'var(--accent)' }}
            />
          </label>
          <label className="flex items-start justify-between gap-3 pt-2 border-t border-[var(--border)] cursor-pointer">
            <div>
              <div className="font-medium">新建环境默认开启「关闭时清除 Cookie 与缓存」</div>
              <div className="text-[var(--muted)]">适合临时一次性环境</div>
            </div>
            <input
              type="checkbox"
              checked={settings.ephemeralDefault}
              onChange={(e) => patch({ ephemeralDefault: e.target.checked })}
              style={{ accentColor: 'var(--accent)' }}
            />
          </label>
        </div>
      )}

      {subTab === 'advanced' && (
        <div className="xiya-card p-4 space-y-3">
          <div className="font-semibold text-sm">内核高级兼容开关与日志</div>
          <label className="flex items-start justify-between gap-3 cursor-pointer">
            <div>
              <div className="font-medium">多语言字体兼容</div>
              <div className="text-[var(--muted)]">让所有环境使用系统字体回退。关闭并重新启动浏览器窗口后生效。</div>
            </div>
            <input
              type="checkbox"
              checked={settings.useSystemFontFallback}
              onChange={(e) => patch({ useSystemFontFallback: e.target.checked })}
              style={{ accentColor: 'var(--accent)' }}
            />
          </label>
          <label className="flex items-start justify-between gap-3 pt-2 border-t border-[var(--border)] cursor-pointer">
            <div>
              <div className="font-medium">全局开启 Canvas 兼容兜底（--disable-spoofing=canvas）</div>
              <div className="text-[var(--muted)]">仅切换 150 实验内核遇 WebGL readPixels 阻塞时需要；默认 148 稳定版保持关闭</div>
            </div>
            <input
              type="checkbox"
              checked={settings.disableCanvasSpoof}
              onChange={(e) => patch({ disableCanvasSpoof: e.target.checked })}
              style={{ accentColor: 'var(--accent)' }}
            />
          </label>
          <div className="flex items-center gap-2 pt-2 border-t border-[var(--border)]">
            <span className="text-[var(--muted)]">日志级别：</span>
            {['info', 'debug'].map((lvl) => (
              <button
                key={lvl}
                type="button"
                onClick={() => patch({ debugLogLevel: lvl })}
                className="px-2.5 py-1 rounded font-mono cursor-pointer"
                style={{
                  background: settings.debugLogLevel === lvl ? 'var(--accent-soft)' : 'var(--bg-subtle)',
                  color: settings.debugLogLevel === lvl ? 'var(--accent)' : 'var(--muted)'
                }}
              >
                {lvl}
              </button>
            ))}
          </div>
        </div>
      )}

      {subTab === 'about' && <AboutUpdatesView />}
    </div>
  );
}
