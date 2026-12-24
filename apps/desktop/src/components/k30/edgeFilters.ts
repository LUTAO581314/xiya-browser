/** 从 baseUrl 中提取主机 IP/域名，如 http://198.51.100.10:18182 -> 198.51.100.10。 */
export function extractHostIp(baseUrl: string): string {
  const trimmed = (baseUrl || '').trim();
  if (!trimmed) return '';
  try {
    const withScheme = /^[a-z][a-z0-9+.-]*:\/\//i.test(trimmed) ? trimmed : `http://${trimmed}`;
    return new URL(withScheme).hostname;
  } catch {
    const stripped = trimmed.replace(/^[a-z][a-z0-9+.-]*:\/\//i, '');
    return stripped.split(/[/?#]/)[0].split(':')[0];
  }
}

/**
 * 基于宿主机 baseUrl 推断默认直连白名单：
 * 仅对私有 IPv4 局域网（10/8、172.16-31/12、192.168/16）返回所在 /24，
 * localhost、公网/保留地址、IPv6、域名或非法输入统一安全返回 []。
 */
export function defaultBypassIpsForHost(baseUrl: string): string[] {
  const host = extractHostIp(baseUrl);
  if (!host) return [];
  const match = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.exec(host);
  if (!match) return [];
  const octets = [match[1], match[2], match[3], match[4]].map((part) => Number(part));
  if (octets.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) return [];
  const [a, b, c] = octets;
  const isLan =
    a === 10 ||
    (a === 172 && b >= 16 && b <= 31) ||
    (a === 192 && b === 168);
  if (!isLan) return [];
  return [`${a}.${b}.${c}.0/24`];
}

/** 拆分逗号或换行分隔的 IP / 域名列表。 */
export function parseCommaLines(text: string): string[] {
  return text
    .split(/[\n,;]+/)
    .map((item) => item.trim())
    .filter(Boolean);
}
