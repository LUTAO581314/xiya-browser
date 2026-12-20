import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { AlertTriangle, Loader2, Plus, RefreshCw, Server } from 'lucide-react';
import type { ProxyView } from '../../types';
import CreateEdgeInstanceModal from './CreateEdgeInstanceModal';
import { EdgeBatchOpsModal, type BatchOpMode } from './EdgeBatchOpsModal';
import { EdgeStreamWorkbench } from './EdgeStreamWorkbench';
import EdgeProxyModal from './EdgeProxyModal';
import type { ProxyFilter, SortKey, StatusFilter, TypeFilter, ViewMode } from './devices/types';
import {
  EdgeAssignProxyModal,
  EdgeDeleteConfirmModal,
  EdgeStopProxyConfirmModal
} from './devices/EdgeConfirmModals';
import { EdgeHostHeader } from './devices/EdgeHostHeader';
import { EdgeHostModal } from './devices/EdgeHostModal';
import { EdgeInstanceGrid } from './devices/EdgeInstanceGrid';
import { EdgeInstanceTable } from './devices/EdgeInstanceTable';
import { EdgeToolbar } from './devices/EdgeToolbar';
import { useEdgeInstances } from './devices/useEdgeInstances';
import { useEdgeProxyActions } from './devices/useEdgeProxyActions';
import {
  computeK30ProxyStatus,
  extractHostIp,
  type K30InstanceView,
  type K30ProxyStatusView
} from './edgeUtils';

interface EdgeDevicesViewProps {
  proxies: ProxyView[];
  onNotify?: (msg: string, tone?: 'info' | 'success' | 'error') => void;
  onOpenRelay?: () => void;
}

