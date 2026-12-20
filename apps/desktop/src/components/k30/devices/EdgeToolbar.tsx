import type { Dispatch, ReactNode, RefObject, SetStateAction } from 'react';
import {
  ChevronDown,
  ClipboardCopy,
  Copy,
  LayoutGrid,
  List,
  Loader2,
  MapPin,
  Package,
  Play,
  Plus,
  Radio,
  RefreshCw,
  RotateCw,
  Search,
  Server,
  ShieldOff,
  Sliders,
  Smartphone,
  Square,
  Star,
  Terminal,
  Trash2,
  Upload
} from 'lucide-react';
import type { K30GlobalDefaultProxy } from '../../../utils/vpnParser';
import type { BatchOpMode } from '../EdgeBatchOpsModal';
import type { K30InstanceAction, K30InstanceView } from '../edgeUtils';
import type {
  EdgeNotify,
  ProxyFilter,
  StatusFilter,
  TypeFilter,
  ViewMode
} from './types';

interface EdgeToolbarProps {
  instances: K30InstanceView[];
  selectedInstances: K30InstanceView[];
  selectedIds: string[];
  setSelectedIds: Dispatch<SetStateAction<string[]>>;
  filteredInstances: K30InstanceView[];
  onSelectAllVisible: () => void;
  onInvertSelection: () => void;
  search: string;
  onSearchChange: (value: string) => void;
  typeFilter: TypeFilter;
  onTypeFilterChange: (value: TypeFilter) => void;
  statusFilter: StatusFilter;
  onStatusFilterChange: (value: StatusFilter) => void;
  proxyFilter: ProxyFilter;
  onProxyFilterChange: (value: ProxyFilter) => void;
  viewMode: ViewMode;
  onViewModeChange: (mode: ViewMode) => void;
  loadingThumbs: boolean;
  onRefreshThumbnails: (list: K30InstanceView[]) => void | Promise<void>;
  loadingOverview: boolean;
  onRefresh: () => void;
  onOpenCreate: () => void;
  batchMenuOpen: boolean;
  setBatchMenuOpen: Dispatch<SetStateAction<boolean>>;
  batchMenuRef: RefObject<HTMLDivElement>;
  onAction: (action: K30InstanceAction, dbIds: string[], label: string) => void | Promise<void>;
  onOpenBatchOp: (mode: BatchOpMode, targets: K30InstanceView[]) => void;
  setConfirmDeleteIds: Dispatch<SetStateAction<string[] | null>>;
  setConfirmStopProxyIds: Dispatch<SetStateAction<string[] | null>>;
  setAssignAllOpen: Dispatch<SetStateAction<boolean>>;
  onApplyGlobal: (targetIds: string[]) => void | Promise<void>;
  globalDefault: K30GlobalDefaultProxy | null;
  hostIp: string;
  onCopyText: (text: string, label: string) => void | Promise<void>;
  notify: EdgeNotify;
  onOpenWorkbench: (dbIds: string[], groupControl: boolean) => void;
  onBatchProbe: (dbIds: string[]) => void;
}

