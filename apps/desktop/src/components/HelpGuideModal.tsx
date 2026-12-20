import { useEffect, useState } from 'react';
import { LEASE_HEARTBEAT_INTERVAL_SEC, LEASE_TTL_SEC, METADATA_SYNC_INTERVAL_SEC } from '../syncContract';
import {
  BookOpen,
  Check,
  Copy,
  Cpu,
  Globe2,
  Keyboard,
  Mail,
  Maximize2,
  ShieldCheck,
  Users,
  X
} from 'lucide-react';

interface Props {
  onClose: () => void;
}

interface GuideStep {
  id: string;
  badge: string;
  navLabel: string;
  title: string;
  subtitle: string;
  image: string;
  imageAlt: string;
  points: string[];
  tip: string;
}

const CONTACT_EMAIL = 'lutao581314@gmail.com';

const SHORTCUTS: { keys: string; label: string }[] = [
  { keys: 'Ctrl+N', label: '新建环境' },
  { keys: 'Ctrl+K', label: '快速搜索' },
  { keys: 'Esc', label: '关闭弹窗' }
];

const GUIDE_STEPS: GuideStep[] = [
  {
    id: 'profiles',
    badge: '01',
    navLabel: '01 · 环境与护栏',
    title: '环境隔离、指纹一致性体检与 AI 防风控护栏',
    subtitle: 'KPI 快捷筛选 + 右侧 7 标签粘性配置抽屉，兼顾高熵防关联与自动化安全配额',
    image: '/guide/guide-profiles.png',
    imageAlt: 'Xiya Browser v0.3.5 环境配置与 AI 防风控护栏真实截图',
    points: [
      '顶部 KPI 快捷筛选条（全部 / 运行中 / 人工接管 / 团队共享）配合 Ctrl+N 新建环境、Ctrl+K 快速搜索，高频切号一目了然；点击行内右侧即展开 7 标签粘性 ProfileDrawer（概览、指纹、网络、启动、数据、安全、活动）。',
      '内置「按绑定代理自动生成指纹」与 Kernel 148 高熵跨平台一致性体检（check_profile_consistency），自动校验 OS / UA / WebGL / 语言 / 时区对齐；开启「后台失焦/可见性保活欺骗（Focus/Visibility Spoof）」防止挂机被平台降权。',
      '「安全」标签页提供实时配额消耗台账进度条（小时动作 / 今日动作 / 今日启动上限）、按环境时区生效的静默休息时段（Circadian Quiet Hours），以及遇风控自动触发 NEEDS_HUMAN_TAKEOVER 人工接管与一键重置冷却。'
    ],
    tip: '外贸实操建议：主力 B2B 与社媒账号务必保持「一环境一独立种子 + 独享代理」，并开启静默休息时段贴近目标市场作息。'
  },
  {
    id: 'proxies',
    badge: '02',
    navLabel: '02 · 代理与熔断',
    title: '海外代理批量导入、国家前缀识别与断流硬熔断',
    subtitle: '4 卡健康度 KPI、智能粘贴解析与 Proxy Kill-Switch 杜绝直连泄露',
    image: '/guide/guide-proxies.png',
    imageAlt: 'Xiya Browser v0.3.5 网络代理健康看板与国别测活真实截图',
    points: [
      '顶部 4 卡代理健康 KPI（全部 / 可用 / 异常 / 未测活）实时呈现节点质量；批量粘贴导入自动解析 socks5:// / http:// 及多种账号密码格式，并自动补全 2 位国家前缀（如 JP / US / DE / VN）与延迟色标。',
      '支持「按代理 IP 自动同步时区 / 语言 / 地理坐标（autoTimezoneByIp / autoLangByIp）」及期望国家防串线校验，启动时自动匹配目标市场地区特征。',
      '内置 Proxy Kill-Switch（断流硬熔断）与「无有效代理禁止启动」门禁：内置 Rust 本地代理桥若在运行前或运行中检测到出口失效，直接硬阻断流量，严防真实本地 IP 暴露给海外平台。'
    ],
    tip: '外贸实操建议：美欧高价值店铺与 LinkedIn 开发号建议填写「期望出口国家代码」，防止代理服务商波动漂移触发异地风控。'
  },
  {
    id: 'hygiene',
    badge: '03',
    navLabel: '03 · 清洗与自检',
    title: '六项环境自检与无损清洗（完整保留登录态）',
    subtitle: '一键排查重复指纹种子、残留锁与磁盘冗余缓存，不丢 Cookie 与会话数据',
    image: '/guide/guide-hygiene.png',
    imageAlt: 'Xiya Browser v0.3.5 六项环境自检与无损清洗真实截图',
    points: [
      '从「环境配置」或「团队管理」打开「环境清洗与自检」，即刻展示 4 项汇总 KPI 与 6 张检测卡片：FingerprintChromium 148 内核门禁、本地加密状态、指纹种子冲突、代理/扩展失效引用、SingletonLock 残留锁与缓存体积。',
      '勾选清洗项执行无损清理时，系统自动跳过正在运行中的浏览器窗口，安全释放 Cache / Code Cache / GPUCache 与崩溃转储文件。',
      '严格保留 Cookies、Local Storage、IndexedDB 与 2FA 登录状态；若检出克隆或异常导致的重复指纹种子，可勾选「自动修复重复指纹种子」一键重分配。'
    ],
    tip: '外贸实操建议：每周定时或在批量克隆环境后运行一次六项体检，既能释放数 GB 空间，也能确保多号指纹种子零碰撞。'
  },
  {
    id: 'team',
    badge: '04',
    navLabel: '04 · 团队与审计',
    title: '本机一键 Team 服务、1H1G 部署与五维责任审计',
    subtitle: '微信邀请码秒接入、全量有状态同步、独占锁防撞号与 5D 审计追溯',
    image: '/guide/guide-team.png',
    imageAlt: 'Xiya Browser v0.3.5 本机 Team 服务与团队管理真实截图',
    points: [
      '零门槛开服：在「团队管理 → 连接与同步」点击「在本机运行 Team 服务」即可拉起内置 Team Server（v0.7.1，默认 18900 端口），也支持通过 install-linux-1c1g.sh 在 1核1G Linux VPS 一键部署静态二进制服务端。',
      '管理员创建成员后自动生成微信 1-Click 邀请消息（xiya-team://v1/...），同事整段粘贴即可自动登录、写入零知识 Team Vault Key 并拉取授权分组资源。',
      `有状态同步涵盖 Cookies、历史记录（History）、书签、站点存储、绑定代理与扩展：关闭浏览器（含窗口 [X]、删除环境或退出应用）自动回传会话快照，另一台设备下次启动时拉取。每 ${METADATA_SYNC_INTERVAL_SEC} 秒后台同步的是环境配置、代理与扩展，不包含正在打开的 Cookie/历史快照。环境档案中的账号会随配置加密同步；浏览器里保存的密码数据库（Login Data / Web Data）不会进入团队快照，并保留在本机。Linux Cookie 密钥由桌面 Secret Service 保护；服务不可用时不会降级到 basic 密码存储。配合环境独占锁（TTL ${LEASE_TTL_SEC}s / ${LEASE_HEARTBEAT_INTERVAL_SEC}s 心跳续租）与 5 维责任追踪日志表（含 UTF-8 BOM CSV 报表导出），减少多人撞号与操作扯皮。`
    ],
    tip: '外贸团队建议：1 台主力主机开服 + Tailscale 组网，或 1 台百元级 1H1G 轻量服务器即可支撑全团队端到端加密协同。'
  },
  {
    id: 'team-hub',
    badge: '05',
    navLabel: '05 · 团队协同派单',
    title: '团队协同中心：1H1G 媒体池与 AI 发布派单闭环',
    subtitle: '动态侧栏协同台、断点续传大视频分发、一键生成 AI 指令与群聊同步',
    image: '/guide/guide-team-hub.png',
    imageAlt: 'Xiya Browser v0.3.5 团队协同中心与 1H1G 媒体池真实截图',
    points: [
      '登录 Team Server 后左侧栏动态显现「团队协同」入口（带待发计数徽标）：顶部 1H1G 媒体池健康度仪表盘实时监控 5GB 配额水位，支持 72h 自动清理过期文件与「一键释放已发布视频空间」。',
      '支持 64 KiB 分块流式上传多路成片，以及 Range 断点续传 + SHA-256 校验缓存下载至本机；每条待发作品卡片均提供「复制 AI 发布指令」一键按钮，直接喂给 Claude / Cursor / MCP Agent 自动领单发片。',
      '右侧集成 # 全员大厅 与按业务分组划分的实时 IM 协同频道，自动广播作品状态变更并支持点击直达对应卡片，运营剪辑与 AI 发片无缝配合。'
    ],
    tip: '矩阵提效技巧：剪辑同学在后端批量上传视频并指派目标环境后，运营或 AI Agent 可直接通过 MCP 拉取媒体并回填已发布链接。'
  },
  {
    id: 'remote',
    badge: '06',
    navLabel: '06 · 41-MCP与远控',
    title: '41 工具闭环 MCP、隐身拟人 SDK 与远程监工台 3.0',
    subtitle: '无 Runtime.enable 隐身控页、Webhook 告警直达与双端零边框反向中继接管',
    image: '/guide/guide-remote.png',
    imageAlt: 'Xiya Browser v0.3.5 远程监工、反向中继与 Webhook 告警真实截图',
    points: [
      '「API → 本地 API 与 MCP」提供 Local REST API、41 工具闭环 MCP 端点及 tools/local-api/xiya-agent-sdk.mjs：支持无 Runtime.enable 的 AXTree 采集与沙盒目录文件上传、含 IndexedDB 的完整 StorageState 迁徙、WindMouse/高斯点击/对数正态打字与全键位输入、以及 Cookie Bot 养号巡检。',
      '当 AI 自动化触发验证码或风控时，自动标记 NEEDS_HUMAN_TAKEOVER 并通过飞书 / 企业微信 / Telegram / Bark Webhook 秒级推送含直达链接的手机告警。',
      '「API → 远程监工」自动过滤 Karing TUN / WSL 等虚拟网卡并生成 Tailscale / 局域网访问胶囊，配合经 Team Server 的反向中继（/relay/<hostId>/remote）与远程监工台 3.0（满屏视口、悬停/边缘收纳条与多标签管理），出门用手机浏览器即可实时划滑块完成人工接管。'
    ],
    tip: '安全提示：公网无暴露架构下推荐优先使用「经 Team Server 反向中继」，并定期重置远程访问口令，非必要保持「允许远程复制凭据」关闭。'
  }
];

