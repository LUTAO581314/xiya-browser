import { invoke } from '@tauri-apps/api/core';
import type {
  CreateHubPostInput,
  CreateTeamMemberInput,
  HubDownloadedMedia,
  HubMediaMeta,
  HubMessage,
  HubOverview,
  HubPost,
  HubPurgeResult,
  LocalTeamServerConfig,
  LocalTeamServerStatus,
  RemoteConsoleConfig,
  RemoteConsoleStatus,
  SnapshotConflict,
  TeamAuditLog,
  TeamAuditQuery,
  TeamBatchResult,
  TeamBatchRow,
  TeamBatchSelection,
  TeamDevice,
  TeamDeviceStatus,
  TeamHealth,
  TeamInviteBundle,
  TeamLease,
  TeamResourceKind,
  TeamResourceMeta,
  TeamResourceSyncResult,
  TeamShareResult,
  TeamStatus,
  TeamSyncAllResult,
  TeamUser,
  UpdateTeamMemberInput
} from '../types';
import { isTauriRuntime } from './shared';

// ---- M3 团队协作（Team Server）----

export async function getTeamStatus(): Promise<TeamStatus> {
  if (!isTauriRuntime()) {
    return {
      enabled: false,
      loggedIn: false,
      serverUrl: '',
      username: '',
      userId: '',
      role: '',
      allowedGroups: [],
      deviceName: '',
      vaultKeySet: false,
      health: null,
      locks: [],
      profiles: [],
      events: [],
      lastError: '浏览器预览模式不会连接 Team Server，请使用 Tauri 桌面端'
    };
  }
  return invoke<TeamStatus>('get_team_status');
}

export async function teamBootstrap(serverUrl: string, username: string, password: string): Promise<TeamStatus> {
  return invoke<TeamStatus>('team_bootstrap', { serverUrl, username, password });
}

/** 检测输入框中的 Team Server 地址（不写入持久化配置）。 */
export async function teamProbeServer(serverUrl: string): Promise<TeamHealth> {
  if (!isTauriRuntime()) {
    throw new Error('浏览器预览模式不会连接 Team Server，请使用 Tauri 桌面端。');
  }
  return invoke<TeamHealth>('team_probe_server', { serverUrl });
}

export async function teamLogin(serverUrl: string, username: string, password: string): Promise<TeamStatus> {
  return invoke<TeamStatus>('team_login', { serverUrl, username, password });
}

export async function teamLogout(): Promise<TeamStatus> {
  return invoke<TeamStatus>('team_logout');
}

export async function teamGenerateVaultKey(): Promise<string> {
  return invoke<string>('team_generate_vault_key');
}

export async function teamSetVaultKey(vaultKey: string): Promise<TeamStatus> {
  return invoke<TeamStatus>('team_set_vault_key', { vaultKey });
}

export async function teamSyncPull(): Promise<TeamStatus> {
  return invoke<TeamStatus>('team_sync_pull');
}

export async function teamSyncAll(): Promise<TeamSyncAllResult> {
  return invoke<TeamSyncAllResult>('team_sync_all');
}

export async function teamCreateInviteCode(options?: {
  username?: string;
  password?: string;
  serverUrlOverride?: string;
}): Promise<TeamInviteBundle> {
  return invoke<TeamInviteBundle>('team_create_invite_code', {
    username: options?.username?.trim() ? options.username.trim() : null,
    password: options?.password ?? null,
    serverUrlOverride: options?.serverUrlOverride?.trim() ? options.serverUrlOverride.trim() : null
  });
}

export async function teamAcceptInviteCode(
  inviteCode: string,
  options?: { usernameOverride?: string; passwordOverride?: string }
): Promise<TeamSyncAllResult> {
  return invoke<TeamSyncAllResult>('team_accept_invite_code', {
    inviteCode,
    usernameOverride: options?.usernameOverride?.trim() ? options.usernameOverride.trim() : null,
    passwordOverride: options?.passwordOverride ?? null
  });
}

export async function teamShareProfiles(profileIds: string[], group?: string): Promise<TeamShareResult> {
  return invoke<TeamShareResult>('team_share_profiles', {
    profileIds,
    group: group?.trim() ? group.trim() : null
  });
}

export async function teamUnshareResource(
  kind: TeamResourceKind | 'stateful_profile',
  resourceId: string
): Promise<void> {
  return invoke<void>('team_unshare_resource', { kind, resourceId });
}

export async function teamPushProfile(profileId: string): Promise<string> {
  return invoke<string>('team_push_profile', { profileId });
}

export async function listTeamResources(): Promise<TeamResourceMeta[]> {
  return invoke<TeamResourceMeta[]>('team_list_resources');
}

