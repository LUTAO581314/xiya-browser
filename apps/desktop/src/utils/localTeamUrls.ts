import type { LocalTeamServerStatus } from '../types';

export interface LocalTeamLanUrl {
  kind: string;
  label: string;
  url: string;
}

export function isLoopbackBindHost(bindHost: string | null | undefined): boolean {
  const host = (bindHost || '').trim().toLowerCase().replace(/^\[|\]$/g, '');
  return host === 'localhost' || host === '::1' || host === '127.0.0.1' || host.startsWith('127.');
}

export function cleanLocalTeamLanUrls(
  localServer: Pick<LocalTeamServerStatus, 'bindHost' | 'port' | 'networkAddresses' | 'lanUrls'> | null | undefined
): LocalTeamLanUrl[] {
  if (!localServer || isLoopbackBindHost(localServer.bindHost)) return [];
  const bindHost = (localServer.bindHost || '').trim();
  if (bindHost && bindHost !== '0.0.0.0' && bindHost !== '::') {
    const boundUrls = (localServer.lanUrls ?? []).map((url) => ({ kind: 'lan', label: url, url }));
    if (boundUrls.length > 0) return boundUrls;
    const url = `http://${bindHost}:${localServer.port}`;
    return [{ kind: 'lan', label: url, url }];
  }
  if (localServer.networkAddresses && localServer.networkAddresses.length > 0) {
    const valid = localServer.networkAddresses
      .filter((addr) => addr.kind !== 'virtual' && addr.kind !== 'loopback')
      .map((addr) => ({
        kind: String(addr.kind),
        label: addr.label,
        url: `http://${addr.address}:${localServer.port}`
      }));
    if (valid.length > 0) return valid;
  }
  return (localServer.lanUrls ?? []).map((url) => ({ kind: 'lan', label: url, url }));
}
