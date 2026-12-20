export type EdgeNotify = (msg: string, tone?: 'info' | 'success' | 'error') => void;

export type SortKey = 'userName' | 'createdAt' | 'status';
export type StatusFilter = 'all' | 'running' | 'stopped';
export type TypeFilter = 'all' | 'real' | 'virtual';
export type ProxyFilter = 'all' | 'bound' | 'unbound';
export type ViewMode = 'table' | 'grid';

export interface ScheduleProbeOptions {
  announce?: boolean;
  force?: boolean;
  label?: string;
  seq?: number;
}
