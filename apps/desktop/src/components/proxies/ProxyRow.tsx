import { Activity, AlertTriangle, CloudUpload, Network, Pencil, Smartphone, Star, Trash2 } from 'lucide-react';
import type { ProxyView } from '../../types';
import { inferProxyCountry, normalizeCountryCode } from '../../utils/proxyParser';
import {
  RELAY_K30_HINT,
  formatConflictTooltip,
  geoConfidenceLabel,
  relayExitModeShortLabel,
  relayIsDirectMode,
  relayNodeSummary,
  relayPrimaryDisplayName,
  relaySummaryTooltip
} from './relayUi';

function latencyBadgeStyle(latencyMs: number): { color: string; background: string } {
  if (latencyMs < 300) return { color: 'var(--success)', background: 'var(--success-soft)' };
  if (latencyMs < 1000) return { color: 'var(--warning)', background: 'var(--warning-soft)' };
  return { color: 'var(--danger)', background: 'var(--danger-soft)' };
}

interface Props {
  proxy: ProxyView;
  boundCount: number;
  boundPhones: string[];
  teamResourceCreators: ReadonlyMap<string, string>;
  canShare: boolean;
  shareDisabledReason: string;
  allowCustomGroup: boolean;
  sharing: boolean;
  shareGroup: string;
  shareableGroups: string[];
  sharingBusy: boolean;
  onShareGroupChange: (value: string) => void;
  onConfirmShare: (proxyId: string) => void;
  onCancelShare: () => void;
  onOpenSharePrompt: (proxy: ProxyView) => void;
  isGlobalDefault: boolean;
  onSetGlobalDefault: (proxy: ProxyView) => void;
  onBindEdge: (proxy: ProxyView) => void;
  onTest: (id: string) => void;
  testDisabled: boolean;
  testing: boolean;
  editDisabled: boolean;
  onEdit: (proxy: ProxyView) => void;
  onDelete: (id: string) => void;
}