async function copyEmail(text: string): Promise<void> {
  if (navigator.clipboard) {
    await navigator.clipboard.writeText(text);
    return;
  }
  const area = document.createElement('textarea');
  area.value = text;
  area.style.position = 'fixed';
  area.style.opacity = '0';
  document.body.appendChild(area);
  area.select();
  document.execCommand('copy');
  document.body.removeChild(area);
}

export function HelpGuideModal({ onClose }: Props) {
  const [copied, setCopied] = useState(false);
  const [activeStepId, setActiveStepId] = useState<string>('about');
  const [zoomImage, setZoomImage] = useState<{ src: string; alt: string } | null>(null);

  useEffect(() => {
    if (!zoomImage) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopImmediatePropagation();
        setZoomImage(null);
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [zoomImage]);

  const handleCopyEmail = async () => {
    try {
      await copyEmail(CONTACT_EMAIL);
      setCopied(true);
      setTimeout(() => setCopied(false), 2500);
    } catch {
      // ignore clipboard errors
    }
  };

  const scrollToSection = (id: string) => {
    setActiveStepId(id);
    const el = document.getElementById(`guide-section-${id}`);
    el?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 backdrop-blur-sm p-3 sm:p-5"
      role="dialog"
      aria-modal="true"
      aria-labelledby="help-guide-title"
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div className="xiya-card-elevated xiya-modal-enter flex max-h-[90vh] w-full max-w-5xl flex-col overflow-hidden text-xs text-[var(--text)]">
        {/* Header */}
        <div className="flex items-center justify-between gap-3 border-b border-[var(--border)] bg-[var(--bg-elevated)] px-5 py-3.5 shrink-0">
          <div className="flex items-center gap-2.5 min-w-0">
            <div
              className="flex h-8 w-8 items-center justify-center rounded-lg shrink-0"
              style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
            >
              <BookOpen className="h-4 w-4" aria-hidden="true" />
            </div>
            <div className="min-w-0">
              <h2 id="help-guide-title" className="text-sm font-semibold">
                希雅指纹浏览器（Xiya Browser v0.3.5）· 使用说明与实战指南
              </h2>
              <p className="text-[var(--muted)]">
                卢涛团队自主研发 · 专为外贸多账号防关联、团队协同派单与 41-MCP AI 自动化打造
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭使用说明"
            className="xiya-btn-secondary p-1.5 text-[var(--muted)]"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Quick Section Nav */}
        <div className="flex items-center gap-1.5 overflow-x-auto whitespace-nowrap no-scrollbar border-b border-[var(--border)] px-5 py-2 shrink-0">
          <div className="xiya-segmented">
            <button
              type="button"
              data-active={activeStepId === 'about'}
              onClick={() => scrollToSection('about')}
              className="xiya-segmented-item"
            >
              关于卢涛团队
            </button>
            {GUIDE_STEPS.map((step) => (
              <button
                key={step.id}
                type="button"
                data-active={activeStepId === step.id}
                onClick={() => scrollToSection(step.id)}
                className="xiya-segmented-item"
              >
                {step.navLabel}
              </button>
            ))}
          </div>
        </div>

        {/* Scrollable Content */}
        <div className="flex-1 overflow-y-auto p-5 space-y-5">
          {/* Team & Foreign Trade Origin Banner */}
          <section
            id="guide-section-about"
            className="rounded-xl border p-4 sm:p-5 space-y-3"
            style={{
              borderColor: 'var(--accent)',
              background: 'var(--bg-subtle)'
            }}
          >
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <Globe2 className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
                <h3 className="text-sm font-semibold">关于我们 · 卢涛团队研发初衷</h3>
              </div>
              <span
                className="rounded-full px-2.5 py-0.5 text-[11px] font-medium"
                style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
              >
                v0.3.5 · 开源免费 · 外贸实战工具
              </span>
            </div>

            <p className="leading-relaxed text-[var(--text)]">
              你好，我是<strong>卢涛</strong>。这款 <strong>Xiya Browser（希雅指纹浏览器）</strong> 是由<strong>我们团队</strong>自主研发并开源维护的多账号防关联桌面浏览器。我们做这款软件的初衷非常纯粹——<strong>主要为了做外贸</strong>：在日常外贸获客、LinkedIn / WhatsApp / Facebook / TikTok 海外社媒矩阵运营、跨境独立站及多平台账号管理中，市面商用指纹浏览器往往按窗口高价收费，且账号 Cookie 存放在第三方云端存在隐私风险。因此我们团队打磨了这套<strong>本机配置加密与零遥测、内置 FingerprintChromium 148 与 Proxy Kill-Switch 断流硬熔断、支持 41 工具闭环 MCP、1H1G 自托管全量同步及团队协同派单</strong>的外贸浏览器，希望能帮更多外贸同行降本增效。
            </p>

            <div className="grid grid-cols-1 gap-2 sm:grid-cols-3 text-[11px]">
              <div className="rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] p-2.5 flex items-start gap-2">
                <ShieldCheck className="h-4 w-4 text-[var(--accent)] shrink-0 mt-0.5" aria-hidden="true" />
                <div>
                  <div className="font-semibold text-[var(--text)]">本地配置加密 + 零遥测</div>
                  <div className="text-[var(--muted)]">应用配置使用 Windows DPAPI 或 Linux/macOS 本地密钥加密。Linux/macOS 请安全备份 state.key 和 state.json；浏览器自身的数据由浏览器管理。</div>
                </div>
              </div>
              <div className="rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] p-2.5 flex items-start gap-2">
                <Cpu className="h-4 w-4 text-[var(--accent)] shrink-0 mt-0.5" aria-hidden="true" />
                <div>
                  <div className="font-semibold text-[var(--text)]">FingerprintChromium 148 + Kill-Switch + 41 MCP</div>
                  <div className="text-[var(--muted)]">断流硬熔断防直连、无 Runtime.enable 隐身控页与 AI 护栏</div>
                </div>
              </div>
              <div className="rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] p-2.5 flex items-start gap-2">
                <Users className="h-4 w-4 text-[var(--accent)] shrink-0 mt-0.5" aria-hidden="true" />
                <div>
                  <div className="font-semibold text-[var(--text)]">1H1G 自托管 + 全量同步 + 团队协同派单</div>
                  <div className="text-[var(--muted)]">支持本机一键开服与 1H1G Linux，Cookies/历史/书签同步与 AI 发片闭环</div>
                </div>
              </div>
            </div>

            {/* Compact Keyboard Shortcuts Row */}
            <div className="flex flex-wrap items-center gap-2 rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] px-3.5 py-2 text-[11px]">
              <span className="inline-flex items-center gap-1.5 font-medium text-[var(--text-secondary)]">
                <Keyboard className="h-3.5 w-3.5 text-[var(--accent)]" aria-hidden="true" />
                快捷键速查
              </span>
              <div className="flex flex-wrap items-center gap-2">
                {SHORTCUTS.map((sc) => (
                  <span
                    key={sc.keys}
                    className="inline-flex items-center gap-1.5 rounded-md border border-[var(--border)] bg-[var(--bg-subtle)] px-2 py-0.5"
                  >
                    <kbd className="xiya-kbd font-mono text-[10px]">{sc.keys}</kbd>
                    <span className="text-[var(--muted)]">{sc.label}</span>
                  </span>
                ))}
              </div>
            </div>

            {/* Contact Email Card */}
            <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] px-3.5 py-2.5">
              <div className="flex items-center gap-2 min-w-0">
                <Mail className="h-4 w-4 text-[var(--accent)] shrink-0" aria-hidden="true" />
                <div className="min-w-0">
                  <div className="text-[11px] text-[var(--muted)]">意见反馈与交流联系邮箱（卢涛）</div>
                  <div className="font-mono text-sm font-semibold text-[var(--text)] select-all break-all">
                    {CONTACT_EMAIL}
                  </div>
                </div>
              </div>
              <div className="flex items-center gap-2 shrink-0">
                <button
                  type="button"
                  onClick={() => void handleCopyEmail()}
                  className="xiya-btn-secondary px-3 py-1.5 text-xs"
                >
                  {copied ? (
                    <>
                      <Check className="h-3.5 w-3.5 text-[var(--success)]" aria-hidden="true" />
                      已复制邮箱
                    </>
                  ) : (
                    <>
                      <Copy className="h-3.5 w-3.5" aria-hidden="true" />
                      复制邮箱
                    </>
                  )}
                </button>
                <a
                  href={`mailto:${CONTACT_EMAIL}?subject=${encodeURIComponent('Xiya Browser 使用建议与反馈')}`}
                  className="xiya-btn-primary px-3 py-1.5 text-xs no-underline"
                >
                  <Mail className="h-3.5 w-3.5" aria-hidden="true" />
                  发邮件提建议
                </a>
              </div>
            </div>
          </section>

          {/* 6 Step-by-Step Illustrated Guide Sections */}
          <div className="space-y-4">
            {GUIDE_STEPS.map((step) => (
              <section
                key={step.id}
                id={`guide-section-${step.id}`}
                className="rounded-xl border border-[var(--border)] bg-[var(--bg-subtle)] p-4 space-y-3"
              >
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <div className="space-y-0.5">
                    <div className="flex items-center gap-2">
                      <span
                        className="rounded px-1.5 py-0.5 font-mono text-[11px] font-semibold"
                        style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
                      >
                        STEP {step.badge}
                      </span>
                      <h3 className="text-sm font-semibold text-[var(--text)]">{step.title}</h3>
                    </div>
                    <p className="text-[var(--muted)]">{step.subtitle}</p>
                  </div>
                </div>

                <div className="grid grid-cols-1 gap-4 lg:grid-cols-12 items-start">
                  <div className="lg:col-span-7">
                    <button
                      type="button"
                      onClick={() => setZoomImage({ src: step.image, alt: step.imageAlt })}
                      className="group relative block w-full overflow-hidden rounded-lg border border-[var(--border)] bg-[var(--bg-window)] text-left cursor-pointer"
                      title="点击放大查看高清截图"
                    >
                      <img
                        src={step.image}
                        alt={step.imageAlt}
                        className="block w-full h-auto object-cover"
                        loading="lazy"
                      />
                      <span className="absolute right-2 bottom-2 inline-flex items-center gap-1 rounded-md bg-black/70 px-2 py-1 text-[11px] text-white opacity-90 group-hover:opacity-100">
                        <Maximize2 className="h-3 w-3" aria-hidden="true" />
                        点击查看大图
                      </span>
                    </button>
                  </div>

                  <div className="lg:col-span-5 space-y-2.5">
                    <ul className="space-y-2 leading-relaxed text-[var(--text)] list-disc ps-4">
                      {step.points.map((point, idx) => (
                        <li key={idx}>{point}</li>
                      ))}
                    </ul>
                    <div
                      className="rounded-lg border px-3 py-2 text-[11px] leading-relaxed"
                      style={{
                        borderColor: 'var(--border)',
                        background: 'var(--bg-surface)',
                        color: 'var(--muted)'
                      }}
                    >
                      <strong className="text-[var(--accent)]">实战提示：</strong>
                      {step.tip}
                    </div>
                  </div>
                </div>
              </section>
            ))}
          </div>
        </div>

        {/* Footer */}
        <div className="flex flex-wrap items-center justify-between gap-2 border-t border-[var(--border)] bg-[var(--bg-elevated)] px-5 py-3 shrink-0 text-[var(--muted)]">
          <span>
            Xiya Browser v0.3.5 · 卢涛团队开源外贸指纹浏览器 · 建议反馈：
            <span className="font-mono text-[var(--text)]">{CONTACT_EMAIL}</span>
          </span>
          <button
            type="button"
            onClick={onClose}
            className="xiya-btn-primary px-4 py-1.5 text-xs"
          >
            我知道了
          </button>
        </div>
      </div>

      {/* Lightbox Image Zoom */}
      {zoomImage && (
        <div
          className="fixed inset-0 z-[60] flex items-center justify-center bg-black/85 p-4"
          role="dialog"
          aria-modal="true"
          aria-label="查看大图"
          onClick={() => setZoomImage(null)}
        >
          <div className="relative max-h-[92vh] max-w-[94vw]" onClick={(e) => e.stopPropagation()}>
            <button
              type="button"
              onClick={() => setZoomImage(null)}
              aria-label="关闭大图预览"
              className="absolute -top-3 -right-3 flex h-8 w-8 items-center justify-center rounded-full bg-black/80 text-white border border-white/20 cursor-pointer"
            >
              <X className="h-4 w-4" />
            </button>
            <img
              src={zoomImage.src}
              alt={zoomImage.alt}
              className="max-h-[88vh] max-w-[92vw] rounded-lg border border-white/15 shadow-2xl"
            />
            <p className="mt-2 text-center text-xs text-white/80">{zoomImage.alt}</p>
          </div>
        </div>
      )}
    </div>
  );
}
