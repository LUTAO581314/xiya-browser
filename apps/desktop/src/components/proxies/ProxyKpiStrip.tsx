import { Globe } from 'lucide-react';

interface Props {
  kpis: {
    total: number;
    okCount: number;
    failedCount: number;
    untestedCount: number;
    avgLatency: number | null;
    countryCount: number;
  };
  vpnNodeCount: number;
  boundCloudCount: number;
}

export function ProxyKpiStrip({ kpis, vpnNodeCount, boundCloudCount }: Props) {
  return (
    <div className="grid grid-cols-2 md:grid-cols-5 gap-2">
      <div className="xiya-card px-3 py-2 flex items-center justify-between gap-2">
        <span className="text-[11px] text-[var(--muted)]">代理节点</span>
        <span className="text-sm font-semibold font-mono tabular-nums">{kpis.total}</span>
      </div>
      <div className="xiya-card px-3 py-2 flex items-center justify-between gap-2">
        <span className="text-[11px] text-[var(--muted)]">测活可用</span>
        <div className="flex items-baseline gap-1.5">
          <span className="text-sm font-semibold font-mono tabular-nums" style={{ color: kpis.okCount > 0 ? 'var(--success)' : undefined }}>
            {kpis.okCount}
          </span>
          {kpis.failedCount > 0 && (
            <span className="text-[10px] font-mono tabular-nums" style={{ color: 'var(--danger)' }}>
              {kpis.failedCount} 异常
            </span>
          )}
        </div>
      </div>
      <div className="xiya-card px-3 py-2 flex items-center justify-between gap-2">
        <span className="text-[11px] text-[var(--muted)]">平均延迟</span>
        <span className="text-sm font-semibold font-mono tabular-nums">
          {kpis.avgLatency !== null ? `${kpis.avgLatency}ms` : '—'}
        </span>
      </div>
      <div className="xiya-card px-3 py-2 flex items-center justify-between gap-2">
        <span className="text-[11px] text-[var(--muted)]">VPN 订阅节点</span>
        <span className="text-sm font-semibold font-mono tabular-nums text-[var(--accent)]">
          {vpnNodeCount}
        </span>
      </div>
      <div className="xiya-card px-3 py-2 flex items-center justify-between gap-2">
        <span className="text-[11px] text-[var(--muted)]">国家 / 已绑云机</span>
        <div className="flex items-center gap-1.5 text-sm font-semibold font-mono tabular-nums">
          <Globe className="w-3.5 h-3.5 text-[var(--accent)]" aria-hidden="true" />
          <span>{kpis.countryCount}</span>
          <span className="text-[var(--muted)] font-normal">/</span>
          <span>{boundCloudCount}</span>
        </div>
      </div>
    </div>
  );
}
