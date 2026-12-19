import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  AlertTriangle,
  Copy,
  Cpu,
  Eye,
  HardDrive,
  LayoutGrid,
  List,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  RotateCw,
  Search,
  Server,
  Shield,
  Smartphone,
  Square,
  Thermometer,
  Trash2,
  X
} from 'lucide-react';
import { api } from '../../api';
import type { ProxyView } from '../../types';
import CreateEdgeInstanceModal from './CreateEdgeInstanceModal';
import { EdgePreviewDrawer } from './EdgePreviewDrawer';
import EdgeProxyModal from './EdgeProxyModal';
import {
  type K30HostConfig,
  type K30HostOverview,
  type K30InstanceAction,
  type K30InstanceView,
  formatMb,
  normalizeInstanceRow,
  parseK30Error,
  statusTone
} from './edgeUtils';

interface EdgeDevicesViewProps {
  proxies: ProxyView[];
  onNotify: (msg: string, tone?: 'info' | 'success' | 'error') => void;
}

const DEFAULT_HOST_URL = 'http://192.168.1.106:18182';

export function EdgeDevicesView({ proxies, onNotify }: EdgeDevicesViewProps) {
  const [hosts, setHosts] = useState<K30HostConfig[]>([]);
  const [activeHostId, setActiveHostId] = useState<string>('');
  const [overview, setOverview] = useState<K30HostOverview | null>(null);
  const [loadingHosts, setLoadingHosts] = useState(true);
  const [loadingOverview, setLoadingOverview] = useState(false);
  const [hostError, setHostError] = useState<string | null>(null);

  const [search, setSearch] = useState('');
  const [statusFilter, setStatusFilter] = useState<'all' | 'running' | 'stopped'>('all');
  const [viewMode, setViewMode] = useState<'table' | 'card'>('table');
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [busyKey, setBusyKey] = useState<string | null>(null);

  // 宿主机弹窗状态
  const [hostModalOpen, setHostModalOpen] = useState(false);
  const [editingHost, setEditingHost] = useState<K30HostConfig>({
    id: '',
    name: 'K30 主机',
    baseUrl: DEFAULT_HOST_URL,
    note: '',
    isDefault: true
  });
  const [savingHost, setSavingHost] = useState(false);

  // 子弹窗 / 抽屉状态
  const [createOpen, setCreateOpen] = useState(false);
  const [proxyTarget, setProxyTarget] = useState<K30InstanceView | null>(null);
  const [previewTarget, setPreviewTarget] = useState<K30InstanceView | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<K30InstanceView | null>(null);

  const activeHost = useMemo(
    () => hosts.find((h) => h.id === activeHostId) ?? hosts.find((h) => h.isDefault) ?? hosts[0] ?? null,
    [hosts, activeHostId]
  );

  const loadHosts = useCallback(async () => {
    setLoadingHosts(true);
    try {
      const list = await api.k30ListHosts();
      setHosts(list);
      setActiveHostId((prev) => {
        if (prev && list.some((h) => h.id === prev)) return prev;
        return list.find((h) => h.isDefault)?.id ?? list[0]?.id ?? '';
      });
    } catch (err) {
      const parsed = parseK30Error(err);
      onNotify(`读取 K30 宿主机列表失败：${parsed.message}`, 'error');
    } finally {
      setLoadingHosts(false);
    }
  }, [onNotify]);

  const loadOverview = useCallback(
    async (hostId: string) => {
      if (!hostId) {
        setOverview(null);
        setHostError(null);
        return;
      }
      setLoadingOverview(true);
      setHostError(null);
      try {
        const data = await api.k30HostOverview(hostId);
        setOverview(data);
        setSelectedIds((prev) => {
          const valid = new Set(data.instances.map((raw) => normalizeInstanceRow(raw).dbId));
          return prev.filter((id) => valid.has(id));
        });
      } catch (err) {
        const parsed = parseK30Error(err);
        setOverview(null);
        setHostError(parsed.message);
      } finally {
        setLoadingOverview(false);
      }
    },
    []
  );

  useEffect(() => {
    void loadHosts();
  }, [loadHosts]);

  useEffect(() => {
    if (activeHost?.id) {
      void loadOverview(activeHost.id);
    } else {
      setOverview(null);
      setHostError(null);
    }
  }, [activeHost?.id, loadOverview]);

  const instances = useMemo(
    () => (overview?.instances ?? []).map((raw) => normalizeInstanceRow(raw)),
    [overview?.instances]
  );

  const filteredInstances = useMemo(() => {
    const kw = search.trim().toLowerCase();
    return instances.filter((inst) => {
      if (statusFilter === 'running' && inst.status !== 'running') return false;
      if (statusFilter === 'stopped' && inst.status !== 'stopped' && inst.status !== 'exited') return false;
      if (!kw) return true;
      return (
        inst.userName.toLowerCase().includes(kw) ||
        inst.dbId.toLowerCase().includes(kw) ||
        inst.adiName.toLowerCase().includes(kw) ||
        inst.ip.toLowerCase().includes(kw) ||
        inst.proxyLabel.toLowerCase().includes(kw)
      );
    });
  }, [instances, search, statusFilter]);

  const openAddHost = () => {
    setEditingHost({
      id: '',
      name: hosts.length === 0 ? 'K30 边缘实机' : `K30 节点 ${hosts.length + 1}`,
      baseUrl: DEFAULT_HOST_URL,
      note: '',
      isDefault: hosts.length === 0
    });
    setHostModalOpen(true);
  };

  const openEditHost = (host: K30HostConfig) => {
    setEditingHost({ ...host });
    setHostModalOpen(true);
  };

  const handleSaveHost = async () => {
    if (!editingHost.name.trim() || !editingHost.baseUrl.trim()) {
      onNotify('请填写宿主机名称和地址（如 http://192.168.1.106:18182）', 'error');
      return;
    }
    setSavingHost(true);
    try {
      const next = await api.k30SaveHost({
        ...editingHost,
        name: editingHost.name.trim(),
        baseUrl: editingHost.baseUrl.trim()
      });
      setHosts(next);
      const picked =
        (editingHost.id && next.find((h) => h.id === editingHost.id)) ||
        next.find((h) => h.baseUrl === editingHost.baseUrl.trim().replace(/\/+$/, '')) ||
        next[next.length - 1];
      if (picked) setActiveHostId(picked.id);
      setHostModalOpen(false);
      onNotify('K30 宿主机配置已保存', 'success');
    } catch (err) {
      const parsed = parseK30Error(err);
      onNotify(`保存宿主机失败：${parsed.message}`, 'error');
    } finally {
      setSavingHost(false);
    }
  };

  const handleDeleteHost = async () => {
    if (!activeHost) return;
    setBusyKey('delete-host');
    try {
      const next = await api.k30DeleteHost(activeHost.id);
      setHosts(next);
      setActiveHostId(next.find((h) => h.isDefault)?.id ?? next[0]?.id ?? '');
      onNotify(`已移除宿主机「${activeHost.name}」`, 'success');
    } catch (err) {
      onNotify(`删除宿主机失败：${parseK30Error(err).message}`, 'error');
    } finally {
      setBusyKey(null);
    }
  };

  const runAction = useCallback(
    async (action: K30InstanceAction, dbIds: string[]) => {
      if (!activeHost || dbIds.length === 0) return;
      setBusyKey(`${action}:${dbIds.join(',')}`);
      try {
        await api.k30InstanceAction(activeHost.id, action, dbIds);
        const labels: Record<K30InstanceAction, string> = {
          run: '启动',
          stop: '停止',
          reboot: '重启',
          reset: '重置',
          delete: '删除',
          replace_devinfo: '一键新机'
        };
        onNotify(`已下发「${labels[action]}」指令（${dbIds.length} 台）`, 'success');
        if (action === 'delete') {
          setSelectedIds((prev) => prev.filter((id) => !dbIds.includes(id)));
          setConfirmDelete(null);
        }
        await loadOverview(activeHost.id);
      } catch (err) {
        onNotify(`操作失败：${parseK30Error(err).message}`, 'error');
      } finally {
        setBusyKey(null);
      }
    },
    [activeHost, loadOverview, onNotify]
  );

  const handleCopyAdb = async (dbId: string) => {
    if (!activeHost) return;
    try {
      const info = await api.k30AdbInfo(activeHost.id, dbId);
      const dataObj =
        info && typeof info === 'object' && info.data && typeof info.data === 'object'
          ? (info.data as Record<string, unknown>)
          : info;
      const cmd =
        (typeof dataObj.adb_command === 'string' && dataObj.adb_command) ||
        (typeof dataObj.command === 'string' && dataObj.command) ||
        (typeof dataObj.cmd === 'string' && dataObj.cmd) ||
        (typeof info.msg === 'string' && info.msg.includes('adb') && info.msg) ||
        JSON.stringify(dataObj);
      await navigator.clipboard.writeText(cmd);
      onNotify(`已复制 ADB 命令：${cmd}`, 'success');
    } catch (err) {
      onNotify(`获取 ADB 命令失败：${parseK30Error(err).message}`, 'error');
    }
  };

  const toggleSelect = (dbId: string) => {
    setSelectedIds((prev) => (prev.includes(dbId) ? prev.filter((id) => id !== dbId) : [...prev, dbId]));
  };

  const toggleSelectAll = () => {
    const visibleIds = filteredInstances.map((i) => i.dbId);
    const allSelected = visibleIds.length > 0 && visibleIds.every((id) => selectedIds.includes(id));
    setSelectedIds(allSelected ? [] : visibleIds);
  };

  const sysInfo = overview?.systemInfo ?? null;
  const hbData =
    overview?.heartbeat && typeof overview.heartbeat.data === 'object'
      ? (overview.heartbeat.data as Record<string, unknown>)
      : overview?.heartbeat ?? null;
  const storageStatus = overview?.storageStatus ?? null;
  const cbsVersion = String(sysInfo?.cbs_version ?? hbData?.version ?? '-');
  const kernelVersion = String(sysInfo?.kernel_version ?? '-');
  const cpuPercent = sysInfo?.cpu !== undefined ? `${sysInfo.cpu}%` : '-';
  const memText =
    sysInfo?.mem_total !== undefined
      ? `${sysInfo.mem_percent ?? 0}% · ${formatMb(sysInfo.mem_total)}`
      : '-';
  const mmcText =
    sysInfo?.mmc_total !== undefined
      ? `${sysInfo.mmc_percent ?? 0}% · ${formatMb(sysInfo.mmc_total)}`
      : '-';
  const tempText = sysInfo?.temperatures !== undefined ? `${sysInfo.temperatures}°C` : '-';
  const imagesEmpty = overview !== null && overview.images.length === 0;
  const ssdUnmounted = storageStatus !== null && storageStatus.mounted === false;

  if (!loadingHosts && hosts.length === 0) {
    return (
      <div className="h-full flex items-center justify-center p-6">
        <div className="xiya-card-elevated max-w-md w-full p-8 text-center space-y-4">
          <div className="mx-auto w-12 h-12 rounded-2xl flex items-center justify-center bg-[var(--bg-subtle)] text-[var(--accent)]">
            <Server className="w-6 h-6" />
          </div>
          <div>
            <h3 className="text-base font-semibold text-[var(--text)]">尚未接入 VMOS Edge K30 实机</h3>
            <p className="text-xs text-[var(--muted)] mt-1.5 leading-relaxed">
              添加局域网内的 K30 ARM 边缘服务器后，即可统一管理虚拟 Android 手机、一键新机、截图预览与
              shared-mihomo 透明代理（含 transit 链式住宅 IP）。
            </p>
          </div>
          <div className="xiya-subtle rounded-lg px-3 py-2 text-[11px] font-mono text-[var(--text-secondary)]">
            默认地址：{DEFAULT_HOST_URL}
          </div>
          <button type="button" className="xiya-btn xiya-btn-primary w-full justify-center" onClick={openAddHost}>
            <Plus className="w-4 h-4" />
            添加 K30 宿主机
          </button>
        </div>

        {hostModalOpen && renderHostModal()}
      </div>
    );
  }

  function renderHostModal() {
    return (
      <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4">
        <div className="xiya-card-elevated xiya-modal-enter w-full max-w-md p-5 space-y-4">
          <div className="flex items-center justify-between">
            <h3 className="text-sm font-semibold text-[var(--text)]">
              {editingHost.id ? '编辑 K30 宿主机' : '添加 K30 宿主机'}
            </h3>
            <button
              type="button"
              className="xiya-btn xiya-btn-ghost p-1"
              onClick={() => setHostModalOpen(false)}
            >
              <X className="w-4 h-4" />
            </button>
          </div>
          <div className="space-y-3 text-xs">
            <label className="block space-y-1">
              <span className="text-[var(--text-secondary)]">宿主机别名</span>
              <input
                type="text"
                value={editingHost.name}
                onChange={(e) => setEditingHost((prev) => ({ ...prev, name: e.target.value }))}
                placeholder="例如：办公室 K30"
                className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-3 py-2 text-[var(--text)] focus:outline-none focus:border-[var(--accent)]"
              />
            </label>
            <label className="block space-y-1">
              <span className="text-[var(--text-secondary)]">Web API 地址（仅限可信局域网）</span>
              <input
                type="text"
                value={editingHost.baseUrl}
                onChange={(e) => setEditingHost((prev) => ({ ...prev, baseUrl: e.target.value }))}
                placeholder={DEFAULT_HOST_URL}
                className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-3 py-2 font-mono text-[var(--text)] focus:outline-none focus:border-[var(--accent)]"
              />
            </label>
            <label className="block space-y-1">
              <span className="text-[var(--text-secondary)]">备注（可选）</span>
              <input
                type="text"
                value={editingHost.note}
                onChange={(e) => setEditingHost((prev) => ({ ...prev, note: e.target.value }))}
                placeholder="机房位置 / 用途"
                className="w-full rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-3 py-2 text-[var(--text)] focus:outline-none focus:border-[var(--accent)]"
              />
            </label>
            <label className="flex items-center gap-2 text-[var(--text-secondary)] cursor-pointer">
              <input
                type="checkbox"
                checked={editingHost.isDefault}
                onChange={(e) => setEditingHost((prev) => ({ ...prev, isDefault: e.target.checked }))}
              />
              <span>设为默认宿主机</span>
            </label>
          </div>
          <div className="flex items-center justify-end gap-2 pt-2">
            <button type="button" className="xiya-btn xiya-btn-secondary" onClick={() => setHostModalOpen(false)}>
              取消
            </button>
            <button
              type="button"
              className="xiya-btn xiya-btn-primary"
              disabled={savingHost}
              onClick={() => void handleSaveHost()}
            >
              {savingHost ? '保存中...' : '保存'}
            </button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="h-full flex flex-col gap-3 p-4 overflow-y-auto">
      {/* 顶部宿主机与 KPI 栏 */}
      <div className="xiya-card-elevated p-3.5 space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            <Server className="w-4 h-4 text-[var(--accent)]" />
            <select
              value={activeHost?.id ?? ''}
              onChange={(e) => setActiveHostId(e.target.value)}
              className="rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-2.5 py-1.5 text-xs font-medium text-[var(--text)]"
            >
              {hosts.map((h) => (
                <option key={h.id} value={h.id}>
                  {h.name} ({h.baseUrl})
                </option>
              ))}
            </select>
            <span className="xiya-badge inline-flex items-center gap-1.5 text-[11px]">
              <span
                className={`xiya-status-dot ${overview?.online ? 'xiya-status-dot-live' : ''}`}
                style={{ background: overview?.online ? 'var(--success)' : 'var(--danger)' }}
              />
              {loadingOverview ? '探测中...' : overview?.online ? '在线' : '离线'}
            </span>
            {overview && (
              <span className="text-[11px] font-mono text-[var(--muted)]">
                CBS {cbsVersion} · Kernel {kernelVersion}
              </span>
            )}
          </div>
          <div className="flex items-center gap-1.5">
            <button type="button" className="xiya-btn xiya-btn-secondary text-xs" onClick={openAddHost}>
              <Plus className="w-3.5 h-3.5" />
              添加宿主机
            </button>
            {activeHost && (
              <>
                <button
                  type="button"
                  className="xiya-btn xiya-btn-ghost p-1.5"
                  title="编辑宿主机"
                  onClick={() => openEditHost(activeHost)}
                >
                  <Pencil className="w-3.5 h-3.5" />
                </button>
                <button
                  type="button"
                  className="xiya-btn xiya-btn-ghost p-1.5 text-[var(--danger)]"
                  title="移除宿主机"
                  disabled={busyKey === 'delete-host'}
                  onClick={() => void handleDeleteHost()}
                >
                  <Trash2 className="w-3.5 h-3.5" />
                </button>
              </>
            )}
          </div>
        </div>

        {/* KPI 条 */}
        <div className="grid grid-cols-2 sm:grid-cols-5 gap-2">
          <KpiChip icon={<Cpu className="w-3.5 h-3.5" />} label="CPU" value={cpuPercent} />
          <KpiChip icon={<Server className="w-3.5 h-3.5" />} label="内存" value={memText} />
          <KpiChip icon={<HardDrive className="w-3.5 h-3.5" />} label="MMC" value={mmcText} />
          <KpiChip icon={<Thermometer className="w-3.5 h-3.5" />} label="温度" value={tempText} />
          <KpiChip icon={<Smartphone className="w-3.5 h-3.5" />} label="实例数" value={String(instances.length)} />
        </div>

        {/* 异常与引导横幅 */}
        {hostError && (
          <div className="rounded-lg border border-[var(--danger)]/40 bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)] flex items-center gap-2">
            <AlertTriangle className="w-4 h-4 shrink-0" />
            <span>连接 K30 失败：{hostError}</span>
          </div>
        )}
        {imagesEmpty && (
          <div className="rounded-lg border border-[var(--warning)]/40 bg-[var(--warning-soft)] px-3 py-2 text-xs text-[var(--warning)] flex items-center gap-2">
            <AlertTriangle className="w-4 h-4 shrink-0" />
            <span>尚未导入 Android 系统镜像，请先在 VMOS Edge 客户端或通过 `/v1/import_image` 导入后再创建云机。</span>
          </div>
        )}
        {ssdUnmounted && (
          <div className="rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] px-3 py-1.5 text-[11px] text-[var(--muted)] flex items-center gap-2">
            <HardDrive className="w-3.5 h-3.5 shrink-0" />
            <span>独立 SSD 未挂载，当前处于 trial 存储模式（{String(storageStatus?.root ?? '/userdata/cbs_lv')}）。</span>
          </div>
        )}
      </div>

      {/* 工具栏 */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <div className="relative">
            <Search className="w-3.5 h-3.5 absolute left-2.5 top-1/2 -translate-y-1/2 text-[var(--muted)]" />
            <input
              type="text"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="搜索实例名 / db_id / IP / 代理..."
              className="pl-8 pr-3 py-1.5 w-60 rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] text-xs text-[var(--text)] focus:outline-none focus:border-[var(--accent)]"
            />
          </div>
          <div className="flex items-center rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] p-0.5 text-xs">
            {([
              ['all', '全部'],
              ['running', '运行中'],
              ['stopped', '已停止']
            ] as const).map(([key, label]) => (
              <button
                key={key}
                type="button"
                onClick={() => setStatusFilter(key)}
                className={`px-2.5 py-1 rounded-md transition ${
                  statusFilter === key
                    ? 'bg-[var(--accent)] text-white'
                    : 'text-[var(--text-secondary)] hover:text-[var(--text)]'
                }`}
              >
                {label}
              </button>
            ))}
          </div>
          {selectedIds.length > 0 && (
            <div className="flex items-center gap-1.5 text-xs">
              <span className="text-[var(--muted)]">已选 {selectedIds.length} 台：</span>
              <button
                type="button"
                className="xiya-btn xiya-btn-secondary py-1 text-xs"
                onClick={() => void runAction('run', selectedIds)}
              >
                <Play className="w-3 h-3" /> 批量启动
              </button>
              <button
                type="button"
                className="xiya-btn xiya-btn-secondary py-1 text-xs"
                onClick={() => void runAction('stop', selectedIds)}
              >
                <Square className="w-3 h-3" /> 批量停止
              </button>
            </div>
          )}
        </div>

        <div className="flex items-center gap-1.5">
          <div className="flex items-center rounded-lg border border-[var(--border)] bg-[var(--bg-surface)] p-0.5">
            <button
              type="button"
              className={`p-1.5 rounded ${viewMode === 'table' ? 'bg-[var(--bg-subtle)] text-[var(--text)]' : 'text-[var(--muted)]'}`}
              title="紧凑表格"
              onClick={() => setViewMode('table')}
            >
              <List className="w-3.5 h-3.5" />
            </button>
            <button
              type="button"
              className={`p-1.5 rounded ${viewMode === 'card' ? 'bg-[var(--bg-subtle)] text-[var(--text)]' : 'text-[var(--muted)]'}`}
              title="卡片视图"
              onClick={() => setViewMode('card')}
            >
              <LayoutGrid className="w-3.5 h-3.5" />
            </button>
          </div>
          <button
            type="button"
            className="xiya-btn xiya-btn-secondary text-xs"
            disabled={loadingOverview || !activeHost}
            onClick={() => activeHost && void loadOverview(activeHost.id)}
          >
            <RefreshCw className={`w-3.5 h-3.5 ${loadingOverview ? 'animate-spin' : ''}`} />
            刷新
          </button>
          <button
            type="button"
            className="xiya-btn xiya-btn-primary text-xs"
            disabled={!activeHost}
            onClick={() => setCreateOpen(true)}
          >
            <Plus className="w-3.5 h-3.5" />
            创建云机
          </button>
        </div>
      </div>

      {/* 实例列表 */}
      {filteredInstances.length === 0 ? (
        <div className="xiya-card-elevated flex-1 min-h-[220px] flex flex-col items-center justify-center p-6 text-center gap-2">
          <Smartphone className="w-8 h-8 text-[var(--muted)]" />
          <p className="text-sm font-medium text-[var(--text)]">暂无虚拟 Android 实例</p>
          <p className="text-xs text-[var(--muted)]">
            {imagesEmpty
              ? '请先向 K30 导入 Android 系统镜像，然后再点击「创建云机」。'
              : '点击右上角「创建云机」启动首台实例并绑定代理 IP。'}
          </p>
        </div>
      ) : viewMode === 'table' ? (
        <div className="xiya-card-elevated overflow-x-auto">
          <table className="w-full text-xs">
            <thead className="border-b border-[var(--border)] bg-[var(--bg-subtle)] text-[var(--muted)]">
              <tr>
                <th className="p-2.5 text-left w-8">
                  <input
                    type="checkbox"
                    checked={
                      filteredInstances.length > 0 &&
                      filteredInstances.every((i) => selectedIds.includes(i.dbId))
                    }
                    onChange={toggleSelectAll}
                  />
                </th>
                <th className="p-2.5 text-left">实例 / db_id</th>
                <th className="p-2.5 text-left">机型 / Android</th>
                <th className="p-2.5 text-left">状态</th>
                <th className="p-2.5 text-left">网络</th>
                <th className="p-2.5 text-left">代理 (TPROXY)</th>
                <th className="p-2.5 text-right">操作</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-[var(--border)]">
              {filteredInstances.map((inst) => {
                const tone = statusTone(inst.status);
                const isRunning = inst.status === 'running';
                return (
                  <tr key={inst.dbId} className="hover:bg-[var(--bg-hover)] transition">
                    <td className="p-2.5">
                      <input
                        type="checkbox"
                        checked={selectedIds.includes(inst.dbId)}
                        onChange={() => toggleSelect(inst.dbId)}
                      />
                    </td>
                    <td className="p-2.5">
                      <div className="font-medium text-[var(--text)]">{inst.userName}</div>
                      <div className="text-[11px] font-mono text-[var(--muted)]">{inst.dbId}</div>
                    </td>
                    <td className="p-2.5 text-[var(--text-secondary)]">
                      {inst.adiName}
                      <span className="ml-1.5 text-[11px] text-[var(--muted)]">AOSP {inst.aospVersion}</span>
                    </td>
                    <td className="p-2.5">
                      <span className="xiya-badge inline-flex items-center gap-1.5 text-[11px]">
                        <span
                          className={`xiya-status-dot ${tone.live ? 'xiya-status-dot-live' : ''}`}
                          style={{ background: tone.colorVar }}
                        />
                        {tone.label}
                      </span>
                    </td>
                    <td className="p-2.5 font-mono text-[11px] text-[var(--text-secondary)]">
                      {inst.networkMode === 'macvlan' ? `Macvlan · ${inst.ip}` : 'NAT'}
                    </td>
                    <td className="p-2.5">
                      {inst.proxyLabel ? (
                        <div className="flex items-center gap-1.5">
                          <span className="text-[var(--text)]">{inst.proxyLabel}</span>
                          {inst.hasTransit && (
                            <span className="xiya-badge text-[10px] text-[var(--accent)]">链式</span>
                          )}
                        </div>
                      ) : (
                        <span className="text-[var(--warning)] text-[11px]">未绑定</span>
                      )}
                    </td>
                    <td className="p-2.5">
                      <div className="flex items-center justify-end gap-1">
                        <button
                          type="button"
                          className="xiya-btn xiya-btn-ghost p-1.5"
                          title={isRunning ? '停止' : '启动'}
                          onClick={() => void runAction(isRunning ? 'stop' : 'run', [inst.dbId])}
                        >
                          {isRunning ? <Square className="w-3.5 h-3.5" /> : <Play className="w-3.5 h-3.5" />}
                        </button>
                        <button
                          type="button"
                          className="xiya-btn xiya-btn-ghost p-1.5"
                          title="重启"
                          onClick={() => void runAction('reboot', [inst.dbId])}
                        >
                          <RotateCw className="w-3.5 h-3.5" />
                        </button>
                        <button
                          type="button"
                          className="xiya-btn xiya-btn-secondary py-1 px-2 text-[11px]"
                          onClick={() => setProxyTarget(inst)}
                        >
                          <Shield className="w-3 h-3" /> 绑代理
                        </button>
                        <button
                          type="button"
                          className="xiya-btn xiya-btn-ghost p-1.5"
                          title="预览 / 截图"
                          onClick={() => setPreviewTarget(inst)}
                        >
                          <Eye className="w-3.5 h-3.5" />
                        </button>
                        <button
                          type="button"
                          className="xiya-btn xiya-btn-ghost p-1.5"
                          title="复制 ADB 命令"
                          onClick={() => void handleCopyAdb(inst.dbId)}
                        >
                          <Copy className="w-3.5 h-3.5" />
                        </button>
                        <button
                          type="button"
                          className="xiya-btn xiya-btn-ghost p-1.5 text-[var(--danger)]"
                          title="删除实例"
                          onClick={() => setConfirmDelete(inst)}
                        >
                          <Trash2 className="w-3.5 h-3.5" />
                        </button>
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      ) : (
        <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-3">
          {filteredInstances.map((inst) => {
            const tone = statusTone(inst.status);
            const isRunning = inst.status === 'running';
            return (
              <div key={inst.dbId} className="xiya-card-elevated p-3.5 space-y-2.5">
                <div className="flex items-start justify-between gap-2">
                  <div>
                    <div className="text-sm font-semibold text-[var(--text)]">{inst.userName}</div>
                    <div className="text-[11px] font-mono text-[var(--muted)]">{inst.dbId}</div>
                  </div>
                  <span className="xiya-badge inline-flex items-center gap-1.5 text-[11px]">
                    <span
                      className={`xiya-status-dot ${tone.live ? 'xiya-status-dot-live' : ''}`}
                      style={{ background: tone.colorVar }}
                    />
                    {tone.label}
                  </span>
                </div>
                <div className="text-xs text-[var(--text-secondary)] flex flex-wrap gap-x-3 gap-y-1">
                  <span>{inst.adiName} (AOSP {inst.aospVersion})</span>
                  <span className="font-mono">{inst.networkMode === 'macvlan' ? inst.ip : 'NAT'}</span>
                </div>
                <div className="text-xs flex items-center gap-1.5">
                  <Shield className="w-3.5 h-3.5 text-[var(--muted)]" />
                  {inst.proxyLabel ? (
                    <span className="text-[var(--text)]">
                      {inst.proxyLabel} {inst.hasTransit ? '（链式）' : ''}
                    </span>
                  ) : (
                    <span className="text-[var(--warning)]">未绑定代理</span>
                  )}
                </div>
                <div className="flex items-center justify-between pt-2 border-t border-[var(--border)]">
                  <div className="flex items-center gap-1">
                    <button
                      type="button"
                      className="xiya-btn xiya-btn-secondary py-1 px-2 text-xs"
                      onClick={() => void runAction(isRunning ? 'stop' : 'run', [inst.dbId])}
                    >
                      {isRunning ? <Square className="w-3 h-3" /> : <Play className="w-3 h-3" />}
                      {isRunning ? '停止' : '启动'}
                    </button>
                    <button
                      type="button"
                      className="xiya-btn xiya-btn-secondary py-1 px-2 text-xs"
                      onClick={() => setProxyTarget(inst)}
                    >
                      <Shield className="w-3 h-3" /> 绑代理
                    </button>
                  </div>
                  <div className="flex items-center gap-1">
                    <button
                      type="button"
                      className="xiya-btn xiya-btn-ghost p-1.5"
                      title="预览"
                      onClick={() => setPreviewTarget(inst)}
                    >
                      <Eye className="w-3.5 h-3.5" />
                    </button>
                    <button
                      type="button"
                      className="xiya-btn xiya-btn-ghost p-1.5 text-[var(--danger)]"
                      title="删除"
                      onClick={() => setConfirmDelete(inst)}
                    >
                      <Trash2 className="w-3.5 h-3.5" />
                    </button>
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {/* 子弹窗与抽屉 */}
      {hostModalOpen && renderHostModal()}

      {activeHost && (
        <>
          <CreateEdgeInstanceModal
            open={createOpen}
            hostId={activeHost.id}
            images={overview?.images ?? []}
            adiList={overview?.adiList ?? []}
            onClose={() => setCreateOpen(false)}
            onCreated={() => void loadOverview(activeHost.id)}
            onNotify={onNotify}
          />
          <EdgeProxyModal
            open={proxyTarget !== null}
            hostId={activeHost.id}
            instance={proxyTarget}
            proxies={proxies}
            onClose={() => setProxyTarget(null)}
            onUpdated={() => void loadOverview(activeHost.id)}
            onNotify={onNotify}
          />
          <EdgePreviewDrawer
            open={previewTarget !== null}
            hostId={activeHost.id}
            instance={previewTarget}
            onClose={() => setPreviewTarget(null)}
            onAction={async (action, dbId) => {
              await runAction(action, [dbId]);
            }}
            onOpenProxy={(inst) => {
              setPreviewTarget(null);
              setProxyTarget(inst);
            }}
            onNotify={onNotify}
          />
        </>
      )}

      {confirmDelete && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4">
          <div className="xiya-card-elevated xiya-modal-enter w-full max-w-sm p-5 space-y-4">
            <h3 className="text-sm font-semibold text-[var(--text)]">确认删除云机实例</h3>
            <p className="text-xs text-[var(--text-secondary)]">
              确定要永久删除「{confirmDelete.userName}」（<code className="font-mono">{confirmDelete.dbId}</code>）吗？此操作不可撤销。
            </p>
            <div className="flex justify-end gap-2">
              <button type="button" className="xiya-btn xiya-btn-secondary" onClick={() => setConfirmDelete(null)}>
                取消
              </button>
              <button
                type="button"
                className="xiya-btn xiya-btn-danger"
                onClick={() => void runAction('delete', [confirmDelete.dbId])}
              >
                确认删除
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

function KpiChip({ icon, label, value }: { icon: React.ReactNode; label: string; value: string }) {
  return (
    <div className="xiya-subtle rounded-lg px-2.5 py-2 flex items-center gap-2 min-w-0">
      <span className="text-[var(--muted)] shrink-0">{icon}</span>
      <div className="min-w-0">
        <div className="text-[10px] text-[var(--muted)] uppercase tracking-wide">{label}</div>
        <div className="text-xs font-mono font-medium text-[var(--text)] truncate">{value}</div>
      </div>
    </div>
  );
}
