export interface CookieSummary {
  empty: boolean;
  label: string;
}

export function describeCookieText(raw: string): CookieSummary {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { empty: true, label: '未填写' };
  }
  if (trimmed.startsWith('[') || trimmed.startsWith('{')) {
    try {
      const parsed = JSON.parse(trimmed);
      if (Array.isArray(parsed)) {
        return { empty: false, label: `JSON · ${parsed.length} 条` };
      }
      if (parsed && typeof parsed === 'object') {
        const count = Array.isArray((parsed as { cookies?: unknown[] }).cookies)
          ? (parsed as { cookies: unknown[] }).cookies.length
          : Object.keys(parsed as Record<string, unknown>).length;
        return { empty: false, label: `JSON · ${count} 条` };
      }
    } catch {
      // fall through to generic text checks
    }
  }

  const pairs = trimmed
    .split(/[;\r\n]+/)
    .map((s) => s.trim())
    .filter((s) => s.includes('=') && !s.startsWith('#'));
  if (pairs.length > 0) {
    return { empty: false, label: `Cookie · ${pairs.length} 项` };
  }

  return { empty: false, label: `已填 ${trimmed.length} 字符` };
}

export function profileBadgeText(platform: string, name: string, maxLen = 6): string {
  const p = platform.trim();
  if (p) return p.slice(0, maxLen);
  const n = name.trim();
  return (n ? n.slice(0, 1) : '#').toUpperCase();
}
