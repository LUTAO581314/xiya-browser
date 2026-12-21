import { RotateCw, Sliders, Smartphone } from 'lucide-react';
import type { ProxyView } from '../../../types';
import type { K30GlobalDefaultProxy, K30VpnNode } from '../../../utils/vpnParser';
import { EdgeNodePicker } from '../EdgeNodePicker';
import {
  computeK30ProxyStatus,
  detectK30ProxyConfigProblem,
  formatK30ProxyTag,
  matchInstanceToNode,
  statusTone,
  type K30InstanceAction,
  type K30InstanceView,
  type K30ProxyProbeResult
} from '../edgeUtils';
import { ProxyEgressBadge } from './EdgeProxyStatusBar';
import type { ScheduleProbeOptions } from './types';

interface EdgeInstanceGridProps {
  instances: K30InstanceView[];
  thumbnails: Record<string, string>;
  selectedIds: string[];
  onToggleSelect: (dbId: string) => void;
  proxies: ProxyView[];
  vpnNodes: K30VpnNode[];
  globalDefault: K30GlobalDefaultProxy | null;
  hostId: string;
  proxyProbes: Record<string, K30ProxyProbeResult>;
  probingIds: string[];
  busyProxyIds: string[];
  scheduleProbe: (hostId: string, dbId: string, options?: ScheduleProbeOptions) => void;
  onBindProxy: (dbId: string, proxy: ProxyView) => void | Promise<void>;
  onBindVpn: (dbId: string, node: K30VpnNode) => void | Promise<void>;
  onClearProxy: (dbId: string) => void;
  onOpenWorkbench: (dbId: string) => void;
  onOpenProxyModal: (instance: K30InstanceView) => void;
  onAction: (action: K30InstanceAction, dbIds: string[], label: string) => void | Promise<void>;
}

export function EdgeInstanceGrid({
  instances,
  thumbnails,
  selectedIds,
  onToggleSelect,
  proxies,
  vpnNodes,
  globalDefault,
  hostId,
  proxyProbes,
  probingIds,
  busyProxyIds,
  scheduleProbe,
  onBindProxy,
  onBindVpn,
  onClearProxy,
  onOpenWorkbench,
  onOpenProxyModal,
  onAction
}: EdgeInstanceGridProps) {
  return (
    /* 实时缩略图宫格视图 */
    <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4 gap-3">
      {instances.map((inst) => {
        const tone = statusTone(inst.status);
        const matched = matchInstanceToNode(inst, proxies, vpnNodes);
        const matchedKey = matched ? `${matched.source}:${matched.id}` : null;
        const thumb = thumbnails[inst.dbId];
        const checked = selectedIds.includes(inst.dbId);
        const probe = proxyProbes[inst.dbId];
        const proxyStatus = computeK30ProxyStatus(probe, {
          engineType: inst.proxyEngineType,
          appliedRev: inst.proxyAppliedRev,
          protocol: inst.proxyType,
          proxyRaw: inst.proxyRaw
        });
        const proxyConfigProblem = detectK30ProxyConfigProblem(inst.proxyRaw, inst.proxyType);
        const proxyTag = formatK30ProxyTag({
          proxyLabel: inst.proxyLabel,
          status: proxyStatus,
          probe,
          fallbackLabel: proxyConfigProblem?.message
        });

        return (
          <div
            key={inst.dbId}
            className={`xiya-card-elevated overflow-hidden flex flex-col border ${
              checked ? 'border-[var(--accent)]' : 'border-[var(--border)]'
            }`}
          >
            <div
              className="relative aspect-[9/14] max-h-60 bg-[var(--bg-subtle)] flex items-center justify-center cursor-pointer overflow-hidden"
              onClick={() => onOpenWorkbench(inst.dbId)}
            >
              {thumb ? (
                <img src={thumb} alt={inst.userName} className="w-full h-full object-contain" />
              ) : (
                <div className="text-center text-[11px] text-[var(--muted)] space-y-1">
                  <Smartphone className="w-6 h-6 mx-auto opacity-40" />
                  <div>{inst.status === 'running' ? '点击刷新画面或打开窗口' : '实例未运行'}</div>
                </div>
              )}
              <input
                type="checkbox"
                checked={checked}
                onClick={(e) => e.stopPropagation()}
                onChange={() => onToggleSelect(inst.dbId)}
                className="absolute left-2 top-2 w-4 h-4 cursor-pointer"
              />
              <span
                className="xiya-badge absolute right-2 top-2 text-[10px] backdrop-blur-sm bg-black/50"
                style={{ color: tone.colorVar }}
              >
                {tone.label}
              </span>
            </div>
            <div className="p-2.5 space-y-2 text-xs">
              <div className="flex items-center justify-between gap-2">
                <span className="font-semibold text-[var(--text)] truncate">{inst.userName}</span>
                <span className="text-[10px] font-mono text-[var(--muted)]">{inst.adbPort ? `:${inst.adbPort}` : ''}</span>
              </div>
              <div className="min-w-0 [&>button]:!max-w-full [&>button]:!w-full">
                <EdgeNodePicker
                  currentLabel={inst.proxyLabel ? proxyTag : ''}
                  hasTransit={inst.hasTransit}
                  matchedKey={matchedKey}
                  proxies={proxies}
                  vpnNodes={vpnNodes}
                  globalDefault={globalDefault}
                  busy={busyProxyIds.includes(inst.dbId)}
                  compact
                  onSelectProxy={(p) => void onBindProxy(inst.dbId, p)}
                  onSelectVpn={(v) => void onBindVpn(inst.dbId, v)}
                  onClear={() => onClearProxy(inst.dbId)}
                />
              </div>
              {inst.proxyLabel && (
                <ProxyEgressBadge
                  status={proxyStatus}
                  probing={probingIds.includes(inst.dbId)}
                  busy={busyProxyIds.includes(inst.dbId)}
                  hideLabel
                  onProbe={() =>
                    scheduleProbe(hostId, inst.dbId, {
                      announce: true,
                      force: true
                    })
                  }
                />
              )}
              <div className="flex items-center justify-between gap-1 pt-0.5">
                <button
                  type="button"
                  className="xiya-btn xiya-btn-secondary py-1 px-2 text-[11px] flex-1 cursor-pointer"
                  onClick={() => onOpenWorkbench(inst.dbId)}
                >
                  实时投屏
                </button>
                <button
                  type="button"
                  className="xiya-btn xiya-btn-ghost p-1 cursor-pointer"
                  title="重启"
                  onClick={() => void onAction('reboot', [inst.dbId], '重启')}
                >
                  <RotateCw className="w-3.5 h-3.5" />
                </button>
                <button
                  type="button"
                  className="xiya-btn xiya-btn-ghost p-1 cursor-pointer"
                  title="高级代理配置"
                  onClick={() => onOpenProxyModal(inst)}
                >
                  <Sliders className="w-3.5 h-3.5" />
                </button>
              </div>
            </div>
          </div>
        );
      })}
    </div>
  );
}
