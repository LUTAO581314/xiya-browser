import { useEffect, useRef, useState } from 'react';
import { api } from '../api';
import type { CookieBotConfig, CookieBotMode, CookieBotStatus, CookieBotTarget, Profile } from '../types';
import { playCaptchaAlert } from '../utils/alert';

const DEFAULT_SITES = ['https://www.wikipedia.org', 'https://www.bbc.com', 'https://www.amazon.com'];
const DEFAULT_KEYWORDS = 'login,signin,captcha,checkpoint,verify';
const SELECTION_KEY = 'xiya.cookieBot.profiles';

const button = 'xiya-btn border border-[var(--border)] bg-[var(--bg-subtle)] px-3 py-1.5 disabled:opacity-50';

const emptyStatus: CookieBotStatus = {
  running: false,
  mode: '',
  startedAt: null,
  current: null,
  cancelRequested: false,
  targets: [],
  logs: []
};

const STATE_LABELS: Record<string, string> = {
  pending: '等待启动',
  launching: '启动中',
  visiting: '浏览中',
  waiting: '巡检中',
  done: '已完成',
  needs_human: '待人工接管',
  failed: '失败',
  cancelled: '已取消'
};

function stateColor(target: CookieBotTarget): string {
  if (target.state === 'needs_human') return 'var(--warning)';
  if (target.state === 'failed') return 'var(--danger)';
  if (target.state === 'done') return 'var(--success)';
  return 'var(--muted)';
}

function toSeconds(value: string): number | undefined {
  const parsed = Number(value);
  return Number.isFinite(parsed) && parsed > 0 ? Math.floor(parsed) : undefined;
}

function splitLines(value: string): string[] {
  return value.split(/\r?\n/).map((item) => item.trim()).filter(Boolean);
}

function splitKeywords(value: string): string[] {
  return value.split(/[,，\n]/).map((item) => item.trim()).filter(Boolean);
}

