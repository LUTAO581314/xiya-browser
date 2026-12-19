import { useEffect, useMemo, useState } from 'react';
import { Layers, Plus, Radio, Smartphone, X } from 'lucide-react';
import { EdgeScreenPlayer } from './EdgeScreenPlayer';
import type {
  K30InstanceAction,
  K30InstanceView,
  K30ProxyStatusView
} from './edgeUtils';

const MAX_VIDEO_TILES = 4;

interface EdgeStreamWorkbenchProps {
  open: boolean;
  hostId: string;
  instances: K30InstanceView[];
  proxyStatusByDbId?: Record<string, K30ProxyStatusView>;
  initialDbIds: string[];
  initialGroupControl?: boolean;
  onClose: () => void;
  onAction: (action: K30InstanceAction, dbId: string) => Promise<void>;
  onOpenProxy: (instance: K30InstanceView) => void;
  onNotify: (msg: string, tone?: 'info' | 'success' | 'error') => void;
}

export function EdgeStreamWorkbench({
  open,
  hostId,
  instances,
  proxyStatusByDbId,
  initialDbIds,
  initialGroupControl = false,
  onClose,
  onAction,
  onOpenProxy,
  onNotify
}: EdgeStreamWorkbenchProps) {
  const [openDbIds, setOpenDbIds] = useState<string[]>([]);
  const [groupControl, setGroupControl] = useState(false);
  const [masterDbId, setMasterDbId] = useState<string>('');
  const [slaveDbIds, setSlaveDbIds] = useState<string[]>([]);
  const [syncedSlaves, setSyncedSlaves] = useState<string[]>([]);
  const [showAddPicker, setShowAddPicker] = useState(false);

  const runningInstances = useMemo(
    () => instances.filter((i) => i.status === 'running'),
    [instances]
  );

  // 打开工作台时初始化窗口列表与群控状态
  useEffect(() => {
    if (!open) return;
    const validInitial = initialDbIds.filter((id) => instances.some((i) => i.dbId === id));
    const fallbackFirst = runningInstances[0]?.dbId ? [runningInstances[0].dbId] : [];
    const chosen = validInitial.length > 0 ? validInitial : fallbackFirst;
    const visible = chosen.slice(0, MAX_VIDEO_TILES);
    setOpenDbIds(visible);
    setMasterDbId(visible[0] ?? '');

    if (initialGroupControl && chosen.length >= 2) {
      setGroupControl(true);
      setSlaveDbIds(chosen.slice(1));
    } else {
      setGroupControl(false);
      setSlaveDbIds(
        runningInstances
          .map((i) => i.dbId)
          .filter((id) => id !== (visible[0] ?? ''))
      );
    }
    setShowAddPicker(false);
  }, [open, initialDbIds.join(','), initialGroupControl]);

  if (!open) return null;

  const instanceMap = new Map(instances.map((i) => [i.dbId, i]));
  const activeTiles = openDbIds
    .map((id) => instanceMap.get(id))
    .filter((v): v is K30InstanceView => Boolean(v));

  const groupSlaves = slaveDbIds
    .filter((id) => id !== masterDbId)
    .map((id) => instanceMap.get(id))
    .filter((v): v is K30InstanceView => Boolean(v && v.status === 'running'));

  const handleAddTile = (dbId: string) => {
    if (openDbIds.includes(dbId)) return;
    if (openDbIds.length >= MAX_VIDEO_TILES) {
      onNotify(`单屏最多并排 ${MAX_VIDEO_TILES} 路实时视频流以保护 GPU 解码性能；群控从机无需开画面即可同步操作`, 'info');
      return;
    }
    setOpenDbIds((prev) => [...prev, dbId]);
    if (!masterDbId) setMasterDbId(dbId);
    setShowAddPicker(false);
  };

  const handleCloseTile = (dbId: string) => {
    setOpenDbIds((prev) => {
      const next = prev.filter((id) => id !== dbId);
      if (next.length === 0) {
        onClose();
      } else if (masterDbId === dbId) {
        setMasterDbId(next[0]);
      }
      return next;
    });
  };

  const toggleSlave = (dbId: string) => {
    setSlaveDbIds((prev) =>
      prev.includes(dbId) ? prev.filter((id) => id !== dbId) : [...prev, dbId]
    );
  };

  const handleToggleGroupControl = () => {
    if (!groupControl) {
      const m = masterDbId || activeTiles[0]?.dbId || '';
      if (!m) {
        onNotify('请先打开至少 1 台运行中的云手机作为主控机', 'error');
        return;
      }
      setMasterDbId(m);
      if (slaveDbIds.filter((id) => id !== m).length === 0) {
        setSlaveDbIds(runningInstances.map((i) => i.dbId).filter((id) => id !== m));
      }
      setGroupControl(true);
    } else {
      setGroupControl(false);
      setSyncedSlaves([]);
    }
  };

  return (
    <div
      style={{
        position: 'fixed',
        inset: 0,
        zIndex: 70,
        background: 'rgba(6, 8, 14, 0.82)',
        backdropFilter: 'blur(8px)',
        display: 'flex',
        flexDirection: 'column',
        padding: 14,
        gap: 10
      }}
    >
      {/* 顶部工作台工具条 */}
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          flexWrap: 'wrap',
          gap: 10,
          padding: '10px 14px',
          borderRadius: 12,
          background: 'var(--panel)',
          border: '1px solid var(--border)'
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
          <Layers size={16} style={{ color: 'var(--accent)' }} />
          <span style={{ fontWeight: 700, fontSize: 14 }}>云手机实时投屏工作台</span>
          <span style={{ fontSize: 12, color: 'var(--muted)' }}>
            已开 {activeTiles.length} / {MAX_VIDEO_TILES} 路实时流 · WebCodecs 硬件加速
          </span>
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: 8, position: 'relative' }}>
          <button
            type="button"
            className={groupControl ? 'btn-primary' : 'btn-ghost'}
            style={{
              fontSize: 12,
              padding: '6px 12px',
              display: 'inline-flex',
              alignItems: 'center',
              gap: 6
            }}
            onClick={handleToggleGroupControl}
          >
            <Radio size={13} />
            {groupControl ? `群控已开启（同步 ${syncedSlaves.length} 台）` : '开启一键群控'}
          </button>

          <button
            type="button"
            className="btn-ghost"
            style={{
              fontSize: 12,
              padding: '6px 10px',
              display: 'inline-flex',
              alignItems: 'center',
              gap: 5
            }}
            onClick={() => setShowAddPicker((v) => !v)}
          >
            <Plus size={13} /> 并排添加手机
          </button>

          {showAddPicker && (
            <div
              style={{
                position: 'absolute',
                top: '115%',
                right: 40,
                width: 260,
                maxHeight: 300,
                overflowY: 'auto',
                background: 'var(--panel)',
                border: '1px solid var(--border)',
                borderRadius: 10,
                padding: 8,
                boxShadow: '0 12px 32px rgba(0,0,0,0.45)',
                zIndex: 80
              }}
            >
              <div style={{ fontSize: 11.5, color: 'var(--muted)', padding: '2px 6px 6px' }}>
                选择运行中的云手机并排投屏
              </div>
              {runningInstances.length === 0 ? (
                <div style={{ fontSize: 12, color: 'var(--muted)', padding: 8 }}>
                  暂无运行中的云手机
                </div>
              ) : (
                runningInstances.map((inst) => {
                  const already = openDbIds.includes(inst.dbId);
                  return (
                    <button
                      key={inst.dbId}
                      type="button"
                      disabled={already}
                      onClick={() => handleAddTile(inst.dbId)}
                      style={{
                        width: '100%',
                        textAlign: 'left',
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'space-between',
                        padding: '6px 8px',
                        borderRadius: 7,
                        border: 'none',
                        background: already ? 'transparent' : 'transparent',
                        color: already ? 'var(--muted)' : 'var(--text)',
                        cursor: already ? 'default' : 'pointer',
                        fontSize: 12
                      }}
                    >
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                        <Smartphone size={12} /> {inst.userName || inst.dbId}
                      </span>
                      <span style={{ fontSize: 11 }}>{already ? '已打开' : '+ 打开'}</span>
                    </button>
                  );
                })
              )}
            </div>
          )}

          <button
            type="button"
            className="btn-ghost"
            style={{ padding: '6px 10px', fontSize: 12, display: 'inline-flex', alignItems: 'center', gap: 4 }}
            onClick={onClose}
          >
            <X size={14} /> 退出工作台
          </button>
        </div>
      </div>

      {/* 群控编排条 */}
      {groupControl && (
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            flexWrap: 'wrap',
            gap: 8,
            padding: '8px 14px',
            borderRadius: 10,
            background: 'rgba(99, 102, 241, 0.1)',
            border: '1px solid rgba(99, 102, 241, 0.35)',
            fontSize: 12
          }}
        >
          <span style={{ fontWeight: 600, color: 'var(--accent)' }}>主控机：</span>
          <select
            value={masterDbId}
            onChange={(e) => setMasterDbId(e.target.value)}
            style={{
              fontSize: 12,
              padding: '3px 8px',
              borderRadius: 6,
              border: '1px solid var(--border)',
              background: 'var(--panel)',
              color: 'var(--text)'
            }}
          >
            {activeTiles.map((t) => (
              <option key={t.dbId} value={t.dbId}>
                {t.userName || t.dbId}
              </option>
            ))}
          </select>

          <span style={{ fontWeight: 600, marginLeft: 8 }}>从控机（仅连触控通道，零解码压力）：</span>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
            {runningInstances
              .filter((i) => i.dbId !== masterDbId)
              .map((inst) => {
                const checked = slaveDbIds.includes(inst.dbId);
                const synced = syncedSlaves.includes(inst.dbId);
                return (
                  <button
                    key={inst.dbId}
                    type="button"
                    onClick={() => toggleSlave(inst.dbId)}
                    style={{
                      fontSize: 11.5,
                      padding: '3px 9px',
                      borderRadius: 999,
                      border: checked ? '1px solid var(--accent)' : '1px solid var(--border)',
                      background: checked ? 'rgba(99,102,241,0.2)' : 'var(--panel)',
                      color: checked ? 'var(--text)' : 'var(--muted)',
                      cursor: 'pointer'
                    }}
                  >
                    {synced ? '● ' : checked ? '○ ' : ''}
                    {inst.userName || inst.dbId}
                  </button>
                );
              })}
          </div>
        </div>
      )}

      {/* 多机实时投屏画布舞台 */}
      <div
        style={{
          flex: 1,
          minHeight: 0,
          display: 'grid',
          gridTemplateColumns:
            activeTiles.length <= 1
              ? 'minmax(340px, 460px)'
              : activeTiles.length === 2
                ? 'repeat(2, minmax(320px, 460px))'
                : `repeat(${Math.min(activeTiles.length, 4)}, minmax(290px, 1fr))`,
          justifyContent: 'center',
          gap: 12,
          overflowX: 'auto',
          overflowY: 'hidden'
        }}
      >
        {activeTiles.map((inst) => (
          <EdgeScreenPlayer
            key={`${hostId}:${inst.dbId}`}
            hostId={hostId}
            instance={inst}
            proxyStatus={proxyStatusByDbId?.[inst.dbId] ?? null}
            isMaster={groupControl && inst.dbId === masterDbId}
            groupSlaves={groupControl && inst.dbId === masterDbId ? groupSlaves : []}
            compact={activeTiles.length >= 3}
            onClose={() => handleCloseTile(inst.dbId)}
            onAction={onAction}
            onOpenProxy={onOpenProxy}
            onNotify={onNotify}
            onGroupJoinedChange={
              groupControl && inst.dbId === masterDbId ? setSyncedSlaves : undefined
            }
          />
        ))}
      </div>
    </div>
  );
}
