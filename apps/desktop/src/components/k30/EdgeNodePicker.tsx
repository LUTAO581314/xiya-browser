import { useEffect, useMemo, useRef, useState } from 'react';
import type { CSSProperties, ReactNode } from 'react';
import type { ProxyView } from '../../types';
import {
  type K30VpnNode,
  type K30GlobalDefaultProxy,
  isK30SupportedProtocol,
  formatLatencyTone,
} from '../../utils/vpnParser';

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

const nodeName = (n: K30VpnNode): string =>
  (n as any).name ?? (n as any).tag ?? (n as any).server ?? '未命名节点';

const proxyName = (p: ProxyView): string => (p as any).name ?? '未命名代理';

const isInfoNode = (n: K30VpnNode): boolean =>
  (n as any).type === 'info' || (n as any).isInfo === true;

const latencyOf = (n: K30VpnNode): string =>
  String(
    formatLatencyTone(
      (n as any).latencyMs ?? (n as any).latency ?? (n as any).ping ?? (null as any),
    ) ?? '',
  );

function PickerRow({
  primary,
  secondary,
  accent,
  disabled,
  active,
  onClick,
}: {
  primary: string;
  secondary?: ReactNode;
  accent?: boolean;
  disabled?: boolean;
  active?: boolean;
  onClick?: () => void;
}) {
  return (
    <button
      type="button"
      disabled={disabled}
      onClick={onClick}
      style={{
        display: 'flex',
        width: '100%',
        gap: 8,
        alignItems: 'center',
        justifyContent: 'space-between',
        padding: '7px 10px',
        background: active ? 'var(--bg-subtle)' : 'transparent',
        border: 0,
        borderRadius: 6,
        textAlign: 'left',
        cursor: disabled ? 'not-allowed' : 'pointer',
        color: disabled ? 'var(--muted)' : accent ? 'var(--accent)' : 'var(--text)',
        fontSize: 12,
        opacity: disabled ? 0.55 : 1,
        transition: 'background 120ms ease',
      }}
      onMouseEnter={(e) => {
        if (!disabled) e.currentTarget.style.background = 'var(--bg-subtle)';
      }}
      onMouseLeave={(e) => {
        if (!active) e.currentTarget.style.background = 'transparent';
      }}
    >
      <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
        {primary}
      </span>
      {secondary ? (
        <span style={{ display: 'inline-flex', gap: 6, alignItems: 'center', flexShrink: 0 }}>
          {secondary}
        </span>
      ) : null}
    </button>
  );
}

function SectionLabel({ children }: { children: ReactNode }) {
  return (
    <div
      style={{
        padding: '8px 10px 4px',
        fontSize: 10,
        fontWeight: 700,
        letterSpacing: 0.6,
        textTransform: 'uppercase',
        color: 'var(--muted)',
      }}
    >
      {children}
    </div>
  );
}

