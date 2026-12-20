// K30 宿主机指标 / 存储 / 探针地理纯函数（独立子模块，经 edgeUtils barrel 统一导出）。

export interface K30SwapStatus {
  percent: number | null;
  memPercent: number | null;
  totalMb: number | null;
  level: 'none' | 'warning' | 'danger';
  warning: string | null;
}

export interface K30StorageInfo {
  mode: string | null;
  mounted: boolean | null;
  root: string;
  extraTotalMb: number | null;
  extraUsedMb: number | null;
  notice: string | null;
  tone: 'muted' | 'warning' | 'success';
}

export interface K30ExitGeo {
  exitCountry: string | null;
  exitRegion: string | null;
  exitCity: string | null;
}

function unwrapEnvelope(val: unknown): Record<string, unknown> | null {
  if (val && typeof val === 'object') {
    const obj = val as Record<string, unknown>;
    const data = obj.data;
    if (data && typeof data === 'object' && !Array.isArray(data)) {
      return data as Record<string, unknown>;
    }
    return obj;
  }
  return null;
}

function parseOptionalNumber(value: unknown): number | null {
  if (typeof value === 'number' && Number.isFinite(value)) return value;
  if (typeof value === 'string' && value.trim()) {
    const parsed = Number(value.trim().replace(/%$/, ''));
    if (Number.isFinite(parsed)) return parsed;
  }
  return null;
}

function pickOptionalString(obj: Record<string, unknown>, keys: string[]): string | null {
  for (const key of keys) {
    const value = obj[key];
    if (typeof value === 'string' && value.trim()) {
      return value.trim();
    }
  }
  return null;
}

/** 归一出网拨测的归属地字段（国家/地区/城市，兼容 camelCase 与 snake_case）。 */
export function readK30ExitGeo(source: Record<string, unknown>): K30ExitGeo {
  return {
    exitCountry: pickOptionalString(source, ['exitCountry', 'exit_country']),
    exitRegion: pickOptionalString(source, ['exitRegion', 'exit_region']),
    exitCity: pickOptionalString(source, ['exitCity', 'exit_city'])
  };
}

/** 兼容 systemInfo 直接对象 / {code,data} / 多层 data 信封，返回实际指标对象。 */
export function unwrapK30SystemInfo(raw: unknown): Record<string, unknown> | null {
  let current: unknown = raw;
  for (let depth = 0; depth < 4; depth++) {
    if (!current || typeof current !== 'object' || Array.isArray(current)) return null;
    const obj = current as Record<string, unknown>;
    const hasMetrics = [
      'swap_percent',
      'swap_total',
      'swapPercent',
      'swapTotal',
      'cpu',
      'mem_percent',
      'mem_total',
      'mmc_percent',
      'mmc_total',
      'kernel_version',
      'cbs_version'
    ].some((key) => key in obj);
    if (hasMetrics) return obj;
    const nested = obj.data;
    if (nested && typeof nested === 'object' && !Array.isArray(nested)) {
      current = nested as Record<string, unknown>;
      continue;
    }
    return obj;
  }
  return current && typeof current === 'object' && !Array.isArray(current)
    ? (current as Record<string, unknown>)
    : null;
}

function formatStorageCapacity(mb: number): string {
  if (mb >= 1024) return `${(mb / 1024).toFixed(1)} GB`;
  return `${Math.round(mb)} MB`;
}

function formatPercentValue(percent: number): string {
  return Number.isInteger(percent) ? String(percent) : percent.toFixed(1);
}

function readOptionalNumber(value: unknown): number | null {
  if (typeof value === 'number' && Number.isFinite(value)) return value;
  if (typeof value === 'string' && value.trim()) {
    const parsed = Number(value.trim());
    if (Number.isFinite(parsed)) return parsed;
  }
  return null;
}

/**
 * 读取 /v1/systeminfo 的 Swap / 内存水位并按压力分级：
 * - danger: mem_percent >= 90 或（mem_percent >= 85 且 swap_percent >= 95）
 * - warning: swap_percent >= 90 且 mem_percent < 85（K30 的 swap 是 zram 压缩盘，不建议盲目扩容）
 */