export async function publishTeamResource(kind: TeamResourceKind, resourceId: string, group: string): Promise<TeamResourceMeta> {
  return invoke<TeamResourceMeta>('team_publish_resource', { kind, resourceId, group });
}

export async function syncTeamResources(): Promise<TeamResourceSyncResult> {
  return invoke<TeamResourceSyncResult>('team_sync_resources');
}

export async function getOwnTeamDevice(): Promise<TeamDeviceStatus | null> {
  return invoke<TeamDeviceStatus | null>('team_get_own_device');
}

export async function requestTeamDevice(): Promise<TeamDeviceStatus> {
  return invoke<TeamDeviceStatus>('team_request_device');
}

export async function listTeamDevices(): Promise<TeamDevice[]> {
  return invoke<TeamDevice[]>('team_list_devices');
}

export async function approveTeamDevice(deviceId: string, expectedRevision: number, pairingCode: string): Promise<TeamDevice> {
  return invoke<TeamDevice>('team_approve_device', { deviceId, expectedRevision, pairingCode });
}

export async function previewTeamBatch(group: string): Promise<TeamBatchRow[]> {
  return invoke<TeamBatchRow[]>('team_preview_batch', { group });
}

export async function republishTeamGroup(group: string, selected: TeamBatchSelection[]): Promise<TeamBatchResult> {
  return invoke<TeamBatchResult>('team_republish_group', { group, selected });
}

export async function teamListMembers(): Promise<TeamUser[]> {
  return invoke<TeamUser[]>('team_list_members');
}

export async function teamCreateMember(input: CreateTeamMemberInput): Promise<TeamUser[]> {
  return invoke<TeamUser[]>('team_create_member', { input });
}

export async function teamUpdateMember(memberId: string, input: UpdateTeamMemberInput): Promise<TeamUser[]> {
  return invoke<TeamUser[]>('team_update_member', { memberId, input });
}

export async function teamListLocks(): Promise<TeamLease[]> {
  return invoke<TeamLease[]>('team_list_locks');
}

export async function teamSnapshotConflicts(): Promise<SnapshotConflict[]> {
  return invoke<SnapshotConflict[]>('team_snapshot_conflicts');
}

export async function teamResolveSnapshotConflict(profileId: string, strategy: 'use_team' | 'keep_local'): Promise<string> {
  return invoke<string>('team_resolve_snapshot_conflict', { profileId, strategy });
}

export async function teamForceUnlock(profileId: string): Promise<TeamLease[]> {
  return invoke<TeamLease[]>('team_force_unlock', { profileId });
}

export async function teamListAuditLogs(query?: TeamAuditQuery): Promise<TeamAuditLog[]> {
  return invoke<TeamAuditLog[]>('team_list_audit_logs', {
    action: query?.action ?? null,
    targetId: query?.targetId ?? null,
    actor: query?.actor ?? null,
    limit: query?.limit ?? null
  });
}

// ---- M4 远程监工 ----

export async function getRemoteConsole(): Promise<RemoteConsoleStatus> {
  if (!isTauriRuntime()) {
    return {
      enabled: false,
      bindHost: '127.0.0.1',
      port: 18950,
      accessToken: '',
      publicBaseUrl: '',
      allowCredentialCopy: false,
      running: false,
      online: 0,
      accessUrl: null,
      accessUrls: [],
      error: '浏览器预览模式不会启动远程监工服务，请使用 Tauri 桌面端',
      networkAddresses: []
    };
  }
  return invoke<RemoteConsoleStatus>('get_remote_console');
}

export async function saveRemoteConsole(config: RemoteConsoleConfig): Promise<RemoteConsoleStatus> {
  if (!isTauriRuntime()) throw new Error('远程监工需要在 Tauri 桌面端中配置');
  return invoke<RemoteConsoleStatus>('save_remote_console', { config });
}

export async function rotateRemoteConsoleToken(): Promise<RemoteConsoleStatus> {
  if (!isTauriRuntime()) throw new Error('远程监工需要在 Tauri 桌面端中配置');
  return invoke<RemoteConsoleStatus>('rotate_remote_console_token');
}

// ---- 本机内嵌 Team Server ----

export async function getLocalTeamServer(): Promise<LocalTeamServerStatus> {
  if (!isTauriRuntime()) {
    return {
      enabled: false,
      running: false,
      bindHost: '0.0.0.0',
      port: 18900,
      version: '0.7.0',
      localUrl: 'http://127.0.0.1:18900',
      lanUrls: [],
      dataDir: '%LOCALAPPDATA%\\XiyaBrowser\\data\\team-server',
      error: null,
      networkAddresses: []
    };
  }
  return invoke<LocalTeamServerStatus>('get_local_team_server');
}

