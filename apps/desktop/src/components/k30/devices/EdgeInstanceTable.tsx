import type { Dispatch, SetStateAction } from 'react';
import { ArrowUpDown, MoreHorizontal, Smartphone } from 'lucide-react';
import type { ProxyView } from '../../../types';
import type { K30GlobalDefaultProxy, K30VpnNode } from '../../../utils/vpnParser';
import type { BatchOpMode } from '../EdgeBatchOpsModal';
import { EdgeNodePicker } from '../EdgeNodePicker';
import {
  buildVmosMcpConfigSnippet,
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
import type { ScheduleProbeOptions, SortKey } from './types';

interface EdgeInstanceTableProps {
  instances: K30InstanceView[];
  loadingOverview: boolean;
  selectedIds: string[];
  setSelectedIds: Dispatch<SetStateAction<string[]>>;
  onToggleSelect: (dbId: string) => void;
  onSelectAllVisible: () => void;
  onToggleSort: (key: SortKey) => void;
  proxies: ProxyView[];
  vpnNodes: K30VpnNode[];
  globalDefault: K30GlobalDefaultProxy | null;
  hostId: string;
  hostBaseUrl: string;
  hostIp: string;
  proxyProbes: Record<string, K30ProxyProbeResult>;
  probingIds: string[];
  busyProxyIds: string[];
  rowMenuId: string | null;
  setRowMenuId: Dispatch<SetStateAction<string | null>>;
  onBindProxy: (dbId: string, proxy: ProxyView) => void | Promise<void>;
  onBindVpn: (dbId: string, node: K30VpnNode) => void | Promise<void>;
  onClearProxy: (dbId: string) => void;
  scheduleProbe: (hostId: string, dbId: string, options?: ScheduleProbeOptions) => void;
  onOpenWorkbench: (dbId: string) => void;
  onOpenProxyModal: (instance: K30InstanceView) => void;
  onAction: (action: K30InstanceAction, dbIds: string[], label: string) => void | Promise<void>;
  onOpenBatchOp: (mode: BatchOpMode, targets: K30InstanceView[]) => void;
  onCopyText: (text: string, label: string) => void | Promise<void>;
  onConfirmDelete: (dbIds: string[]) => void;
}

export function EdgeInstanceTable({
  instances,
  loadingOverview,
  selectedIds,
  setSelectedIds,
  onToggleSelect,
  onSelectAllVisible,
  onToggleSort,
  proxies,
  vpnNodes,
  globalDefault,
  hostId,
  hostBaseUrl,
  hostIp,
  proxyProbes,
  probingIds,
  busyProxyIds,
  rowMenuId,
  setRowMenuId,
  onBindProxy,
  onBindVpn,
  onClearProxy,
  scheduleProbe,
  onOpenWorkbench,
  onOpenProxyModal,
  onAction,
  onOpenBatchOp,
  onCopyText,
  onConfirmDelete
}: EdgeInstanceTableProps) {
  return (
    <div className="xiya-card-elevated overflow-hidden">
      <div className="overflow-x-auto">
        <table className="xiya-table w-full min-w-[1480px] text-left border-collapse text-xs">
          <thead>
            <tr className="border-b border-[var(--border)] bg-[var(--bg-elevated)] text-[var(--muted)]">
              <th className="py-2.5 px-3 w-8">
                <input
                  type="checkbox"
                  checked={
                    instances.length > 0 &&
                    instances.every((i) => selectedIds.includes(i.dbId))
                  }
                  onChange={(e) => (e.target.checked ? onSelectAllVisible() : setSelectedIds([]))}
                />
              </th>
              <th className="py-2.5 px-2 font-medium cursor-pointer" onClick={() => onToggleSort('userName')}>
                云机名称 <ArrowUpDown className="w-3 h-3 inline ml-0.5 opacity-60" />
              </th>
              <th className="py-2.5 px-2 font-medium">云机ID</th>
              <th className="py-2.5 px-2 font-medium">类型</th>
              <th className="py-2.5 px-2 font-medium">ADB端口</th>
              <th className="py-2.5 px-2 font-medium cursor-pointer" onClick={() => onToggleSort('status')}>
                状态
              </th>
              <th className="py-2.5 px-2 font-medium">机型 / Android</th>
              <th className="py-2.5 px-2 font-medium w-[380px] min-w-[320px] max-w-[420px] whitespace-nowrap">代理节点（点击快选）</th>
              <th className="py-2.5 px-2 font-medium w-[200px] max-w-[200px] whitespace-nowrap">镜像版本</th>
              <th className="py-2.5 px-2 font-medium cursor-pointer" onClick={() => onToggleSort('createdAt')}>
                创建时间
              </th>
              <th className="py-2.5 px-3 font-medium text-right">操作</th>
            </tr>
          </thead>
          <tbody>
            {instances.length === 0 ? (
              <tr>
                <td colSpan={11} className="py-10 text-center text-[var(--muted)]">
                  {loadingOverview ? '加载云手机列表中…' : '暂无符合条件的云手机实例'}
                </td>
              </tr>
            ) : (
              instances.map((inst) => {
                const tone = statusTone(inst.status);
                const matched = matchInstanceToNode(inst, proxies, vpnNodes);
                const matchedKey = matched ? `${matched.source}:${matched.id}` : null;
                const adbCmd = inst.adbPort ? `${hostIp}:${inst.adbPort}` : '-';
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
                  <tr key={inst.dbId} className="border-b border-[var(--border)]/60 hover:bg-[var(--bg-subtle)]/40">
                    <td className="py-2 px-3">
                      <input
                        type="checkbox"
                        checked={selectedIds.includes(inst.dbId)}
                        onChange={() => onToggleSelect(inst.dbId)}
                      />
                    </td>
                    <td className="py-2 px-2 font-semibold text-[var(--text)] whitespace-nowrap">
                      {inst.userName}
                    </td>
                    <td className="py-2 px-2 font-mono text-[11px] text-[var(--muted)] whitespace-nowrap">
                      {inst.dbId}
                    </td>
                    <td className="py-2 px-2 whitespace-nowrap">
                      <span
                        className="xiya-badge text-[10px]"
                        style={{ color: 'var(--success)', background: 'rgba(34,197,94,0.12)' }}
                      >
                        {inst.deviceType === 'real' ? '云真机' : inst.deviceType || '虚拟'}
                      </span>
                    </td>
                    <td className="py-2 px-2 whitespace-nowrap">
                      {inst.adbPort ? (
                        <button
                          type="button"
                          className="font-mono text-[11px] text-[var(--accent)] hover:underline cursor-pointer"
                          title="点击复制 adb connect 命令"
                          onClick={() => void onCopyText(`adb connect ${adbCmd}`, ' ADB 连接命令')}
                        >
                          {adbCmd}
                        </button>
                      ) : (
                        <span className="text-[var(--muted)]">-</span>
                      )}
                    </td>
                    <td className="py-2 px-2 whitespace-nowrap">
                      <span className="xiya-badge inline-flex items-center gap-1 text-[11px]" style={{ color: tone.colorVar }}>
                        <span className={`xiya-status-dot ${tone.live ? 'xiya-status-dot-live' : ''}`} style={{ background: tone.colorVar }} />
                        {tone.label}
                      </span>
                    </td>
                    <td className="py-2 px-2 whitespace-nowrap">
                      <div className="text-[var(--text)]">{inst.adiName}</div>
                      <div className="text-[10px] text-[var(--muted)]">Android {inst.aospVersion}</div>
                    </td>
                    <td className="py-2 px-2 w-[380px] min-w-[320px] max-w-[420px]">
                      <div className="flex items-center gap-1.5 min-w-0 max-w-[380px]">
                        <div className={inst.proxyLabel ? 'min-w-0 flex-1 [&>button]:!max-w-full [&>button]:!w-full' : 'min-w-0'}>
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
                      </div>
                    </td>
                    <td className="py-2 px-2 w-[200px] max-w-[200px]">
                      <div
                        className="w-[180px] max-w-[180px] truncate font-mono text-[10px] text-[var(--muted)]"
                        title={inst.image || '-'}
                      >
                        {inst.image ? (
                          <button
                            type="button"
                            className="block w-full max-w-[180px] truncate text-left font-mono text-[10px] text-[var(--muted)] hover:text-[var(--text)] hover:underline cursor-pointer"
                            title={`${inst.image}（点击复制）`}
                            onClick={() => void onCopyText(inst.image, '镜像版本')}
                          >
                            {inst.image}
                          </button>
                        ) : (
                          '-'
                        )}
                      </div>
                    </td>
                    <td className="py-2 px-2 whitespace-nowrap font-mono text-[10px] text-[var(--muted)]">
                      {inst.createdAt || '-'}
                    </td>
                    <td className="py-2 px-3 whitespace-nowrap text-right">
                      <div className="inline-flex items-center gap-1" data-row-menu>
                        <button
                          type="button"
                          className="xiya-btn xiya-btn-secondary py-1 px-2 text-[11px] cursor-pointer"
                          onClick={() => onOpenWorkbench(inst.dbId)}
                        >
                          <Smartphone className="w-3 h-3" />
                          实时投屏
                        </button>
                        <div className="relative">
                          <button
                            type="button"
                            className="xiya-btn xiya-btn-ghost p-1 cursor-pointer"
                            onClick={() => setRowMenuId(rowMenuId === inst.dbId ? null : inst.dbId)}
                          >
                            <MoreHorizontal className="w-4 h-4" />
                          </button>
                          {rowMenuId === inst.dbId && (
                            <div className="absolute right-0 top-full mt-1 z-40 w-44 rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] shadow-xl py-1 text-left text-xs">
                              <RowMenuItem label="高级代理 / 中转链" onClick={() => { setRowMenuId(null); onOpenProxyModal(inst); }} />
                              <RowMenuItem label={inst.status === 'running' ? '关闭云机' : '启动云机'} onClick={() => { setRowMenuId(null); void onAction(inst.status === 'running' ? 'stop' : 'run', [inst.dbId], inst.status === 'running' ? '关闭' : '启动'); }} />
                              <RowMenuItem label="重启云机" onClick={() => { setRowMenuId(null); void onAction('reboot', [inst.dbId], '重启'); }} />
                              <RowMenuItem label="一键新机" onClick={() => { setRowMenuId(null); void onAction('replace_devinfo', [inst.dbId], '一键新机'); }} />
                              <RowMenuItem label="克隆云机" onClick={() => onOpenBatchOp('clone', [inst])} />
                              <RowMenuItem label="执行命令 (Shell)" onClick={() => onOpenBatchOp('shell', [inst])} />
                              <RowMenuItem
                                label="复制官方 MCP 配置 (SSE)"
                                onClick={() => {
                                  setRowMenuId(null);
                                  const snippet = buildVmosMcpConfigSnippet(hostBaseUrl, inst);
                                  void onCopyText(
                                    snippet,
                                    `「${inst.userName}」VMOS 原生 MCP SSE 配置`
                                  );
                                }}
                              />
                              <RowMenuItem label="修改位置 (GPS)" onClick={() => onOpenBatchOp('gps', [inst])} />
                              <RowMenuItem label="修改系统属性" onClick={() => onOpenBatchOp('prop', [inst])} />
                              <RowMenuItem label="重置云机" onClick={() => { setRowMenuId(null); void onAction('reset', [inst.dbId], '重置'); }} />
                              <RowMenuItem label="删除云机" danger onClick={() => { setRowMenuId(null); onConfirmDelete([inst.dbId]); }} />
                            </div>
                          )}
                        </div>
                      </div>
                    </td>
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}

function RowMenuItem({ label, onClick, danger }: { label: string; onClick: () => void; danger?: boolean }) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={`w-full px-3 py-1.5 text-left hover:bg-[var(--bg-subtle)] cursor-pointer ${
        danger ? 'text-[var(--danger)]' : 'text-[var(--text)]'
      }`}
    >
      {label}
    </button>
  );
}
