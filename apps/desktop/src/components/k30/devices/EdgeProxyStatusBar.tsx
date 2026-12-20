import type { K30ProxyStatusView } from '../edgeUtils';

export function ProxyEgressBadge({
  status,
  probing,
  busy,
  onProbe
}: {
  status: K30ProxyStatusView;
  probing: boolean;
  busy?: boolean;
  onProbe: () => void;
}) {
  const colorVar =
    status.tone === 'success'
      ? 'var(--success)'
      : status.tone === 'danger'
        ? 'var(--danger)'
        : 'var(--warning)';
  return (
    <div className="flex items-center gap-1.5 text-[10px] whitespace-nowrap">
      <span
        className="inline-flex items-center gap-1 min-w-0"
        style={{ color: colorVar }}
        title={status.title}
      >
        <span
          className={`xiya-status-dot shrink-0 ${status.state === 'egress_ok' ? 'xiya-status-dot-live' : ''}`}
          style={{ background: colorVar }}
        />
        <span className="truncate">{status.label}</span>
      </span>
      {status.warning && (
        <span
          className="shrink-0 cursor-help text-[10px] text-[var(--warning)]"
          title={`${status.warning}（固件控制面口径，不代表出网结果；以真实拨测为准）`}
        >
          ⚠ legacy
        </span>
      )}
      <button
        type="button"
        className="xiya-btn xiya-btn-secondary py-0.5 px-1.5 text-[10px] cursor-pointer"
        disabled={probing || busy}
        onClick={onProbe}
        title="调用 k30_proxy_probe_egress 向云机容器发起真实出网拨测（cbs_proxy_get.healthy 不代表外网已通）"
      >
        {probing ? '拨测中…' : '测出网'}
      </button>
    </div>
  );
}