export function EdgeDevicesView({ proxies, onNotify, onOpenRelay }: EdgeDevicesViewProps) {
  const notify = useCallback(
    (msg: string, tone: 'info' | 'success' | 'error' = 'info') => {
      onNotify?.(msg, tone);
    },
    [onNotify]
  );

  const {
    hosts, initialLoadingHosts, relayHostsInfo, relayStatus, setActiveHostId, overview, instances, loadingOverview, hostError,
    vpnNodes, globalDefault, thumbnails, loadingThumbs, busyKey, busyProxyIds, setBusyProxyIds,
    proxyProbes, setProxyProbes, probingIds, setProbingIds, activeHost, defaultBypassIps,
    loadMeta, loadHosts, loadOverview, refreshThumbnails, autoRefreshThumbnails, handleAction, clearProbeDisplay, isProbeCurrent,
    beginBindProbe, resetProbe, scheduleProbe, hostModalOpen, setHostModalOpen, editingHost,
    hostFormName, setHostFormName, hostFormUrl, setHostFormUrl, hostFormNote, setHostFormNote,
    hostFormShare, setHostFormShare, savingHost, openAddHost, openEditHost, handleSaveHost,
    handleDeleteHost, setHostRelayShare
  } = useEdgeInstances(notify);

  // Filters & view
  const [search, setSearch] = useState('');
  const [statusFilter, setStatusFilter] = useState<StatusFilter>('all');
  const [typeFilter, setTypeFilter] = useState<TypeFilter>('all');
  const [proxyFilter, setProxyFilter] = useState<ProxyFilter>('all');
  const [sortKey, setSortKey] = useState<SortKey>('userName');
  const [sortAsc, setSortAsc] = useState(true);
  const [viewMode, setViewMode] = useState<ViewMode>('table');
  const [selectedIds, setSelectedIds] = useState<string[]>([]);

  // Menus & modals
  const [batchMenuOpen, setBatchMenuOpen] = useState(false);
  const batchMenuRef = useRef<HTMLDivElement>(null);
  const [rowMenuId, setRowMenuId] = useState<string | null>(null);

  const [createModalOpen, setCreateModalOpen] = useState(false);
  const [proxyModalTarget, setProxyModalTarget] = useState<K30InstanceView | null>(null);
  const [workbenchOpen, setWorkbenchOpen] = useState(false);
  const [workbenchDbIds, setWorkbenchDbIds] = useState<string[]>([]);
  const [workbenchGroupControl, setWorkbenchGroupControl] = useState(false);
  const [batchOpMode, setBatchOpMode] = useState<BatchOpMode | null>(null);
  const [batchOpTargets, setBatchOpTargets] = useState<K30InstanceView[]>([]);
  const [confirmStopProxyIds, setConfirmStopProxyIds] = useState<string[] | null>(null);
  const [confirmDeleteIds, setConfirmDeleteIds] = useState<string[] | null>(null);
  const [assignAllOpen, setAssignAllOpen] = useState(false);
  const [assignMode, setAssignMode] = useState<'single' | 'roundRobin'>('roundRobin');

  const {
    bindProxyToPhone,
    bindVpnToPhone,
    handleStopProxyConfirmed,
    handleApplyGlobal,
    handleRoundRobinAssign
  } = useEdgeProxyActions({
    proxies,
    vpnNodes,
    globalDefault,
    activeHost,
    defaultBypassIps,
    loadOverview,
    scheduleProbe,
    beginBindProbe,
    isProbeCurrent,
    clearProbeDisplay,
    resetProbe,
    setBusyProxyIds,
    setProxyProbes,
    setProbingIds,
    setConfirmStopProxyIds,
    setAssignAllOpen,
    assignMode,
    notify
  });

  const filteredInstances = useMemo(() => {
    const kw = search.trim().toLowerCase();
    const list = instances.filter((inst) => {
      if (statusFilter === 'running' && inst.status !== 'running') return false;
      if (statusFilter === 'stopped' && inst.status !== 'stopped' && inst.status !== 'exited') {
        return false;
      }
      if (typeFilter === 'real' && inst.deviceType !== 'real') return false;
      if (typeFilter === 'virtual' && inst.deviceType === 'real') return false;
      if (proxyFilter === 'bound' && !inst.proxyLabel) return false;
      if (proxyFilter === 'unbound' && inst.proxyLabel) return false;
      if (kw) {
        const hay = `${inst.userName} ${inst.dbId} ${inst.ip} ${inst.adbPort} ${inst.adiName} ${inst.proxyLabel}`.toLowerCase();
        if (!hay.includes(kw)) return false;
      }
      return true;
    });
    return [...list].sort((a, b) => {
      const av = (a[sortKey] ?? '').toLowerCase();
      const bv = (b[sortKey] ?? '').toLowerCase();
      return sortAsc ? av.localeCompare(bv) : bv.localeCompare(av);
    });
  }, [instances, search, statusFilter, typeFilter, proxyFilter, sortKey, sortAsc]);

  const selectedInstances = useMemo(
    () => instances.filter((i) => selectedIds.includes(i.dbId)),
    [instances, selectedIds]
  );

  const proxyStatusByDbId = useMemo(() => {
    const map: Record<string, K30ProxyStatusView> = {};
    for (const inst of instances) {
      if (!inst.proxyLabel) continue;
      map[inst.dbId] = computeK30ProxyStatus(proxyProbes[inst.dbId], {
        engineType: inst.proxyEngineType,
        appliedRev: inst.proxyAppliedRev,
        protocol: inst.proxyType,
        proxyRaw: inst.proxyRaw
      });
    }
    return map;
  }, [instances, proxyProbes]);

  const hostIp = activeHost ? extractHostIp(activeHost.baseUrl) : '';

  const toggleSort = (key: SortKey) => {
    if (sortKey === key) {
      setSortAsc((v) => !v);
    } else {
      setSortKey(key);
      setSortAsc(true);
    }
  };

  const toggleSelect = (dbId: string) => {
    setSelectedIds((prev) =>
      prev.includes(dbId) ? prev.filter((id) => id !== dbId) : [...prev, dbId]
    );
  };

  const selectAllVisible = () => {
    setSelectedIds(filteredInstances.map((i) => i.dbId));
  };

  const invertSelection = () => {
    const visible = filteredInstances.map((i) => i.dbId);
    setSelectedIds(visible.filter((id) => !selectedIds.includes(id)));
  };

  const copyText = async (text: string, label: string) => {
    try {
      await navigator.clipboard.writeText(text);
      notify(`已复制${label}`, 'success');
    } catch {
      notify('复制失败，请检查剪贴板权限', 'error');
    }
  };

  const openWorkbench = (dbIds: string[], groupControl: boolean) => {
    setWorkbenchDbIds(dbIds);
    setWorkbenchGroupControl(groupControl);
    setWorkbenchOpen(true);
  };

  const refreshAll = () => {
    void loadMeta();
    if (activeHost) void loadOverview(activeHost.id);
  };

  const handleBatchProbe = (dbIds: string[]) => {
    if (!activeHost) {
      notify('请先选择 K30 宿主机', 'info');
      return;
    }
    const targets = dbIds.filter((dbId) =>
      instances.some((inst) => inst.dbId === dbId && Boolean(inst.proxyLabel))
    );
    if (targets.length === 0) {
      notify('没有已绑定代理的云机可拨测', 'info');
      return;
    }
    for (const dbId of targets) {
      scheduleProbe(activeHost.id, dbId, { force: true });
    }
    notify(`已加入批量出网拨测队列（${targets.length} 台，最大并发 2）`, 'info');
  };

  const openBatchOp = (mode: BatchOpMode, targets: K30InstanceView[]) => {
    setBatchMenuOpen(false);
    setRowMenuId(null);
    if (targets.length === 0) {
      notify('请先勾选至少一台云手机', 'info');
      return;
    }
    setBatchOpTargets(targets);
    setBatchOpMode(mode);
  };

  useEffect(() => {
    const onClickOutside = (e: MouseEvent) => {
      if (batchMenuRef.current && !batchMenuRef.current.contains(e.target as Node)) {
        setBatchMenuOpen(false);
      }
      if (!(e.target as HTMLElement)?.closest('[data-row-menu]')) {
        setRowMenuId(null);
      }
    };
    window.addEventListener('mousedown', onClickOutside);
    return () => window.removeEventListener('mousedown', onClickOutside);
  }, []);

  useEffect(() => {
    if (viewMode !== 'grid' || instances.length === 0) return;
    if (Object.keys(thumbnails).length > 0) return;
    void autoRefreshThumbnails(instances);
  }, [viewMode, activeHost?.id, instances, thumbnails, autoRefreshThumbnails]);

  if (initialLoadingHosts && hosts.length === 0) {
    return (
      <div className="py-12 flex items-center justify-center">
        <div className="xiya-card-elevated max-w-md w-full p-8 text-center space-y-3">
          <Loader2 className="w-6 h-6 mx-auto animate-spin text-[var(--accent)]" />
          <div className="text-sm font-medium text-[var(--text)]">正在读取宿主机配置…</div>
          <p className="text-xs text-[var(--muted)]">正在检测本机 K30 宿主机与团队共享中继，请稍候。</p>
        </div>
      </div>
    );
  }

  if (!initialLoadingHosts && hosts.length === 0) {
    return (
      <div className="py-12 flex items-center justify-center">
        <div className="xiya-card-elevated max-w-md w-full p-8 text-center space-y-4">
          <div className="mx-auto w-12 h-12 rounded-2xl flex items-center justify-center bg-[var(--bg-subtle)] text-[var(--accent)]">
            <Server className="w-6 h-6" />
          </div>
          <div className="space-y-1">
            <h2 className="text-base font-semibold text-[var(--text)]">接入第一台 VMOS Edge K30</h2>
            <p className="text-xs text-[var(--muted)]">
              配置局域网内 K30 边缘实机地址（如 http://192.168.1.106:18182），即可统一管理虚拟 Android 云手机与一机一 IP 透明代理。
            </p>
            <p className="text-xs text-[var(--muted)]">
              团队成员无需填写局域网 IP，等待宿主机开启「通过 Team Server 反向中继共享」且反向中继在线后点击刷新即可
            </p>
          </div>
          {relayHostsInfo?.upgradeRequired && (
            <div className="rounded-lg border border-[var(--warning)]/40 bg-[var(--warning-soft)] px-3 py-2 text-xs text-[var(--warning)] flex items-start gap-2 text-left">
              <AlertTriangle className="w-4 h-4 shrink-0 mt-0.5" />
              <span>
                {relayHostsInfo.message || '团队服务版本过低，请升级 Team Server 后刷新团队共享宿主机。'}
              </span>
            </div>
          )}
          <div className="flex flex-wrap items-center justify-center gap-2">
            <button type="button" className="xiya-btn xiya-btn-primary cursor-pointer" onClick={openAddHost}>
              <Plus className="w-4 h-4" />
              添加宿主机
            </button>
            <button
              type="button"
              className="xiya-btn xiya-btn-secondary cursor-pointer"
              onClick={() => void loadHosts()}
            >
              <RefreshCw className="w-4 h-4" />
              刷新团队共享
            </button>
          </div>
        </div>
        {hostModalOpen && (
          <EdgeHostModal
            editing={editingHost}
            name={hostFormName}
            url={hostFormUrl}
            note={hostFormNote}
            shareViaRelay={hostFormShare}
            saving={savingHost}
            onName={setHostFormName}
            onUrl={setHostFormUrl}
            onNote={setHostFormNote}
            onShareViaRelay={setHostFormShare}
            onCancel={() => setHostModalOpen(false)}
            onSave={() => void handleSaveHost()}
          />
        )}
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-3 min-w-0">
      {/* 顶部宿主机与 KPI 栏 */}
      <EdgeHostHeader
        hosts={hosts}
        activeHost={activeHost}
        loadingOverview={loadingOverview}
        overview={overview}
        instances={instances}
        globalDefault={globalDefault}
        selectedIds={selectedIds}
        busyKey={busyKey}
        hostError={hostError}
        relayHostsInfo={relayHostsInfo}
        relayStatus={relayStatus}
        onSelectHost={setActiveHostId}
        onAddHost={openAddHost}
        onEditHost={openEditHost}
        onDeleteHost={handleDeleteHost}
        onApplyGlobal={handleApplyGlobal}
        onToggleShare={(share) => {
          if (activeHost) void setHostRelayShare(activeHost, share);
        }}
        onOpenRelay={onOpenRelay}
      />

      {/* VMOS 风格选择与批量操作栏 */}
      <EdgeToolbar
        instances={instances}
        selectedInstances={selectedInstances}
        selectedIds={selectedIds}
        setSelectedIds={setSelectedIds}
        filteredInstances={filteredInstances}
        onSelectAllVisible={selectAllVisible}
        onInvertSelection={invertSelection}
        search={search}
        onSearchChange={setSearch}
        typeFilter={typeFilter}
        onTypeFilterChange={setTypeFilter}
        statusFilter={statusFilter}
        onStatusFilterChange={setStatusFilter}
        proxyFilter={proxyFilter}
        onProxyFilterChange={setProxyFilter}
        viewMode={viewMode}
        onViewModeChange={setViewMode}
        loadingThumbs={loadingThumbs}
        onRefreshThumbnails={refreshThumbnails}
        loadingOverview={loadingOverview}
        onRefresh={refreshAll}
        onOpenCreate={() => {
          if (activeHost?.mode === 'team_relay') {
            notify('团队中继宿主机暂不支持在本机创建云手机，请在宿主端操作', 'info');
            return;
          }
          setCreateModalOpen(true);
        }}
        batchMenuOpen={batchMenuOpen}
        setBatchMenuOpen={setBatchMenuOpen}
        batchMenuRef={batchMenuRef}
        onAction={handleAction}
        onOpenBatchOp={openBatchOp}
        setConfirmDeleteIds={setConfirmDeleteIds}
        setConfirmStopProxyIds={setConfirmStopProxyIds}
        setAssignAllOpen={setAssignAllOpen}
        onApplyGlobal={handleApplyGlobal}
        globalDefault={globalDefault}
        hostIp={hostIp}
        onCopyText={copyText}
        notify={notify}
        onOpenWorkbench={openWorkbench}
        onBatchProbe={handleBatchProbe}
      />

      {/* 列表视图（对齐 VMOS 完整列 + 行内节点下拉选择） */}
      {viewMode === 'table' ? (
        <EdgeInstanceTable
          instances={filteredInstances}
          loadingOverview={loadingOverview}
          selectedIds={selectedIds}
          setSelectedIds={setSelectedIds}
          onToggleSelect={toggleSelect}
          onSelectAllVisible={selectAllVisible}
          onToggleSort={toggleSort}
          proxies={proxies}
          vpnNodes={vpnNodes}
          globalDefault={globalDefault}
          hostId={activeHost?.id ?? ''}
          hostBaseUrl={activeHost?.baseUrl ?? ''}
          hostIp={hostIp}
          proxyProbes={proxyProbes}
          probingIds={probingIds}
          busyProxyIds={busyProxyIds}
          rowMenuId={rowMenuId}
          setRowMenuId={setRowMenuId}
          onBindProxy={bindProxyToPhone}
          onBindVpn={bindVpnToPhone}
          onClearProxy={(dbId) => setConfirmStopProxyIds([dbId])}
          scheduleProbe={scheduleProbe}
          onOpenWorkbench={(dbId) => openWorkbench([dbId], false)}
          onOpenProxyModal={setProxyModalTarget}
          onAction={handleAction}
          onOpenBatchOp={openBatchOp}
          onCopyText={copyText}
          onConfirmDelete={(dbIds) => setConfirmDeleteIds(dbIds)}
        />
      ) : (
        /* 实时缩略图宫格视图 */
        <EdgeInstanceGrid
          instances={filteredInstances}
          thumbnails={thumbnails}
          selectedIds={selectedIds}
          onToggleSelect={toggleSelect}
          proxies={proxies}
          vpnNodes={vpnNodes}
          globalDefault={globalDefault}
          hostId={activeHost?.id ?? ''}
          proxyProbes={proxyProbes}
          probingIds={probingIds}
          busyProxyIds={busyProxyIds}
          scheduleProbe={scheduleProbe}
          onBindProxy={bindProxyToPhone}
          onBindVpn={bindVpnToPhone}
          onClearProxy={(dbId) => setConfirmStopProxyIds([dbId])}
          onOpenWorkbench={(dbId) => openWorkbench([dbId], false)}
          onOpenProxyModal={setProxyModalTarget}
          onAction={handleAction}
        />
      )}

      {/* 子弹窗 / 抽屉 */}
      {hostModalOpen && (
        <EdgeHostModal
          editing={editingHost}
          name={hostFormName}
          url={hostFormUrl}
          note={hostFormNote}
          shareViaRelay={hostFormShare}
          saving={savingHost}
          onName={setHostFormName}
          onUrl={setHostFormUrl}
          onNote={setHostFormNote}
          onShareViaRelay={setHostFormShare}
          onCancel={() => setHostModalOpen(false)}
          onSave={() => void handleSaveHost()}
        />
      )}

      <CreateEdgeInstanceModal
        open={createModalOpen}
        hostId={activeHost?.id ?? ''}
        hostOffline={Boolean(hostError) || (overview !== null && !overview.online)}
        images={overview?.images ?? []}
        adiList={overview?.adiList ?? []}
        onClose={() => setCreateModalOpen(false)}
        onCreated={() => {
          setCreateModalOpen(false);
          if (activeHost) void loadOverview(activeHost.id);
        }}
        onNotify={notify}
      />

      <EdgeProxyModal
        open={proxyModalTarget !== null}
        hostId={activeHost?.id ?? ''}
        hostBaseUrl={activeHost?.baseUrl ?? ''}
        instance={proxyModalTarget}
        proxies={proxies}
        vpnNodes={vpnNodes}
        onClose={() => setProxyModalTarget(null)}
        onUpdated={() => {
          if (activeHost && proxyModalTarget) {
            resetProbe(activeHost.id, proxyModalTarget.dbId);
          }
          if (activeHost) void loadOverview(activeHost.id);
        }}
        onProbeRequest={(targetDbId, label) => {
          if (!activeHost) return false;
          scheduleProbe(activeHost.id, targetDbId, {
            announce: true,
            force: true,
            label
          });
          return true;
        }}
        onNotify={notify}
      />

      <EdgeStreamWorkbench
        open={workbenchOpen}
        hostId={activeHost?.id ?? ''}
        instances={instances}
        proxyStatusByDbId={proxyStatusByDbId}
        initialDbIds={workbenchDbIds}
        initialGroupControl={workbenchGroupControl}
        onClose={() => setWorkbenchOpen(false)}
        onOpenProxy={(inst) => {
          setWorkbenchOpen(false);
          setProxyModalTarget(inst);
        }}
        onAction={(action, dbId) => handleAction(action, [dbId], action)}
        onNotify={notify}
      />

      <EdgeBatchOpsModal
        mode={batchOpMode}
        hostId={activeHost?.id}
        targets={batchOpTargets}
        onClose={() => setBatchOpMode(null)}
        onDone={() => {
          if (activeHost) void loadOverview(activeHost.id);
        }}
        onNotify={notify}
      />

      {/* 一键分配节点弹窗 */}
      {assignAllOpen && (
        <EdgeAssignProxyModal
          selectedIds={selectedIds}
          instances={instances}
          assignMode={assignMode}
          onAssignModeChange={setAssignMode}
          onClose={() => setAssignAllOpen(false)}
          onAssign={() => void handleRoundRobinAssign(selectedIds.length ? selectedInstances : instances)}
        />
      )}

      {/* Fail-open 停止代理二次确认 */}
      {confirmStopProxyIds && (
        <EdgeStopProxyConfirmModal
          dbIds={confirmStopProxyIds}
          onCancel={() => setConfirmStopProxyIds(null)}
          onConfirm={() => void handleStopProxyConfirmed(confirmStopProxyIds)}
        />
      )}

      {/* 删除确认 */}
      {confirmDeleteIds && (
        <EdgeDeleteConfirmModal
          count={confirmDeleteIds.length}
          onCancel={() => setConfirmDeleteIds(null)}
          onConfirm={() => {
            const ids = confirmDeleteIds;
            setConfirmDeleteIds(null);
            setSelectedIds([]);
            void handleAction('delete', ids, '删除');
          }}
        />
      )}
    </div>
  );
}