export function EdgeNodePicker({
  currentLabel,
  hasTransit,
  matchedKey,
  proxies,
  vpnNodes,
  globalDefault,
  busy,
  compact,
  onSelectProxy,
  onSelectVpn,
  onClear,
}: Props) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [k30Only, setK30Only] = useState(true);
  const [pos, setPos] = useState<{
    left: number;
    width: number;
    maxHeight: number;
    top?: number;
    bottom?: number;
  } | null>(null);
  const btnRef = useRef<HTMLButtonElement>(null);
  const popRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    const r = btnRef.current?.getBoundingClientRect();
    if (!r) return;
    const margin = 8;
    const gap = 6;
    const width = Math.max(r.width, 320);
    const below = window.innerHeight - r.bottom - gap - margin;
    const above = r.top - gap - margin;
    const flip = below < 260 && above > below;
    const maxHeight = Math.min(440, Math.max(180, flip ? above : below));
    const left = Math.min(Math.max(margin, r.left), window.innerWidth - width - margin);
    setPos({
      left,
      width,
      maxHeight,
      ...(flip ? { bottom: window.innerHeight - r.top + gap } : { top: r.bottom + gap }),
    });
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      const t = e.target as Node;
      if (popRef.current?.contains(t) || btnRef.current?.contains(t)) return;
      setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [open]);

  const q = query.trim().toLowerCase();

  const filteredProxies = useMemo(
    () => proxies.filter((p) => !q || proxyName(p).toLowerCase().includes(q)),
    [proxies, q],
  );

  const groups = useMemo(() => {
    const map = new Map<string, K30VpnNode[]>();
    for (const n of vpnNodes) {
      if (isInfoNode(n)) continue;
      if (q && !nodeName(n).toLowerCase().includes(q)) continue;
      const supported = isK30SupportedProtocol(n.protocol);
      if (k30Only && !supported) continue;
      const key = (n as any).subscriptionName || '未分组';
      const list = map.get(key);
      if (list) list.push(n);
      else map.set(key, [n]);
    }
    return Array.from(map.entries());
  }, [vpnNodes, q, k30Only]);

  const pickProxy = (p: ProxyView) => {
    onSelectProxy(p);
    setOpen(false);
  };
  const pickVpn = (n: K30VpnNode) => {
    onSelectVpn(n);
    setOpen(false);
  };
  const clear = () => {
    onClear();
    setOpen(false);
  };

  const pillStyle: CSSProperties = {
    display: 'inline-flex',
    alignItems: 'center',
    gap: 6,
    maxWidth: '100%',
    padding: compact ? '2px 8px' : '4px 10px',
    fontSize: compact ? 11 : 12,
    lineHeight: 1.4,
    borderRadius: 999,
    border: '1px solid var(--border)',
    background: 'var(--bg-elevated)',
    color: currentLabel ? 'var(--text)' : 'var(--muted)',
    cursor: 'pointer',
    whiteSpace: 'nowrap',
  };

  const rowActive = (key: string) => !!matchedKey && matchedKey === key;

  return (
    <>
      <style>{'@keyframes edgeNodeSpin{to{transform:rotate(360deg)}}'}</style>
      <button
        ref={btnRef}
        type="button"
        onClick={() => setOpen((o) => !o)}
        style={pillStyle}
        title={currentLabel || '选择出口节点'}
      >
        {hasTransit ? (
          <span
            style={{
              width: 6,
              height: 6,
              borderRadius: 999,
              background: 'var(--success)',
              boxShadow: '0 0 0 2px rgba(0,0,0,0.15)',
              flexShrink: 0,
            }}
          />
        ) : null}
        <span style={{ overflow: 'hidden', textOverflow: 'ellipsis' }}>
          {currentLabel || '未绑定 · 选节点'}
        </span>
        {busy ? (
          <span
            style={{
              width: 10,
              height: 10,
              borderRadius: 999,
              border: '2px solid var(--border)',
              borderTopColor: 'var(--accent)',
              animation: 'edgeNodeSpin 0.8s linear infinite',
              flexShrink: 0,
            }}
          />
        ) : null}
        <span
          style={{
            fontSize: 9,
            color: 'var(--muted)',
            transform: open ? 'rotate(180deg)' : 'none',
            transition: 'transform 140ms ease',
          }}
        >
          ▼
        </span>
      </button>

      {open && pos ? (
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
            boxShadow: '0 12px 32px rgba(0,0,0,0.35)',
            overflow: 'hidden',
          }}
        >
          <div
            style={{
              padding: 8,
              borderBottom: '1px solid var(--border)',
              background: 'var(--bg-subtle)',
              display: 'flex',
              flexDirection: 'column',
              gap: 6,
            }}
          >
            <input
              autoFocus
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="搜索代理 / 节点…"
              style={{
                width: '100%',
                boxSizing: 'border-box',
                padding: '6px 8px',
                fontSize: 12,
                color: 'var(--text)',
                background: 'var(--bg-elevated)',
                border: '1px solid var(--border)',
                borderRadius: 6,
                outline: 'none',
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
                userSelect: 'none',
              }}
            >
              <input
                type="checkbox"
                checked={k30Only}
                onChange={(e) => setK30Only(e.target.checked)}
              />
              仅看 K30 兼容
            </label>
          </div>

          <div style={{ flex: 1, overflowY: 'auto', padding: 4 }}>
            {globalDefault ? (
              <>
                <SectionLabel>全局默认</SectionLabel>
                <PickerRow
                  primary={(globalDefault as any).label ?? (globalDefault as any).name ?? '默认出口'}
                  accent
                  onClick={() => {
                    setOpen(false);
                    onClear();
                  }}
                />
              </>
            ) : null}

            {filteredProxies.length ? (
              <>
                <SectionLabel>Xiya 代理池</SectionLabel>
                {filteredProxies.map((p, i) => (
                  <PickerRow
                    key={`px-${(p as any).id ?? proxyName(p)}-${i}`}
                    primary={proxyName(p)}
                    active={rowActive(proxyName(p))}
                    onClick={() => pickProxy(p)}
                  />
                ))}
              </>
            ) : null}

            {groups.map(([groupName, nodes]) => (
              <div key={`grp-${groupName}`}>
                <SectionLabel>{groupName}</SectionLabel>
                {nodes.map((n, i) => {
                  const supported = isK30SupportedProtocol(n.protocol);
                  const lat = latencyOf(n);
                  return (
                    <PickerRow
                      key={`vn-${nodeName(n)}-${i}`}
                      primary={nodeName(n)}
                      active={rowActive(nodeName(n))}
                      disabled={!supported}
                      onClick={() => pickVpn(n)}
                      secondary={
                        <>
                          {lat && !/^(undefined|null|)$/i.test(lat) ? (
                            <span style={{ fontSize: 10, color: 'var(--muted)' }}>{lat}</span>
                          ) : null}
                          {!supported ? (
                            <span
                              style={{
                                fontSize: 10,
                                color: 'var(--muted)',
                                padding: '0 6px',
                                borderRadius: 999,
                                border: '1px solid var(--border)',
                              }}
                            >
                              K30 不支持
                            </span>
                          ) : null}
                        </>
                      }
                    />
                  );
                })}
              </div>
            ))}

            {!filteredProxies.length && !groups.length && !globalDefault ? (
              <div style={{ padding: '16px 10px', fontSize: 12, color: 'var(--muted)' }}>
                没有匹配的节点
              </div>
            ) : null}
          </div>

          {currentLabel ? (
            <div
              style={{
                padding: 8,
                borderTop: '1px solid var(--border)',
                background: 'var(--bg-subtle)',
              }}
            >
              <button
                type="button"
                onClick={clear}
                style={{
                  width: '100%',
                  padding: '6px 10px',
                  fontSize: 12,
                  borderRadius: 6,
                  cursor: 'pointer',
                  color: 'var(--danger)',
                  background: 'transparent',
                  border: '1px solid var(--danger)',
                }}
              >
                停止代理（恢复直连）
              </button>
            </div>
          ) : null}
        </div>
      ) : null}
    </>
  );
}
