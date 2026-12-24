import { useEffect, useLayoutEffect, useRef, useState, type Dispatch, type SetStateAction } from 'react';
import { createPortal } from 'react-dom';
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
  const triggerRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const menuRef = useRef<HTMLDivElement | null>(null);
  const [menuPos, setMenuPos] = useState<{ top: number; left: number } | null>(null);

  const activeInst = rowMenuId ? instances.find((i) => i.dbId === rowMenuId) ?? null : null;

  useLayoutEffect(() => {
    if (!rowMenuId || !activeInst) {
      setMenuPos(null);
      return;
    }
    const trigger = triggerRefs.current[rowMenuId];
    if (!trigger) {
      setMenuPos(null);
      return;
    }
    const rect = trigger.getBoundingClientRect();
    const menuEl = menuRef.current;
    const menuWidth = menuEl?.offsetWidth || 192;
    const menuHeight = menuEl?.offsetHeight || 360;
    const spaceBelow = window.innerHeight - rect.bottom;
    const shouldFlipUp = spaceBelow < menuHeight + 8 && rect.top > menuHeight + 8;
    const top = shouldFlipUp
      ? Math.max(8, rect.top - menuHeight - 4)
      : Math.min(Math.max(8, rect.bottom + 4), Math.max(8, window.innerHeight - menuHeight - 8));
    const left = Math.max(
      8,
      Math.min(rect.right - menuWidth, window.innerWidth - menuWidth - 8)
    );
    setMenuPos({ top, left });
  }, [rowMenuId, activeInst]);

  useEffect(() => {
    if (!rowMenuId) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        e.preventDefault();
        setRowMenuId(null);
      }
    };
    const onResize = () => setRowMenuId(null);
    const onScroll = (e: Event) => {
      if (menuRef.current && e.target instanceof Node && menuRef.current.contains(e.target)) {
        return;
      }
      setRowMenuId(null);
    };
    window.addEventListener('keydown', onKeyDown, true);
    window.addEventListener('resize', onResize);
    window.addEventListener('scroll', onScroll, true);
    return () => {
      window.removeEventListener('keydown', onKeyDown, true);
      window.removeEventListener('resize', onResize);
      window.removeEventListener('scroll', onScroll, true);
    };
  }, [rowMenuId, setRowMenuId]);

  return (
    <div className="xiya-card-elevated overflow-hidden">
      {instances.length > 0 && (
        <div className="flex items-center justify-end px-3 py-1 text-[10px] text-[var(--muted)] border-b border-[var(--border)]/50 bg-[var(--bg-subtle)]/40 xl:hidden">
          表格支持横向滚动查看更多列 →
        </div>
      )}
      <div className="overflow-x-auto">
        <table className="xiya-table w-full min-w-[1160px] text-left border-collapse text-xs">
          <thead>
            <tr className="border-b border-[var(--border)] bg-[var(--bg-elevated)] text-[var(--muted)]">
              <th className="py-2.5 px-3 w-8 whitespace-nowrap">
                <input
                  type="checkbox"
                  checked={
                    instances.length > 0 &&
                    instances.every((i) => selectedIds.includes(i.dbId))
                  }
                  onChange={(e) => (e.target.checked ? onSelectAllVisible() : setSelectedIds([]))}
                />
              </th>
              <th className="py-2.5 px-2 font-medium cursor-pointer whitespace-nowrap" onClick={() => onToggleSort('userName')}>
                云机名称 <ArrowUpDown className="w-3 h-3 inline ml-0.5 opacity-60" />
              </th>
              <th className="py-2.5 px-2 font-medium whitespace-nowrap">云机ID</th>
              <th className="py-2.5 px-2 font-medium whitespace-nowrap">类型</th>
              <th className="py-2.5 px-2 font-medium whitespace-nowrap">ADB端口</th>
              <th className="py-2.5 px-2 font-medium cursor-pointer whitespace-nowrap" onClick={() => onToggleSort('status')}>
                状态
              </th>
              <th className="py-2.5 px-2 font-medium whitespace-nowrap">机型 / Android</th>
              <th className="py-2.5 px-2 font-medium w-[230px] min-w-[200px] max-w-[260px] whitespace-nowrap">代理节点（点击快选）</th>
              <th className="py-2.5 px-2 font-medium w-[160px] min-w-[140px] max-w-[180px] whitespace-nowrap">镜像版本</th>
              <th className="py-2.5 px-2 font-medium cursor-pointer whitespace-nowrap" onClick={() => onToggleSort('createdAt')}>
                创建时间
              </th>
              <th className="py-2.5 px-3 font-medium text-right whitespace-nowrap sticky right-0 z-[12] bg-[var(--bg-elevated)] border-l border-[var(--border)]/60">
                操作
              </th>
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
                  <tr key={inst.dbId} className="group border-b border-[var(--border)]/60 hover:bg-[var(--bg-subtle)]/40">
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
                    <td className="py-2 px-2 w-[230px] min-w-[200px] max-w-[260px]">
                      <div className="flex items-center gap-1.5 min-w-0 max-w-[240px]">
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
                    <td className="py-2 px-2 w-[160px] min-w-[140px] max-w-[180px]">
                      <div
                        className="w-[150px] max-w-[160px] truncate font-mono text-[10px] text-[var(--muted)]"
                        title={inst.image || '-'}
                      >
                        {inst.image ? (
                          <button
                            type="button"
                            className="block w-full max-w-[160px] truncate text-left font-mono text-[10px] text-[var(--muted)] hover:text-[var(--text)] hover:underline cursor-pointer"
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
                    <td className="py-2 px-3 whitespace-nowrap text-right sticky right-0 z-[1] bg-[var(--bg-elevated)] border-l border-[var(--border)]/60">
                      <div className="inline-flex items-center gap-1" data-row-menu>
                        <button
                          type="button"
                          className="xiya-btn xiya-btn-secondary py-1 px-2 text-[11px] cursor-pointer"
                          onClick={() => onOpenWorkbench(inst.dbId)}
                        >
                          <Smartphone className="w-3 h-3" />
                          实时投屏
                        </button>
                        <button
                          ref={(el) => {
                            triggerRefs.current[inst.dbId] = el;
                          }}
                          type="button"
                          aria-label="更多操作"
                          aria-haspopup="menu"
                          aria-expanded={rowMenuId === inst.dbId}
                          className="xiya-btn xiya-btn-ghost p-1 cursor-pointer"
                          onClick={() => setRowMenuId(rowMenuId === inst.dbId ? null : inst.dbId)}
                        >
                          <MoreHorizontal className="w-4 h-4" />
                        </button>
                      </div>
                    </td>
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </div>
      {activeInst &&
        createPortal(
          <div
            ref={menuRef}
            data-row-menu
            role="menu"
            style={{
              position: 'fixed',
              top: menuPos?.top ?? -9999,
              left: menuPos?.left ?? -9999,
              visibility: menuPos ? 'visible' : 'hidden'
            }}
            className="z-[60] w-48 max-h-[calc(100vh-16px)] overflow-y-auto rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] shadow-2xl py-1 text-left text-xs"
          >
            <RowMenuItem label="高级代理 / 中转链" onClick={() => { setRowMenuId(null); onOpenProxyModal(activeInst); }} />
            <RowMenuItem label={activeInst.status === 'running' ? '关闭云机' : '启动云机'} onClick={() => { setRowMenuId(null); void onAction(activeInst.status === 'running' ? 'stop' : 'run', [activeInst.dbId], activeInst.status === 'running' ? '关闭' : '启动'); }} />
            <RowMenuItem label="重启云机" onClick={() => { setRowMenuId(null); void onAction('reboot', [activeInst.dbId], '重启'); }} />
            <RowMenuItem label="一键新机" onClick={() => { setRowMenuId(null); void onAction('replace_devinfo', [activeInst.dbId], '一键新机'); }} />
            <RowMenuItem label="克隆云机" onClick={() => onOpenBatchOp('clone', [activeInst])} />
            <RowMenuItem label="执行命令 (Shell)" onClick={() => onOpenBatchOp('shell', [activeInst])} />
            <RowMenuItem
              label="复制官方 MCP 配置 (SSE)"
              onClick={() => {
                setRowMenuId(null);
                const snippet = buildVmosMcpConfigSnippet(hostBaseUrl, activeInst);
                void onCopyText(
                  snippet,
                  `「${activeInst.userName}」VMOS 原生 MCP SSE 配置`
                );
              }}
            />
            <RowMenuItem label="修改位置 (GPS)" onClick={() => onOpenBatchOp('gps', [activeInst])} />
            <RowMenuItem label="修改系统属性" onClick={() => onOpenBatchOp('prop', [activeInst])} />
            <RowMenuItem label="重置云机" onClick={() => { setRowMenuId(null); void onAction('reset', [activeInst.dbId], '重置'); }} />
            <RowMenuItem label="删除云机" danger onClick={() => { setRowMenuId(null); onConfirmDelete([activeInst.dbId]); }} />
          </div>,
          document.body
        )}
    </div>
  );
}

function RowMenuItem({ label, onClick, danger }: { label: string; onClick: () => void; danger?: boolean }) {
  return (
    <button
      type="button"
      role="menuitem"
      onClick={onClick}
      className={`w-full px-3 py-1.5 text-left hover:bg-[var(--bg-subtle)] cursor-pointer ${
        danger ? 'text-[var(--danger)]' : 'text-[var(--text)]'
      }`}
    >
      {label}
    </button>
  );
}
