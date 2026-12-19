import { invoke } from '@tauri-apps/api/core';
import type { CreateProxyInput, IpCheckResult, ProxyView } from '../types';
import { fallbackState, isTauriRuntime } from './shared';

export async function createProxy(input: CreateProxyInput): Promise<ProxyView> {
  if (!isTauriRuntime()) {
    const px: ProxyView = {
      id: 'px-' + Math.random().toString(36).slice(2, 10),
      label: input.label,
      proxyType: input.proxyType,
      host: input.host,
      port: input.port,
      username: input.username || '',
      hasPassword: Boolean(input.password),
      expectedCountry: (input.expectedCountry || '').toUpperCase(),
      lastCheck: null
    };
    fallbackState.proxies.push(px);
    return px;
  }
  return invoke<ProxyView>('create_proxy', { input });
}

export async function deleteProxy(proxyId: string): Promise<void> {
  if (!isTauriRuntime()) {
    fallbackState.proxies = fallbackState.proxies.filter((p) => p.id !== proxyId);
    fallbackState.profiles = fallbackState.profiles.map((p) =>
      p.proxyId === proxyId ? { ...p, proxyId: null } : p
    );
    return;
  }
  return invoke<void>('delete_proxy', { proxyId });
}

export async function updateProxy(proxyId: string, input: CreateProxyInput): Promise<ProxyView> {
  if (isTauriRuntime()) return invoke<ProxyView>('update_proxy', { proxyId, input });
  const index = fallbackState.proxies.findIndex((proxy) => proxy.id === proxyId);
  if (index < 0) throw new Error('找不到代理');
  const previous = fallbackState.proxies[index];
  const updated: ProxyView = {
    ...previous,
    label: input.label,
    proxyType: input.proxyType,
    host: input.host,
    port: input.port,
    username: input.username || '',
    hasPassword: input.password === undefined ? previous.hasPassword : Boolean(input.password),
    expectedCountry: (input.expectedCountry || '').toUpperCase(),
    lastCheck: null
  };
  fallbackState.proxies[index] = updated;
  return structuredClone(updated);
}

export async function testProxy(proxyId: string): Promise<IpCheckResult> {
  if (!isTauriRuntime()) {
    throw new Error('代理连通性检测需要在 Tauri 桌面端中执行');
  }
  return invoke<IpCheckResult>('test_proxy', { proxyId });
}