export function ProxyRow({
  proxy,
  boundCount,
  boundPhones,
  teamResourceCreators,
  canShare,
  shareDisabledReason,
  allowCustomGroup,
  sharing,
  shareGroup,
  shareableGroups,
  sharingBusy,
  onShareGroupChange,
  onConfirmShare,
  onCancelShare,
  onOpenSharePrompt,
  isGlobalDefault,
  onSetGlobalDefault,
  onBindEdge,
  onTest,
  testDisabled,
  testing,
  editDisabled,
  onEdit,
  onDelete
}: Props) {
  const countryCode =
    normalizeCountryCode(proxy.lastCheck?.country) ||
    normalizeCountryCode(proxy.expectedCountry) ||
    inferProxyCountry({ host: proxy.host, username: proxy.username, expectedCountry: proxy.expectedCountry });

  const lastCheck = proxy.lastCheck;
  const relay = proxy.relay ?? null;
  const relayDirect = relay ? relayIsDirectMode(relay.exitMode) : false;
  const relayBadgeLabel = relay ? relayPrimaryDisplayName(relay) : '';
  const relayModeLabel = relay ? relayExitModeShortLabel(relay.exitMode) : '';
  const conflicts =
    lastCheck && Array.isArray(lastCheck.conflicts) ? lastCheck.conflicts : [];
  const sourcesCount =
    typeof lastCheck?.sourcesCount === 'number' && Number.isFinite(lastCheck.sourcesCount)
      ? lastCheck.sourcesCount
      : null;
  const geoConfidence = lastCheck?.geoConfidence;
  const geoConflictBadge =
    Boolean(lastCheck?.ok) && (Boolean(lastCheck?.geoConflict) || geoConfidence === 'conflict');
  const geoPartialBadge =
    Boolean(lastCheck?.ok) && !geoConflictBadge && geoConfidence === 'partial';
  const geoSummaryTitle = [
    countryCode ? `国家/地区：${countryCode}` : '国家/地区：未知',
    `地理置信度：${geoConfidenceLabel(geoConfidence)}`,
    sourcesCount !== null ? `来源数：${sourcesCount}` : null,
    lastCheck?.geoNote || null
  ]
    .filter(Boolean)
    .join(' · ');
  const viaRelay = Boolean(lastCheck?.viaRelay);
  const viaRelayLabel = (lastCheck?.relayName || relay?.primaryName || '').trim();
  const conflictsTitle = conflicts.map((conflict) => formatConflictTooltip(conflict)).join('\n\n');

  return (
    <tr>
      <td className="py-2.5 px-3">
        <div className="space-y-1 min-w-0">
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="font-semibold text-[var(--text)]">{proxy.label}</span>
            {relay && (
              <span
                className="xiya-badge font-medium cursor-help"
                style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
                title={relaySummaryTooltip(relay)}
              >
                <Network className="w-3 h-3" />
                Relay: {relayBadgeLabel} · {relayModeLabel}
              </span>
            )}
            {teamResourceCreators.has(proxy.id) && (
              <span className="xiya-badge bg-[var(--bg-chip)] text-[var(--muted)]">
                团队 @{teamResourceCreators.get(proxy.id)}
              </span>
            )}
          </div>
          {relay ? (
            <>
              <div
                className="font-mono text-[11px] text-[var(--muted)] truncate max-w-[320px]"
                title={relaySummaryTooltip(relay)}
              >
                主 Relay {relayNodeSummary(relay.primaryName, relay.primaryServer, relay.primaryPort)}
                {relay.backupName || relay.backupServer || relay.hasBackupUri
                  ? ` · 备用 ${relayNodeSummary(relay.backupName, relay.backupServer, relay.backupPort)}`
                  : ''}
              </div>
              <div className="font-mono text-[11px] text-[var(--muted)] truncate max-w-[320px]">
                {relayDirect
                  ? '出口：DIRECT（由 Relay 服务端按节点 UUID 决定）'
                  : `出口：${proxy.proxyType.toUpperCase()} ${proxy.host}:${proxy.port}${
                      proxy.username ? ` · ${proxy.username}` : ''
                    }${proxy.hasPassword ? ' · 已存密' : ''}`}
              </div>
            </>
          ) : (
            <div className="font-mono text-[11px] text-[var(--muted)] truncate max-w-[280px]">
              {proxy.host}:{proxy.port}
              {proxy.username ? ` · ${proxy.username}` : ''}
              {proxy.hasPassword ? ' · 已存密' : ''}
            </div>
          )}
          {canShare && shareDisabledReason && !sharing && (
            <div className="text-[11px] text-[var(--warning)]">{shareDisabledReason}</div>
          )}
          {canShare && sharing && (
            <div className="flex flex-wrap items-center gap-1.5 pt-1">
              <span className="text-[var(--muted)]">目标分组：</span>
              {allowCustomGroup ? (
                <>
                  {shareableGroups.length > 0 && (
                    <select
                      aria-label="代理共享分组"
                      value={shareableGroups.includes(shareGroup) ? shareGroup : '__custom__'}
                      onChange={(e) => {
                        if (e.target.value !== '__custom__') onShareGroupChange(e.target.value);
                      }}
                      className="xiya-select px-2 py-1 text-xs"
                    >
                      {shareableGroups.map((g) => (
                        <option key={g} value={g} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                          {g}
                        </option>
                      ))}
                      <option value="__custom__" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                        自定义…
                      </option>
                    </select>
                  )}
                  <input
                    type="text"
                    value={shareGroup}
                    onChange={(e) => onShareGroupChange(e.target.value)}
                    placeholder="分组名（如 default）"
                    className="xiya-input w-28 px-2 py-1 text-xs"
                  />
                </>
              ) : shareableGroups.length > 0 ? (
                <select
                  aria-label="代理共享分组"
                  value={shareableGroups.includes(shareGroup) ? shareGroup : (shareableGroups[0] ?? '')}
                  onChange={(e) => onShareGroupChange(e.currentTarget.value)}
                  className="xiya-select px-2 py-1 text-xs"
                >
                  {shareableGroups.map((g) => (
                    <option key={g} value={g} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                      {g}
                    </option>
                  ))}
                </select>
              ) : (
                <span className="font-mono text-[var(--muted)]">default（按原分组）</span>
              )}
              <button
                type="button"
                disabled={sharingBusy || Boolean(shareDisabledReason)}
                onClick={() => onConfirmShare(proxy.id)}
                className="xiya-btn xiya-btn-primary px-2.5 py-1 font-medium cursor-pointer disabled:opacity-50 disabled:cursor-default"
              >
                {sharingBusy ? '共享中…' : '确认共享'}
              </button>
              <button
                type="button"
                disabled={sharingBusy}
                onClick={onCancelShare}
                className="xiya-btn xiya-btn-secondary px-2 py-1 cursor-pointer"
              >
                取消
              </button>
            </div>
          )}
        </div>
      </td>
      <td className="py-2.5 px-3 whitespace-nowrap">
        <span className="xiya-badge bg-[var(--bg-chip)] font-mono text-[var(--text-secondary)]">
          {proxy.proxyType.toUpperCase()}
        </span>
      </td>
      <td className="py-2.5 px-3 whitespace-nowrap">
        <div className="space-y-1">
          <div className="flex items-center gap-1.5 flex-wrap">
            {countryCode && (
              <span
                className="xiya-badge font-mono font-semibold cursor-help"
                style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
                title={geoSummaryTitle}
              >
                {countryCode}
              </span>
            )}
            {lastCheck?.ok && lastCheck.exitIp ? (
              <span className="font-mono text-[11px] text-[var(--text-secondary)] tabular-nums">
                {lastCheck.exitIp}
              </span>
            ) : proxy.expectedCountry ? (
              <span className="text-[11px] text-[var(--muted)]">期望 {proxy.expectedCountry}</span>
            ) : (
              <span className="text-[11px] text-[var(--muted)]">—</span>
            )}
            {geoConflictBadge && (
              <span
                className="xiya-badge font-medium cursor-help"
                style={{ background: 'var(--warning-soft)', color: 'var(--warning)' }}
                title={
                  lastCheck?.geoNote ||
                  `不同地理库对该出口 IP 归属判定不一致${
                    sourcesCount !== null ? `（${sourcesCount} 个来源）` : ''
                  }`
                }
              >
                地理库分歧
              </span>
            )}
            {geoPartialBadge && (
              <span
                className="xiya-badge font-medium cursor-help"
                style={{ background: 'var(--warning-soft)', color: 'var(--warning)' }}
                title={`地理置信度有限（partial）${
                  sourcesCount !== null ? `：仅 ${sourcesCount} 个来源返回结果` : ''
                }`}
              >
                地理置信度有限
              </span>
            )}
          </div>
          {(viaRelay || conflicts.length > 0) && (
            <div className="flex items-center gap-1.5 flex-wrap">
              {viaRelay && (
                <span
                  className="xiya-badge cursor-help"
                  style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
                  title={`本次测活经 Relay 出口${viaRelayLabel ? `：${viaRelayLabel}` : ''}`}
                >
                  <Network className="w-3 h-3" />
                  经 Relay{viaRelayLabel ? ` · ${viaRelayLabel}` : ''}
                </span>
              )}
              {conflicts.length > 0 && (
                <span
                  className="xiya-badge font-medium cursor-help"
                  style={{ background: 'var(--warning-soft)', color: 'var(--warning)' }}
                  title={conflictsTitle || '检测到出口冲突'}
                >
                  <AlertTriangle className="w-3 h-3" />
                  出口冲突（{conflicts.length}）
                </span>
              )}
            </div>
          )}
        </div>
      </td>
      <td className="py-2.5 px-3 whitespace-nowrap">
        {!proxy.lastCheck ? (
          <span className="xiya-badge bg-[var(--bg-chip)] text-[var(--muted)]">未测活</span>
        ) : proxy.lastCheck.ok ? (
          <span
            className="xiya-badge font-mono tabular-nums font-medium"
            style={latencyBadgeStyle(proxy.lastCheck.latencyMs)}
          >
            <span className="xiya-status-dot" style={{ background: latencyBadgeStyle(proxy.lastCheck.latencyMs).color }} />
            {proxy.lastCheck.latencyMs}ms
          </span>
        ) : (
          <span
            className="xiya-badge font-mono"
            style={{
              background: 'var(--danger-soft)',
              color: 'var(--danger)',
              display: 'inline-block',
              maxWidth: 180,
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
              verticalAlign: 'middle'
            }}
            title={proxy.lastCheck.error || '校验失败'}
          >
            {proxy.lastCheck.error || '校验失败'}
          </span>
        )}
      </td>
      <td className="py-2.5 px-3 whitespace-nowrap">
        <div className="flex flex-wrap items-center gap-1">
          <span
            className="xiya-badge font-mono tabular-nums"
            style={{
              background: boundCount > 0 ? 'var(--accent-soft)' : 'var(--bg-chip)',
              color: boundCount > 0 ? 'var(--accent)' : 'var(--muted)'
            }}
          >
            {boundCount} 个环境
          </span>
          {boundPhones.map((phoneName) => (
            <span
              key={phoneName}
              className="xiya-badge inline-flex items-center gap-0.5 text-[10px]"
              style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}
            >
              <Smartphone className="w-2.5 h-2.5" />
              {phoneName}
            </span>
          ))}
        </div>
      </td>
      <td className="py-2.5 px-2.5 whitespace-nowrap text-right sticky right-0 z-[1] bg-[var(--bg-elevated)] border-l border-[var(--border)]/60">
        <div className="inline-flex items-center gap-1">
          {canShare && (
            <button
              type="button"
              disabled={sharingBusy || Boolean(shareDisabledReason)}
              onClick={() => onOpenSharePrompt(proxy)}
              className="xiya-btn xiya-btn-ghost inline-flex items-center gap-1 px-1.5 py-1 font-medium cursor-pointer disabled:opacity-50 disabled:cursor-default"
              style={{ color: 'var(--accent)' }}
              title={shareDisabledReason || '加密共享代理节点及账密到团队'}
            >
              <CloudUpload className="w-3.5 h-3.5" />
              共享
            </button>
          )}
          <span className="inline-flex" title={relay ? RELAY_K30_HINT : undefined}>
            <button
              type="button"
              disabled={Boolean(relay)}
              onClick={() => {
                if (!relay) onSetGlobalDefault(proxy);
              }}
              className="xiya-btn xiya-btn-ghost p-1 cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed"
              title={
                relay
                  ? RELAY_K30_HINT
                  : isGlobalDefault
                    ? '当前云手机全局默认节点'
                    : '设为云手机全局默认节点'
              }
            >
              <Star
                className={`w-3.5 h-3.5 ${
                  isGlobalDefault
                    ? 'text-[var(--accent)] fill-[var(--accent)]'
                    : 'text-[var(--muted)]'
                }`}
              />
            </button>
          </span>
          <span className="inline-flex" title={relay ? RELAY_K30_HINT : undefined}>
            <button
              type="button"
              disabled={Boolean(relay)}
              onClick={() => {
                if (!relay) onBindEdge(proxy);
              }}
              className="xiya-btn xiya-btn-ghost inline-flex items-center gap-1 px-1.5 py-1 font-medium cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed"
              title={
                relay
                  ? RELAY_K30_HINT
                  : '一键绑定该代理到云手机（支持 transit 链式代理）'
              }
            >
              <Smartphone className="w-3.5 h-3.5" />
              云手机
            </button>
          </span>
          <button
            type="button"
            disabled={testDisabled}
            onClick={() => onTest(proxy.id)}
            className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1 px-2 py-1 font-medium cursor-pointer disabled:opacity-50"
            style={{ color: 'var(--accent)' }}
          >
            <Activity className="w-3.5 h-3.5" />
            {testing ? '测活中…' : '测活校验'}
          </button>
          <button
            type="button"
            disabled={editDisabled}
            onClick={() => onEdit(proxy)}
            className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1 px-2 py-1 cursor-pointer"
            aria-label={`编辑代理 ${proxy.label}`}
          >
            <Pencil className="w-3.5 h-3.5" />
            编辑
          </button>
          <button
            type="button"
            onClick={() => onDelete(proxy.id)}
            className="xiya-btn xiya-btn-danger p-1.5 cursor-pointer"
            title="删除代理"
            aria-label={`删除代理 ${proxy.label}`}
          >
            <Trash2 className="w-3.5 h-3.5" />
          </button>
        </div>
      </td>
    </tr>
  );
}
