import { Search, X } from 'lucide-react';

export type ProxyStatusFilter = 'all' | 'ok' | 'failed' | 'untested';

interface Props {
  filterTabs: { id: ProxyStatusFilter; label: string; count: number }[];
  statusFilter: ProxyStatusFilter;
  onStatusFilterChange: (status: ProxyStatusFilter) => void;
  search: string;
  onSearchChange: (value: string) => void;
}

export function ProxyFilterBar({
  filterTabs,
  statusFilter,
  onStatusFilterChange,
  search,
  onSearchChange
}: Props) {
  return (
    <div className="flex flex-wrap items-center justify-between gap-2">
      <div className="xiya-segmented" role="tablist" aria-label="代理测活状态筛选">
        {filterTabs.map((ft) => (
          <button
            key={ft.id}
            type="button"
            role="tab"
            aria-selected={statusFilter === ft.id}
            data-active={statusFilter === ft.id}
            onClick={() => onStatusFilterChange(ft.id)}
            className="xiya-segmented-item inline-flex items-center gap-1.5 cursor-pointer tabular-nums"
          >
            <span>{ft.label}</span>
            <span className="text-[11px] opacity-75 font-mono">{ft.count}</span>
          </button>
        ))}
      </div>

      <label className="relative grow sm:grow-0 min-w-[240px] max-w-sm">
        <Search className="absolute left-2.5 top-1/2 -translate-y-1/2 w-3.5 h-3.5 text-[var(--muted)] pointer-events-none" aria-hidden="true" />
        <input
          type="search"
          data-xiya-search="true"
          aria-label="搜索代理节点"
          value={search}
          onChange={(e) => onSearchChange(e.target.value)}
          placeholder="搜索别名、主机、国家或出口 IP"
          className="xiya-input w-full pl-8 pr-8 py-1.5 text-xs"
        />
        {search && (
          <button
            type="button"
            onClick={() => onSearchChange('')}
            aria-label="清空代理搜索"
            className="absolute right-2 top-1/2 -translate-y-1/2 p-0.5 rounded hover:bg-[var(--bg-hover)] text-[var(--muted)] hover:text-[var(--text)] cursor-pointer"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        )}
      </label>
    </div>
  );
}
