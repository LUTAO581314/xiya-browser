import { AlertTriangle } from 'lucide-react';
import type { K30InstanceView } from '../edgeUtils';
import { useEscapeToClose } from '../../../hooks/useEscapeToClose';

export function EdgeAssignProxyModal({
  selectedIds,
  instances,
  assignMode,
  onAssignModeChange,
  onClose,
  onAssign
}: {
  selectedIds: string[];
  instances: K30InstanceView[];
  assignMode: 'single' | 'roundRobin';
  onAssignModeChange: (mode: 'single' | 'roundRobin') => void;
  onClose: () => void;
  onAssign: () => void;
}) {
  useEscapeToClose(true, false, onClose);
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4">
      <div className="xiya-card-elevated max-w-md w-full p-5 space-y-4 text-xs">
        <h3 className="text-sm font-semibold text-[var(--text)]">一键分配代理节点到云手机</h3>
        <p className="text-[var(--muted)]">
          目标：{selectedIds.length > 0 ? `已选 ${selectedIds.length} 台` : `全部 ${instances.length} 台`}。
          K30 1.1.9.3.1 真机验证 SOCKS5 / Shadowsocks / VLESS / Hysteria2 可用；anytls（返回 healthy 但容器无法出网）与 trojan 均已确认不可用，自动跳过。优先选择低延迟节点。
        </p>
        <div className="space-y-2">
          <label className="flex items-start gap-2 cursor-pointer xiya-subtle p-2.5 rounded-lg">
            <input
              type="radio"
              checked={assignMode === 'roundRobin'}
              onChange={() => onAssignModeChange('roundRobin')}
            />
            <div>
              <div className="font-medium text-[var(--text)]">一机一节点（按顺序轮询分配）</div>
              <div className="text-[11px] text-[var(--muted)]">优先使用 Xiya 代理池与低延迟 K30 兼容 VPN 节点，尽量避免多台撞 IP。</div>
            </div>
          </label>
          <label className="flex items-start gap-2 cursor-pointer xiya-subtle p-2.5 rounded-lg">
            <input
              type="radio"
              checked={assignMode === 'single'}
              onChange={() => onAssignModeChange('single')}
            />
            <div>
              <div className="font-medium text-[var(--text)]">统一绑定首个兼容节点</div>
              <div className="text-[11px] text-[var(--muted)]">所有目标云手机共用同一个出口节点。</div>
            </div>
          </label>
        </div>
        <div className="flex justify-end gap-2">
          <button type="button" className="xiya-btn xiya-btn-secondary cursor-pointer" onClick={onClose}>
            取消
          </button>
          <button
            type="button"
            className="xiya-btn xiya-btn-primary cursor-pointer"
            onClick={onAssign}
          >
            立即分配
          </button>
        </div>
      </div>
    </div>
  );
}

export function EdgeStopProxyConfirmModal({
  dbIds,
  onCancel,
  onConfirm
}: {
  dbIds: string[];
  onCancel: () => void;
  onConfirm: () => void;
}) {
  useEscapeToClose(true, false, onCancel);
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4">
      <div className="xiya-card-elevated max-w-sm w-full p-5 space-y-3 text-xs">
        <h3 className="text-sm font-semibold text-[var(--danger)] flex items-center gap-1.5">
          <AlertTriangle className="w-4 h-4" />
          确认停止代理（fail-open 提醒）
        </h3>
        <p className="text-[var(--muted)] leading-relaxed">
          停止代理后，所选 <b>{dbIds.length}</b> 台云手机将恢复<b>宿主机直连</b>，可能暴露真实网络 IP。如只是切换节点，请直接在下拉框选择新节点覆盖即可。
        </p>
        <div className="flex justify-end gap-2 pt-1">
          <button type="button" className="xiya-btn xiya-btn-secondary cursor-pointer" onClick={onCancel}>
            取消
          </button>
          <button
            type="button"
            className="xiya-btn bg-[var(--danger)] text-white cursor-pointer"
            onClick={onConfirm}
          >
            确认停止并直连
          </button>
        </div>
      </div>
    </div>
  );
}

export function EdgeDeleteConfirmModal({
  count,
  onCancel,
  onConfirm
}: {
  count: number;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  useEscapeToClose(true, false, onCancel);
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4">
      <div className="xiya-card-elevated max-w-sm w-full p-5 space-y-3 text-xs">
        <h3 className="text-sm font-semibold text-[var(--danger)]">确认删除云手机？</h3>
        <p className="text-[var(--muted)]">
          即将永久删除 <b>{count}</b> 台云手机实例及其容器数据，此操作不可恢复。
        </p>
        <div className="flex justify-end gap-2 pt-1">
          <button type="button" className="xiya-btn xiya-btn-secondary cursor-pointer" onClick={onCancel}>
            取消
          </button>
          <button
            type="button"
            className="xiya-btn bg-[var(--danger)] text-white cursor-pointer"
            onClick={onConfirm}
          >
            确认删除
          </button>
        </div>
      </div>
    </div>
  );
}