export function readK30SwapStatus(systemInfo: unknown): K30SwapStatus {
  const info = unwrapK30SystemInfo(systemInfo);
  const percent = parseOptionalNumber(info?.swap_percent ?? info?.swapPercent);
  const memPercent = parseOptionalNumber(info?.mem_percent ?? info?.memPercent);
  const totalMb = parseOptionalNumber(info?.swap_total ?? info?.swapTotal);
  let level: K30SwapStatus['level'] = 'none';
  let warning: string | null = null;
  if (
    memPercent !== null &&
    (memPercent >= 90 ||
      (memPercent >= 85 && percent !== null && percent >= 95))
  ) {
    level = 'danger';
    warning = `内存压力过高 (${formatPercentValue(memPercent)}%) 且 Swap 已满 · 建议立即停掉闲置云机避免卡顿或 OOM`;
  } else if (
    percent !== null &&
    percent >= 90 &&
    memPercent !== null &&
    memPercent < 85
  ) {
    level = 'warning';
    const size =
      totalMb !== null && totalMb > 0 ? ` (${formatStorageCapacity(totalMb)})` : '';
    warning = `Swap 已满${size} · 内存 ${formatPercentValue(memPercent)}%（若为 zram 且出现卡顿，建议优先停掉闲置云机；不建议盲目扩容 zram）`;
  }
  return { percent, memPercent, totalMb, level, warning };
}

/**
 * 解析主存储 / 扩展数据盘状态。
 * K30 CBS 1.1.9.3.1 的 `/v1/systeminfo` 把主盘 (/userdata) 报在 `mmc_*` 字段；
 * `/storage/status` 只有在挂载第二块独立扩展数据盘时才返回 ssd/new_ssd，
 * 仅主盘时为 trial（root=/userdata/cbs_lv）。扩展盘容量优先取 `/v1/get_hardware_cfg` 的 ssd_*。
 */
export function readK30StorageInfo(
  hardwareCfgRaw: unknown,
  storageRaw: unknown
): K30StorageInfo {
  const hardwareCfg = hardwareCfgRaw ? unwrapEnvelope(hardwareCfgRaw) : null;
  const storage = storageRaw ? unwrapEnvelope(storageRaw) : null;
  const mode =
    typeof storage?.mode === 'string' && storage.mode.trim()
      ? storage.mode.trim().toLowerCase()
      : null;
  const mounted = typeof storage?.mounted === 'boolean' ? storage.mounted : null;
  const root =
    typeof storage?.root === 'string' && storage.root.trim()
      ? storage.root.trim()
      : '/userdata/cbs_lv';
  const extraTotalMb = readOptionalNumber(hardwareCfg?.ssd_total);
  const extraUsedMb = readOptionalNumber(hardwareCfg?.ssd_use);
  const hasExtraDisk =
    (extraTotalMb !== null && extraTotalMb > 0) || mode === 'ssd';
  let notice: string | null = null;
  let tone: K30StorageInfo['tone'] = 'muted';
  if (mode === 'new_ssd') {
    const candidate = storage?.candidate as Record<string, unknown> | undefined;
    const model = typeof candidate?.model === 'string' ? candidate.model : '';
    const size = typeof candidate?.size === 'string' ? candidate.size : '';
    const descriptor = model || size ? `（${[model, size].filter(Boolean).join(' · ')}）` : '';
    notice = `检测到待挂载的额外扩展数据盘${descriptor}（CBS mode: new_ssd），请在 VMOS Edge 中确认挂载/导入后再使用。`;
    tone = 'warning';
  } else if (hasExtraDisk) {
    const usage =
      extraTotalMb !== null && extraTotalMb > 0
        ? `，总容量 ${formatStorageCapacity(extraTotalMb)}${
            extraUsedMb !== null ? `，已用 ${formatStorageCapacity(extraUsedMb)}` : ''
          }`
        : '';
    notice = `额外扩展数据盘已挂载（CBS mode: ${mode ?? 'ssd'}${usage}）。`;
    tone = 'success';
  } else if (mode === 'trial' || (mode === null && mounted === false)) {
    notice = `未挂载额外扩展数据盘（当前使用主盘 ${root}，CBS mode: ${mode ?? 'trial'}）。`;
  } else if (mode) {
    notice = `存储状态：CBS mode: ${mode}${
      mounted === false ? '（未挂载）' : mounted === true ? '（已挂载）' : ''
    }。`;
  }
  return { mode, mounted, root, extraTotalMb, extraUsedMb, notice, tone };
}

/** Only conclude that images are missing when the host is online and the image list is actually empty. */
export function isK30ImagesEmpty(
  overview: { online?: boolean | null; images?: unknown[] | null } | null | undefined
): boolean {
  if (!overview || !overview.online) return false;
  return Array.isArray(overview.images) && overview.images.length === 0;
}