export function EdgeToolbar({
  instances,
  selectedInstances,
  selectedIds,
  setSelectedIds,
  filteredInstances,
  onSelectAllVisible,
  onInvertSelection,
  search,
  onSearchChange,
  typeFilter,
  onTypeFilterChange,
  statusFilter,
  onStatusFilterChange,
  proxyFilter,
  onProxyFilterChange,
  viewMode,
  onViewModeChange,
  loadingThumbs,
  onRefreshThumbnails,
  loadingOverview,
  onRefresh,
  onOpenCreate,
  batchMenuOpen,
  setBatchMenuOpen,
  batchMenuRef,
  onAction,
  onOpenBatchOp,
  setConfirmDeleteIds,
  setConfirmStopProxyIds,
  setAssignAllOpen,
  onApplyGlobal,
  globalDefault,
  hostIp,
  onCopyText,
  notify,
  onOpenWorkbench,
  onBatchProbe
}: EdgeToolbarProps) {
  const batchProbeTargets = (selectedIds.length > 0 ? selectedInstances : instances)
    .filter((inst) => Boolean(inst.proxyLabel))
    .map((inst) => inst.dbId);
  return (
    <div className="xiya-card-elevated px-3 py-2 flex flex-wrap items-center justify-between gap-2 text-xs">
      <div className="flex flex-wrap items-center gap-2">
        <button type="button" className="hover:text-[var(--accent)] cursor-pointer" onClick={onSelectAllVisible}>
          全选
        </button>
        <button type="button" className="hover:text-[var(--accent)] cursor-pointer" onClick={onInvertSelection}>
          反选
        </button>
        <span className="font-mono text-[var(--accent)] font-medium">{selectedIds.length} 已选</span>
        {selectedIds.length > 0 && (
          <button
            type="button"
            className="text-[var(--muted)] hover:text-[var(--text)] cursor-pointer"
            onClick={() => setSelectedIds([])}
          >
            取消选择
          </button>
        )}

        {/* 批量操作下拉菜单 */}
        <div className="relative" ref={batchMenuRef}>
          <button
            type="button"
            className="xiya-btn xiya-btn-secondary py-1 px-2.5 text-xs cursor-pointer"
            onClick={() => setBatchMenuOpen((v) => !v)}
          >
            <Sliders className="w-3.5 h-3.5" />
            批量操作
            <ChevronDown className="w-3.5 h-3.5" />
          </button>
          {batchMenuOpen && (
            <div className="absolute left-0 top-full mt-1.5 z-40 w-[440px] max-w-[90vw] rounded-xl border border-[var(--border)] bg-[var(--bg-elevated)] shadow-2xl p-3 space-y-2.5">
              <div className="flex items-center justify-between gap-2 text-[11px] text-[var(--muted)]">
                <span>
                  作用于：{selectedIds.length > 0 ? `已选 ${selectedIds.length} 台云手机` : '当前未勾选云手机'}
                </span>
                {selectedIds.length === 0 && instances.some((i) => i.status === 'running') && (
                  <button
                    type="button"
                    className="text-[var(--accent)] hover:underline cursor-pointer font-medium"
                    onClick={() =>
                      setSelectedIds(
                        instances.filter((i) => i.status === 'running').map((i) => i.dbId)
                      )
                    }
                  >
                    一键全选运行中（{instances.filter((i) => i.status === 'running').length} 台）
                  </button>
                )}
              </div>
              <MenuGroup title="生命周期">
                <MenuBtn icon={<Play className="w-3.5 h-3.5" />} label="启动云机" onClick={() => { setBatchMenuOpen(false); void onAction('run', selectedIds, '启动'); }} disabled={selectedIds.length === 0} />
                <MenuBtn icon={<RotateCw className="w-3.5 h-3.5" />} label="重启云机" onClick={() => { setBatchMenuOpen(false); void onAction('reboot', selectedIds, '重启'); }} disabled={selectedIds.length === 0} />
                <MenuBtn icon={<Square className="w-3.5 h-3.5" />} label="关闭云机" onClick={() => { setBatchMenuOpen(false); void onAction('stop', selectedIds, '关闭'); }} disabled={selectedIds.length === 0} />
                <MenuBtn icon={<RefreshCw className="w-3.5 h-3.5" />} label="一键新机" onClick={() => { setBatchMenuOpen(false); void onAction('replace_devinfo', selectedIds, '一键新机'); }} disabled={selectedIds.length === 0} />
                <MenuBtn icon={<Copy className="w-3.5 h-3.5" />} label="克隆云机" onClick={() => onOpenBatchOp('clone', selectedInstances.slice(0, 1))} disabled={selectedIds.length !== 1} />
                <MenuBtn icon={<RotateCw className="w-3.5 h-3.5" />} label="重置云机" onClick={() => { setBatchMenuOpen(false); void onAction('reset', selectedIds, '重置'); }} disabled={selectedIds.length === 0} />
                <MenuBtn icon={<Trash2 className="w-3.5 h-3.5 text-[var(--danger)]" />} label="删除云机" danger onClick={() => { setBatchMenuOpen(false); if (selectedIds.length) setConfirmDeleteIds(selectedIds); }} disabled={selectedIds.length === 0} />
              </MenuGroup>
              <MenuGroup title="网络代理">
                <MenuBtn icon={<Server className="w-3.5 h-3.5" />} label="一键分配节点" onClick={() => { setBatchMenuOpen(false); setAssignAllOpen(true); }} disabled={instances.length === 0} />
                <MenuBtn icon={<Star className="w-3.5 h-3.5" />} label="应用全局默认" onClick={() => { setBatchMenuOpen(false); void onApplyGlobal(selectedIds.length ? selectedIds : instances.map((i) => i.dbId)); }} disabled={!globalDefault} />
                <MenuBtn icon={<ShieldOff className="w-3.5 h-3.5 text-[var(--danger)]" />} label="关闭代理(直连)" danger onClick={() => { setBatchMenuOpen(false); if (selectedIds.length) setConfirmStopProxyIds(selectedIds); }} disabled={selectedIds.length === 0} />
              </MenuGroup>
              <MenuGroup title="运维操控（真实 K30 API）">
                <MenuBtn icon={<Terminal className="w-3.5 h-3.5" />} label="执行命令" onClick={() => onOpenBatchOp('shell', selectedInstances)} disabled={selectedIds.length === 0} />
                <MenuBtn icon={<Package className="w-3.5 h-3.5" />} label="批量安装 APK" onClick={() => onOpenBatchOp('apk', selectedInstances)} disabled={selectedIds.length === 0} />
                <MenuBtn icon={<Upload className="w-3.5 h-3.5" />} label="批量上传文件" onClick={() => onOpenBatchOp('upload', selectedInstances)} disabled={selectedIds.length === 0} />
                <MenuBtn icon={<MapPin className="w-3.5 h-3.5" />} label="修改位置 GPS" onClick={() => onOpenBatchOp('gps', selectedInstances)} disabled={selectedIds.length === 0} />
                <MenuBtn icon={<Sliders className="w-3.5 h-3.5" />} label="修改系统属性" onClick={() => onOpenBatchOp('prop', selectedInstances)} disabled={selectedIds.length === 0} />
                <MenuBtn
                  icon={<ClipboardCopy className="w-3.5 h-3.5" />}
                  label="复制信息"
                  onClick={() => {
                    setBatchMenuOpen(false);
                    const text = selectedInstances
                      .map((i) => `${i.userName}\t${i.dbId}\t${hostIp}:${i.adbPort}\t${i.proxyLabel || '未绑定'}`)
                      .join('\n');
                    void onCopyText(text, ` ${selectedInstances.length} 台云机信息`);
                  }}
                  disabled={selectedIds.length === 0}
                />
              </MenuGroup>
            </div>
          )}
        </div>

        <button
          type="button"
          className="xiya-btn xiya-btn-secondary py-1 px-2.5 text-xs cursor-pointer"
          title="打开实时投屏工作台（支持 1~4 台并排）"
          onClick={() => {
            const running = instances.filter((i) => i.status === 'running').map((i) => i.dbId);
            const picked = selectedIds.length > 0 ? selectedIds : running.slice(0, 1);
            if (picked.length === 0) {
              notify('暂无运行中的云手机可投屏', 'info');
              return;
            }
            onOpenWorkbench(picked, false);
          }}
        >
          <Smartphone className="w-3.5 h-3.5" />
          实时投屏
        </button>

        <button
          type="button"
          className="xiya-btn xiya-btn-secondary py-1 px-2.5 text-xs cursor-pointer"
          title="主控 1 台，同步操作所有选中的运行中云手机"
          onClick={() => {
            const running = instances.filter((i) => i.status === 'running').map((i) => i.dbId);
            const picked = selectedIds.length >= 2 ? selectedIds : running;
            if (picked.length < 2) {
              notify('一键群控至少需要 2 台运行中的云手机', 'info');
              return;
            }
            onOpenWorkbench(picked, true);
          }}
        >
          <Radio className="w-3.5 h-3.5 text-[var(--accent)]" />
          一键群控
        </button>

        <div className="relative">
          <Search className="w-3.5 h-3.5 text-[var(--muted)] absolute left-2.5 top-1/2 -translate-y-1/2" />
          <input
            type="text"
            value={search}
            onChange={(e) => onSearchChange(e.target.value)}
            placeholder="搜索云机名 / ID / ADB / 节点…"
            className="w-48 sm:w-56 rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] pl-8 pr-2.5 py-1 text-xs text-[var(--text)]"
          />
        </div>
        <select
          value={typeFilter}
          onChange={(e) => onTypeFilterChange(e.target.value as TypeFilter)}
          className="rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2 py-1 text-xs text-[var(--text)]"
        >
          <option value="all">全部类型</option>
          <option value="real">云真机</option>
          <option value="virtual">虚拟</option>
        </select>
        <select
          value={statusFilter}
          onChange={(e) => onStatusFilterChange(e.target.value as StatusFilter)}
          className="rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2 py-1 text-xs text-[var(--text)]"
        >
          <option value="all">全部状态</option>
          <option value="running">运行中</option>
          <option value="stopped">已停止</option>
        </select>
        <select
          value={proxyFilter}
          onChange={(e) => onProxyFilterChange(e.target.value as ProxyFilter)}
          className="rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2 py-1 text-xs text-[var(--text)]"
        >
          <option value="all">全部代理状态</option>
          <option value="bound">已绑代理</option>
          <option value="unbound">未绑代理</option>
        </select>
      </div>

      <div className="flex items-center gap-1.5">
        <button
          type="button"
          className="xiya-btn xiya-btn-secondary py-1 px-2 text-xs cursor-pointer"
          title="对选中（或全部）已绑定代理的云机执行真实出网拨测（队列并发上限 2，结果含出口 IP、归属国家、延迟与失败原因）"
          disabled={batchProbeTargets.length === 0}
          onClick={() => onBatchProbe(batchProbeTargets)}
        >
          <Radio className="w-3.5 h-3.5" />
          批量测出网
        </button>
        <div className="inline-flex rounded-lg border border-[var(--border)] overflow-hidden">
          <button
            type="button"
            className={`px-2 py-1 cursor-pointer ${viewMode === 'table' ? 'bg-[var(--accent)] text-white' : 'bg-[var(--bg-subtle)] text-[var(--muted)]'}`}
            title="列表视图"
            onClick={() => onViewModeChange('table')}
          >
            <List className="w-3.5 h-3.5" />
          </button>
          <button
            type="button"
            className={`px-2 py-1 cursor-pointer ${viewMode === 'grid' ? 'bg-[var(--accent)] text-white' : 'bg-[var(--bg-subtle)] text-[var(--muted)]'}`}
            title="实时缩略图宫格"
            onClick={() => onViewModeChange('grid')}
          >
            <LayoutGrid className="w-3.5 h-3.5" />
          </button>
        </div>
        {viewMode === 'grid' && (
          <button
            type="button"
            className="xiya-btn xiya-btn-secondary py-1 px-2 text-xs cursor-pointer"
            disabled={loadingThumbs}
            onClick={() => void onRefreshThumbnails(filteredInstances)}
          >
            {loadingThumbs ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <RefreshCw className="w-3.5 h-3.5" />}
            刷新画面
          </button>
        )}
        <button
          type="button"
          className="xiya-btn xiya-btn-secondary py-1 px-2 text-xs cursor-pointer"
          disabled={loadingOverview}
          onClick={onRefresh}
        >
          <RefreshCw className={`w-3.5 h-3.5 ${loadingOverview ? 'animate-spin' : ''}`} />
        </button>
        <button
          type="button"
          className="xiya-btn xiya-btn-primary py-1 px-2.5 text-xs cursor-pointer"
          onClick={onOpenCreate}
        >
          <Plus className="w-3.5 h-3.5" />
          创建云机
        </button>
      </div>
    </div>
  );
}

function MenuGroup({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div className="space-y-1">
      <div className="text-[10px] uppercase tracking-wider text-[var(--muted)]">{title}</div>
      <div className="grid grid-cols-3 gap-1">{children}</div>
    </div>
  );
}

function MenuBtn({
  icon,
  label,
  onClick,
  disabled,
  danger
}: {
  icon: ReactNode;
  label: string;
  onClick: () => void;
  disabled?: boolean;
  danger?: boolean;
}) {
  return (
    <button
      type="button"
      disabled={disabled}
      onClick={onClick}
      className={`flex items-center gap-1.5 rounded-lg px-2 py-1.5 text-[11px] border border-[var(--border)]/60 bg-[var(--bg-subtle)] hover:bg-[var(--bg-elevated)] transition cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed ${
        danger ? 'text-[var(--danger)]' : 'text-[var(--text)]'
      }`}
    >
      {icon}
      <span className="truncate">{label}</span>
    </button>
  );
}
