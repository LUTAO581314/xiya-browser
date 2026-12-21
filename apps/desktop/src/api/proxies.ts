import { invoke } from '@tauri-apps/api/core';
import type {
  CreateProxyInput,
  IpCheckResult,
  ProxyRelayInput,
  ProxyRelayView,
  ProxyView
} from '../types';
import { fallbackState, isTauriRuntime } from './shared';

/**
 * Web 预览兜底：只构造非敏感 Relay 摘要，不在前端解析或持久化完整 URI。
 * 语义与后端 proxy_from_input 保持一致：
 * - primaryUri 留空（undefined 或空串）时沿用已有主 Relay；
 * - backupUri 为 undefined 时沿用已有备用 Relay，显式空串表示清除备用 Relay；
 * - removeRelay 先清除，再应用本次 relay 输入。
 */
function mergeFallbackRelayView(
  input: ProxyRelayInput,
  previous: ProxyRelayView | null | undefined
): ProxyRelayView {
  const prev = previous ?? null;
  const trimmedPrimaryUri = input.primaryUri?.trim() ?? '';
  const primaryReplaced = trimmedPrimaryUri.length > 0;
  const exitMode = input.exitMode?.trim() || prev?.exitMode || 'relay';
  const primaryName = primaryReplaced
    ? input.primaryName?.trim() || 'Relay'
    : prev?.primaryName || input.primaryName?.trim() || 'Relay';
  const primaryServer = primaryReplaced ? '' : prev?.primaryServer ?? '';
  const primaryPort = primaryReplaced ? 0 : prev?.primaryPort ?? 0;

  let backupName = prev?.backupName ?? null;
  let backupServer = prev?.backupServer ?? null;
  let backupPort = prev?.backupPort ?? null;
  let hasBackupUri = Boolean(prev?.hasBackupUri);
  if (input.backupUri !== undefined) {
    const trimmedBackupUri = input.backupUri.trim();
    if (trimmedBackupUri) {
      backupName = input.backupName?.trim() || 'Backup';
      backupServer = null;
      backupPort = null;
      hasBackupUri = true;
    } else {
      backupName = null;
      backupServer = null;
      backupPort = null;
      hasBackupUri = false;
    }
  }

  return {
    exitMode,
    primaryName,
    primaryServer,
    primaryPort,
    backupName,
    backupServer,
    backupPort,
    hasPrimaryUri: primaryReplaced ? true : Boolean(prev?.hasPrimaryUri),
    hasBackupUri
  };
}

function resolveFallbackRelay(
  input: CreateProxyInput,
  previous: ProxyRelayView | null | undefined
): ProxyRelayView | null {
  let relay = input.removeRelay ? null : previous ?? null;
  if (input.relay) {
    relay = mergeFallbackRelayView(input.relay, relay);
  }
  return relay;
}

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
      lastCheck: null,
      relay: resolveFallbackRelay(input, null)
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
    lastCheck: null,
    relay: resolveFallbackRelay(input, previous.relay)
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
