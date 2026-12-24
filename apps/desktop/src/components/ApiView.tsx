import { useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { api } from '../api';
import type {
  LocalApiStatus,
  NetworkAddress,
  Profile,
  RelayConfig,
  RelayStatus,
  RemoteConsoleConfig,
  RemoteConsoleStatus,
  RunningSessionView,
  SessionTabSummary,
  TeamStatus,
  WebhookConfig,
  WebhookProvider
} from '../types';

interface Props {
  profiles: Profile[];
  runningSessions: RunningSessionView[];
  soundAlert: boolean;
  mcpToolCount?: number;
  onCloseProfile: (id: string) => Promise<void>;
  onTakeoverChange: (session: RunningSessionView, needsHuman: boolean) => void;
  initialTab?: 'api' | 'sessions' | 'remote' | null;
  tabRequest?: number;
}

const button = 'xiya-btn-secondary px-3 py-1.5 text-xs';
const primaryButton = 'xiya-btn-primary px-3 py-1.5 text-xs font-medium';
const field = 'xiya-input w-full px-2.5 py-1.5 text-xs';
const selectField = 'xiya-select w-full px-2.5 py-1.5 text-xs';

function httpMethodStyle(method: string): { bg: string; color: string; border: string } {
  const m = method.trim().toUpperCase();
  if (m === 'GET') {
    return { bg: 'var(--success-soft)', color: 'var(--success)', border: 'rgba(34, 197, 94, 0.35)' };
  }
  if (m === 'POST') {
    return { bg: 'var(--accent-soft)', color: 'var(--accent)', border: 'var(--accent-border)' };
  }
  if (m === 'PUT' || m === 'PATCH') {
    return { bg: 'var(--warning-soft)', color: 'var(--warning)', border: 'rgba(245, 158, 11, 0.35)' };
  }
  if (m === 'DELETE') {
    return { bg: 'var(--danger-soft)', color: 'var(--danger)', border: 'rgba(239, 68, 68, 0.35)' };
  }
  return { bg: 'var(--bg-chip)', color: 'var(--text-secondary)', border: 'var(--border)' };
}

const restEndpoints = [
  ['GET', '/health', '检查服务状态，无需 Token'],
  ['GET / POST', '/api/v1/profiles', '读取脱敏环境列表或创建环境（自动指纹一致性与 IP 对齐）'],
  ['PATCH / DELETE', '/api/v1/profiles/:id', '编辑环境资料或永久删除环境'],
  ['PUT / POST', '/api/v1/profiles/:id/proxy', '绑定或解绑代理（proxyId 为 null 解绑）'],
  ['PUT / POST', '/api/v1/profiles/:id/tags', '更新环境标签列表'],
  ['POST / GET', '/api/v1/profiles/:id/consistency', '高熵跨平台指纹与内核 148 一致性体检及对齐'],
  ['POST', '/api/v1/profiles/:id/launch', '启动或复用环境，含代理熔断门禁与配额护栏'],
  ['POST', '/api/v1/profiles/:id/close', '关闭环境并释放代理桥'],
  ['POST', '/api/v1/profiles/:id/cookies/inject', '向运行中的 CDP 会话注入 Cookie'],
  ['GET', '/api/v1/profiles/:id/cookies/export', '导出运行中窗口 Cookie，?save=true 写回档案'],
  ['GET / POST', '/api/v1/profiles/:id/storage-state', '导出/导入完整 Playwright StorageState（含 IndexedDB）'],
  ['GET / PUT / POST', '/api/v1/profiles/:id/guardrails', '读取或配置防风控护栏、人工接管与冷却重置'],
  ['POST', '/api/v1/profiles/:id/page/navigate', '隐身导航并实时检测验证码/掉线/限流异常'],
  ['GET / POST', '/api/v1/profiles/:id/page/snapshot', '无 Runtime.enable 采集 AXTree 交互节点'],
  ['GET / POST', '/api/v1/profiles/:id/page/screenshot', '采集页面 base64 截图（PNG/JPEG）'],
  ['POST', '/api/v1/profiles/:id/page/click', 'WindMouse 物理轨迹 + 高斯区域点击'],
  ['POST', '/api/v1/profiles/:id/page/type', '对数正态人工打字节律输入'],
  ['POST', '/api/v1/profiles/:id/page/scroll', '惯性衰减曲线模拟滚轮滚动'],
  ['POST', '/api/v1/profiles/:id/page/upload', '无 Runtime.enable 通过 DOM.setFileInputFiles 注入本地文件'],
  ['GET / POST', '/api/v1/team-hub/posts', '读取或创建团队协同待发作品/视频派单'],
  ['POST', '/api/v1/team-hub/messages', '向团队协同频道发送实时消息'],
  ['POST', '/api/v1/team-hub/posts/:id/download-media', '断点续传并校验 SHA-256 下载待发视频（可选认领）'],
  ['PATCH', '/api/v1/team-hub/posts/:id/status', '更新协同作品状态（认领 / 回填已发布 URL / 需复核）'],
  ['GET', '/api/v1/sessions', '读取活动会话、wsEndpoint 及接管状态'],
  ['GET', '/api/v1/profiles/:id/inspection', '检查运行中的环境登录状态'],
  ['GET', '/api/v1/proxies', '读取脱敏代理列表'],
  ['POST', '/api/v1/proxies/:id/test', '检测已配置代理的连通性、出口国家与经纬度']
];

const mcpToolGroups: { title: string; badge: string; tools: [string, string][] }[] = [
  {
    title: '环境、代理与一致性管理',
    badge: '基础设施',
    tools: [
      ['list_profiles', '读取脱敏环境列表与护栏台账'],
      ['list_proxies', '读取已配置代理节点列表'],
      ['test_proxy', '检测代理连通性、国家与经纬度'],
      ['create_profile', '创建新环境并自动对齐 IP 语言/时区'],
      ['bind_proxy', '为环境绑定或解绑代理节点'],
      ['update_profile_tags', '更新环境标签列表'],
      ['check_profile_consistency', '跨平台高熵指纹一致性体检']
    ]
  },
  {
    title: '生命周期与 StorageState 迁移',
    badge: '会话与状态',
    tools: [
      ['launch_profile', '启动环境（含 Proxy Kill-Switch 熔断）'],
      ['close_profile', '关闭环境并释放进程与代理桥'],
      ['list_sessions', '读取运行中会话与 wsEndpoint'],
      ['inject_cookies', '向运行中会话注入 Cookie'],
      ['export_cookies', '导出会话 Cookie 并可选写回档案'],
      ['export_storage_state', '导出 Cookies + Storage + IndexedDB'],
      ['import_storage_state', '导入 Playwright 兼容 StorageState']
    ]
  },
  {
    title: '无 Runtime.enable 拟人化控页与护栏',
    badge: '隐身拟人',
    tools: [
      ['page_navigate', '导航至指定网址并触发异常风控检测'],
      ['page_snapshot', '采集 AXTree 无障碍交互节点与坐标'],
      ['page_screenshot', '采集当前运行页面 base64 截图'],
      ['human_click', 'WindMouse 曲线移动 + 高斯区域点击'],
      ['human_type', '对数正态打字节律输入文本'],
      ['human_scroll', '惯性衰减曲线模拟真实滚轮'],
      ['manage_guardrails', '配额护栏、静默时段、人工接管与冷却重置']
    ]
  },
  {
    title: '团队协同派单与隐身文件上传',
    badge: '协同闭环',
    tools: [
      ['list_team_posts', '查询待发视频与帖子派单池（支持分组/状态/环境筛选）'],
      ['download_team_media', '断点续传 + SHA-256 校验下载待发视频到本机缓存'],
      ['update_team_post_status', '认领作品、回填已发布链接或标记需复核'],
      ['page_upload_files', '无 Runtime.enable 通过 DOM.setFileInputFiles 注入文件']
    ]
  },
  {
    title: '云手机（VMOS Edge K30）与控制闭环',
    badge: 'edge_*',
    tools: [
      ['edge_list_hosts', '列出已配置的 K30 宿主机与控制面状态'],
      ['edge_host_status', '读取宿主机心跳、系统指标与镜像概览'],
      ['edge_list_instances', '列出宿主机上的云手机实例与端口映射'],
      ['edge_create_instance', '批量创建云手机实例（支持 ADI 与随机属性）'],
      ['edge_instance_action', '批量执行 run/stop/reboot/reset/delete/一键新机'],
      ['edge_proxy_get', '查询实例脱敏代理状态与控制面信息'],
      ['edge_proxy_set', '绑定或覆盖代理（支持 extra 与 transit 链式代理）'],
      ['edge_proxy_stop', '停止实例代理（fail-open 回退直连）'],
      ['edge_proxy_probe_egress', '容器内真实 curl 出口探测并返回出口 IP 与诊断'],
      ['edge_screenshot', '获取实例实时截图（JPEG/PNG MCP image）'],
      ['edge_adb_info', '获取实例 ADB 连接命令'],
      ['edge_exec_shell', '在实例内执行 Shell 命令'],
      ['edge_gps_inject', '向实例注入 GPS 定位坐标'],
      ['edge_install_apk_batch', '通过 URL 批量安装 APK'],
      ['edge_upload_file_batch', '通过 URL 批量上传文件'],
      ['edge_update_user_prop', '批量更新 Android 系统属性']
    ]
  }
];

const listedMcpToolCount = mcpToolGroups.reduce((sum, group) => sum + group.tools.length, 0);

function SessionTabs({ profileId, pid }: { profileId: string; pid: number }) {
  const [open, setOpen] = useState(false);
  const [tabs, setTabs] = useState<SessionTabSummary[] | null>(null);
  const [error, setError] = useState('');

  useEffect(() => {
    if (!open) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    async function refresh() {
      try {
        const next = await api.listSessionTabs(profileId, pid);
        if (active) { setTabs(next); setError(''); }
      } catch (failure) {
        if (active) { setTabs(null); setError(String(failure)); }
      } finally {
        if (active) timer = setTimeout(refresh, 3000);
      }
    }
    void refresh();
    return () => { active = false; clearTimeout(timer); };
  }, [open, profileId, pid]);

  return (
    <details className="w-full border-t border-[var(--border)] pt-2" onToggle={(event) => {
      const expanded = event.currentTarget.open;
      setOpen(expanded);
      if (!expanded) { setTabs(null); setError(''); }
    }}>
      <summary className="cursor-pointer text-xs text-[var(--muted)]">标签页概览</summary>
      {error && <p role="status" className="pt-2 text-xs text-[var(--danger)]">{error}</p>}
      {!error && tabs === null && <p className="pt-2 text-xs text-[var(--muted)]">正在读取标签页…</p>}
      {tabs?.length === 0 && <p className="pt-2 text-xs text-[var(--muted)]">暂无网页标签页。</p>}
      {tabs && tabs.length > 0 && <ul className="max-h-56 space-y-1 overflow-y-auto pt-2 text-xs">
        {tabs.map((item, index) => (
          <li key={index} className="flex flex-wrap gap-x-3 gap-y-1 break-all">
            <span>{item.title || '无标题'}</span>
            <span className="text-[var(--muted)]">{item.origin}</span>
          </li>
        ))}
      </ul>}
    </details>
  );
}

async function playAlert(context: AudioContext) {
  await context.resume();
  const oscillator = context.createOscillator();
  const volume = context.createGain();
  const start = context.currentTime;
  oscillator.frequency.setValueAtTime(520, start);
  oscillator.frequency.setValueAtTime(660, start + 0.13);
  volume.gain.setValueAtTime(0, start);
  volume.gain.linearRampToValueAtTime(0.15, start + 0.04);
  volume.gain.linearRampToValueAtTime(0, start + 0.28);
  oscillator.connect(volume).connect(context.destination);
  oscillator.onended = () => { void context.close(); };
  oscillator.start(start);
  oscillator.stop(start + 0.29);
}

export function ApiView({
  profiles,
  runningSessions,
  soundAlert,
  mcpToolCount: mcpToolCountProp,
  onCloseProfile,
  onTakeoverChange,
  initialTab,
  tabRequest
}: Props) {
  const [tab, setTab] = useState<'api' | 'sessions' | 'remote'>('api');
  const [status, setStatus] = useState<LocalApiStatus | null>(null);
  const [enabled, setEnabled] = useState(false);
  const [port, setPort] = useState('18910');
  const [proxyHosts, setProxyHosts] = useState('');
  const [proxyOrigins, setProxyOrigins] = useState('');
  const [reveal, setReveal] = useState(false);
  const [busy, setBusy] = useState(false);
  const [feedback, setFeedback] = useState('');
  const [error, setError] = useState('');

  useEffect(() => {
    if (initialTab) setTab(initialTab);
  }, [initialTab, tabRequest]);

  function sync(next: LocalApiStatus) {
    setStatus(next);
    setEnabled(next.apiEnabled);
    setPort(String(next.apiPort));
    setProxyHosts(next.allowProxyHosts.join('\n'));
    setProxyOrigins(next.allowProxyOrigins.join('\n'));
  }

  useEffect(() => {
    if (!api.isTauri()) return;
    let active = true;
    api.localApiStatus().then((next) => {
      if (active) sync(next);
    }).catch((failure: unknown) => { if (active) setError(String(failure)); });
    return () => { active = false; };
  }, []);

  async function perform(action: () => Promise<void>) {
    setBusy(true);
    setError('');
    setFeedback('');
    try { await action(); }
    catch (failure) { setError(String(failure)); }
    finally { setBusy(false); }
  }

  async function copy(value: string, message: string) {
    await perform(async () => {
      await navigator.clipboard.writeText(value);
      setFeedback(message);
    });
  }

  async function toggleTakeover(session: RunningSessionView) {
    const needsHuman = !session.needsHuman;
    const audio = needsHuman && soundAlert && typeof AudioContext !== 'undefined' ? new AudioContext() : null;
    try {
      await api.setSessionTakeover(session, needsHuman);
      onTakeoverChange(session, needsHuman);
      if (audio) await playAlert(audio).catch(() => audio.close());
    } catch (failure) {
      if (audio) void audio.close();
      throw failure;
    }
  }

  const address = status?.address;
  const mcpToolCount = status?.mcpToolCount ?? mcpToolCountProp ?? 0;
  const mcpUrl = address ? `${address}/mcp` : '';
  const mcpConfig = address ? JSON.stringify({
    mcpServers: { xiya: { url: `${address}/mcp`, headers: { Authorization: 'Bearer <在此粘贴本地 Token>' } } }
  }, null, 2) : '';
  const cdpExample = address ? `// 1) 以自动化 CDP 模式启动环境，拿 wsEndpoint
const response = await fetch('${address}/api/v1/profiles/<profileId>/launch', {
  method: 'POST',
  headers: {
    'Content-Type': 'application/json',
    Authorization: 'Bearer <在此粘贴本地 Token>'
  },
  body: JSON.stringify({ mode: 'agent' })
});
const session = await response.json();
const wsEndpoint = session.data.wsEndpoint;

// 2) 官方 Node.js Agent SDK（tools/local-api/xiya-agent-sdk.mjs）：
//    内置自动端口发现、MCP 工具闭环、WindMouse/高斯点击/对数正态输入 + 团队派单自动发布闭环
import { createXiyaAgentClient } from './tools/local-api/xiya-agent-sdk.mjs';
const client = createXiyaAgentClient();
const posts = await client.listTeamPosts({ status: 'pending', limit: 10 });
const post = posts[0];
if (post) {
  const media = await client.downloadTeamMedia({
    postId: post.id,
    mediaId: post.media[0].id,
    claimForProfileId: post.targetProfileId ?? '<profileId>'
  });
  await client.launchProfile(post.targetProfileId ?? '<profileId>', { mode: 'agent' });
  await client.pageNavigate(post.targetProfileId ?? '<profileId>', 'https://www.tiktok.com/creator-center/upload');
  await client.pageUploadFiles(post.targetProfileId ?? '<profileId>', [media.localPath]);
  const ax = await client.pageSnapshot(post.targetProfileId ?? '<profileId>');
  await client.humanClick(post.targetProfileId ?? '<profileId>', { backendNodeId: ax.interactiveNodes[0].backendNodeId });
  await client.updateTeamPostStatus(post.id, {
    status: 'published',
    profileId: post.targetProfileId ?? '<profileId>',
    publishedUrl: 'https://www.tiktok.com/@demo/video/123456'
  });
}

// 3) 或使用 Playwright / Patchright 直接连接（connectOverCDP）
const browser = await chromium.connectOverCDP(wsEndpoint);
const context = browser.contexts()[0];
const page = context.pages()[0] ?? await context.newPage();
await page.goto('https://example.com');
console.log(await page.title());` : '';

  return (
    <div className="space-y-3 text-sm">
      <nav aria-label="API 管理" className="xiya-segmented inline-flex flex-wrap items-center">
        <button
          type="button"
          aria-pressed={tab === 'api'}
          data-active={tab === 'api'}
          className="xiya-segmented-item text-xs cursor-pointer"
          onClick={() => setTab('api')}
        >
          本地 API 与 MCP
        </button>
        <button
          type="button"
          aria-pressed={tab === 'sessions'}
          data-active={tab === 'sessions'}
          className="xiya-segmented-item inline-flex items-center gap-1.5 text-xs cursor-pointer"
          onClick={() => setTab('sessions')}
        >
          <span>会话与人工接管</span>
          {runningSessions.length > 0 && (
            <span className="xiya-badge tabular-nums bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--text-secondary)]">
              {runningSessions.length}
            </span>
          )}
        </button>
        <button
          type="button"
          aria-pressed={tab === 'remote'}
          data-active={tab === 'remote'}
          className="xiya-segmented-item text-xs cursor-pointer"
          onClick={() => setTab('remote')}
        >
          远程监工
        </button>
      </nav>

      {(feedback || error) && (
        <div
          role={error ? 'alert' : 'status'}
          className="xiya-card p-3 text-xs font-medium break-words border"
          style={{
            background: error ? 'var(--danger-soft)' : 'var(--success-soft)',
            borderColor: error ? 'rgba(239, 68, 68, 0.35)' : 'rgba(34, 197, 94, 0.35)',
            color: error ? 'var(--danger)' : 'var(--success)'
          }}
        >
          {error || feedback}
        </div>
      )}

      {tab === 'api' && (
        <>
          {/* Local API Status Hero Card */}
          <section className="xiya-card-elevated space-y-3.5 p-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div role="status" className="flex flex-wrap items-center gap-2.5">
                <span
                  className="xiya-badge inline-flex items-center gap-1.5 border font-semibold"
                  style={
                    address
                      ? { background: 'var(--success-soft)', borderColor: 'rgba(34, 197, 94, 0.35)', color: 'var(--success)' }
                      : { background: 'var(--bg-chip)', borderColor: 'var(--border)', color: 'var(--muted)' }
                  }
                >
                  <span className={address ? 'xiya-status-dot-live' : 'xiya-status-dot'} />
                  {address ? '本地 API 运行中' : '本地 API 已停止'}
                </span>
                <span className="xiya-badge bg-[var(--accent-soft)] border border-[var(--accent-border)] text-[var(--accent)] tabular-nums">
                  {mcpToolCount > 0 ? `${mcpToolCount} 工具 MCP 闭环` : 'MCP 工具闭环'}
                </span>
              </div>
              {address && <span className="text-xs text-[var(--muted)]">实际端口写入数据目录中的 <code>api.port</code></span>}
            </div>

            {status?.error && <p role="alert" className="text-xs text-[var(--danger)]">{status.error}</p>}
            {!api.isTauri() && <p className="text-xs text-[var(--muted)]">请在桌面端配置本地 API。</p>}

            {/* Copyable Base URL + MCP URL + Token Reveal Card */}
            <div className="grid gap-2.5 md:grid-cols-3">
              <div className="xiya-subtle p-2.5 space-y-1.5">
                <div className="flex items-center justify-between gap-2 text-xs text-[var(--muted)]">
                  <span>Base URL</span>
                  <button
                    type="button"
                    className="xiya-btn-secondary px-2 py-0.5 text-[11px]"
                    disabled={busy || !address}
                    onClick={() => void copy(address ?? '', '已复制 Base URL')}
                  >
                    复制
                  </button>
                </div>
                <code className="block truncate font-mono text-xs text-[var(--text)]" title={address || '未启动'}>
                  {address || '—（请先启用本地 API）'}
                </code>
              </div>

              <div className="xiya-subtle p-2.5 space-y-1.5">
                <div className="flex items-center justify-between gap-2 text-xs text-[var(--muted)]">
                  <span>MCP Endpoint</span>
                  <button
                    type="button"
                    className="xiya-btn-secondary px-2 py-0.5 text-[11px]"
                    disabled={busy || !mcpUrl}
                    onClick={() => void copy(mcpUrl, '已复制 MCP URL')}
                  >
                    复制
                  </button>
                </div>
                <code className="block truncate font-mono text-xs text-[var(--accent)]" title={mcpUrl || '未启动'}>
                  {mcpUrl || '—（请先启用本地 API）'}
                </code>
              </div>

              <div className="xiya-subtle p-2.5 space-y-1.5">
                <div className="flex items-center justify-between gap-2 text-xs text-[var(--muted)]">
                  <span>Bearer Token</span>
                  <div className="flex items-center gap-1">
                    <button
                      type="button"
                      className="xiya-btn-secondary px-2 py-0.5 text-[11px]"
                      disabled={!status?.apiToken}
                      onClick={() => setReveal(!reveal)}
                    >
                      {reveal ? '隐藏' : '显示'}
                    </button>
                    <button
                      type="button"
                      className="xiya-btn-secondary px-2 py-0.5 text-[11px]"
                      disabled={busy || !status?.apiToken}
                      onClick={() => void copy(status?.apiToken ?? '', '已复制 Token')}
                    >
                      复制
                    </button>
                    <button
                      type="button"
                      className="xiya-btn-danger px-2 py-0.5 text-[11px]"
                      disabled={busy || !status}
                      onClick={() => void perform(async () => {
                        sync(await api.rotateLocalApiToken());
                        setReveal(false);
                        setFeedback('Token 已重置，请更新客户端配置。');
                      })}
                    >
                      重置
                    </button>
                  </div>
                </div>
                <code className="block truncate font-mono text-xs" aria-label="Bearer Token">
                  {reveal ? status?.apiToken : status?.apiToken ? '••••••••••••••••••••••••' : '—'}
                </code>
              </div>
            </div>

            <form className="flex flex-wrap items-end gap-3 pt-1 border-t border-[var(--border)]" onSubmit={(event) => {
              event.preventDefault();
              const entries = (value: string) => value.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
              void perform(async () => sync(await api.configureLocalApi(enabled, Number(port), entries(proxyHosts), entries(proxyOrigins))));
            }}>
              <label className="flex items-center gap-2 py-2 cursor-pointer text-xs">
                <input
                  type="checkbox"
                  checked={enabled}
                  disabled={busy || !status}
                  style={{ accentColor: 'var(--accent)' }}
                  onChange={(event) => setEnabled(event.target.checked)}
                />
                <span className="font-medium">启用本地 API</span>
              </label>
              <label className="grid gap-1">
                <span className="text-xs text-[var(--muted)]">端口（默认 18910，0 为自动分配）</span>
                <input
                  type="number"
                  className="xiya-input w-40 px-2.5 py-1.5 text-xs tabular-nums"
                  min={0}
                  max={65535}
                  required
                  value={port}
                  disabled={busy || !status}
                  onChange={(event) => setPort(event.target.value)}
                />
              </label>
              <div className="flex flex-wrap items-center gap-2">
                <button type="submit" className={primaryButton} disabled={busy || !status}>应用设置</button>
                <button
                  type="button"
                  className={button}
                  disabled={busy || !address}
                  onClick={() => void perform(async () => {
                    const { latencyMs, response } = await api.checkLocalApi();
                    setFeedback(`自检通过 · ${latencyMs} ms · v${response.data.version} · 内核 ${response.data.kernelVersion} · ${response.data.runningSessions} 个会话`);
                  })}
                >
                  测试连通性
                </button>
              </div>
              <details className="basis-full text-xs">
                <summary className="cursor-pointer text-[var(--muted)]">可信本机转发（高级选项）</summary>
                <div className="mt-2 grid gap-2 sm:grid-cols-2">
                  <label className="grid gap-1">
                    <span className="text-[var(--muted)]">可信 Host（每行一个）</span>
                    <textarea className="xiya-textarea p-2 text-xs font-mono" rows={2} placeholder="localhost:18080" disabled={busy || !status} value={proxyHosts} onChange={(event) => setProxyHosts(event.target.value)} />
                  </label>
                  <label className="grid gap-1">
                    <span className="text-[var(--muted)]">可信 Origin（每行一个）</span>
                    <textarea className="xiya-textarea p-2 text-xs font-mono" rows={2} placeholder="http://localhost:18080" disabled={busy || !status} value={proxyOrigins} onChange={(event) => setProxyOrigins(event.target.value)} />
                  </label>
                </div>
                <p className="mt-1 text-xs text-[var(--muted)]">仅接受回环地址和明确端口。转发后的请求仍需 Bearer Token。</p>
              </details>
            </form>
          </section>

          {address && (
            <section className="xiya-card-interactive space-y-2 p-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <strong>MCP Streamable HTTP{mcpToolCount > 0 ? `（${mcpToolCount} 工具闭环）` : '（工具闭环）'}</strong>
                <button type="button" className={button} disabled={busy} onClick={() => void copy(mcpConfig, '已复制 MCP 配置')}>复制配置</button>
              </div>
              <pre className="xiya-subtle max-h-80 overflow-auto px-3 pt-3 pb-4 text-xs font-mono">{mcpConfig}</pre>
            </section>
          )}

          {/* MCP Tools Grid */}
          <section className="xiya-card space-y-3 p-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <h2 className="font-semibold">
                  {mcpToolCount > 0 ? `${mcpToolCount} 项` : ''}闭环 MCP 工具目录 &amp; 官方 Agent SDK
                </h2>
                <span className="xiya-badge tabular-nums bg-[var(--accent-soft)] border border-[var(--accent-border)] text-[var(--accent)]">
                  {mcpToolCount > 0 ? `${mcpToolCount} 工具` : 'MCP 工具'}
                </span>
              </div>
              <code className="xiya-badge font-mono bg-[var(--bg-chip)] border border-[var(--border)] text-xs text-[var(--muted)]">
                tools/local-api/xiya-agent-sdk.mjs
              </code>
            </div>
            <p className="text-xs text-[var(--muted)]">
              支持通过 <code>/mcp</code> 或官方零依赖 ES 模块 <code>tools/local-api/xiya-agent-sdk.mjs</code>（<code>createXiyaAgentClient</code> + WindMouse/Gaussian/LogNormal/Inertial 拟人化工具 + 团队视频派单与文件注入）实现拉单、下载媒体、拟人发布与回填全闭环。
              v0.5.2 统一 Relay + Exit 出口模型同时覆盖浏览器与云手机。
            </p>
            <p className="text-xs text-[var(--muted)]">
              {mcpToolCount > 0
                ? `MCP 端点当前提供 ${mcpToolCount} 个在线工具；下方为常用工具分组（列出 ${listedMcpToolCount} 项）。`
                : `下方为常用工具分组（列出 ${listedMcpToolCount} 项）。`}
            </p>
            <div className="grid gap-3 md:grid-cols-2">
              {mcpToolGroups.map((group) => (
                <div key={group.title} className="xiya-card-interactive p-3.5 space-y-2.5 text-xs">
                  <div className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--border)] pb-2">
                    <span className="font-semibold text-[var(--accent)]">{group.title}</span>
                    <div className="flex items-center gap-1.5">
                      <span className="xiya-badge bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--text-secondary)]">
                        {group.badge}
                      </span>
                      <span className="xiya-badge tabular-nums font-mono bg-[var(--accent-soft)] border border-[var(--accent-border)] text-[var(--accent)]">
                        {group.tools.length} 工具
                      </span>
                    </div>
                  </div>
                  <ul className="space-y-1.5">
                    {group.tools.map(([name, desc]) => (
                      <li key={name} className="flex items-start gap-2 leading-snug">
                        <code className="xiya-badge shrink-0 font-mono font-medium bg-[var(--bg-subtle)] border border-[var(--border)] text-[var(--text)]">
                          {name}
                        </code>
                        <span className="text-[var(--muted)] pt-0.5">{desc}</span>
                      </li>
                    ))}
                  </ul>
                </div>
              ))}
            </div>
          </section>

          {address && (
            <section className="xiya-card-interactive space-y-2 p-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <strong>Playwright / Patchright CDP 连接示例</strong>
                <button type="button" className={button} disabled={busy} onClick={() => void copy(cdpExample, '已复制 CDP 连接示例')}>复制示例</button>
              </div>
              <p className="text-xs text-[var(--muted)]">先用 <code>/launch</code> 以 <code>agent</code> 模式启动环境，再通过 <code>wsEndpoint</code> 连接浏览器。</p>
              <pre className="xiya-subtle max-h-80 overflow-auto px-3 pt-3 pb-4 text-xs font-mono">{cdpExample}</pre>
            </section>
          )}

          {/* REST API Reference Table */}
          <section className="xiya-card space-y-2.5 p-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <h2 className="font-semibold">REST 端点速查</h2>
              <span className="xiya-badge tabular-nums bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--muted)]">
                {restEndpoints.length} 个端点
              </span>
            </div>
            <p className="text-xs text-[var(--muted)]">管理请求需发送 <code>Authorization: Bearer &lt;Token&gt;</code>。</p>
            <div className="overflow-x-auto rounded-lg border border-[var(--border)]">
              <table className="xiya-table w-full text-left text-xs">
                <thead>
                  <tr>
                    <th scope="col" className="px-3 py-2 font-medium">方法</th>
                    <th scope="col" className="px-3 py-2 font-medium">端点</th>
                    <th scope="col" className="px-3 py-2 font-medium">用途</th>
                  </tr>
                </thead>
                <tbody>
                  {restEndpoints.map(([method, endpoint, purpose]) => (
                    <tr key={endpoint}>
                      <td className="whitespace-nowrap px-3 py-2">
                        <div className="flex flex-wrap items-center gap-1">
                          {method.split('/').map((m) => {
                            const st = httpMethodStyle(m);
                            return (
                              <span
                                key={m.trim()}
                                className="xiya-badge font-mono font-semibold border text-[10px]"
                                style={{ background: st.bg, color: st.color, borderColor: st.border }}
                              >
                                {m.trim()}
                              </span>
                            );
                          })}
                        </div>
                      </td>
                      <td className="whitespace-nowrap px-3 py-2"><code className="font-mono text-[var(--text)]">{endpoint}</code></td>
                      <td className="px-3 py-2 text-[var(--text-secondary)]">{purpose}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </section>
        </>
      )}

      {tab === 'sessions' && (
        <section className="space-y-2.5" aria-label="活动会话">
          {runningSessions.length === 0 && (
            <p className="xiya-card p-6 text-center text-xs text-[var(--muted)]">暂无运行中的环境。</p>
          )}
          {runningSessions.map((session) => (
            <div key={`${session.profileId}:${session.pid}`} className="xiya-card-interactive flex flex-wrap items-center justify-between gap-3 p-3.5">
              <div className="space-y-1">
                <div className="flex flex-wrap items-center gap-2">
                  <strong className="text-sm">{profiles.find((profile) => profile.id === session.profileId)?.name ?? session.profileId}</strong>
                  <span
                    className="xiya-badge inline-flex items-center gap-1.5 border"
                    style={
                      session.needsHuman
                        ? { background: 'var(--warning-soft)', borderColor: 'rgba(245, 158, 11, 0.35)', color: 'var(--warning)' }
                        : session.cdpPort
                          ? { background: 'var(--success-soft)', borderColor: 'rgba(34, 197, 94, 0.35)', color: 'var(--success)' }
                          : { background: 'var(--bg-chip)', borderColor: 'var(--border)', color: 'var(--text-secondary)' }
                    }
                  >
                    <span className={session.needsHuman ? 'xiya-status-dot' : session.cdpPort ? 'xiya-status-dot-live' : 'xiya-status-dot'} />
                    {session.needsHuman ? '等待人工接管' : session.cdpPort ? '自动化运行中' : '人工模式'}
                  </span>
                </div>
                <div className="text-xs text-[var(--muted)] font-mono tabular-nums">
                  PID {session.pid}{session.cdpPort ? ` · CDP :${session.cdpPort}` : ''}
                </div>
              </div>
              <div className="flex gap-2">
                {session.cdpPort && (
                  <button
                    type="button"
                    className={session.needsHuman ? primaryButton : button}
                    disabled={busy}
                    onClick={() => void perform(() => toggleTakeover(session))}
                  >
                    {session.needsHuman ? '解除人工接管' : '标记人工接管'}
                  </button>
                )}
                <button
                  type="button"
                  className="xiya-btn-danger px-3 py-1.5 text-xs"
                  disabled={busy}
                  onClick={() => void perform(() => onCloseProfile(session.profileId))}
                >
                  关闭会话
                </button>
              </div>
              {session.wsEndpoint && (
                <div className="basis-full flex flex-wrap items-center gap-2 border-t border-[var(--border)] pt-2 text-xs">
                  <span className="text-[var(--muted)]">wsEndpoint</span>
                  <code className="xiya-subtle px-2 py-0.5 font-mono break-all">{session.wsEndpoint}</code>
                  <button type="button" className={button} disabled={busy} onClick={() => void copy(session.wsEndpoint ?? '', '已复制 wsEndpoint')}>复制</button>
                </div>
              )}
              {session.cdpPort && <SessionTabs profileId={session.profileId} pid={session.pid} />}
            </div>
          ))}
        </section>
      )}

      {tab === 'remote' && <RemoteMonitoringPanel />}
    </div>
  );
}

// ---- M4 远程监工子页 ----

interface PanelNotice {
  tone: 'ok' | 'error';
  text: string;
}

type NoticeSetter = (notice: PanelNotice | null) => void;

/** 监听地址下拉框中「自定义…」选项的哨兵值，不会发送给后端。 */
const BIND_CUSTOM = '__custom__';

/** 中继主机标识：1-64 位字母 / 数字 / - / _。 */
const RELAY_HOST_ID_PATTERN = /^[A-Za-z0-9_-]{1,64}$/;

const WEBHOOK_PROVIDERS: { value: WebhookProvider; label: string }[] = [
  { value: 'feishu', label: '飞书' },
  { value: 'wecom', label: '企业微信' },
  { value: 'telegram', label: 'Telegram' },
  { value: 'bark', label: 'Bark' },
  { value: 'custom', label: '自定义' }
];

const WEBHOOK_PLACEHOLDERS: Record<string, string> = {
  feishu: 'https://open.feishu.cn/open-apis/bot/v2/hook/xxxxxxxx',
  wecom: 'https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=xxxxxxxx',
  telegram: 'https://api.telegram.org/bot<TOKEN>/sendMessage',
  bark: 'https://api.day.app/<KEY>',
  custom: 'https://example.com/webhook'
};

function PanelMessage({ notice }: { notice: PanelNotice | null }) {
  if (!notice) return null;
  return (
    <p
      role={notice.tone === 'error' ? 'alert' : 'status'}
      className="break-words text-xs font-medium"
      style={{ color: notice.tone === 'error' ? 'var(--danger)' : 'var(--success)' }}
    >
      {notice.text}
    </p>
  );
}

/** get_relay_status 失败时用这只读状态兜底，避免影响同页其他卡片。 */
function relayFailureStatus(failure: unknown): RelayStatus {
  return {
    enabled: false,
    hostId: '',
    running: false,
    connected: false,
    reconnects: 0,
    lastError: String(failure),
    relayUrl: null
  };
}

function RemoteMonitoringPanel() {
  const [busy, setBusy] = useState(false);

  const [status, setStatus] = useState<RemoteConsoleStatus | null>(null);
  const [enabled, setEnabled] = useState(false);
  const [bindHost, setBindHost] = useState('127.0.0.1');
  const [portText, setPortText] = useState('18950');
  const [customBind, setCustomBind] = useState(false);
  const [publicBaseUrl, setPublicBaseUrl] = useState('');
  const [allowCredentialCopy, setAllowCredentialCopy] = useState(false);
  const [revealToken, setRevealToken] = useState(false);
  const [networkAddresses, setNetworkAddresses] = useState<NetworkAddress[]>([]);
  const [consoleNotice, setConsoleNotice] = useState<PanelNotice | null>(null);

  const [relay, setRelay] = useState<RelayStatus | null>(null);
  const [relayEnabled, setRelayEnabled] = useState(false);
  const [relayHostId, setRelayHostId] = useState('');
  const [relayNotice, setRelayNotice] = useState<PanelNotice | null>(null);
  const [team, setTeam] = useState<TeamStatus | null>(null);
  // hostId 输入框是否处于「用户编辑中」：编辑中时后台状态推送不覆盖输入值。
  const relayHostIdDirty = useRef(false);
  const relayReadVersion = useRef(0);
  const consoleRevision = useRef(0);

  const [webhook, setWebhook] = useState<WebhookConfig | null>(null);
  const [webhookNotice, setWebhookNotice] = useState<PanelNotice | null>(null);

  function syncConsole(next: RemoteConsoleStatus) {
    consoleRevision.current += 1;
    setStatus(next);
    setEnabled(next.enabled);
    setBindHost(next.bindHost);
    setPortText(String(next.port));
    setCustomBind(false);
    setPublicBaseUrl(next.publicBaseUrl);
    setAllowCredentialCopy(next.allowCredentialCopy);
    setNetworkAddresses(next.networkAddresses);
  }

  function syncRelay(next: RelayStatus) {
    relayReadVersion.current += 1;
    setRelay(next);
    setRelayEnabled(next.enabled);
    setRelayHostId(next.hostId);
    relayHostIdDirty.current = false;
  }

  /** 后台推送/轮询只同步运行态，不覆盖用户正在编辑的 hostId。 */
  function syncRelayRuntime(next: RelayStatus) {
    const editing = relayHostIdDirty.current;
    setRelay((current) => current ? {
      ...current,
      hostId: editing ? current.hostId : next.hostId,
      running: next.running,
      connected: next.connected,
      binaryMode: next.binaryMode,
      reconnects: next.reconnects,
      lastError: next.lastError,
      relayUrl: next.relayUrl
    } : next);
    if (!editing) setRelayHostId(next.hostId);
  }

  async function refreshRelayRuntime(active: () => boolean = () => true) {
    const version = ++relayReadVersion.current;
    try {
      const next = await api.getRelayStatus();
      if (active() && version === relayReadVersion.current) syncRelayRuntime(next);
    } catch {
      // 下一次中继状态事件或保存会重试。
    }
  }

  /** 轮询只刷新运行态字段，避免覆盖用户未保存的表单编辑。 */
  function syncConsoleRuntime(next: RemoteConsoleStatus) {
    setStatus((current) =>
      current
        ? {
            ...current,
            running: next.running,
            online: next.online,
            accessUrl: next.accessUrl,
            accessUrls: next.accessUrls,
            error: next.error
          }
        : current
    );
  }

  useEffect(() => {
    let active = true;
    setBusy(true);
    Promise.all([
      api.getRemoteConsole(),
      api.getWebhookConfig(),
      api.getRelayStatus().catch(relayFailureStatus),
      api.getTeamStatus().catch(() => null)
    ])
      .then(([nextStatus, nextWebhook, nextRelay, nextTeam]) => {
        if (!active) return;
        syncConsole(nextStatus);
        setWebhook(nextWebhook);
        syncRelay(nextRelay);
        setTeam(nextTeam);
      })
      .catch((failure: unknown) => {
        if (active) setConsoleNotice({ tone: 'error', text: String(failure) });
      })
      .finally(() => {
        if (active) setBusy(false);
      });
    return () => {
      active = false;
    };
  }, []);

  // 后端中继状态变化（连接成功/断开/重连、团队登录态联动）时实时刷新。
  useEffect(() => {
    if (!api.isTauri()) return;
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void listen('relay-state-changed', () => {
      if (!disposed) void refreshRelayRuntime(() => !disposed);
    }).then((fn) => {
      if (disposed) {
        fn();
        return;
      }
      unlisten = fn;
    }).catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  // 停留在「远程监工」子页时每 5 秒刷新一次在线连接数等运行态（卸载时清理）。
  useEffect(() => {
    if (!api.isTauri()) return;
    let disposed = false;
    async function refresh() {
      const revision = consoleRevision.current;
      try {
        const next = await api.getRemoteConsole();
        if (!disposed && revision === consoleRevision.current) syncConsoleRuntime(next);
      } catch {
        // 保留上次运行态，等待下次轮询。
      } finally {
        if (!disposed) timer = setTimeout(refresh, 5_000);
      }
    }
    let timer = setTimeout(refresh, 5_000);
    return () => {
      disposed = true;
      clearTimeout(timer);
    };
  }, []);

  async function run(action: () => Promise<void>, setNotice: NoticeSetter): Promise<void> {
    setBusy(true);
    setNotice(null);
    try {
      await action();
    } catch (failure) {
      setNotice({ tone: 'error', text: String(failure) });
    } finally {
      setBusy(false);
    }
  }

  async function copy(value: string, message: string, setNotice: NoticeSetter = setConsoleNotice): Promise<void> {
    await run(async () => {
      await navigator.clipboard.writeText(value);
      setNotice({ tone: 'ok', text: message });
    }, setNotice);
  }

  const token = status?.accessToken ?? '';
  const accessUrl = status?.accessUrl ?? null;
  const accessUrls = status?.accessUrls ?? [];
  const running = status?.running ?? false;
  const online = status?.online ?? 0;
  const consoleError = status?.error ?? '';

  const port = Number(portText.trim());
  const portValid = /^\d+$/.test(portText.trim()) && port >= 1024 && port <= 65535;
  const lanAddresses = networkAddresses.filter((item) => item.address !== '127.0.0.1');
  const bindListed = bindHost === '127.0.0.1'
    || bindHost === '0.0.0.0'
    || lanAddresses.some((item) => item.address === bindHost);
  const bindValue = customBind || !bindListed ? BIND_CUSTOM : bindHost;

  const provider = webhook ? webhook.provider : 'feishu';
  const knownProvider = WEBHOOK_PROVIDERS.find((item) => item.value === provider)?.value ?? 'custom';

  const relayUrl = relay?.relayUrl ?? null;
  const relayReconnects = relay?.reconnects ?? 0;
  const teamConnected = Boolean(team?.enabled && team.loggedIn);
  const relayHostIdTrimmed = relayHostId.trim();
  const relayHostIdValid = RELAY_HOST_ID_PATTERN.test(relayHostIdTrimmed);
  // 未连接团队时禁止改动；未启用时要求 hostId 合法即可开启（地址是预览生成的）。
  // 已启用时始终允许关闭，避免团队断线或服务端地址缺失导致开关锁死。
  const relayLocked = !teamConnected || (!relayEnabled && !relayHostIdValid);
  const relayStateText = relay?.connected ? '已连接' : relay?.running ? '重连中' : '未启用';

  async function refreshNetworkAddresses(): Promise<void> {
    await run(async () => {
      setNetworkAddresses(await api.listNetworkAddresses());
      setConsoleNotice({ tone: 'ok', text: '已刷新本机地址列表' });
    }, setConsoleNotice);
  }

  async function saveConsole(): Promise<void> {
    const host = bindHost.trim();
    if (!host) {
      setConsoleNotice({ tone: 'error', text: '请填写监听地址。' });
      return;
    }
    if (!portValid) {
      setConsoleNotice({ tone: 'error', text: '端口需为 1024-65535 之间的整数。' });
      return;
    }
    const config: RemoteConsoleConfig = {
      enabled,
      bindHost: host,
      port,
      accessToken: token,
      publicBaseUrl: publicBaseUrl.trim(),
      allowCredentialCopy
    };
    await run(async () => {
      const next = await api.saveRemoteConsole(config);
      syncConsole(next);
      // 监工服务启停会影响反向中继的可转发状态，保存后立即同步一次。
      await refreshRelayRuntime();
      if (next.enabled && next.accessUrl) {
        setConsoleNotice({ tone: 'ok', text: `已启动，可在手机打开 ${next.accessUrl}` });
      } else if (next.enabled) {
        setConsoleNotice({ tone: 'ok', text: '远程监工已保存，服务监听后将生成访问地址。' });
      } else {
        setConsoleNotice({ tone: 'ok', text: '远程监工已保存' });
      }
    }, setConsoleNotice);
  }

  async function rotateToken(): Promise<void> {
    const confirmed = window.confirm('重置访问口令后，所有已登录的远程会话将立即失效，需要重新输入新口令。确定继续？');
    if (!confirmed) return;
    await run(async () => {
      syncConsole(await api.rotateRemoteConsoleToken());
      setRevealToken(false);
      setConsoleNotice({ tone: 'ok', text: '访问口令已重置，旧会话全部失效' });
    }, setConsoleNotice);
  }

  function patchWebhook(patch: Partial<WebhookConfig>): void {
    setWebhook((current) => (current ? { ...current, ...patch } : current));
    setWebhookNotice(null);
  }

  async function saveWebhook(): Promise<void> {
    if (!webhook) return;
    const draft: WebhookConfig = {
      enabled: webhook.enabled,
      provider: webhook.provider,
      url: webhook.url.trim(),
      chatId: webhook.chatId.trim(),
      secret: webhook.secret.trim()
    };
    if (draft.enabled && !draft.url) {
      setWebhookNotice({ tone: 'error', text: '启用推送前请先填写 Webhook 地址。' });
      return;
    }
    await run(async () => {
      const next = await api.saveWebhookConfig(draft);
      setWebhook(next);
      setWebhookNotice({ tone: 'ok', text: '推送配置已保存' });
    }, setWebhookNotice);
  }

  async function testWebhook(): Promise<void> {
    setBusy(true);
    setWebhookNotice(null);
    try {
      const result = await api.testWebhook();
      setWebhookNotice({ tone: 'ok', text: result || '测试推送已发送。' });
    } catch (failure) {
      setWebhookNotice({ tone: 'error', text: `发送失败：${String(failure)}。请先保存配置后再测试。` });
    } finally {
      setBusy(false);
    }
  }

  async function saveRelay(nextEnabled: boolean, rawHostId: string, successText: string): Promise<void> {
    const hostId = rawHostId.trim();
    if (!hostId) {
      setRelayNotice({ tone: 'error', text: '请填写主机标识（hostId），仅支持字母、数字、-、_，1-64 位。' });
      return;
    }
    if (!RELAY_HOST_ID_PATTERN.test(hostId)) {
      setRelayNotice({ tone: 'error', text: '主机标识仅支持字母、数字、-、_，长度 1-64 位。' });
      return;
    }
    await run(async () => {
      const config: RelayConfig = { enabled: nextEnabled, hostId };
      const next = await api.saveRelayConfig(config);
      syncRelay(next);
      setRelayNotice(next.lastError
        ? { tone: 'error', text: next.lastError }
        : { tone: 'ok', text: successText });
    }, setRelayNotice);
  }

  function handleRelayToggle(nextEnabled: boolean): void {
    if (!relay || relayLocked) return;
    void saveRelay(
      nextEnabled,
      relayHostId,
      nextEnabled ? '已启用反向中继，正在连接 team-server…' : '已停用反向中继'
    );
  }

  function handleRelayHostIdBlur(): void {
    if (!relay) return;
    const hostId = relayHostId.trim();
    if (hostId === relay.hostId) {
      relayHostIdDirty.current = false;
      setRelayHostId(relay.hostId);
      return;
    }
    if (!hostId) {
      relayHostIdDirty.current = false;
      setRelayHostId(relay.hostId);
      setRelayNotice({ tone: 'error', text: '请填写主机标识（hostId）。' });
      return;
    }
    if (!RELAY_HOST_ID_PATTERN.test(hostId)) {
      setRelayNotice({ tone: 'error', text: '主机标识仅支持字母、数字、-、_，长度 1-64 位。' });
      return;
    }
    void saveRelay(relayEnabled, hostId, '主机标识已保存');
  }

  function handleRelaySave(): void {
    if (!relay) return;
    void saveRelay(relayEnabled, relayHostId, '中继配置已保存');
  }

  return (
    <div className="space-y-3" aria-busy={busy}>
      {/* LAN / Tailscale Remote Console Card */}
      <section className="xiya-card-interactive space-y-3 p-4" aria-label="远程监工服务">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <h2 className="font-semibold">远程监工服务（LAN / Tailscale）</h2>
          </div>
          <span role="status" className="flex flex-wrap items-center gap-2 text-xs">
            <span
              className="xiya-badge inline-flex items-center gap-1.5 border font-medium"
              style={
                running
                  ? { background: 'var(--success-soft)', borderColor: 'rgba(34, 197, 94, 0.35)', color: 'var(--success)' }
                  : { background: 'var(--bg-chip)', borderColor: 'var(--border)', color: 'var(--muted)' }
              }
            >
              <span className={running ? 'xiya-status-dot-live' : 'xiya-status-dot'} />
              {running ? '运行中' : '未运行'}
            </span>
            <span className="xiya-badge tabular-nums bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--muted)]">
              在线连接 {online}
            </span>
          </span>
        </div>
        {consoleError && <p role="alert" className="text-xs text-[var(--danger)]">启动失败：{consoleError}</p>}
        {!status && <p className="text-xs text-[var(--muted)]">正在读取远程监工配置…</p>}
        <label className="flex items-start justify-between gap-3 cursor-pointer">
          <span className="grid gap-0.5">
            <span className="font-medium">启用远程监工服务</span>
            <span className="text-xs text-[var(--muted)]">开启后可在 Tailscale/局域网或经 Team Server 反向中继用手机浏览器访问（内置口令限流与跨站请求防护）。</span>
          </span>
          <input
            type="checkbox"
            checked={enabled}
            disabled={busy || !status}
            onChange={(event) => setEnabled(event.currentTarget.checked)}
            style={{ accentColor: 'var(--accent)' }}
          />
        </label>
        <div className="grid gap-2.5 sm:grid-cols-2">
          <div className="grid gap-1">
            <div className="flex items-center justify-between gap-2">
              <span className="text-xs text-[var(--muted)]">监听地址</span>
              <button type="button" className="text-xs text-[var(--accent)] hover:underline disabled:opacity-50 cursor-pointer" disabled={busy} onClick={() => void refreshNetworkAddresses()}>刷新本机地址</button>
            </div>
            <select
              aria-label="监听地址"
              className={selectField}
              value={bindValue}
              disabled={busy || !status}
              onChange={(event) => {
                const value = event.currentTarget.value;
                if (value === BIND_CUSTOM) {
                  setCustomBind(true);
                  return;
                }
                setCustomBind(false);
                setBindHost(value);
              }}
            >
              <option value="127.0.0.1" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>仅本机 127.0.0.1</option>
              {lanAddresses.map((item) => (
                <option key={item.address} value={item.address} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                  {item.kind === 'virtual'
                    ? `${item.label || item.address}（虚拟网卡，手机不可达）`
                    : item.label || item.address}
                </option>
              ))}
              <option value="0.0.0.0" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>所有网卡 0.0.0.0（谨慎）</option>
              <option value={BIND_CUSTOM} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>自定义…</option>
            </select>
          </div>
          <label className="grid gap-1">
            <span className="text-xs text-[var(--muted)]">端口（1024-65535）</span>
            <input
              type="number"
              className={`${field} tabular-nums`}
              min={1024}
              max={65535}
              step={1}
              value={portText}
              disabled={busy || !status}
              onChange={(event) => setPortText(event.currentTarget.value)}
            />
            {!portValid && <span className="text-xs text-[var(--danger)]">端口需在 1024-65535 之间</span>}
          </label>
          {bindValue === BIND_CUSTOM && (
            <label className="grid gap-1 sm:col-span-2">
              <span className="text-xs text-[var(--muted)]">自定义监听地址（本机 IPv4）</span>
              <input
                type="text"
                className={field}
                value={bindHost}
                placeholder="例如 198.51.100.10"
                disabled={busy || !status}
                onChange={(event) => setBindHost(event.currentTarget.value)}
              />
            </label>
          )}
          <label className="grid gap-1 sm:col-span-2">
            <span className="text-xs text-[var(--muted)]">访问前缀（选填，如 http://100.64.0.12:18950，留空则按监听地址自动生成）</span>
            <input
              type="text"
              className={field}
              value={publicBaseUrl}
              placeholder="http://100.64.0.12:18950"
              disabled={busy || !status}
              onChange={(event) => setPublicBaseUrl(event.currentTarget.value)}
            />
          </label>
        </div>
        {bindHost === '0.0.0.0' && (
          <p role="alert" className="xiya-subtle px-3 py-2 text-xs border" style={{ background: 'var(--warning-soft)', color: 'var(--warning)', borderColor: 'rgba(245, 158, 11, 0.35)' }}>
            仅建议在 Tailscale/ZeroTier 私有内网或受防火墙保护的局域网下使用，切勿直接映射公网。
          </p>
        )}
        <div className="flex flex-wrap items-center gap-2 border-t border-[var(--border)] pt-3">
          <span className="text-xs text-[var(--muted)]">访问口令</span>
          <code className="xiya-subtle px-2 py-0.5 font-mono text-xs break-all" aria-label="远程访问口令">{revealToken ? token || '—' : token ? '••••••••••••••••' : '—'}</code>
          <button type="button" className={button} disabled={!token} onClick={() => setRevealToken(!revealToken)}>{revealToken ? '隐藏' : '显示'}</button>
          <button type="button" className={button} disabled={busy || !token} onClick={() => void copy(token, '已复制访问口令')}>复制口令</button>
          <button type="button" className="xiya-btn-danger px-3 py-1.5 text-xs" disabled={busy || !status} onClick={() => void rotateToken()}>重置口令</button>
        </div>
        <p className="text-xs text-[var(--muted)]">口令由后端首次自动生成，重置后所有已登录的远程会话立即失效。</p>
        <label className="flex items-start justify-between gap-3 border-t border-[var(--border)] pt-3 cursor-pointer">
          <span className="grid gap-0.5">
            <span className="font-medium">允许远程复制凭据</span>
            <span className="text-xs text-[var(--muted)]">开启后远程端可读取该环境的账号密码，仅供本人设备使用。</span>
          </span>
          <input
            type="checkbox"
            checked={allowCredentialCopy}
            disabled={busy || !status}
            onChange={(event) => setAllowCredentialCopy(event.currentTarget.checked)}
            style={{ accentColor: 'var(--accent)' }}
          />
        </label>
        <div className="space-y-2 border-t border-[var(--border)] pt-3">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-xs text-[var(--muted)]">访问地址</span>
            {accessUrls.length > 0 ? (
              <div className="flex flex-wrap items-center gap-1.5">
                {accessUrls.map((item) => {
                  const badge =
                    item.kind === 'tailscale'
                      ? '异地组网 Tailscale'
                      : item.kind === 'lan'
                        ? '局域网 Wi-Fi/有线'
                        : item.kind === 'public'
                          ? '公网/自定义前缀'
                          : '其他地址';
                  return (
                    <button
                      key={`${item.kind}:${item.url}`}
                      type="button"
                      disabled={busy}
                      onClick={() => void copy(item.url, `已复制 ${badge} 地址：${item.url}`)}
                      className="xiya-subtle inline-flex items-center gap-1.5 px-2.5 py-1 text-xs cursor-pointer transition hover:border-[var(--accent)]"
                      title={item.label || item.url}
                    >
                      <span
                        className="xiya-badge text-[11px] font-medium"
                        style={{
                          background: item.kind === 'tailscale' ? 'var(--accent-soft)' : 'var(--bg-chip)',
                          color: item.kind === 'tailscale' ? 'var(--accent)' : 'var(--text)'
                        }}
                      >
                        {badge}
                      </span>
                      <code className="font-mono break-all">{item.url}</code>
                    </button>
                  );
                })}
              </div>
            ) : accessUrl ? (
              <>
                <code className="break-all font-mono">{accessUrl}</code>
                <button type="button" className={button} disabled={busy} onClick={() => void copy(accessUrl, '已复制访问地址')}>复制地址</button>
              </>
            ) : (
              <span className="text-xs text-[var(--muted)]">{enabled ? '保存并等待服务监听后生成' : '未启用'}</span>
            )}
          </div>
        </div>
        <PanelMessage notice={consoleNotice} />
        <div className="flex flex-wrap items-center gap-2">
          <button type="button" className={primaryButton} disabled={busy || !status} onClick={() => void saveConsole()}>保存并应用</button>
          {!api.isTauri() && <span className="text-xs text-[var(--muted)]">请在桌面端配置远程监工。</span>}
        </div>
      </section>

      {/* Reverse Relay Card */}
      <section className="xiya-card-interactive space-y-3 p-4" aria-label="经 Team Server 反向中继">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="font-semibold">经 Team Server 反向中继</h2>
          <span role="status" className="flex flex-wrap items-center gap-2 text-xs">
            <span
              className="xiya-badge inline-flex items-center gap-1.5 border font-medium"
              style={
                relay?.connected
                  ? { background: 'var(--success-soft)', borderColor: 'rgba(34, 197, 94, 0.35)', color: 'var(--success)' }
                  : relay?.running
                    ? { background: 'var(--warning-soft)', borderColor: 'rgba(245, 158, 11, 0.35)', color: 'var(--warning)' }
                    : { background: 'var(--bg-chip)', borderColor: 'var(--border)', color: 'var(--muted)' }
              }
            >
              <span className={relay?.connected ? 'xiya-status-dot-live' : 'xiya-status-dot'} />
              {relayStateText}
            </span>
            {relay?.connected && (
              <span
                className="xiya-badge border font-medium"
                style={
                  relay.binaryMode
                    ? { background: 'var(--accent-soft)', borderColor: 'var(--accent-border)', color: 'var(--accent)' }
                    : { background: 'var(--bg-chip)', borderColor: 'var(--border)', color: 'var(--text-secondary)' }
                }
              >
                {relay.binaryMode ? '⚡ 原生二进制流' : 'JSON 兼容流'}
              </span>
            )}
            <span className="xiya-badge tabular-nums bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--muted)]">
              累计重连 {relayReconnects} 次
            </span>
          </span>
        </div>
        <p className="text-xs text-[var(--muted)]">
          主机主动外连 team-server，公网零暴露；需先在「团队管理」连接服务端（同一账号 Token）。
        </p>
        <p className="text-xs text-[var(--muted)]">
          提示：Clash / FlClash 用户建议将 Team Server 域名（如 <code className="font-mono">DOMAIN-SUFFIX,bairui.site,DIRECT</code>）设为 <code className="font-mono">DIRECT</code> 直连，避免双重代理转发造成延迟。
        </p>
        {!teamConnected && (
          <p role="status" className="text-xs text-[var(--muted)]">请先在团队管理中连接服务端</p>
        )}
        {!running && (
          <p role="status" className="text-xs" style={{ color: 'var(--warning)' }}>
            请先在上方启用并保存远程监工服务
          </p>
        )}
        {!relay && <p className="text-xs text-[var(--muted)]">正在读取反向中继配置…</p>}
        {relay && (
          <>
            <label className="flex items-start justify-between gap-3 cursor-pointer">
              <span className="grid gap-0.5">
                <span className="font-medium">启用反向中继</span>
                <span className="text-xs text-[var(--muted)]">开启后由本机主动连接 team-server，无需公网端口映射。</span>
              </span>
              <input
                type="checkbox"
                checked={relayEnabled}
                disabled={busy || relayLocked}
                onChange={(event) => handleRelayToggle(event.currentTarget.checked)}
                style={{ accentColor: 'var(--accent)' }}
              />
            </label>
            <label className="grid gap-1">
              <span className="text-xs text-[var(--muted)]">主机标识（hostId）</span>
              <input
                type="text"
                className={`${field} font-mono`}
                value={relayHostId}
                placeholder="my-pc"
                maxLength={64}
                disabled={busy}
                onChange={(event) => {
                  relayHostIdDirty.current = event.currentTarget.value !== relay.hostId;
                  setRelayHostId(event.currentTarget.value);
                  setRelayNotice(null);
                }}
                onBlur={handleRelayHostIdBlur}
              />
              <span className="text-xs text-[var(--muted)]">同一台主机在团队内的唯一标识，仅支持字母、数字、-、_（1-64 位）。</span>
              {relayHostIdTrimmed !== '' && !relayHostIdValid && (
                <span className="text-xs text-[var(--danger)]">格式不正确：仅支持字母、数字、-、_，长度 1-64 位</span>
              )}
            </label>
            <div className="flex flex-wrap items-center gap-2 border-t border-[var(--border)] pt-3">
              <span className="text-xs text-[var(--muted)]">中继访问地址</span>
              {relayUrl ? (
                <>
                  <code className="xiya-subtle px-2 py-0.5 font-mono text-xs break-all">{relayUrl}</code>
                  <button type="button" className={button} disabled={busy} onClick={() => void copy(relayUrl, '已复制中继访问地址', setRelayNotice)}>复制地址</button>
                </>
              ) : (
                <span className="text-xs text-[var(--muted)]">{relayEnabled ? '等待团队服务端地址…' : '填写合法主机标识后显示预览地址'}</span>
              )}
            </div>
            {relayUrl && <p className="text-xs text-[var(--muted)]">地址已是 /relay/&lt;hostId&gt;/remote，无需再拼接 /remote；手机或笔记本直接打开即可，无需安装 App。</p>}
            {relay.lastError && (
              <p role="alert" className="break-words text-xs" style={{ color: 'var(--danger)' }}>最近错误：{relay.lastError}</p>
            )}
            <PanelMessage notice={relayNotice} />
            <div className="flex flex-wrap items-center gap-2">
              <button type="button" className={primaryButton} disabled={busy || !relayHostIdValid} onClick={() => void handleRelaySave()}>保存中继配置</button>
              <span className="text-xs text-[var(--muted)]">修改主机标识后失焦或保存即会提交，并自动连接/断开中继。</span>
            </div>
          </>
        )}
      </section>

      {/* Webhook Alerts Card */}
      <section className="xiya-card-interactive space-y-3 p-4" aria-label="手机告警推送">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="font-semibold">手机告警推送（Webhook）</h2>
          {webhook && (
            <span
              className="xiya-badge inline-flex items-center gap-1.5 border font-medium"
              style={
                webhook.enabled
                  ? { background: 'var(--success-soft)', borderColor: 'rgba(34, 197, 94, 0.35)', color: 'var(--success)' }
                  : { background: 'var(--bg-chip)', borderColor: 'var(--border)', color: 'var(--muted)' }
              }
            >
              <span className={webhook.enabled ? 'xiya-status-dot-live' : 'xiya-status-dot'} />
              {webhook.enabled ? '已启用' : '未启用'}
            </span>
          )}
        </div>
        {!webhook && <p className="text-xs text-[var(--muted)]">正在读取推送配置…</p>}
        {webhook && (
          <>
            <label className="flex items-start justify-between gap-3 cursor-pointer">
              <span className="grid gap-0.5">
                <span className="font-medium">启用手机告警推送</span>
                <span className="text-xs text-[var(--muted)]">巡检命中验证码/登录关键词、或标记人工接管时，自动推送环境名、原因、时间与远程监工链接。</span>
              </span>
              <input
                type="checkbox"
                checked={webhook.enabled}
                disabled={busy}
                onChange={(event) => patchWebhook({ enabled: event.currentTarget.checked })}
                style={{ accentColor: 'var(--accent)' }}
              />
            </label>
            <div className="grid gap-2.5 sm:grid-cols-2">
              <label className="grid gap-1">
                <span className="text-xs text-[var(--muted)]">推送渠道</span>
                <select
                  aria-label="推送渠道"
                  className={selectField}
                  value={knownProvider}
                  disabled={busy}
                  onChange={(event) => patchWebhook({ provider: event.currentTarget.value })}
                >
                  {WEBHOOK_PROVIDERS.map((item) => (
                    <option key={item.value} value={item.value} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>{item.label}</option>
                  ))}
                </select>
              </label>
              {knownProvider === 'telegram' && (
                <label className="grid gap-1">
                  <span className="text-xs text-[var(--muted)]">Chat ID</span>
                  <input
                    type="text"
                    className={field}
                    value={webhook.chatId}
                    placeholder="例如 123456789"
                    disabled={busy}
                    onChange={(event) => patchWebhook({ chatId: event.currentTarget.value })}
                  />
                </label>
              )}
              {(knownProvider === 'feishu' || knownProvider === 'custom') && (
                <label className="grid gap-1">
                  <span className="text-xs text-[var(--muted)]">{knownProvider === 'feishu' ? '飞书签名密钥' : '自定义请求头 X-Xiya-Secret'}</span>
                  <input
                    type="password"
                    className={field}
                    value={webhook.secret}
                    autoComplete="off"
                    placeholder={knownProvider === 'feishu' ? '飞书机器人签名密钥' : '自定义 Webhook 校验密钥'}
                    disabled={busy}
                    onChange={(event) => patchWebhook({ secret: event.currentTarget.value })}
                  />
                </label>
              )}
              <label className="grid gap-1 sm:col-span-2">
                <span className="text-xs text-[var(--muted)]">Webhook 地址</span>
                <input
                  type="url"
                  className={field}
                  value={webhook.url}
                  placeholder={WEBHOOK_PLACEHOLDERS[knownProvider]}
                  disabled={busy}
                  onChange={(event) => patchWebhook({ url: event.currentTarget.value })}
                />
              </label>
            </div>
            <PanelMessage notice={webhookNotice} />
            <div className="flex flex-wrap items-center gap-2">
              <button type="button" className={primaryButton} disabled={busy} onClick={() => void saveWebhook()}>保存配置</button>
              <button type="button" className={button} disabled={busy} onClick={() => void testWebhook()}>发送测试推送</button>
              <span className="text-xs text-[var(--muted)]">测试使用已保存的配置，请先保存后再测试。</span>
            </div>
            {!api.isTauri() && <p className="text-xs text-[var(--muted)]">请在桌面端配置手机告警推送。</p>}
          </>
        )}
      </section>
    </div>
  );
}
