import type { ReactNode } from 'react';
import { AlertTriangle, Cpu, HardDrive, Server, Smartphone, Thermometer } from 'lucide-react';
import { formatMb, type K30InstanceView } from '../edgeUtils';

function KpiChip({
  icon,
  label,
  value,
  percent
}: {
  icon: ReactNode;
  label: string;
  value: string;
  percent?: number;
}) {
  const clamped =
    percent !== undefined && Number.isFinite(percent)
      ? Math.max(0, Math.min(100, percent))
      : null;
  const barColor =
    clamped === null
      ? 'var(--accent)'
      : clamped >= 85
        ? 'var(--danger)'
        : clamped >= 70
          ? 'var(--warning)'
          : 'var(--success)';
  return (
    <div className="xiya-subtle rounded-lg px-2.5 py-2 flex flex-col gap-1.5 min-w-0">
      <div className="flex items-center gap-2 min-w-0">
        <div className="text-[var(--muted)] shrink-0">{icon}</div>
        <div className="min-w-0 flex-1">
          <div className="text-[10px] text-[var(--muted)] truncate">{label}</div>
          <div className="text-xs font-semibold font-mono tabular-nums text-[var(--text)] truncate">{value}</div>
        </div>
      </div>
      {clamped !== null && (
        <div className="h-1 w-full rounded-full bg-[var(--border)]/50 overflow-hidden">
          <div
            className="h-full rounded-full transition-all duration-300"
            style={{ width: `${clamped}%`, background: barColor }}
          />
        </div>
      )}
    </div>
  );
}

export function HostKpiGrid({
  sysInfo,
  instances
}: {
  sysInfo: Record<string, unknown> | null;
  instances: K30InstanceView[];
}) {
  const cpuPercent =
    sysInfo?.cpu !== undefined && sysInfo?.cpu !== null ? `${sysInfo.cpu}%` : '-';
  const memText =
    sysInfo?.mem_total !== undefined && sysInfo?.mem_total !== null
      ? `${sysInfo.mem_percent ?? 0}% · ${formatMb(sysInfo.mem_total)}`
      : '-';
  const mmcText =
    sysInfo?.mmc_total !== undefined && sysInfo?.mmc_total !== null
      ? `${sysInfo.mmc_percent ?? 0}% · ${formatMb(sysInfo.mmc_total)}`
      : '-';
  const tempText =
    sysInfo?.temperatures !== undefined && sysInfo?.temperatures !== null
      ? `${sysInfo.temperatures}°C`
      : '-';
  return (
    <div className="grid grid-cols-2 sm:grid-cols-5 gap-2">
      <KpiChip
        icon={<Cpu className="w-3.5 h-3.5" />}
        label="CPU"
        value={cpuPercent}
        percent={typeof sysInfo?.cpu === 'number' ? sysInfo.cpu : Number(sysInfo?.cpu)}
      />
      <KpiChip
        icon={<Server className="w-3.5 h-3.5" />}
        label="内存"
        value={memText}
        percent={typeof sysInfo?.mem_percent === 'number' ? sysInfo.mem_percent : Number(sysInfo?.mem_percent)}
      />
      <KpiChip
        icon={<HardDrive className="w-3.5 h-3.5" />}
        label="MMC"
        value={mmcText}
        percent={typeof sysInfo?.mmc_percent === 'number' ? sysInfo.mmc_percent : Number(sysInfo?.mmc_percent)}
      />
      <KpiChip icon={<Thermometer className="w-3.5 h-3.5" />} label="温度" value={tempText} />
      <KpiChip
        icon={<Smartphone className="w-3.5 h-3.5" />}
        label="实例 / 已绑代理"
        value={`${instances.length} / ${instances.filter((i) => Boolean(i.proxyLabel)).length}`}
      />
    </div>
  );
}

export function SwapWarningBanner({
  warning,
  totalMb
}: {
  warning: string | null;
  totalMb: number | null;
}) {
  if (!warning) return null;
  return (
    <div className="rounded-lg border border-[var(--danger)]/50 bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)] flex flex-wrap items-center gap-2">
      <AlertTriangle className="w-4 h-4 shrink-0" />
      <span className="font-semibold">{warning}</span>
      {totalMb !== null && (
        <span className="text-[10px] font-mono opacity-80">
          Swap 总量 {formatMb(totalMb)}
        </span>
      )}
    </div>
  );
}