export async function saveLocalTeamServer(config: LocalTeamServerConfig): Promise<LocalTeamServerStatus> {
  if (!isTauriRuntime()) {
    throw new Error('本机运行 Team 服务需要在 Tauri 桌面端中执行');
  }
  return invoke<LocalTeamServerStatus>('save_local_team_server', { config });
}

// ---- 团队协同中心（频道沟通 & 待发作品/视频派单池）----

export async function chooseMediaFiles(): Promise<string[]> {
  if (!isTauriRuntime()) return [];
  return invoke<string[]>('choose_media_files');
}

export async function teamHubOverview(options?: {
  group?: string | null;
  status?: string | null;
  sinceMessageId?: number | null;
}): Promise<HubOverview> {
  if (!isTauriRuntime()) {
    return {
      messages: [],
      posts: [],
      stats: {
        activeMediaBytes: 0,
        activeMediaCount: 0,
        pendingMediaBytes: 0,
        publishedMediaBytes: 0,
        purgedMediaCount: 0,
        mediaPoolMaxBytes: 5 * 1024 * 1024 * 1024,
        maxMediaBytes: 250 * 1024 * 1024,
        mediaRetentionHours: 72,
        pendingPostCount: 0,
        claimedPostCount: 0,
        publishedPostCount: 0,
        needsReviewPostCount: 0
      }
    };
  }
  return invoke<HubOverview>('team_hub_overview', {
    group: options?.group?.trim() ? options.group.trim() : null,
    status: options?.status?.trim() ? options.status.trim() : null,
    sinceMessageId: options?.sinceMessageId ?? null
  });
}

export async function teamSendHubMessage(
  channelGroup: string,
  body: string,
  postId?: string | null
): Promise<HubMessage> {
  if (!isTauriRuntime()) {
    throw new Error('团队频道消息需要在 Tauri 桌面端中发送');
  }
  return invoke<HubMessage>('team_send_hub_message', {
    channelGroup,
    body,
    postId: postId?.trim() ? postId.trim() : null
  });
}

export async function teamUploadHubMedia(filePath: string, group: string): Promise<HubMediaMeta> {
  if (!isTauriRuntime()) {
    throw new Error('流式媒体上传需要在 Tauri 桌面端中执行');
  }
  return invoke<HubMediaMeta>('team_upload_hub_media', { filePath, group });
}

export async function teamCreateHubPost(input: CreateHubPostInput): Promise<HubPost> {
  if (!isTauriRuntime()) {
    throw new Error('发布待发作品需要在 Tauri 桌面端中执行');
  }
  return invoke<HubPost>('team_create_hub_post', { input });
}

export async function teamUpdateHubPostStatus(
  postId: string,
  status: string,
  options?: {
    profileId?: string | null;
    publishedUrl?: string | null;
    note?: string | null;
  }
): Promise<HubPost> {
  if (!isTauriRuntime()) {
    throw new Error('更新作品状态需要在 Tauri 桌面端中执行');
  }
  return invoke<HubPost>('team_update_hub_post_status', {
    postId,
    status,
    profileId: options?.profileId?.trim() ? options.profileId.trim() : null,
    publishedUrl: options?.publishedUrl?.trim() ? options.publishedUrl.trim() : null,
    note: options?.note?.trim() ? options.note.trim() : null
  });
}

export async function teamDeleteHubPost(postId: string): Promise<void> {
  if (!isTauriRuntime()) {
    throw new Error('删除协同作品需要在 Tauri 桌面端中执行');
  }
  return invoke<void>('team_delete_hub_post', { postId });
}

export async function teamDownloadHubMedia(
  mediaId: string,
  options?: {
    postId?: string | null;
    claimForProfileId?: string | null;
    saveAsPath?: string | null;
  }
): Promise<HubDownloadedMedia> {
  if (!isTauriRuntime()) {
    throw new Error('下载团队媒体文件需要在 Tauri 桌面端中执行');
  }
  return invoke<HubDownloadedMedia>('team_download_hub_media', {
    postId: options?.postId?.trim() ? options.postId.trim() : null,
    mediaId,
    claimForProfileId: options?.claimForProfileId?.trim() ? options.claimForProfileId.trim() : null,
    saveAsPath: options?.saveAsPath?.trim() ? options.saveAsPath.trim() : null
  });
}

export async function teamPurgePublishedMedia(): Promise<HubPurgeResult> {
  if (!isTauriRuntime()) {
    throw new Error('清理已发布媒体空间需要在 Tauri 桌面端中执行');
  }
  return invoke<HubPurgeResult>('team_purge_published_media');
}
