import { useEffect, useState } from 'react';
import pkg from '../../package.json';
import { CONTACT_EMAIL, GUIDE_STEPS, SHORTCUTS } from './helpGuideData';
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
  mcpToolCount?: number;
}

const APP_VERSION = typeof pkg.version === 'string' && pkg.version.trim() ? pkg.version.trim() : '0.0.0';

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

export function HelpGuideModal({ onClose, mcpToolCount }: Props) {
  const [copied, setCopied] = useState(false);
  const [activeStepId, setActiveStepId] = useState<string>('about');
  const [zoomImage, setZoomImage] = useState<{ src: string; alt: string } | null>(null);
  const mcpCount = typeof mcpToolCount === 'number' && Number.isFinite(mcpToolCount) && mcpToolCount > 0
    ? Math.floor(mcpToolCount)
    : 0;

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
                希雅指纹浏览器（Xiya Browser v{APP_VERSION}）· 使用说明与实战指南
              </h2>
              <p className="text-[var(--muted)]">
                卢涛团队自主研发 · 专为外贸多账号防关联、云手机群控、团队协同派单与{mcpCount > 0 ? ` ${mcpCount} 工具` : ''} MCP AI 自动化打造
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
                v{APP_VERSION} · 开源免费 · 外贸实战工具
              </span>
            </div>

            <p className="leading-relaxed text-[var(--text)]">
              你好，我是<strong>卢涛</strong>。这款 <strong>Xiya Browser（希雅指纹浏览器）</strong> 是由<strong>我们团队</strong>自主研发并开源维护的外贸工作台。我们做这款软件的初衷非常纯粹——<strong>主要为了做外贸</strong>：在日常外贸获客、LinkedIn / WhatsApp / Facebook / TikTok 海外社媒矩阵运营、跨境独立站及多平台账号管理中，市面商用指纹浏览器往往按窗口高价收费，商业云手机按月租赁，且账号 Cookie 存放在第三方云端存在隐私风险。因此我们团队打磨了这套<strong>PC 指纹浏览器 + VMOS Edge K30 物理云手机 + 双跳透明代理 + {mcpCount > 0 ? `${mcpCount} 工具 ` : ''}AI 自动化闭环 + 自托管 E2EE 团队协作</strong>的一体化工作台，坚持<strong>本地配置加密与零遥测、Proxy Kill-Switch 断流硬熔断、1H1G 低成本私有部署与人工接管可控</strong>，希望帮更多外贸同行<strong>省钱、守住数据安全、把 PC 与手机账号管在一起，并让 AI 真正可落地</strong>。
            </p>

            <div className="grid grid-cols-1 gap-2 sm:grid-cols-3 text-[11px]">
              <div className="rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] p-2.5 flex items-start gap-2">
                <ShieldCheck className="h-4 w-4 text-[var(--accent)] shrink-0 mt-0.5" aria-hidden="true" />
                <div>
                  <div className="font-semibold text-[var(--text)]">数据私有 · 本地加密 · 零遥测</div>
                  <div className="text-[var(--muted)]">配置使用 Windows DPAPI 或 Linux/macOS 本地密钥加密；团队快照只同步 Cookie/站点存储白名单，Login Data 与 Web Data 始终留在本机。</div>
                </div>
              </div>
              <div className="rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] p-2.5 flex items-start gap-2">
                <Cpu className="h-4 w-4 text-[var(--accent)] shrink-0 mt-0.5" aria-hidden="true" />
                <div>
                  <div className="font-semibold text-[var(--text)]">PC + K30 物理云手机 + 双跳代理</div>
                  <div className="text-[var(--muted)]">FingerprintChromium 148 + 代理硬熔断；K30 H.264 投屏群控、一机一双跳纯净 IP 与真实出网拨测。</div>
                </div>
              </div>
              <div className="rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] p-2.5 flex items-start gap-2">
                <Users className="h-4 w-4 text-[var(--accent)] shrink-0 mt-0.5" aria-hidden="true" />
                <div>
                  <div className="font-semibold text-[var(--text)]">{mcpCount > 0 ? `${mcpCount} 工具 ` : ''}MCP AI 闭环 + 1H1G 私有团队</div>
                  <div className="text-[var(--muted)]">浏览器 / 团队 / 云手机工具统一接入{mcpCount > 0 ? `（当前 ${mcpCount} 项）` : ''}，遇验证码/风控硬拦截转人工接管；自托管 Team Server 独占锁防撞号与 29 类审计。</div>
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

          {/* 7 Step-by-Step Illustrated Guide Sections */}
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
            Xiya Browser v{APP_VERSION} · 卢涛团队开源外贸指纹浏览器 · 建议反馈：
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
