import { formatReadableError } from '../../utils/readableError';
import React, { useCallback, useEffect, useMemo, useState } from 'react';
import {
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  Globe,
  Link2,
  Loader2,
  Network,
  Play,
  Radio,
  Server,
  ShieldCheck,
  Square,
  X,
} from 'lucide-react';
import { api } from '../../api';
import type { ProxyView } from '../../types';
import { getK30ProtocolSupport, type K30VpnNode } from '../../utils/vpnParser';
import {
  buildK30ProxyRequestFromVpnNode,
  computeK30GeoWarnings,
  conflictsFromInstance,
  conflictsFromProbe,
  defaultBypassIpsForHost,
  extractEgressConflicts,
  k30ProbeResultFromError,
  normalizeProxyProbeResult,
  unwrapEnvelope,
  type K30InstanceView,
  type K30ProxyProbeResult,
  type K30ProxyRequest,
  parseCommaLines,
  parseK30Error,
} from './edgeUtils';
import { useEscapeToClose } from '../../hooks/useEscapeToClose';

type Tab = 'xiya' | 'uri' | 'advanced';

interface EdgeProxyModalProps {
  open: boolean;
  hostId: string;
  hostBaseUrl?: string;
  instance: K30InstanceView | null;
  proxies: ProxyView[];
  vpnNodes?: K30VpnNode[];
  onClose: () => void;
  onUpdated: () => void;
  onProbeResult?: (dbId: string, result: K30ProxyProbeResult) => void;
  /** 若返回 true，则由父组件通过共享有界队列/序号守卫接管本次拨测（不再直接调用 RPC）。 */
  onProbeRequest?: (dbId: string, label: string) => boolean;
  onNotify: (msg: string, tone?: 'info' | 'success' | 'error') => void;
}

function errInfo(e: unknown): { code?: string; message: string } {
  let parsed: any = null;
  try {
    parsed = parseK30Error(e);
  } catch {
    parsed = null;
  }
  const code: string | undefined =
    typeof parsed === 'string' ? undefined : parsed?.code ?? (e as any)?.code;
  const message: string =
    (typeof parsed === 'string' ? parsed : parsed?.message) ||
    (e instanceof Error ? e.message : formatReadableError(e)) ||
    '操作失败';
  return { code, message };
}

function proxyLabel(p: any): string {
  const name = p?.label || p?.name || p?.id || '未命名节点';
  const proto = p?.proxyType || p?.protocol || p?.type || '';
  const host = p?.host || p?.server || '';
  const port = p?.port;
  const addr = host && port ? `${host}:${port}` : host;
  return [name, proto, addr].filter(Boolean).join(' · ');
}

function formatProbeCheckedAt(value: number | null | undefined): string {
  if (typeof value !== 'number' || !Number.isFinite(value) || value <= 0) return '-';
  const ms = value > 1e12 ? value : value * 1000;
  try {
    return new Date(ms).toLocaleString();
  } catch {
    return String(value);
  }
}

