import { useEffect, useMemo, useRef, useState } from 'react';
import type { CSSProperties } from 'react';
import type { ProxyView } from '../../types';
import {
  type K30VpnNode,
  type K30GlobalDefaultProxy,
  getK30ProtocolSupport,
  isInfoNode,
  formatLatencyTone
} from '../../utils/vpnParser';

const TCP_LATENCY_HINT = 'TCP 建连延迟（仅端口可达，不代表协议可用或真实出网）';
const TCP_SPEED_HINT = 'TCP 建连测速（仅端口可达，不代表协议可用或真实出网）';

type Props = {
  currentLabel: string;
  hasTransit?: boolean;
  matchedKey?: string | null;
  proxies: ProxyView[];
  vpnNodes: K30VpnNode[];
  globalDefault: K30GlobalDefaultProxy | null;
  busy?: boolean;
  compact?: boolean;
  onSelectProxy: (p: ProxyView) => void;
  onSelectVpn: (n: K30VpnNode) => void;
  onClear: () => void;
};

interface PopPos {
  left: number;
  width: number;
  maxHeight: number;
  top?: number;
  bottom?: number;
}

export function EdgeNodePicker({
  currentLabel,
  hasTransit = false,
  matchedKey = null,
  proxies,
  vpnNodes,
  globalDefault,
  busy = false,
  compact = false,
  onSelectProxy,
  onSelectVpn,
  onClear
}: Props) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [k30Only, setK30Only] = useState(true);
  const [pos, setPos] = useState<PopPos | null>(null);

  const btnRef = useRef<HTMLButtonElement>(null);
  const popRef = useRef<HTMLDivElement>(null);

  const updatePos = () => {
    const rect = btnRef.current?.getBoundingClientRect();
    if (!rect) return;
    const width = 300;
    const spaceBelow = window.innerHeight - rect.bottom - 12;
    const spaceAbove = rect.top - 12;
    const flipUp = spaceBelow < 240 && spaceAbove > spaceBelow;
    const maxHeight = Math.max(180, Math.min(360, flipUp ? spaceAbove : spaceBelow));
    const left = Math.max(8, Math.min(rect.left, window.innerWidth - width - 8));
    setPos(
      flipUp
        ? { left, width, maxHeight, bottom: window.innerHeight - rect.top + 6 }
        : { left, width, maxHeight, top: rect.bottom + 6 }
    );
  };

  useEffect(() => {
    if (!open) return;
    updatePos();
    const onResize = () => updatePos();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    const onDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (!btnRef.current?.contains(target) && !popRef.current?.contains(target)) {
        setOpen(false);
      }
    };
    window.addEventListener('resize', onResize);
    window.addEventListener('scroll', onResize, true);
    window.addEventListener('keydown', onKey);
    window.addEventListener('mousedown', onDown);
    return () => {
      window.removeEventListener('resize', onResize);
      window.removeEventListener('scroll', onResize, true);
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('mousedown', onDown);
    };
  }, [open]);

  const kw = query.trim().toLowerCase();

  const filteredProxies = useMemo(() => {
    return proxies.filter((p) => {
      if (!kw) return true;
      return `${p.label} ${p.proxyType} ${p.host}:${p.port}`.toLowerCase().includes(kw);
    });
  }, [proxies, kw]);

  const groupedVpn = useMemo(() => {
    const map = new Map<string, K30VpnNode[]>();
    for (const n of vpnNodes) {
      if (n.isInfo || isInfoNode(n.name)) continue;
      if (k30Only && !getK30ProtocolSupport(n.protocol).usable) continue;
      if (kw) {
        const hay = `${n.name} ${n.protocol} ${n.server ?? ''} ${n.subscriptionName ?? ''}`.toLowerCase();
        if (!hay.includes(kw)) continue;
      }
      const groupName = n.subscriptionName?.trim() || '未分组';
      const list = map.get(groupName) ?? [];
      list.push(n);
      map.set(groupName, list);
    }
    return Array.from(map.entries());
  }, [vpnNodes, k30Only, kw]);

  const globalTarget = useMemo(() => {
    if (!globalDefault) return null;
    if (globalDefault.source === 'proxy') {
      const p = proxies.find((x) => x.id === globalDefault.id);
      return p ? { kind: 'proxy' as const, item: p } : null;
    }
    const v = vpnNodes.find((x) => x.id === globalDefault.id);
    return v ? { kind: 'vpn' as const, item: v } : null;
  }, [globalDefault, proxies, vpnNodes]);

  const pickProxy = (p: ProxyView) => {
    setOpen(false);
    onSelectProxy(p);
  };

  const pickVpn = (n: K30VpnNode) => {
    if (!getK30ProtocolSupport(n.protocol).usable) return;
    setOpen(false);
    onSelectVpn(n);
  };

  const triggerStyle: CSSProperties = {
    display: 'inline-flex',
    alignItems: 'center',
    gap: 6,
    maxWidth: compact ? 200 : 260,
    minWidth: compact ? 130 : 160,
    padding: compact ? '4px 8px' : '6px 10px',
    borderRadius: 8,
    fontSize: 11,
    border: `1px solid ${currentLabel ? 'var(--accent)' : 'var(--border)'}`,
    background: currentLabel ? 'rgba(79,140,255,0.1)' : 'var(--bg-subtle)',
    color: currentLabel ? 'var(--text)' : 'var(--warning)',
    cursor: busy ? 'wait' : 'pointer',
    whiteSpace: 'nowrap'
  };

  return (
    <>
      <button
        ref={btnRef}
        type="button"
        disabled={busy}
        style={triggerStyle}
        title={currentLabel ? `当前代理：${currentLabel}（点击切换）` : '点击选择代理或 VPN 节点'}
        onClick={() => setOpen((v) => !v)}
      >
        {hasTransit && (
          <span
            style={{
              width: 6,
              height: 6,
              borderRadius: 999,
              background: 'var(--accent)',
              flexShrink: 0
            }}
            title="链式代理"
          />
        )}
        <span style={{ flex: 1, overflow: 'hidden', textOverflow: 'ellipsis', textAlign: 'left' }}>
          {busy ? '绑定中…' : currentLabel || '未绑定 · 选节点'}
        </span>
        <span
          style={{
            fontSize: 9,
            color: 'var(--muted)',
            transform: open ? 'rotate(180deg)' : 'none',
            transition: 'transform 140ms ease',
            flexShrink: 0
          }}
        >
          ▼
        </span>
      </button>

      {open && pos && (
        <div
          ref={popRef}
          style={{
            position: 'fixed',
            zIndex: 2000,
            left: pos.left,
            top: pos.top,
            bottom: pos.bottom,
            width: pos.width,
            maxHeight: pos.maxHeight,
            display: 'flex',
            flexDirection: 'column',
            background: 'var(--bg-elevated)',
            color: 'var(--text)',
            border: '1px solid var(--border)',
            borderRadius: 10,
            boxShadow: '0 14px 36px rgba(0,0,0,0.45)',
            overflow: 'hidden'
          }}
        >
          <div
            style={{
              padding: 8,
              borderBottom: '1px solid var(--border)',
              background: 'var(--bg-subtle)',
              display: 'flex',
              flexDirection: 'column',
              gap: 6
            }}
          >
            <input
              autoFocus
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="搜索节点 / 订阅 / IP…"
              style={{
                width: '100%',
                boxSizing: 'border-box',
                padding: '5px 8px',
                fontSize: 12,
                color: 'var(--text)',
                background: 'var(--bg-elevated)',
                border: '1px solid var(--border)',
                borderRadius: 6,
                outline: 'none'
              }}
            />
            <label
              style={{
                display: 'inline-flex',
                alignItems: 'center',
                gap: 6,
                fontSize: 11,
                color: 'var(--muted)',
                cursor: 'pointer',
                userSelect: 'none'
              }}
            >
              <input
                type="checkbox"
                checked={k30Only}
                onChange={(e) => setK30Only(e.target.checked)}
              />
          仅看 K30 可用协议（SOCKS5 / Shadowsocks / VLESS / Hysteria2 / HTTP；anytls / trojan 已停用）
            </label>
            <div style={{ fontSize: 10, color: 'var(--muted)', lineHeight: 1.4 }}>
              {TCP_SPEED_HINT}；延迟为 TCP 建连延迟
            </div>
          </div>

          <div style={{ flex: 1, overflowY: 'auto', padding: 4 }}>
            {globalTarget && (
              <>
                <div style={sectionLabelStyle}>全局默认</div>
                <button
                  type="button"
                  style={rowStyle(false, true, false)}
                  onClick={() => {
                    if (globalTarget.kind === 'proxy') pickProxy(globalTarget.item);
                    else pickVpn(globalTarget.item);
                  }}
                >
                  <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                    ★ {globalDefault?.label}
                  </span>
                  <span style={{ fontSize: 10, color: 'var(--accent)', flexShrink: 0 }}>一键应用</span>
                </button>
              </>
            )}

            {filteredProxies.length > 0 && (
              <>
                <div style={sectionLabelStyle}>Xiya 代理池（{filteredProxies.length}）</div>
                {filteredProxies.map((p) => {
                  const active = matchedKey === `proxy:${p.id}`;
                  return (
                    <button
                      key={`px-${p.id}`}
                      type="button"
                      style={rowStyle(active, false, false)}
                      onClick={() => pickProxy(p)}
                    >
                      <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                        {p.label}
                      </span>
                      <span style={{ fontSize: 10, color: 'var(--muted)', flexShrink: 0 }}>
                        {p.proxyType.toUpperCase()}
                        {active ? ' ✓' : ''}
                      </span>
                    </button>
                  );
                })}
              </>
            )}

            {groupedVpn.map(([groupName, list]) => (
              <div key={`grp-${groupName}`}>
                <div style={sectionLabelStyle}>
                  {groupName}（{list.length}）
                </div>
                {list.map((n) => {
                  const support = getK30ProtocolSupport(n.protocol);
                  const usable = support.usable;
                  const blocked = support.warning?.level === 'unsupported';
                  const experimental = support.warning?.level === 'experimental';
                  const active = matchedKey === `vpn:${n.id}`;
                  const lat = formatLatencyTone(n);
                  return (
                    <button
                      key={`vn-${n.id}`}
                      type="button"
                      disabled={!usable}
                      title={
                        support.warning?.message ||
                        support.reason ||
                        `${n.name} · ${TCP_LATENCY_HINT}`
                      }
                      style={rowStyle(active, false, !usable)}
                      onClick={() => pickVpn(n)}
                    >
                      <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                        {n.name}
                      </span>
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5, flexShrink: 0 }}>
                        <span
                          title={TCP_LATENCY_HINT}
                          style={{ fontSize: 10, color: lat.colorVar, fontFamily: 'monospace' }}
                        >
                          {lat.ok ? `TCP ${lat.text}` : lat.text}
                        </span>
                        {!support.supported ? (
                          <span style={{ fontSize: 10, color: 'var(--warning)' }}>不支持</span>
                        ) : blocked ? (
                          <span style={{ fontSize: 10, color: 'var(--danger)' }}>已停用</span>
                        ) : (
                          <>
                            {experimental && (
                              <span style={{ fontSize: 10, color: 'var(--warning)' }}>实验性</span>
                            )}
                            {active && (
                              <span style={{ fontSize: 10, color: 'var(--accent)' }}>✓</span>
                            )}
                          </>
                        )}
                      </span>
                    </button>
                  );
                })}
              </div>
            ))}

            {filteredProxies.length === 0 && groupedVpn.length === 0 && !globalTarget && (
              <div style={{ padding: '16px 10px', fontSize: 12, color: 'var(--muted)', textAlign: 'center' }}>
                没有匹配的 K30 可用节点
              </div>
            )}
          </div>

          {currentLabel && (
            <div
              style={{
                padding: 8,
                borderTop: '1px solid var(--border)',
                background: 'var(--bg-subtle)'
              }}
            >
              <button
                type="button"
                onClick={() => {
                  setOpen(false);
                  onClear();
                }}
                style={{
                  width: '100%',
                  padding: '6px 10px',
                  fontSize: 11,
                  borderRadius: 6,
                  cursor: 'pointer',
                  color: 'var(--danger)',
                  background: 'transparent',
                  border: '1px solid var(--danger)'
                }}
              >
                停止代理（恢复直连）
              </button>
            </div>
          )}
        </div>
      )}
    </>
  );
}

const sectionLabelStyle: CSSProperties = {
  padding: '6px 10px 3px',
  fontSize: 10,
  fontWeight: 600,
  color: 'var(--muted)',
  letterSpacing: 0.3
};

function rowStyle(active: boolean, accent: boolean, disabled: boolean): CSSProperties {
  return {
    display: 'flex',
    width: '100%',
    gap: 8,
    alignItems: 'center',
    justifyContent: 'space-between',
    padding: '6px 10px',
    background: active ? 'var(--bg-subtle)' : 'transparent',
    border: 0,
    borderRadius: 6,
    textAlign: 'left',
    cursor: disabled ? 'not-allowed' : 'pointer',
    color: disabled ? 'var(--muted)' : accent ? 'var(--accent)' : 'var(--text)',
    fontSize: 12,
    opacity: disabled ? 0.55 : 1
  };
}
