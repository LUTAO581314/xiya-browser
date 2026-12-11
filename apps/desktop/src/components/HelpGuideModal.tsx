import { useState } from 'react';
import {
  BookOpen,
  Check,
  Copy,
  Globe2,
  Mail,
  Maximize2,
  ShieldCheck,
  Sparkles,
  Users,
  X
} from 'lucide-react';

interface Props {
  onClose: () => void;
}

interface GuideStep {
  id: string;
  badge: string;
  title: string;
  subtitle: string;
  image: string;
  imageAlt: string;
  points: string[];
  tip: string;
}

const CONTACT_EMAIL = 'lutao581314@gmail.com';

const GUIDE_STEPS: GuideStep[] = [
  {
    id: 'profiles',
    badge: '01',
    title: '环境配置与外贸多账号防关联隔离',
    subtitle: '每个外贸平台账号拥有独立指纹种子、独立数据目录与独立 WebRTC 防泄露保护',
    image: '/guide/guide-profiles.png',
    imageAlt: 'Xiya Browser 环境配置主界面真实截图',
    points: [
      '点击右上角「新建环境」，按业务线建立分组（如 LinkedIn 领英获客、WhatsApp 客户开发、Facebook 社媒询盘、跨境独立站）。',
      '系统自动为每个环境分配唯一的 --fingerprint 随机种子与独立磁盘目录，账号密码、Cookie 和 2FA 密钥均经本机 Windows DPAPI 加密保存。',
      '支持「人工模式（manual，不开调试端口）」与「自动化模式（agent，供脚本/Cookie Bot 接管）」按需切换，保留原有浏览器登录态。'
    ],
    tip: '外贸实操建议：同一平台多个主力号务必「一环境一独立种子 + 一独享代理」，切勿混用浏览器目录。'
  },
  {
    id: 'proxies',
    badge: '02',
    title: '海外代理批量导入与出口 IP / 时区自动对齐',
    subtitle: '内置 Rust 本地代理桥，支持带账密的 HTTP / SOCKS5 住宅与专线代理一键测活',
    image: '/guide/guide-proxies.png',
    imageAlt: 'Xiya Browser 网络代理与出口 IP 测活真实截图',
    points: [
      '进入左侧「网络代理」，支持单条新增或批量粘贴导入多条海外代理节点，启动前点击「一键全部测活」核验出口 IP、国家代码与延迟。',
      '在环境配置中勾选「按代理 IP 自动同步时区/语言」，启动浏览器时自动匹配目标市场（美/欧/英/日等）时区与 Accept-Language，降低海外平台风控。',
      '可在「设置 → 启动」中开启「无有效代理时禁止启动环境」，防止误用本机直连 IP 登录海外高价值外贸账号。'
    ],
    tip: '外贸实操建议：开发欧美客户优先选用目标国静态住宅 ISP 代理，避免频繁切换出口国家。'
  },
  {
    id: 'hygiene',
    badge: '03',
    title: '环境清洗与防关联自检（无损保留登录态）',
    subtitle: '定期排查重复指纹种子、残留锁与冗余缓存，既防关联又释放磁盘空间',
    image: '/guide/guide-hygiene.png',
    imageAlt: 'Xiya Browser 环境清洗与自检工作台真实截图',
    points: [
      '在「环境配置」或「团队管理」中点击「环境清洗与自检」，系统立即完成内核、DPAPI 加密、种子防关联冲突、失效引用、残留锁与缓存体积六项体检。',
      '勾选清洗项后点击「一键执行环境清洗」，自动跳过运行中窗口，彻底清理浏览器缓存、崩溃转储与异常退出残留的 SingletonLock。',
      '清洗过程严格保留 Cookies、Local Storage、IndexedDB 与账号登录状态；如检测到重复指纹种子，可勾选「自动修复重复指纹种子」一键去重。'
    ],
    tip: '外贸实操建议：每周或大批量克隆环境后跑一次自检，确保没有重复种子或失效代理。'
  },
  {
    id: 'team',
    badge: '04',
    title: '本机一键运行 Team 服务与外贸团队加密协作',
    subtitle: '无需命令行与云服务器，主机一键开服，局域网 / Tailscale 零知识端到端加密同步',
    image: '/guide/guide-team.png',
    imageAlt: 'Xiya Browser 本机一键运行 Team 服务与团队管理真实截图',
    points: [
      '进入「团队管理 → 连接与同步」，点击「在本机运行 Team 服务」即可在当前电脑一键拉起内置 Team Server（默认端口 18900），并自动生成局域网 / Tailscale 共享地址。',
      '首次连接点击「初始化并登录」创建 Owner 管理员账号，再生成 Team Vault Key（密钥仅团队内保管，服务端不存任何明文 Cookie 或密码）。',
      '在「成员与权限」「团队资源」「环境独占锁」中按外贸分组授权业务员；启动团队环境自动加独占锁，避免两位同事同时打开同一外贸号触发风控。'
    ],
    tip: '外贸团队建议：主控电脑开启本机 Team 服务并配合 Tailscale 组网，居家办公或出差同事也能安全同步环境。'
  },
  {
    id: 'remote',
    badge: '05',
    title: 'Local API / Cookie Bot 与手机远程接管验证码',
    subtitle: '有头预热养号、登录态只读巡检，出差遇人机验证直接用手机浏览器远程滑块接管',
    image: '/guide/guide-remote.png',
    imageAlt: 'Xiya Browser API 与远程监工台真实截图',
    points: [
      '「环境配置 → Cookie Bot」支持有头浏览预热与只读登录态巡检，识别到登录失效、安全检查点或账号限制时自动暂停并保留窗口待人工处理。',
      '「API → 远程监工」开启后，配合「经 Team Server 反向中继」无需公网端口映射，直接用手机浏览器打开 /relay/<hostId>/remote 即可实时投屏、滑动验证码并输入文字。',
      '配置飞书、企业微信、Telegram 或 Bark Webhook 后，外贸账号遇到风控或验证码会第一时间把直达接管链接推送到手机。'
    ],
    tip: '安全提示：请定期重置远程监工访问口令，非必要时保持「允许远程复制凭据」关闭。'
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
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 p-3 sm:p-5"
      role="dialog"
      aria-modal="true"
      aria-labelledby="help-guide-title"
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div className="xiya-card flex max-h-[90vh] w-full max-w-5xl flex-col overflow-hidden text-xs text-[var(--text)]">
        {/* Header */}
        <div className="flex items-center justify-between gap-3 border-b border-[var(--border)] px-5 py-3.5 shrink-0">
          <div className="flex items-center gap-2.5 min-w-0">
            <div
              className="flex h-8 w-8 items-center justify-center rounded-lg shrink-0"
              style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
            >
              <BookOpen className="h-4 w-4" aria-hidden="true" />
            </div>
            <div className="min-w-0">
              <h2 id="help-guide-title" className="text-sm font-semibold">
                希雅指纹浏览器（Xiya Browser）· 使用说明与实战指南
              </h2>
              <p className="text-[var(--muted)]">
                卢涛团队自主研发 · 专为外贸多账号防关联与团队协同打造（附真实界面截图）
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭使用说明"
            className="xiya-btn border border-[var(--border)] bg-[var(--bg-subtle)] p-1.5 text-[var(--muted)] cursor-pointer"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Quick Section Nav */}
        <div className="flex items-center gap-1.5 overflow-x-auto whitespace-nowrap border-b border-[var(--border)] px-5 py-2 shrink-0">
          <button
            type="button"
            onClick={() => scrollToSection('about')}
            className="rounded-full px-3 py-1 text-xs font-medium cursor-pointer transition shrink-0"
            style={{
              background: activeStepId === 'about' ? 'var(--accent-soft)' : 'transparent',
              color: activeStepId === 'about' ? 'var(--accent)' : 'var(--muted)',
              border: activeStepId === 'about' ? '1px solid var(--accent)' : '1px solid var(--border)'
            }}
          >
            关于卢涛团队
          </button>
          {GUIDE_STEPS.map((step) => (
            <button
              key={step.id}
              type="button"
              onClick={() => scrollToSection(step.id)}
              className="rounded-full px-3 py-1 text-xs font-medium cursor-pointer transition shrink-0"
              style={{
                background: activeStepId === step.id ? 'var(--accent-soft)' : 'transparent',
                color: activeStepId === step.id ? 'var(--accent)' : 'var(--muted)',
                border: activeStepId === step.id ? '1px solid var(--accent)' : '1px solid var(--border)'
              }}
            >
              {step.badge} · {step.title.slice(0, 8)}
            </button>
          ))}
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
                开源免费 · 外贸实战工具
              </span>
            </div>

            <p className="leading-relaxed text-[var(--text)]">
              你好，我是<strong>卢涛</strong>。这款 <strong>Xiya Browser（希雅指纹浏览器）</strong> 是由<strong>我们团队</strong>自主研发并开源维护的多账号防关联桌面浏览器。我们做这款软件的初衷非常纯粹——<strong>主要为了做外贸</strong>：在日常外贸获客、LinkedIn / WhatsApp / Facebook / TikTok 海外社媒矩阵运营、跨境独立站及多平台账号管理中，市面商用指纹浏览器往往按窗口高价收费，且账号 Cookie 存放在第三方云端存在隐私风险。因此我们团队自己打磨了这套<strong>本机 Windows DPAPI 加密、内置纯净 FingerprintChromium 148 内核、支持本机一键运行 Team 服务与手机远程接管验证码</strong>的外贸浏览器，希望能帮更多外贸同行降本增效。
            </p>

            <div className="grid grid-cols-1 gap-2 sm:grid-cols-3 text-[11px]">
              <div className="rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] p-2.5 flex items-start gap-2">
                <ShieldCheck className="h-4 w-4 text-[var(--accent)] shrink-0 mt-0.5" aria-hidden="true" />
                <div>
                  <div className="font-semibold text-[var(--text)]">本机加密 · 零遥测</div>
                  <div className="text-[var(--muted)]">账号密码与 Cookie 仅存本机 DPAPI，不上传第三方</div>
                </div>
              </div>
              <div className="rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] p-2.5 flex items-start gap-2">
                <Users className="h-4 w-4 text-[var(--accent)] shrink-0 mt-0.5" aria-hidden="true" />
                <div>
                  <div className="font-semibold text-[var(--text)]">自托管外贸协作</div>
                  <div className="text-[var(--muted)]">一键开本机 Team 服务，端到端加密同步与独占锁防撞号</div>
                </div>
              </div>
              <div className="rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] p-2.5 flex items-start gap-2">
                <Sparkles className="h-4 w-4 text-[var(--accent)] shrink-0 mt-0.5" aria-hidden="true" />
                <div>
                  <div className="font-semibold text-[var(--text)]">持续迭代 · 欢迎建议</div>
                  <div className="text-[var(--muted)]">外贸实战中遇到的任何痛点或新需求，欢迎随时来信</div>
                </div>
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
                  className="xiya-btn inline-flex items-center gap-1.5 border border-[var(--border)] bg-[var(--bg-subtle)] px-3 py-1.5 text-xs font-medium cursor-pointer"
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
                  className="xiya-btn inline-flex items-center gap-1.5 bg-[var(--accent)] px-3 py-1.5 text-xs font-medium text-[var(--accent-fg)] no-underline"
                >
                  <Mail className="h-3.5 w-3.5" aria-hidden="true" />
                  发邮件提建议
                </a>
              </div>
            </div>
          </section>

          {/* 5 Step-by-Step Illustrated Guide Sections */}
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
        <div className="flex flex-wrap items-center justify-between gap-2 border-t border-[var(--border)] px-5 py-3 shrink-0 text-[var(--muted)]">
          <span>
            Xiya Browser · 卢涛团队开源外贸指纹浏览器 · 建议反馈：
            <span className="font-mono text-[var(--text)]">{CONTACT_EMAIL}</span>
          </span>
          <button
            type="button"
            onClick={onClose}
            className="xiya-btn bg-[var(--accent)] px-4 py-1.5 text-xs font-medium text-[var(--accent-fg)] cursor-pointer"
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
