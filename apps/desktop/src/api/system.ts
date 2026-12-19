import { Channel, invoke } from '@tauri-apps/api/core';
import { version as packageVersion } from '../../package.json';
import type {
  AppSettings,
  AppStateResponse,
  AppUpdateStatus,
  EnvironmentHealthReport,
  ExtensionItem,
  HygieneCleanOptions,
  HygieneCleanResult,
  KernelInfo,
  LocalApiCheck,
  LocalApiStatus,
  NetworkAddress,
  RelayConfig,
  RelayStatus,
  UpdateDownloadProgress,
  WebhookConfig
} from '../types';
import { fallbackState, isTauriRuntime, localTimestamp } from './shared';

export async function getAppVersion(): Promise<string> {
  return isTauriRuntime() ? invoke<string>('get_app_version') : packageVersion;
}

export async function checkAppUpdate(): Promise<AppUpdateStatus> {
  return invoke<AppUpdateStatus>('check_app_update');
}

export async function installAppUpdate(version: string, onProgress: (progress: UpdateDownloadProgress) => void): Promise<string> {
  const progress = new Channel<UpdateDownloadProgress>();
  progress.onmessage = onProgress;
  return invoke<string>('install_app_update', { version, progress });
}

export async function openAppRelease(version?: string): Promise<void> {
  if (!isTauriRuntime()) {
    window.open('https://github.com/LUTAO581314/xiya-browser/releases/latest', '_blank', 'noopener,noreferrer');
    return;
  }
  return invoke<void>('open_app_release', { version: version ?? null });
}

export async function localApiStatus(): Promise<LocalApiStatus> {
  return invoke<LocalApiStatus>('get_local_api');
}

export async function configureLocalApi(enabled: boolean, port: number, allowProxyHosts: string[], allowProxyOrigins: string[]): Promise<LocalApiStatus> {
  return invoke<LocalApiStatus>('configure_local_api', { enabled, port, allowProxyHosts, allowProxyOrigins });
}

export async function rotateLocalApiToken(): Promise<LocalApiStatus> {
  return invoke<LocalApiStatus>('rotate_local_api_token');
}

export async function checkLocalApi(): Promise<LocalApiCheck> {
  return invoke<LocalApiCheck>('check_local_api');
}

export async function getAppState(): Promise<AppStateResponse> {
  if (!isTauriRuntime()) return structuredClone(fallbackState);
  return invoke<AppStateResponse>('get_app_state');
}

export async function saveSettings(settings: AppSettings): Promise<AppSettings> {
  if (!isTauriRuntime()) {
    fallbackState.settings = settings;
    return settings;
  }
  return invoke<AppSettings>('save_settings', { settings });
}

export async function listExtensions(): Promise<ExtensionItem[]> {
  if (!isTauriRuntime()) return [...fallbackState.extensions];
  return invoke<ExtensionItem[]>('list_extensions');
}

export async function chooseExtensionFolder(): Promise<string | null> {
  return invoke<string | null>('choose_extension_folder');
}

export async function importExtensionDir(dirPath: string, scope?: string): Promise<ExtensionItem> {
  if (!isTauriRuntime()) {
    throw new Error('本地目录导入需要在 Tauri 桌面端中执行');
  }
  return invoke<ExtensionItem>('import_extension_dir', { dirPath, scope: scope ?? null });
}

export async function updateExtensionScope(extId: string, scope: string, enabled: boolean): Promise<ExtensionItem> {
  if (!isTauriRuntime()) {
    const ext = fallbackState.extensions.find((e) => e.id === extId);
    if (!ext) throw new Error('Not found');
    ext.scope = scope;
    ext.enabled = enabled;
    return ext;
  }
  return invoke<ExtensionItem>('update_extension_scope', { extId, scope, enabled });
}

export async function deleteExtension(extId: string): Promise<void> {
  if (!isTauriRuntime()) {
    fallbackState.extensions = fallbackState.extensions.filter((e) => e.id !== extId);
    return;
  }
  return invoke<void>('delete_extension', { extId });
}

export async function listKernels(): Promise<KernelInfo[]> {
  if (!isTauriRuntime()) return [...fallbackState.kernels];
  return invoke<KernelInfo[]>('list_kernels');
}

export async function openDataDir(): Promise<void> {
  if (!isTauriRuntime()) return;
  return invoke<void>('open_data_dir');
}

export async function listNetworkAddresses(): Promise<NetworkAddress[]> {
  if (!isTauriRuntime()) return [];
  return invoke<NetworkAddress[]>('list_network_addresses');
}

// ---- 经 Team Server 反向中继 ----

export async function getRelayStatus(): Promise<RelayStatus> {
  if (!isTauriRuntime()) {
    return {
      enabled: false,
      hostId: '',
      running: false,
      connected: false,
      reconnects: 0,
      lastError: '浏览器预览模式不会连接 Team Server 中继，请使用 Tauri 桌面端',
      relayUrl: null
    };
  }
  return invoke<RelayStatus>('get_relay_status');
}

export async function saveRelayConfig(config: RelayConfig): Promise<RelayStatus> {
  if (!isTauriRuntime()) throw new Error('反向中继需要在 Tauri 桌面端中配置');
  return invoke<RelayStatus>('save_relay_config', { config });
}

// ---- 手机告警推送（Webhook）----

export async function getWebhookConfig(): Promise<WebhookConfig> {
  if (!isTauriRuntime()) {
    return { enabled: false, provider: 'feishu', url: '', chatId: '', secret: '' };
  }
  return invoke<WebhookConfig>('get_webhook_config');
}

export async function saveWebhookConfig(config: WebhookConfig): Promise<WebhookConfig> {
  if (!isTauriRuntime()) throw new Error('手机告警推送需要在 Tauri 桌面端中配置');
  return invoke<WebhookConfig>('save_webhook_config', { config });
}

export async function testWebhook(): Promise<string> {
  if (!isTauriRuntime()) throw new Error('手机告警推送需要在 Tauri 桌面端中配置');
  return invoke<string>('test_webhook');
}

// ---- 环境清洗与自检 ----

export async function inspectEnvironmentHealth(): Promise<EnvironmentHealthReport> {
  if (!isTauriRuntime()) {
    return {
      checkedAt: localTimestamp(),
      overall: 'ok',
      totalProfiles: fallbackState.profiles.length,
      runningProfiles: 0,
      reclaimableBytes: 0,
      duplicateSeedCount: 0,
      staleLockCount: 0,
      orphanDirCount: 0,
      brokenRefCount: 0,
      items: [
        {
          id: 'kernel',
          title: '指纹内核与防泄露门禁',
          level: 'ok',
          summary: 'FingerprintChromium 148.0.7778.215 就绪',
          details: ['WebRTC 防泄露已开启（--disable-non-proxied-udp）']
        }
      ]
    };
  }
  return invoke<EnvironmentHealthReport>('inspect_environment_health');
}

export async function cleanEnvironmentHygiene(options: HygieneCleanOptions): Promise<HygieneCleanResult> {
  if (!isTauriRuntime()) {
    throw new Error('环境清洗需要在 Tauri 桌面端中执行');
  }
  return invoke<HygieneCleanResult>('clean_environment_hygiene', { options });
}