export default function EdgeProxyModal({
  open,
  hostId,
  hostBaseUrl = '',
  instance,
  proxies,
  vpnNodes = [],
  onClose,
  onUpdated,
  onProbeResult,
  onProbeRequest,
  onNotify,
}: EdgeProxyModalProps) {
  const dbId = instance?.dbId ?? '';
  const instName = instance?.userName || instance?.dbId || '未命名实例';

  const [tab, setTab] = useState<Tab>('xiya');
  const [current, setCurrent] = useState<unknown>(null);
  const [loadingCurrent, setLoadingCurrent] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [conflict, setConflict] = useState<{ message: string; tab: Tab } | null>(null);
  const [confirmStop, setConfirmStop] = useState(false);
  useEscapeToClose(open, busy, onClose);

  // Xiya tab
  const [exitId, setExitId] = useState('');
  const [relayRef, setRelayRef] = useState('');
  const [xiyaBypassIps, setXiyaBypassIps] = useState(() =>
    defaultBypassIpsForHost(hostBaseUrl).join(', ')
  );
  const [xiyaBypassDomains, setXiyaBypassDomains] = useState('');

  // URI tab
  const [uriText, setUriText] = useState('');
  const [uriName, setUriName] = useState('');
  const [uriBypassIps, setUriBypassIps] = useState(() =>
    defaultBypassIpsForHost(hostBaseUrl).join(', ')
  );

  // Advanced tab
  const [proxyType, setProxyType] = useState('socks5');
  const [advServer, setAdvServer] = useState('');
  const [advPort, setAdvPort] = useState('');
  const [advUsername, setAdvUsername] = useState('');
  const [advPassword, setAdvPassword] = useState('');
  const [advUuid, setAdvUuid] = useState('');
  const [advCipher, setAdvCipher] = useState('');
  const [advBypassIps, setAdvBypassIps] = useState(() =>
    defaultBypassIpsForHost(hostBaseUrl).join(', ')
  );
  const [advBypassDomains, setAdvBypassDomains] = useState('');

  const refreshCurrent = useCallback(async () => {
    if (!hostId || !dbId) return;
    setLoadingCurrent(true);
    try {
      const res = await api.k30ProxyGet(hostId, dbId);
      setCurrent(res);
    } catch (e) {
      const info = errInfo(e);
      setError(info.message);
    } finally {
      setLoadingCurrent(false);
    }
  }, [hostId, dbId]);

  useEffect(() => {
    if (!open || !dbId) return;
    setError(null);
    setConflict(null);
    setConfirmStop(false);
    setRelayRef('');
    const bypassDefault = defaultBypassIpsForHost(hostBaseUrl).join(', ');
    setXiyaBypassIps(bypassDefault);
    setUriBypassIps(bypassDefault);
    setAdvBypassIps(bypassDefault);
    void refreshCurrent();
  }, [open, dbId, hostBaseUrl, refreshCurrent]);

  const redactedSummary = useMemo(() => {
    if (!current) return '';
    try {
      return JSON.stringify(current, null, 2);
    } catch {
      return String(current);
    }
  }, [current]);

  const currentProbeInfo = useMemo(() => {
    const data = unwrapEnvelope(current);
    const hasLatestInResponse = Boolean(data && 'latestProbe' in data);
    const probe = hasLatestInResponse
      ? normalizeProxyProbeResult(data?.latestProbe)
      : instance?.latestProbe ?? null;
    const conflictMessages: string[] = [];
    const pushMessages = (list: Array<{ message?: string }> | undefined | null) => {
      for (const item of list ?? []) {
        const msg = (item?.message ?? '').trim();
        if (msg && !conflictMessages.includes(msg)) conflictMessages.push(msg);
      }
    };
    pushMessages(extractEgressConflicts(current));
    if (probe) pushMessages(conflictsFromProbe(probe));
    if (instance) pushMessages(conflictsFromInstance(instance));
    const geoWarnings = computeK30GeoWarnings(probe, instance);
    return { probe, conflictMessages, geoWarnings };
  }, [current, instance]);

  const proxyName = (id: string) => {
    const p = (proxies as any[]).find((x) => x?.id === id);
    return p ? proxyLabel(p) : '未选择';
  };

  const vpnRelayOptions = useMemo(
    () =>
      vpnNodes.filter(
        (n) =>
          !n.isInfo &&
          getK30ProtocolSupport(n.protocol).usable &&
          Boolean(n.uri || n.server || n.rawConfig)
      ),
    [vpnNodes]
  );
  const proxyRelayId = relayRef.startsWith('proxy:') ? relayRef.slice('proxy:'.length) : '';
  const vpnRelayNode = relayRef.startsWith('vpn:')
    ? vpnRelayOptions.find((n) => n.id === relayRef.slice('vpn:'.length)) ?? null
    : null;
  const relayLabel = vpnRelayNode
    ? `${vpnRelayNode.name} (${vpnRelayNode.protocol.toUpperCase()})`
    : proxyRelayId
      ? proxyName(proxyRelayId)
      : '';

  const buildUriPayload = (): K30ProxyRequest => {
    const trimmed = uriText.trim();
    const scheme = trimmed.split('://')[0]?.toLowerCase() ?? '';
    return buildK30ProxyRequestFromVpnNode(
      {
        name: uriName.trim() || scheme || 'proxy',
        protocol: scheme,
        uri: trimmed
      },
      null,
      parseCommaLines(uriBypassIps)
    );
  };

  const buildAdvancedRequest = (): K30ProxyRequest => {
    const extra: Record<string, unknown> = {};
    if (advUsername.trim()) extra.username = advUsername.trim();
    if (advPassword) extra.password = advPassword;
    if (advUuid.trim()) extra.uuid = advUuid.trim();
    if (advCipher.trim()) extra.cipher = advCipher.trim();
    return {
      proxyType,
      server: advServer.trim(),
      port: Number(advPort) || 0,
      extra: Object.keys(extra).length > 0 ? extra : undefined,
      bypassIpList: parseCommaLines(advBypassIps),
      bypassDomainList: parseCommaLines(advBypassDomains),
    };
  };

  const triggerProbe = (label: string) => {
    if (!hostId || !dbId) return;
    if (onProbeRequest?.(dbId, label)) return;
    // 绑定 invoke 已成功；拨测结果异步回报，失败只提示、不回滚绑定
    void api
      .k30ProxyProbeEgress(hostId, dbId)
      .then((raw) => {
        const result = normalizeProxyProbeResult(raw);
        if (!result) {
          onNotify(`「${label}」出网拨测返回格式无法识别`, 'error');
          return;
        }
        onProbeResult?.(dbId, result);
        if (result.egressOk) {
          onNotify(`「${label}」出网已通${result.exitIp ? ` · ${result.exitIp}` : ''}`, 'success');
        } else {
          onNotify(`「${label}」出网不通 (${result.error || 'EGRESS_FAILED'})`, 'error');
        }
        const conflicts = conflictsFromProbe(result);
        if (conflicts.length > 0) {
          onNotify(
            `一机一 IP 告警「${label}」：${conflicts[0].message}${conflicts.length > 1 ? `（共 ${conflicts.length} 项）` : ''}`,
            'error'
          );
        }
        void refreshCurrent();
      })
      .catch((err) => {
        const failure = k30ProbeResultFromError(err);
        onProbeResult?.(dbId, failure);
        onNotify(`「${label}」出网拨测失败：${parseK30Error(err).message}`, 'error');
        void refreshCurrent();
      });
  };

  const submit = async (kind: Tab) => {
    if (!hostId || !dbId || busy) return;
    if (kind === 'xiya' && !exitId) {
      setError('请先选择出口节点');
      return;
    }
    if (kind === 'uri') {
      const trimmedUri = uriText.trim();
      if (!trimmedUri) {
        setError('请粘贴代理 URI');
        return;
      }
      const scheme = trimmedUri.split('://')[0]?.toLowerCase() ?? '';
      if (scheme) {
        const support = getK30ProtocolSupport(scheme);
        if (!support.supported) {
          setError(`不支持的协议：${scheme.toUpperCase()}`);
          return;
        }
        if (!support.usable) {
          setError(support.reason || `${scheme.toUpperCase()} 在当前 K30 固件不可用`);
          return;
        }
        if (support.warning?.level === 'experimental') {
          onNotify(support.warning.message, 'info');
        }
      }
    }
    if (kind === 'advanced') {
      if (!advServer.trim() || !advPort) {
        setError('请填写服务器地址与端口');
        return;
      }
      const support = getK30ProtocolSupport(proxyType);
      if (!support.supported || !support.usable) {
        setError(support.reason || `不支持的协议类型：${proxyType.toUpperCase()}`);
        return;
      }
      if (support.warning?.level === 'experimental') {
        onNotify(support.warning.message, 'info');
      }
    }

    setBusy(true);
    setError(null);
    setConflict(null);
    try {
      if (kind === 'xiya') {
        const transitRequest = vpnRelayNode
          ? buildK30ProxyRequestFromVpnNode(vpnRelayNode, null)
          : null;
        await api.k30ProxySetFromXiya(
          hostId,
          dbId,
          exitId,
          proxyRelayId || null,
          parseCommaLines(xiyaBypassIps),
          parseCommaLines(xiyaBypassDomains),
          transitRequest,
          { skipProbe: true }
        );
      } else if (kind === 'uri') {
        await api.k30ProxySet(hostId, dbId, buildUriPayload(), null, { skipProbe: true });
      } else {
        await api.k30ProxySet(hostId, dbId, buildAdvancedRequest(), null, { skipProbe: true });
      }
      const probeLabel =
        kind === 'xiya'
          ? proxyName(exitId)
          : kind === 'uri'
            ? uriName.trim() || uriText.trim().split('://')[0] || 'URI 代理'
            : `结构化代理 (${proxyType})`;
      onNotify('代理配置已下发，正在拨测出网…', 'success');
      onUpdated();
      triggerProbe(probeLabel);
      await refreshCurrent();
    } catch (e) {
      const info = errInfo(e);
      if (info.code === 'LEGACY_PROXY_CONFLICT') {
        setConflict({ message: info.message, tab: kind });
      } else {
        setError(info.message);
        onNotify(info.message, 'error');
      }
    } finally {
      setBusy(false);
    }
  };

  const cleanLegacyAndRetry = async () => {
    if (!conflict || !hostId || !dbId || busy) return;
    const legacyTab = conflict.tab;
    setBusy(true);
    setError(null);
    try {
      if (legacyTab === 'xiya') {
        const transitRequest = vpnRelayNode
          ? buildK30ProxyRequestFromVpnNode(vpnRelayNode, null)
          : null;
        await api.k30ProxyStop(hostId, dbId, true);
        await api.k30ProxySetFromXiya(
          hostId,
          dbId,
          exitId,
          proxyRelayId || null,
          parseCommaLines(xiyaBypassIps),
          parseCommaLines(xiyaBypassDomains),
          transitRequest,
          { skipProbe: true }
        );
      } else if (legacyTab === 'uri') {
        await api.k30ProxySwitchFromLegacy(hostId, dbId, buildUriPayload(), { skipProbe: true });
      } else {
        await api.k30ProxySwitchFromLegacy(hostId, dbId, buildAdvancedRequest(), {
          skipProbe: true
        });
      }
      setConflict(null);
      const probeLabel =
        legacyTab === 'xiya'
          ? proxyName(exitId)
          : legacyTab === 'uri'
            ? uriName.trim() || uriText.trim().split('://')[0] || 'URI 代理'
            : `结构化代理 (${proxyType})`;
      onNotify('已清理旧版代理并下发新配置，正在拨测出网…', 'success');
      onUpdated();
      triggerProbe(probeLabel);
      await refreshCurrent();
    } catch (e) {
      const info = errInfo(e);
      if (info.code === 'LEGACY_PROXY_CONFLICT') {
        setConflict({ message: info.message, tab: conflict.tab });
      } else {
        setError(info.message);
        onNotify(info.message, 'error');
      }
    } finally {
      setBusy(false);
    }
  };

  const stopProxy = async () => {
    if (!hostId || !dbId || busy) return;
    setBusy(true);
    setError(null);
    try {
      await api.k30ProxyStop(hostId, dbId, false);
      setConfirmStop(false);
      setConflict(null);
      onNotify('代理已停止，回落到局域网直连', 'success');
      onUpdated();
      await refreshCurrent();
    } catch (e) {
      const info = errInfo(e);
      setError(info.message);
      onNotify(info.message, 'error');
    } finally {
      setBusy(false);
    }
  };

  const chainNodes = useMemo(() => {
    const nodes: Array<{ label: string; value: string; Icon: any }> = [];
    nodes.push({ label: '安卓实例', value: instName || dbId || '实例', Icon: Server });
    if (relayLabel) nodes.push({ label: '中转节点', value: relayLabel, Icon: Network });
    nodes.push({ label: '出口 IP', value: exitId ? proxyName(exitId) : '未选择', Icon: Globe });
    nodes.push({ label: '互联网', value: '目标站点', Icon: Radio });
    return nodes;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [instName, dbId, relayLabel, exitId, proxies]);

  if (!open) return null;

  const uriScheme = uriText.trim().split('://')[0]?.toLowerCase() ?? '';
  const uriSupport = uriText.trim().includes('://')
    ? getK30ProtocolSupport(uriScheme)
    : null;
  const uriBlocked = Boolean(uriText.trim() && uriSupport && !uriSupport.usable);
  const advSupport = getK30ProtocolSupport(proxyType);
  const advBlocked = !advSupport.usable;

  const tabBtn = (key: Tab, text: string) => {
    const active = tab === key;
    return (
      <button
        key={key}
        type="button"
        onClick={() => {
          setTab(key);
          setError(null);
          setConflict(null);
        }}
        className="px-3 py-2 text-xs font-medium rounded-md transition-colors"
        style={{
          background: active ? 'var(--bg-elevated)' : 'transparent',
          color: active ? 'var(--text)' : 'var(--text-secondary)',
          border: `1px solid ${active ? 'var(--border)' : 'transparent'}`,
        }}
      >
        {text}
      </button>
    );
  };

  const fieldLabel = (t: string) => (
    <label className="mb-1 block text-[11px] font-medium text-[var(--text-secondary)]">{t}</label>
  );

  const inputCls =
    'w-full rounded-md border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 text-xs text-[var(--text)] outline-none placeholder:text-[var(--muted)] focus:border-[var(--accent)]';

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4">
      <div
        className="xiya-modal-enter flex max-h-[90vh] w-full max-w-2xl flex-col overflow-hidden rounded-xl border border-[var(--border)] shadow-2xl"
        style={{ background: 'var(--bg-surface)' }}
      >
        {/* Header */}
        <div className="flex items-start justify-between gap-3 border-b border-[var(--border)] px-5 py-4">
          <div className="min-w-0">
            <div className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
              <ShieldCheck className="h-4 w-4" style={{ color: 'var(--accent)' }} />
              边缘代理配置
            </div>
            <div className="mt-1 truncate text-xs text-[var(--muted)]">
              {instName} · dbId: <span className="font-mono">{dbId || '—'}</span>
            </div>
            <div className="mt-2 flex flex-wrap items-center gap-1.5">
                <span className="xiya-badge">K30 CBS 代理（FFI / TProxy）</span>
              <span className="xiya-badge">Fail-close</span>
              <span className="xiya-badge">IPv6 已禁用</span>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭"
            className="rounded-md p-1 text-[var(--muted)] hover:bg-[var(--bg-subtle)]"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Body */}
        <div className="flex-1 overflow-y-auto px-5 py-4">
          {/* Current status card */}
          <div className="xiya-card-elevated mb-4">
            <div className="mb-2 flex items-center justify-between">
              <div className="flex items-center gap-2 text-xs font-semibold text-[var(--text)]">
                <Link2 className="h-3.5 w-3.5" style={{ color: 'var(--accent)' }} />
                当前代理状态
              </div>
              <button
                type="button"
                onClick={() => void refreshCurrent()}
                disabled={loadingCurrent}
                className="xiya-btn xiya-btn-ghost px-2 py-1 text-[11px] text-[var(--text-secondary)] hover:text-[var(--text)] disabled:opacity-50"
              >
                {loadingCurrent ? '读取中…' : '刷新'}
              </button>
            </div>
            {currentProbeInfo.probe && (
              <div className="mb-2 space-y-1 rounded-md border border-[var(--border)] bg-[var(--bg-subtle)] p-2 text-[11px] text-[var(--text-secondary)]">
                <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
                  <span
                    className="font-medium"
                    style={{
                      color: currentProbeInfo.probe.egressOk
                        ? 'var(--success)'
                        : 'var(--danger)'
                    }}
                  >
                    {currentProbeInfo.probe.egressOk
                      ? '最近拨测：出网已通'
                      : `最近拨测：出网不通${currentProbeInfo.probe.error ? ` (${currentProbeInfo.probe.error})` : ''}`}
                  </span>
                  <span>
                    出口 IP：
                    <span className="font-mono">
                      {currentProbeInfo.probe.exitIp?.trim() || '-'}
                    </span>
                  </span>
                  <span>出口国家：{currentProbeInfo.probe.exitCountry?.trim() || '-'}</span>
                  <span>
                    延迟：
                    {typeof currentProbeInfo.probe.latencyMs === 'number' &&
                    Number.isFinite(currentProbeInfo.probe.latencyMs) &&
                    currentProbeInfo.probe.latencyMs > 0
                      ? `${Math.round(currentProbeInfo.probe.latencyMs)}ms`
                      : '-'}
                  </span>
                  <span>拨测时间：{formatProbeCheckedAt(currentProbeInfo.probe.checkedAt)}</span>
                </div>
                {currentProbeInfo.conflictMessages.length > 0 && (
                  <div className="space-y-0.5" style={{ color: 'var(--warning)' }}>
                    {currentProbeInfo.conflictMessages.map((msg, idx) => (
                      <div key={`conflict-${idx}`}>⚠ 冲突：{msg}</div>
                    ))}
                  </div>
                )}
                {currentProbeInfo.geoWarnings.length > 0 && (
                  <div className="space-y-0.5" style={{ color: 'var(--warning)' }}>
                    {currentProbeInfo.geoWarnings.map((warning) => (
                      <div key={warning.code}>⚠ {warning.message}</div>
                    ))}
                  </div>
                )}
              </div>
            )}
            {loadingCurrent && !current ? (
              <div className="flex items-center gap-2 text-xs text-[var(--muted)]">
                <Loader2 className="h-3.5 w-3.5 animate-spin" /> 正在读取…
              </div>
            ) : redactedSummary ? (
              <pre
                className="max-h-40 overflow-auto rounded-md border border-[var(--border)] px-2 pt-2 pb-3 text-[11px] leading-relaxed"
                style={{
                  background: 'var(--bg-subtle)',
                  color: 'var(--text-secondary)',
                  fontFamily: 'ui-monospace, SFMono-Regular, Menlo, monospace',
                }}
              >
                {redactedSummary}
              </pre>
            ) : (
              <div className="text-xs text-[var(--muted)]">尚未读取到代理状态</div>
            )}
          </div>

          {/* Tabs */}
          <div
            className="mb-4 flex items-center gap-1 rounded-lg p-1"
            style={{ background: 'var(--bg-subtle)', border: '1px solid var(--border)' }}
          >
            {tabBtn('xiya', 'Xiya 代理库')}
            {tabBtn('uri', '粘贴代理 URI')}
            {tabBtn('advanced', '高级结构化配置')}
          </div>

          {/* Error / conflict */}
          {error && (
            <div
              className="mb-3 flex items-start gap-2 rounded-md border px-3 py-2 text-xs"
              style={{
                borderColor: 'var(--danger)',
                color: 'var(--danger)',
                background: 'var(--bg-subtle)',
              }}
            >
              <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
              <span className="break-all">{error}</span>
            </div>
          )}

          {conflict && (
            <div
              className="mb-3 rounded-md border p-3"
              style={{
                borderColor: 'var(--warning)',
                background: 'var(--bg-subtle)',
              }}
            >
              <div
                className="flex items-start gap-2 text-xs font-medium"
                style={{ color: 'var(--warning)' }}
              >
                <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
                <div>
                  <div>检测到旧版代理配置冲突（LEGACY_PROXY_CONFLICT）</div>
                  <div className="mt-1 font-normal text-[var(--text-secondary)]">
                    {conflict.message ||
                      '该实例当前仍由旧版代理模块接管，需先清理旧版代理后才能切换到新的 TPROXY 配置。'}
                  </div>
                </div>
              </div>
              <div className="mt-3 flex justify-end">
                <button
                  type="button"
                  className="xiya-btn xiya-btn-primary"
                  disabled={busy}
                  onClick={() => void cleanLegacyAndRetry()}
                >
                  {busy ? (
                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  ) : (
                    <CheckCircle2 className="h-3.5 w-3.5" />
                  )}
                  一键清理旧版代理并切换
                </button>
              </div>
            </div>
          )}

          {/* Tab: Xiya */}
          {tab === 'xiya' && (
            <div className="space-y-3">
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <div>
                  {fieldLabel('出口节点（必选）')}
                  <select
                    className={inputCls}
                    value={exitId}
                    onChange={(e) => {
                      const nextExit = e.target.value;
                      setExitId(nextExit);
                      if (relayRef === `proxy:${nextExit}`) setRelayRef('');
                    }}
                  >
                    <option value="">请选择出口节点</option>
                    {(proxies as any[]).map((p) => (
                      <option key={p?.id} value={p?.id}>
                        {proxyLabel(p)}
                      </option>
                    ))}
                  </select>
                </div>
                <div>
                  {fieldLabel('中转节点（可选，串联前置）')}
                  <select
                    className={inputCls}
                    value={relayRef}
                    onChange={(e) => setRelayRef(e.target.value)}
                  >
                    <option value="">不使用中转</option>
                    {vpnRelayOptions.length > 0 && (
                      <optgroup label="VPN 订阅高速节点（已过滤不兼容协议）">
                        {vpnRelayOptions.map((n) => (
                          <option key={'vpn:' + n.id} value={'vpn:' + n.id}>
                            {n.name} ({String(n.protocol).toUpperCase()})
                          </option>
                        ))}
                      </optgroup>
                    )}
                    {(proxies as any[]).filter((p) => p?.id !== exitId).length > 0 && (
                      <optgroup label="Xiya 代理库">
                        {(proxies as any[])
                          .filter((p) => p?.id !== exitId)
                          .map((p) => (
                            <option key={'proxy:' + p?.id} value={'proxy:' + p?.id}>
                              {proxyLabel(p)}
                            </option>
                          ))}
                      </optgroup>
                    )}
                  </select>
                </div>
              </div>

              {/* Chain diagram */}
              <div
                className="flex flex-wrap items-center gap-2 rounded-md border p-3"
                style={{ borderColor: 'var(--border)', background: 'var(--bg-subtle)' }}
              >
                {chainNodes.map((n, i) => (
                  <React.Fragment key={`${n.label}-${i}`}>
                    <div
                      className="flex min-w-[104px] flex-col rounded-md border px-2.5 py-2"
                      style={{
                        borderColor: 'var(--border)',
                        background: 'var(--bg-elevated)',
                      }}
                    >
                      <div className="flex items-center gap-1.5 text-[10px] text-[var(--muted)]">
                        <n.Icon className="h-3 w-3" />
                        {n.label}
                      </div>
                      <div className="mt-0.5 truncate text-[11px] text-[var(--text)]">
                        {n.value}
                      </div>
                    </div>
                    {i < chainNodes.length - 1 && (
                      <ArrowRight className="h-3.5 w-3.5 shrink-0" style={{ color: 'var(--muted)' }} />
                    )}
                  </React.Fragment>
                ))}
              </div>

              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <div>
                  {fieldLabel('绕过 IP 列表（每行或逗号分隔，可选）')}
                  <textarea
                    className={inputCls}
                    rows={3}
                    placeholder="198.51.100.0/24, 203.0.113.10"
                    value={xiyaBypassIps}
                    onChange={(e) => setXiyaBypassIps(e.target.value)}
                  />
                </div>
                <div>
                  {fieldLabel('绕过域名列表（每行或逗号分隔，可选）')}
                  <textarea
                    className={inputCls}
                    rows={3}
                    placeholder="example.com, internal.example.com"
                    value={xiyaBypassDomains}
                    onChange={(e) => setXiyaBypassDomains(e.target.value)}
                  />
                </div>
              </div>

              <div className="flex justify-end">
                <button
                  type="button"
                  className="xiya-btn xiya-btn-primary"
                  disabled={busy || !exitId}
                  onClick={() => void submit('xiya')}
                >
                  {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
                  应用 Xiya 代理
                </button>
              </div>
            </div>
          )}

          {/* Tab: URI */}
          {tab === 'uri' && (
            <div className="space-y-3">
              <div>
                {fieldLabel('代理 URI（支持 socks5:// · http:// · https:// · vless:// · vmess:// · ss:// · hysteria2://）')}
                <textarea
                  className={inputCls}
                  rows={4}
                  placeholder="socks5://user:pass@203.0.113.10:1080"
                  value={uriText}
                  onChange={(e) => setUriText(e.target.value)}
                  spellCheck={false}
                />
                <div className="mt-1 text-[11px] text-[var(--muted)]">
                  粘贴完整分享链接即可，系统会自动解析协议、服务器与认证信息；anytls / trojan 在当前 K30 固件不支持，必断网。
                </div>
              </div>
              {uriSupport && (!uriSupport.supported || uriSupport.warning) && (
                <div
                  className="flex items-start gap-2 rounded-md border px-3 py-2 text-[11px]"
                  style={{
                    borderColor: uriBlocked ? 'var(--danger)' : 'var(--warning)',
                    background: 'var(--bg-subtle)',
                    color: uriBlocked ? 'var(--danger)' : 'var(--warning)'
                  }}
                >
                  <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                  <span>{uriSupport.reason || uriSupport.warning?.message}</span>
                </div>
              )}
              <div>
                {fieldLabel('显示名称（可选）')}
                <input
                  className={inputCls}
                  value={uriName}
                  onChange={(e) => setUriName(e.target.value)}
                  placeholder="例如：东京出口-01"
                />
              </div>
              <div>
                {fieldLabel('直连白名单 IP / CIDR（每行或逗号分隔）')}
                <input
                  className={inputCls}
                  value={uriBypassIps}
                  onChange={(e) => setUriBypassIps(e.target.value)}
                  placeholder="例如 198.51.100.0/24（按宿主机网段自动填入）"
                  spellCheck={false}
                />
              </div>
              <div className="flex justify-end">
                <button
                  type="button"
                  className="xiya-btn xiya-btn-primary"
                  disabled={busy || !uriText.trim() || uriBlocked}
                  onClick={() => void submit('uri')}
                >
                  {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
                  应用代理 URI
                </button>
              </div>
            </div>
          )}

          {/* Tab: Advanced */}
          {tab === 'advanced' && (
            <div className="space-y-3">
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                <div>
                  {fieldLabel('代理类型')}
                  <select
                    className={inputCls}
                    value={proxyType}
                    onChange={(e) => setProxyType(e.target.value)}
                  >
                    <option value="socks5">socks5</option>
                    <option value="http">http</option>
                    <option value="ss">shadowsocks (ss)</option>
                    <option value="vmess">vmess</option>
                    <option value="vless">vless</option>
                    <option value="trojan" disabled>
                      trojan（当前固件不支持）
                    </option>
                    <option value="hysteria2">hysteria2</option>
                    <option value="anytls" disabled>
                      anytls（当前固件已确认不可用）
                    </option>
                  </select>
                </div>
                <div className="sm:col-span-2">
                  {fieldLabel('服务器地址')}
                  <input
                    className={inputCls}
                    value={advServer}
                    onChange={(e) => setAdvServer(e.target.value)}
                    placeholder="203.0.113.10 或 example.com"
                    spellCheck={false}
                  />
                </div>
              </div>

              {!advSupport.usable && (
                <div
                  className="flex items-start gap-2 rounded-md border px-3 py-2 text-[11px]"
                  style={{
                    borderColor: 'var(--danger)',
                    background: 'var(--bg-subtle)',
                    color: 'var(--danger)'
                  }}
                >
                  <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                  <span>{advSupport.reason || `${proxyType.toUpperCase()} 在当前 K30 固件不可用`}</span>
                </div>
              )}
              {advSupport.usable && advSupport.warning && (
                <div
                  className="flex items-start gap-2 rounded-md border px-3 py-2 text-[11px]"
                  style={{
                    borderColor: 'var(--warning)',
                    background: 'var(--bg-subtle)',
                    color: 'var(--warning)'
                  }}
                >
                  <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                  <span>{advSupport.warning.message}</span>
                </div>
              )}

              <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                <div>
                  {fieldLabel('端口')}
                  <input
                    className={inputCls}
                    value={advPort}
                    onChange={(e) => setAdvPort(e.target.value.replace(/[^\d]/g, ''))}
                    placeholder="1080"
                    inputMode="numeric"
                  />
                </div>
                <div>
                  {fieldLabel('用户名（可选）')}
                  <input
                    className={inputCls}
                    value={advUsername}
                    onChange={(e) => setAdvUsername(e.target.value)}
                    autoComplete="off"
                  />
                </div>
                <div>
                  {fieldLabel('密码（可选）')}
                  <input
                    className={inputCls}
                    type="password"
                    value={advPassword}
                    onChange={(e) => setAdvPassword(e.target.value)}
                    autoComplete="new-password"
                  />
                </div>
              </div>

              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <div>
                  {fieldLabel('UUID（vmess / vless，可选）')}
                  <input
                    className={inputCls}
                    value={advUuid}
                    onChange={(e) => setAdvUuid(e.target.value)}
                    spellCheck={false}
                  />
                </div>
                <div>
                  {fieldLabel('加密方式 / Cipher（可选）')}
                  <input
                    className={inputCls}
                    value={advCipher}
                    onChange={(e) => setAdvCipher(e.target.value)}
                    placeholder="aes-256-gcm / auto"
                    spellCheck={false}
                  />
                </div>
              </div>

              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <div>
                  {fieldLabel('绕过 IP 列表（每行或逗号分隔）')}
                  <textarea
                    className={inputCls}
                    rows={3}
                    placeholder="198.51.100.0/24, 203.0.113.10"
                    value={advBypassIps}
                    onChange={(e) => setAdvBypassIps(e.target.value)}
                  />
                </div>
                <div>
                  {fieldLabel('绕过域名列表（每行或逗号分隔）')}
                  <textarea
                    className={inputCls}
                    rows={3}
                    placeholder="example.com, internal.example.com"
                    value={advBypassDomains}
                    onChange={(e) => setAdvBypassDomains(e.target.value)}
                  />
                </div>
              </div>

              <div
                className="flex items-start gap-2 rounded-md border px-3 py-2 text-[11px]"
                style={{
                  borderColor: 'var(--border)',
                  background: 'var(--bg-subtle)',
                  color: 'var(--text-secondary)',
                }}
              >
                <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" style={{ color: 'var(--warning)' }} />
                <span>
                  注意：绑定由后端按固件引擎类型执行——
                  <span className="font-mono">engineType=1</span>（legacy 引擎）采用
                  <span className="font-medium">「先清理旧绑定再下发」</span>
                  的分步切换，切换瞬间可能短暂断网；
                  <span className="font-mono">engineType=2</span>（TPROXY）为
                  <span className="font-medium">原子覆盖</span>
                  ，无需先停止旧代理。另：<span className="font-mono">cbs_proxy_get</span> 返回的{' '}
                  <span className="font-mono">healthy=true</span> 仅代表控制面已下发，
                  <span className="font-medium" style={{ color: 'var(--warning)' }}>
                    不等于真实出网可用
                  </span>
                  ，请以「真实出网拨测」结果为准。
                </span>
              </div>

              <div className="flex justify-end">
                <button
                  type="button"
                  className="xiya-btn xiya-btn-primary"
                  disabled={busy || !advServer.trim() || !advPort || advBlocked}
                  onClick={() => void submit('advanced')}
                >
                  {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
                  应用结构化配置
                </button>
              </div>
            </div>
          )}
        </div>

        {/* Footer: stop proxy with inline confirmation */}
        <div
          className="border-t px-5 py-3"
          style={{ borderColor: 'var(--border)', background: 'var(--bg-elevated)' }}
        >
          {confirmStop ? (
            <div
              className="rounded-md border p-3 text-xs"
              style={{ borderColor: 'var(--danger)', background: 'var(--bg-subtle)' }}
            >
              <div className="flex items-start gap-2" style={{ color: 'var(--danger)' }}>
                <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
                <div>
                  <div className="font-medium">确认停止代理？</div>
                  <div className="mt-1 text-[var(--text-secondary)]">
                    <span className="font-mono">cbs_proxy_stop</span> 是{' '}
                    <span className="font-medium" style={{ color: 'var(--danger)' }}>
                      fail-open
                    </span>{' '}
                    操作：停止后该实例将回落到局域网直连，流量不再经过代理。
                    <br />
                    如需切换节点，请直接覆盖绑定（bind），<span className="font-medium">不要先停止代理</span>。
                  </div>
                </div>
              </div>
              <div className="mt-3 flex justify-end gap-2">
                <button
                  type="button"
                  className="xiya-btn xiya-btn-secondary"
                  disabled={busy}
                  onClick={() => setConfirmStop(false)}
                >
                  取消
                </button>
                <button
                  type="button"
                  className="xiya-btn xiya-btn-danger"
                  disabled={busy}
                  onClick={() => void stopProxy()}
                >
                  {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Square className="h-3.5 w-3.5" />}
                  确认停止代理
                </button>
              </div>
            </div>
          ) : (
            <div className="flex items-center justify-between gap-3">
              <div className="text-[11px] text-[var(--muted)]">
                TPROXY + Fail-close：代理异常时默认阻断，避免流量泄漏。
              </div>
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  className="xiya-btn xiya-btn-secondary"
                  disabled={busy}
                  onClick={onClose}
                >
                  关闭
                </button>
                <button
                  type="button"
                  className="xiya-btn xiya-btn-danger"
                  disabled={busy}
                  onClick={() => setConfirmStop(true)}
                >
                  <Square className="h-3.5 w-3.5" />
                  停止代理
                </button>
              </div>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