function loadSelection(): string[] {
  try {
    const raw = window.localStorage.getItem(SELECTION_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    return Array.isArray(parsed) ? parsed.filter((item): item is string => typeof item === 'string') : [];
  } catch {
    return [];
  }
}

export function CookieBotPanel({ profiles, soundAlert }: { profiles: Profile[]; soundAlert: boolean }) {
  const [mode, setMode] = useState<CookieBotMode>('warmup');
  const [selected, setSelected] = useState<string[]>(loadSelection);
  const [sites, setSites] = useState(DEFAULT_SITES.join('\n'));
  const [minDwell, setMinDwell] = useState('8');
  const [maxDwell, setMaxDwell] = useState('20');
  const [inspectUrl, setInspectUrl] = useState('');
  const [successTitle, setSuccessTitle] = useState('');
  const [keywords, setKeywords] = useState(DEFAULT_KEYWORDS);
  const [holdSecs, setHoldSecs] = useState('5');
  const [status, setStatus] = useState<CookieBotStatus>(emptyStatus);
  const [now, setNow] = useState(() => Date.now());
  const [busy, setBusy] = useState(false);
  const [feedback, setFeedback] = useState('');
  const [error, setError] = useState('');
  const alerted = useRef<Set<string>>(new Set());
  const soundRef = useRef(soundAlert);
  soundRef.current = soundAlert;

  useEffect(() => {
    if (!api.isTauri()) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    async function refresh() {
      try {
        const next = await api.getCookieBotStatus();
        if (!active) return;
        setStatus(next);
        setNow(Date.now());
        const fresh = next.targets.filter((target) =>
          target.state === 'needs_human' && !alerted.current.has(target.profileId)
        );
        for (const target of fresh) alerted.current.add(target.profileId);
        for (const target of next.targets) {
          if (target.state !== 'needs_human') alerted.current.delete(target.profileId);
        }
        if (fresh.length > 0 && soundRef.current) {
          void playCaptchaAlert().catch(() => undefined);
        }
      } catch {
        // 轮询失败静默重试，避免打断面板操作。
      } finally {
        if (active) timer = setTimeout(refresh, 2000);
      }
    }
    void refresh();
    const tick = setInterval(() => { if (active) setNow(Date.now()); }, 1000);
    return () => { active = false; clearTimeout(timer); clearInterval(tick); };
  }, []);

  useEffect(() => {
    try { window.localStorage.setItem(SELECTION_KEY, JSON.stringify(selected)); } catch { /* 忽略存储失败 */ }
  }, [selected]);

  const isTauri = api.isTauri();
  const selectedProfiles = profiles.filter((profile) => selected.includes(profile.id));
  const elapsedSecs = status.running && status.startedAt
    ? Math.max(0, Math.round((now - Date.parse(status.startedAt)) / 1000))
    : 0;
  const sitesCount = splitLines(sites).length;
  const singleInspectProfile = selectedProfiles.length === 1 ? selectedProfiles[0] : null;

  function toggleProfile(id: string) {
    setSelected((current) => current.includes(id) ? current.filter((item) => item !== id) : [...current, id]);
  }

  function toggleAll() {
    const all = profiles.map((profile) => profile.id);
    setSelected((current) => current.length === all.length ? [] : all);
  }

  async function start() {
    setBusy(true);
    setError('');
    setFeedback('');
    try {
      let config: CookieBotConfig;
      if (mode === 'warmup') {
        config = {
          mode,
          profileIds: selected,
          sites: splitLines(sites),
          minDwellSecs: toSeconds(minDwell),
          maxDwellSecs: toSeconds(maxDwell)
        };
      } else {
        config = {
          mode,
          profileIds: selected,
          inspectUrl: inspectUrl.trim() || undefined,
          successTitle: successTitle.trim() || undefined,
          keywords: splitKeywords(keywords),
          holdSecs: toSeconds(holdSecs)
        };
      }
      const next = await api.startCookieBot(config);
      alerted.current.clear();
      setStatus(next);
      setNow(Date.now());
      setFeedback('任务已启动');
    } catch (failure) {
      setError(String(failure));
    } finally {
      setBusy(false);
    }
  }

  async function stop() {
    setBusy(true);
    setError('');
    try {
      const next = await api.stopCookieBot();
      setStatus(next);
      setFeedback('已请求停止任务，正在回收当前窗口…');
    } catch (failure) {
      setError(String(failure));
    } finally {
      setBusy(false);
    }
  }

  const targets = status.targets;

  return (
    <div className="space-y-3 text-xs">
      <div className="xiya-card p-4 space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="space-y-1">
            <div className="text-sm font-semibold">Cookie Bot · 本地有头窗口任务</div>
            <div className="text-[var(--muted)]">
              以自动化 CDP 模式顺序复用环境窗口（禁用 headless），完成后自动释放进程与代理桥。
            </div>
          </div>
          <div className="flex items-center gap-2">
            {status.running && (
              <span className="px-2.5 py-1 rounded-full font-medium" style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}>
                运行中 · {elapsedSecs}s
              </span>
            )}
            <button type="button" className={button} disabled={busy || status.running || !isTauri} onClick={() => void start()}>启动任务</button>
            <button type="button" className={button} disabled={busy || !status.running} onClick={() => void stop()}>停止任务</button>
          </div>
        </div>
        {(feedback || error) && (
          <p role={error ? 'alert' : 'status'} className="break-words" style={{ color: error ? 'var(--danger)' : 'var(--success)' }}>{error || feedback}</p>
        )}
        {!isTauri && <p className="text-[var(--muted)]">请在 Windows 桌面端执行 Cookie Bot 任务。</p>}

        <div className="flex gap-2">
          {(['warmup', 'keepalive'] as const).map((item) => (
            <button
              key={item}
              type="button"
              aria-pressed={mode === item}
              disabled={status.running}
              onClick={() => setMode(item)}
              className="xiya-btn px-3 py-1.5 text-xs font-medium cursor-pointer disabled:opacity-50"
              style={{
                background: mode === item ? 'var(--accent-soft)' : 'transparent',
                color: mode === item ? 'var(--accent)' : 'var(--muted)',
                border: mode === item ? '1px solid var(--accent)' : '1px solid var(--border)'
              }}
            >
              {item === 'warmup' ? '站点预热（Cookie Robot）' : '登录状态巡检'}
            </button>
          ))}
        </div>

        <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
          <div className="xiya-subtle p-3 space-y-2">
            <div className="flex items-center justify-between">
              <strong>选择环境（可多选）</strong>
              <button type="button" className="text-[var(--muted)] underline cursor-pointer" onClick={toggleAll} disabled={status.running}>全选 / 清空</button>
            </div>
            {profiles.length === 0 && <p className="text-[var(--muted)]">暂无环境。</p>}
            <div className="max-h-48 overflow-y-auto space-y-1">
              {profiles.map((profile) => (
                <label key={profile.id} className="flex items-start gap-2">
                  <input type="checkbox" className="mt-0.5" checked={selected.includes(profile.id)} disabled={status.running} onChange={() => toggleProfile(profile.id)} />
                  <span className="break-all">
                    {profile.name}
                    {profile.group ? <span className="text-[var(--muted)]"> · {profile.group}</span> : null}
                    <span className="block text-[var(--muted)]">{profile.startUrl || '未设置起始网址'}</span>
                  </span>
                </label>
              ))}
            </div>
            {selected.length === 0 && <p className="text-[var(--warning)]">至少勾选 1 个环境。</p>}
          </div>

          <div className="xiya-subtle p-3 space-y-2">
            {mode === 'warmup' ? (
              <>
                <strong>站点列表（每行一个）</strong>
                <textarea
                  className="xiya-subtle w-full p-2 font-mono"
                  rows={5}
                  value={sites}
                  disabled={status.running}
                  onChange={(event) => setSites(event.target.value)}
                  aria-label="预热站点列表"
                />
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-[var(--muted)]">每站随机停留</span>
                  <input type="number" className="xiya-subtle w-16 px-2 py-1" min={3} max={300} value={minDwell} disabled={status.running} onChange={(event) => setMinDwell(event.target.value)} aria-label="最短停留秒数" />
                  <span>–</span>
                  <input type="number" className="xiya-subtle w-16 px-2 py-1" min={3} max={300} value={maxDwell} disabled={status.running} onChange={(event) => setMaxDwell(event.target.value)} aria-label="最长停留秒数" />
                  <span className="text-[var(--muted)]">秒 · 共 {sitesCount} 个站点</span>
                </div>
              </>
            ) : (
              <>
                <strong>巡检 URL</strong>
                <input
                  type="url"
                  className="xiya-subtle w-full px-2 py-1"
                  placeholder={singleInspectProfile?.startUrl || '留空则使用所选环境的起始网址'}
                  value={inspectUrl}
                  disabled={status.running}
                  onChange={(event) => setInspectUrl(event.target.value)}
                  aria-label="巡检 URL"
                />
                <label className="grid gap-1">
                  <strong>已登录页面标题（可选）</strong>
                  <input type="text" className="xiya-subtle w-full px-2 py-1" maxLength={160}
                    value={successTitle} disabled={status.running} onChange={(event) => setSuccessTitle(event.target.value)}
                    placeholder="精确匹配后报告在线" />
                </label>
                <strong>异常 / 验证码关键词</strong>
                <input
                  type="text"
                  className="xiya-subtle w-full px-2 py-1"
                  value={keywords}
                  disabled={status.running}
                  onChange={(event) => setKeywords(event.target.value)}
                  aria-label="异常关键词"
                />
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-[var(--muted)]">检查结束后停留</span>
                  <input type="number" className="xiya-subtle w-16 px-2 py-1" min={0} max={120} value={holdSecs} disabled={status.running} onChange={(event) => setHoldSecs(event.target.value)} aria-label="停留秒数" />
                  <span className="text-[var(--muted)]">秒；命中关键词将保留窗口并标记待人工接管</span>
                </div>
              </>
            )}
          </div>
        </div>
      </div>

      <div className="xiya-card p-4 space-y-2">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <strong>任务状态与日志</strong>
          <span className="text-[var(--muted)]">
            {status.running ? `当前：${status.current || '准备中'}${status.cancelRequested ? ' · 正在停止' : ''}` : '空闲'}
          </span>
        </div>
        {targets.length === 0 && <p className="text-[var(--muted)]">尚未启动任务。勾选环境并选择模式后点击「启动任务」。</p>}
        {targets.length > 0 && (
          <ul className="space-y-1">
            {targets.map((target) => (
              <li key={target.profileId} className="flex flex-wrap items-center gap-x-3 gap-y-1 border-t border-[var(--border)] pt-1 first:border-t-0 first:pt-0">
                <span className="font-medium">{target.profileName}</span>
                <span style={{ color: stateColor(target) }}>{STATE_LABELS[target.state] ?? target.state}</span>
                <span className="break-all text-[var(--muted)]">{target.detail}</span>
              </li>
            ))}
          </ul>
        )}
        {status.logs.length > 0 && (
          <pre className="xiya-subtle max-h-64 overflow-auto p-3 text-xs font-mono">{status.logs.join('\n')}</pre>
        )}
      </div>
    </div>
  );
}
