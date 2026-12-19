import { Activity, Link2, Plus, Upload } from 'lucide-react';

interface Props {
  proxiesCount: number;
  testingAll: boolean;
  testingId: string | null;
  onTestAll: () => void;
  onOpenVpnImport: () => void;
  onToggleImport: () => void;
  onAddProxy: () => void;
}

export function ProxyToolbar({
  proxiesCount,
  testingAll,
  testingId,
  onTestAll,
  onOpenVpnImport,
  onToggleImport,
  onAddProxy
}: Props) {
  return (
    <div className="xiya-card-elevated p-4 flex flex-wrap items-center justify-between gap-2">
      <div className="space-y-0.5">
        <div className="text-sm font-semibold">网络代理与 Rust 本地转发桥</div>
        <div className="text-[var(--muted)]">
          支持任意代理串一键粘贴自动解析；Chromium 启动环境时自动拉起本地无密码转发桥（动态端口避让系统保留段）。
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-2 shrink-0">
        <button
          type="button"
          disabled={proxiesCount === 0 || testingAll || Boolean(testingId)}
          onClick={onTestAll}
          className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1.5 px-3.5 py-1.5 font-medium cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed"
        >
          <Activity className="w-3.5 h-3.5 text-[var(--accent)]" />
          {testingAll ? '批量测活中…' : '全部一键测活'}
        </button>
        <button
          type="button"
          onClick={onOpenVpnImport}
          className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1.5 px-3.5 py-1.5 font-medium cursor-pointer"
        >
          <Link2 className="w-3.5 h-3.5 text-[var(--accent)]" />
          导入 VPN / 订阅
        </button>
        <button
          type="button"
          onClick={onToggleImport}
          className="xiya-btn xiya-btn-primary inline-flex items-center gap-1.5 px-3.5 py-1.5 font-medium cursor-pointer"
        >
          <Upload className="w-3.5 h-3.5" />
          一键导入
        </button>
        <button
          type="button"
          onClick={onAddProxy}
          className="xiya-btn xiya-btn-secondary inline-flex items-center gap-1.5 px-3.5 py-1.5 font-medium cursor-pointer"
        >
          <Plus className="w-3.5 h-3.5" />
          手动添加
        </button>
      </div>
    </div>
  );
}
