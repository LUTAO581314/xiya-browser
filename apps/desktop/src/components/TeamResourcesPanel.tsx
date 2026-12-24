import { formatReadableError } from '../utils/readableError';
import { useState } from 'react';
import { CloudUpload, Download, RefreshCw, Trash2, Upload } from 'lucide-react';
import type {
  ExtensionItem,
  Profile,
  ProxyView,
  TeamResourceKind,
  TeamResourceMeta,
  TeamResourceSyncResult,
  TeamShareResult,
  TeamStatus,
  TeamSyncAllResult
} from '../types';
import { TeamBatchRepublish } from './TeamBatchRepublish';
import {
  allowedShareGroups,
  canUploadOwnStatus,
  hasAllowedGroups,
  isTeamAdmin,
  ownsTeamProfile,
  ownsTeamResource,
  teamShareBlockedReason
} from '../utils/teamPermissions';

type Kind = TeamResourceMeta['kind'];

const TYPES: Record<Kind, string> = {
  profile: '环境配置（模板）',
  proxy: '代理节点',
  extension: '浏览器扩展'
};

function canonicalLocalId(resourceId: string): string {
  return resourceId.split('__g_')[0] || resourceId;
}

function formatBytes(bytes: number): string {
  if (!bytes || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
}

interface Props {
  status: TeamStatus | null;
  groups: string[];
  profiles: Profile[];
  proxies: ProxyView[];
  extensions: ExtensionItem[];
  resources: TeamResourceMeta[];
  onConnect: () => void;
  onRefreshCatalog: () => Promise<TeamResourceMeta[]>;
  onPublish: (kind: Kind, resourceId: string, group: string) => Promise<TeamResourceMeta>;
  onSync: () => Promise<TeamResourceSyncResult>;
  onSyncAll?: () => Promise<TeamSyncAllResult | null>;
  onShareProfiles?: (profileIds: string[], group?: string) => Promise<TeamShareResult | null>;
  onPushProfileSnapshot?: (profileId: string) => Promise<string | null>;
  onUnshareResource?: (kind: TeamResourceKind | 'stateful_profile', resourceId: string) => Promise<void>;
}

export function TeamResourcesPanel({
  status,
  groups,
  profiles,
  proxies,
  extensions,
  resources,
  onConnect,
  onRefreshCatalog,
  onSync,
  onSyncAll,
  onShareProfiles,
  onPushProfileSnapshot,
  onUnshareResource
}: Props) {
  const [selectedProfileIds, setSelectedProfileIds] = useState<Set<string>>(() => new Set());
  const [shareGroup, setShareGroup] = useState('');
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [notice, setNotice] = useState<{ text: string; errors?: string[]; warnings?: string[] } | null>(null);

  const connected = Boolean(status?.enabled && status.loggedIn);
  const isAdmin = isTeamAdmin(status);
  const canUploadOwn = canUploadOwnStatus(status);
  const isOperator = canUploadOwn && !isAdmin;
  const allowedGroupsForRole = hasAllowedGroups(status);
  const hasVault = Boolean(status?.vaultKeySet);
  const shareableGroups = allowedShareGroups(status, groups);
  const shareBlockedReason = teamShareBlockedReason(status);
  const publishGroups = isAdmin ? groups.filter((group) => group.trim() && group.trim() !== '*') : shareableGroups;

  const profilesById = new Map(profiles.map((p) => [p.id, p]));
  const proxiesById = new Map(proxies.map((p) => [p.id, p]));
  const extensionsById = new Map(extensions.map((e) => [e.id, e]));
  const teamProfiles = status?.profiles ?? [];
  const shareableProfiles = !canUploadOwn
    ? []
    : isAdmin
      ? profiles
      : profiles.filter((profile) => {
          const template = resources.find(
            (resource) => resource.kind === 'profile' && canonicalLocalId(resource.resourceId) === profile.id
          );
          if (template && !ownsTeamResource(status, template)) return false;
          const meta = teamProfiles.find((item) => item.profileId === profile.id);
          return !meta || ownsTeamProfile(status, meta);
        });
  const selectedShareableIds = shareableProfiles
    .filter((profile) => selectedProfileIds.has(profile.id))
    .map((profile) => profile.id);
  const operatorShareGroup = shareableGroups.includes(shareGroup)
    ? shareGroup
    : (shareableGroups[0] ?? '');

  const toggleProfileSelection = (id: string, checked: boolean) => {
    setSelectedProfileIds((prev) => {
      const next = new Set(prev);
      if (checked) next.add(id);
      else next.delete(id);
      return next;
    });
  };

  async function runAction(key: string, action: () => Promise<void>) {
    setBusyKey(key);
    setNotice(null);
    try {
      await action();
    } catch (error) {
      setNotice({ text: '操作失败', errors: [formatReadableError(error)] });
    } finally {
      setBusyKey(null);
    }
  }

  async function handleShareSelected() {
    if (!onShareProfiles || selectedShareableIds.length === 0 || busyKey !== null || shareBlockedReason) return;
    const ids = selectedShareableIds;
    const targetGroup = isAdmin
      ? (shareGroup.trim() || undefined)
      : (shareableGroups.includes(shareGroup) ? shareGroup : (shareableGroups[0] || undefined));
    await runAction('share-batch', async () => {
      const res = await onShareProfiles(ids, targetGroup);
      if (!res) return;
      setNotice({
        text: `已一键共享：环境 ${res.profilesShared} 个、代理 ${res.proxiesShared} 条、扩展 ${res.extensionsShared} 个`,
        warnings: res.skipped,
        errors: res.errors
      });
      if (res.errors.length === 0) {
        setSelectedProfileIds(new Set());
      }
    });
  }

  if (!connected) {
    return (
      <section className="xiya-card-interactive space-y-3 p-4">
        <p className="text-[var(--text-secondary)]">连接 Team Server 并登录后，即可获取授权分组的团队环境、代理与扩展。Cookie/历史快照在启动环境时拉取，关闭浏览器时回传。</p>
        <button type="button" className="xiya-btn-primary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium" onClick={onConnect}>前往连接与同步</button>
      </section>
    );
  }

  const sharedDeps = resources.filter((r) => r.kind === 'proxy' || r.kind === 'extension');
  const profileTemplates = resources.filter((r) => r.kind === 'profile');
  const profileTemplateIds = new Set(profileTemplates.map((resource) => canonicalLocalId(resource.resourceId)));

  return (
    <div className="space-y-3" aria-busy={busyKey !== null}>
      {!hasVault && (
        <div
          className="xiya-subtle p-3 flex flex-wrap items-center justify-between gap-2 border"
          style={{ background: 'var(--warning-soft)', borderColor: 'rgba(245, 158, 11, 0.35)' }}
        >
          <span className="text-[var(--text)]">在「设备授权」申请并获批后，或通过团队接入码加入，即可同步与解密团队资源。</span>
          <button type="button" className="xiya-btn-secondary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs" onClick={onConnect}>前往连接与同步</button>
        </div>
      )}

      {shareBlockedReason && (
        <div
          role="status"
          className="xiya-subtle p-3 border text-[var(--text)]"
          style={{ background: 'var(--warning-soft)', borderColor: 'rgba(245, 158, 11, 0.35)' }}
        >
          {shareBlockedReason}
        </div>
      )}

      {notice && (
        <div
          role={notice.errors?.length ? 'alert' : 'status'}
          className="xiya-card space-y-1 p-3 text-xs break-words border"
          style={{
            background: notice.errors?.length ? 'var(--danger-soft)' : 'var(--success-soft)',
            borderColor: notice.errors?.length ? 'rgba(239, 68, 68, 0.35)' : 'rgba(34, 197, 94, 0.35)'
          }}
        >
          <p className="font-medium" style={{ color: notice.errors?.length ? 'var(--danger)' : 'var(--success)' }}>
            {notice.text}
          </p>
          {Boolean(notice.warnings?.length) && (
            <ul className="list-disc ps-5 text-[var(--warning)]">
              {notice.warnings?.map((message, index) => <li key={index}>{formatReadableError(message)}</li>)}
            </ul>
          )}
          {Boolean(notice.errors?.length) && (
            <ul className="list-disc ps-5 text-[var(--danger)]">
              {notice.errors?.map((message, index) => <li key={index}>{formatReadableError(message)}</li>)}
            </ul>
          )}
        </div>
      )}

      {/* Section 1: 勾选环境一键全量共享 */}
      {canUploadOwn && (
        <section className="xiya-card-interactive space-y-3 p-4" aria-label="勾选环境一键全量共享">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <h2 className="text-sm font-semibold">1. 勾选环境一键全量共享</h2>
              <p className="text-[var(--muted)]">
                自动打包所选环境的配置（含档案中的账号，不含浏览器已存密码）及关联代理和扩展；仅历史有状态共享环境继续包含 Cookie/浏览历史快照。配置模板在各设备使用独立浏览器会话，不传输 Cookie、浏览历史或快照，跨分组资源自动隔离命名。
              </p>
              {isOperator && (
                <p className="text-[var(--muted)]">
                  Operator 仅可上传自己创建或尚未共享的环境与代理（仅限授权分组内）；扩展共享、取消共享/删除团队资源、生成团队密钥仅 Owner / Admin 可操作。
                </p>
              )}
            </div>
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                className="xiya-btn-secondary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs"
                disabled={busyKey !== null || shareableProfiles.length === 0}
                onClick={() => setSelectedProfileIds(new Set(shareableProfiles.map((p) => p.id)))}
              >
                全选 (<span className="tabular-nums">{shareableProfiles.length}</span>)
              </button>
              <button
                type="button"
                className="xiya-btn-secondary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs"
                disabled={busyKey !== null || selectedShareableIds.length === 0}
                onClick={() => setSelectedProfileIds(new Set())}
              >
                清空
              </button>
            </div>
          </div>

          {shareableProfiles.length === 0 ? (
            <p className="text-[var(--muted)]">
              {isOperator ? '本机暂无本人创建或尚未共享的环境可上传。' : '本机暂无环境，请先在「环境配置」创建环境。'}
            </p>
          ) : (
            <div className="max-h-56 overflow-y-auto rounded-lg border border-[var(--border)] bg-[var(--bg-subtle)] divide-y divide-[var(--border)]">
              {shareableProfiles.map((profile) => {
                const checked = selectedProfileIds.has(profile.id);
                const proxy = profile.proxyId ? proxiesById.get(profile.proxyId) : undefined;
                const sharedMeta = teamProfiles.find((m) => m.profileId === profile.id);
                const isConfigurationTemplate = profileTemplateIds.has(profile.id);
                return (
                  <label
                    key={profile.id}
                    className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 cursor-pointer transition hover:bg-[var(--bg-hover)]"
                  >
                    <span className="flex items-center gap-2 min-w-0">
                      <input
                        type="checkbox"
                        checked={checked}
                        disabled={busyKey !== null}
                        onChange={(e) => toggleProfileSelection(profile.id, e.currentTarget.checked)}
                        style={{ accentColor: 'var(--accent)' }}
                      />
                      <span className="font-medium truncate">{profile.name}</span>
                      <span className="xiya-badge bg-[var(--bg-chip)] border border-[var(--border)] text-[11px] text-[var(--muted)]">
                        {profile.group || 'default'}
                      </span>
                      {isConfigurationTemplate && sharedMeta && sharedMeta.snapshotRevision > 0 ? (
                        <span
                          className="xiya-badge tabular-nums border text-[11px]"
                          style={{
                            background: 'var(--success-soft)',
                            borderColor: 'rgba(34, 197, 94, 0.35)',
                            color: 'var(--success)'
                          }}
                          title={`配置模板独立同步；状态快照仍有效 · 快照 v${sharedMeta.snapshotRevision} · 配置 v${sharedMeta.revision}`}
                        >
                          模板 + 快照 v{sharedMeta.snapshotRevision}
                        </span>
                      ) : isConfigurationTemplate ? (
                        <span
                          className="xiya-badge border text-[11px]"
                          style={{
                            background: 'var(--accent-soft)',
                            borderColor: 'var(--accent-border)',
                            color: 'var(--accent)'
                          }}
                          title="仅同步配置模板；各设备使用独立会话，不传输 Cookie、浏览历史或快照。"
                        >
                          不同步会话
                        </span>
                      ) : sharedMeta ? (
                        <span
                          className="xiya-badge tabular-nums border text-[11px]"
                          style={{
                            background: sharedMeta.snapshotRevision > 0 ? 'var(--success-soft)' : 'var(--accent-soft)',
                            borderColor: sharedMeta.snapshotRevision > 0 ? 'rgba(34, 197, 94, 0.35)' : 'var(--accent-border)',
                            color: sharedMeta.snapshotRevision > 0 ? 'var(--success)' : 'var(--accent)'
                          }}
                          title={sharedMeta.snapshotRevision > 0
                            ? `快照 v${sharedMeta.snapshotRevision} · 配置 v${sharedMeta.revision}`
                            : '当前暂无会话快照；已共享配置，关闭一次浏览器后将自动上传快照'}
                        >
                          {sharedMeta.snapshotRevision > 0
                            ? `已共享 · 快照 v${sharedMeta.snapshotRevision}`
                            : '已共享 · 暂无快照'}
                        </span>
                      ) : null}
                    </span>
                    <span className="text-[var(--muted)] font-mono tabular-nums truncate">
                      {proxy ? `代理: ${proxy.label}` : '直连'} · #{profile.seed}
                    </span>
                  </label>
                );
              })}
            </div>
          )}

          <div className="flex flex-wrap items-center gap-2">
            {isAdmin ? (
              <label className="inline-flex items-center gap-1.5">
                <span className="text-[var(--muted)]">目标分组（选填）：</span>
                <input
                  list="xiya-team-share-groups"
                  value={shareGroup}
                  disabled={busyKey !== null}
                  onChange={(e) => setShareGroup(e.currentTarget.value)}
                  placeholder="留空则沿用环境原分组 / default"
                  className="xiya-input w-56 px-2.5 py-1.5 text-xs"
                />
                <datalist id="xiya-team-share-groups">
                  {publishGroups.map((g) => (
                    <option key={g} value={g} />
                  ))}
                </datalist>
              </label>
            ) : (
              <label className="inline-flex items-center gap-1.5">
                <span className="text-[var(--muted)]">目标分组：</span>
                <select
                  aria-label="团队共享目标分组"
                  value={operatorShareGroup}
                  disabled={busyKey !== null || Boolean(shareBlockedReason) || shareableGroups.length === 0}
                  onChange={(e) => setShareGroup(e.currentTarget.value)}
                  className="xiya-select px-2.5 py-1.5 text-xs cursor-pointer disabled:opacity-40 disabled:cursor-default"
                >
                  {shareableGroups.length === 0 && (
                    <option value="">
                      {allowedGroupsForRole ? '按原分组/default' : '未授权分组'}
                    </option>
                  )}
                  {shareableGroups.map((g) => (
                    <option key={g} value={g}>{g}</option>
                  ))}
                </select>
              </label>
            )}
            <button
              type="button"
              className="xiya-btn-primary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium"
              disabled={
                busyKey !== null ||
                selectedShareableIds.length === 0 ||
                !onShareProfiles ||
                Boolean(shareBlockedReason)
              }
              title={
                shareBlockedReason ||
                (isOperator
                  ? '上传本人创建或未共享的环境及其快照到授权分组'
                  : '一键共享并同步配置、Cookie、历史、档案账号、代理与扩展到团队（不含浏览器已存密码）')
              }
              onClick={() => void handleShareSelected()}
            >
              <CloudUpload className="size-3.5" aria-hidden="true" />
              {busyKey === 'share-batch'
                ? '正在加密打包共享…'
                : `一键全量共享 (${selectedShareableIds.length})`}
            </button>
          </div>
        </section>
      )}

      {/* Section 2: 团队共享环境目录 */}
      <section aria-label="团队共享环境目录" className="xiya-card-interactive space-y-3 p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <div className="flex items-center gap-2">
              <h2 className="text-sm font-semibold">2. 团队共享环境目录（含 Cookie / 历史快照）</h2>
              <span className="xiya-badge tabular-nums bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--muted)]">
                {teamProfiles.length} 项
              </span>
            </div>
            <p className="text-[var(--muted)]">
              展示服务端所有已授权的历史有状态共享环境、配置版本、快照版本与占用锁；启动时自动校验锁与同步快照。
            </p>
          </div>
          <div className="flex flex-wrap gap-1.5">
            <button
              type="button"
              className="xiya-btn-secondary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs"
              disabled={busyKey !== null}
              onClick={() => void runAction('refresh', async () => {
                await onRefreshCatalog();
                setNotice({ text: '已刷新团队环境与资源目录' });
              })}
            >
              <RefreshCw className="size-3.5" aria-hidden="true" />
              刷新目录
            </button>
            <button
              type="button"
              className="xiya-btn-primary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium"
              disabled={busyKey !== null}
              onClick={() => void runAction('sync-all', async () => {
                if (onSyncAll) {
                  const res = await onSyncAll();
                  if (res) {
                    setNotice({
                      text: `全量同步完成：环境配置 ${res.profilesSynced} 个，导入资源 ${res.resourcesImported} 项，跳过 ${res.resourcesSkipped} 项`,
                      errors: res.errors
                    });
                  }
                } else {
                  const res = await onSync();
                  setNotice({ text: `已应用 ${res.imported} 项，跳过 ${res.skipped} 项`, errors: res.errors });
                }
              })}
            >
              <Download className="size-3.5" aria-hidden="true" />
              {busyKey === 'sync-all' ? '同步中…' : '一键同步全部'}
            </button>
          </div>
        </div>

        {teamProfiles.length > 0 ? (
          <div className="overflow-x-auto rounded-lg border border-[var(--border)]">
            <table className="xiya-table w-full text-left text-xs">
              <thead>
                <tr>
                  <th scope="col" className="px-2.5 py-2 font-medium">环境名称</th>
                  <th scope="col" className="px-2.5 py-2 font-medium">授权分组</th>
                  <th scope="col" className="px-2.5 py-2 font-medium">配置 / 快照版本</th>
                  <th scope="col" className="px-2.5 py-2 font-medium">当前占用锁</th>
                  <th scope="col" className="px-2.5 py-2 text-right font-medium">操作</th>
                </tr>
              </thead>
              <tbody>
                {teamProfiles.map((meta) => {
                  const localProfile = profilesById.get(meta.profileId);
                  return (
                    <tr key={meta.profileId}>
                      <td className="px-2.5 py-2">
                        <div className="font-medium">{localProfile?.name || meta.profileId}</div>
                        <div className="font-mono text-[11px] text-[var(--muted)]">{meta.profileId}</div>
                      </td>
                      <td className="px-2.5 py-2">
                        <span className="xiya-badge bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--text-secondary)]">
                          {meta.group || 'default'}
                        </span>
                      </td>
                      <td className="px-2.5 py-2 font-mono tabular-nums">
                        <div>配置 v{meta.revision} · @{meta.updatedBy}</div>
                        <div className="text-[var(--muted)]">
                          {meta.snapshotRevision > 0
                            ? `快照 v${meta.snapshotRevision} (${formatBytes(meta.snapshotSize)})`
                            : '暂无会话快照'}
                        </div>
                      </td>
                      <td className="px-2.5 py-2">
                        {meta.activeLock ? (
                          <span
                            className="xiya-badge border"
                            style={{
                              background: 'var(--warning-soft)',
                              borderColor: 'rgba(245, 158, 11, 0.35)',
                              color: 'var(--warning)'
                            }}
                          >
                            @{meta.activeLock.holderUsername || meta.activeLock.holderUserId} · {meta.activeLock.deviceName}
                          </span>
                        ) : (
                          <span
                            className="xiya-badge border"
                            style={{
                              background: 'var(--success-soft)',
                              borderColor: 'rgba(34, 197, 94, 0.35)',
                              color: 'var(--success)'
                            }}
                          >
                            空闲
                          </span>
                        )}
                      </td>
                      <td className="px-2.5 py-2 text-right whitespace-nowrap">
                        <div className="inline-flex items-center gap-1.5">
                          {canUploadOwn && onPushProfileSnapshot && localProfile && (
                            <button
                              type="button"
                              className="xiya-btn-secondary inline-flex items-center gap-1.5 px-2.5 py-1 text-xs"
                              disabled={busyKey !== null || !hasVault || Boolean(isOperator && shareBlockedReason)}
                              onClick={() => void runAction(`push:${meta.profileId}`, async () => {
                                const msg = await onPushProfileSnapshot(meta.profileId);
                                if (msg) setNotice({ text: msg });
                              })}
                              title={
                                isOperator && shareBlockedReason
                                  ? shareBlockedReason
                                  : '加密上传最新配置、Cookie 与浏览历史快照到团队'
                              }
                            >
                              <Upload className="size-3" aria-hidden="true" />
                              推送快照
                            </button>
                          )}
                          {isAdmin && onUnshareResource && (
                            <button
                              type="button"
                              className="xiya-btn-danger inline-flex items-center gap-1.5 px-2.5 py-1 text-xs"
                              disabled={busyKey !== null}
                              onClick={() => {
                                if (!window.confirm(`确认从团队取消共享环境「${localProfile?.name || meta.profileId}」？服务端密文快照将移除，本机数据保留。`)) return;
                                void runAction(`unshare:stateful:${meta.profileId}`, async () => {
                                  await onUnshareResource('stateful_profile', meta.profileId);
                                  setNotice({ text: `已取消共享环境「${localProfile?.name || meta.profileId}」` });
                                });
                              }}
                            >
                              <Trash2 className="size-3" aria-hidden="true" />
                              取消共享
                            </button>
                          )}
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        ) : (
          <p className="py-2 text-[var(--muted)]">暂无团队共享环境，请在上方勾选本机环境一键共享，或等待管理员共享后同步。</p>
        )}
      </section>

      {/* Section 3: 共享代理与扩展目录 */}
      <section aria-label="共享配置模板、代理与扩展目录" className="xiya-card-interactive space-y-3 p-4">
        <div className="flex flex-wrap items-center gap-2">
          <h2 className="text-sm font-semibold">3. 共享配置模板、代理与扩展目录</h2>
          <span className="xiya-badge tabular-nums bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--muted)]">
            {sharedDeps.length + profileTemplates.length} 项
          </span>
        </div>
        <p className="text-[var(--muted)]">
          随环境共享或单独发布的团队配置模板、代理节点与浏览器扩展（支持跨分组同名资源自动隔离）。配置模板本身不传输会话；已登记的状态快照在上方目录中独立显示与同步。
        </p>

        {sharedDeps.length > 0 || profileTemplates.length > 0 ? (
          <div className="overflow-x-auto rounded-lg border border-[var(--border)]">
            <table className="xiya-table w-full text-left text-xs">
              <thead>
                <tr>
                  <th scope="col" className="px-2.5 py-2 font-medium">资源</th>
                  <th scope="col" className="px-2.5 py-2 font-medium">授权分组</th>
                  <th scope="col" className="px-2.5 py-2 font-medium">团队创建者</th>
                  <th scope="col" className="px-2.5 py-2 font-medium">本机状态</th>
                  {isAdmin && <th scope="col" className="px-2.5 py-2 text-right font-medium">操作</th>}
                </tr>
              </thead>
              <tbody>
                {[...sharedDeps, ...profileTemplates].map((resource) => {
                  const localId = canonicalLocalId(resource.resourceId);
                  const proxyItem = resource.kind === 'proxy' ? proxiesById.get(localId) : undefined;
                  const extItem = resource.kind === 'extension' ? extensionsById.get(localId) : undefined;
                  const profileItem = resource.kind === 'profile' ? profilesById.get(localId) : undefined;
                  const stateMeta = resource.kind === 'profile'
                    ? teamProfiles.find((meta) => meta.profileId === localId)
                    : undefined;
                  const displayName = proxyItem?.label || extItem?.name || profileItem?.name || localId;
                  const localSynced = Boolean(extItem?.enabled || proxyItem || profileItem);
                  return (
                    <tr key={`${resource.kind}:${resource.resourceId}`}>
                      <td className="px-2.5 py-2 break-all">
                        <span className="inline-flex flex-wrap items-center gap-1.5">
                          <span className="font-medium">{displayName}</span>
                          {resource.kind === 'profile' && (
                            <span
                              className="xiya-badge border text-[11px]"
                              style={{
                                background: 'var(--accent-soft)',
                                borderColor: 'var(--accent-border)',
                                color: 'var(--accent)'
                              }}
                              title={stateMeta && stateMeta.snapshotRevision > 0
                                ? `配置模板独立同步；状态快照仍有效 · 快照 v${stateMeta.snapshotRevision}`
                                : '团队配置模板；每台设备使用独立浏览器会话，Cookie、浏览历史与快照不会在设备间传输。'}
                            >
                              {stateMeta && stateMeta.snapshotRevision > 0
                                ? `模板 + 快照 v${stateMeta.snapshotRevision}`
                                : '配置模板 · 不同步会话'}
                            </span>
                          )}
                        </span>
                        <span className="block text-[var(--muted)] tabular-nums">
                          {TYPES[resource.kind]} · v{resource.revision}
                        </span>
                      </td>
                      <td className="px-2.5 py-2">
                        <span className="xiya-badge bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--text-secondary)]">
                          {resource.group}
                        </span>
                      </td>
                      <td className="px-2.5 py-2 break-all font-mono">
                        @{resource.createdBy || resource.updatedBy || '未知'}
                      </td>
                      <td className="px-2.5 py-2">
                        <span
                          className="xiya-badge border"
                          style={
                            localSynced
                              ? {
                                  background: 'var(--success-soft)',
                                  borderColor: 'rgba(34, 197, 94, 0.35)',
                                  color: 'var(--success)'
                                }
                              : {
                                  background: 'var(--bg-chip)',
                                  borderColor: 'var(--border)',
                                  color: 'var(--muted)'
                                }
                          }
                        >
                          {extItem
                            ? extItem.enabled
                              ? '已启用'
                              : '待启用'
                            : proxyItem || profileItem
                              ? '本机已有'
                              : '待拉取'}
                        </span>
                      </td>
                      {isAdmin && (
                        <td className="px-2.5 py-2 text-right whitespace-nowrap">
                          {onUnshareResource && (
                            <button
                              type="button"
                              className="xiya-btn-danger inline-flex items-center gap-1.5 px-2.5 py-1 text-xs"
                              disabled={busyKey !== null}
                              onClick={() => {
                                if (!window.confirm(`确认从团队取消共享「${displayName}」？本机资源保留。`)) return;
                                void runAction(`unshare:${resource.kind}:${resource.resourceId}`, async () => {
                                  await onUnshareResource(resource.kind, resource.resourceId);
                                  setNotice({ text: `已取消共享「${displayName}」` });
                                });
                              }}
                            >
                              <Trash2 className="size-3" aria-hidden="true" />
                              取消共享
                            </button>
                          )}
                        </td>
                      )}
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        ) : (
          <p className="py-2 text-[var(--muted)]">当前目录暂无共享配置模板、代理或扩展。共享环境时，相关资源会出现在这里。</p>
        )}
      </section>

      {isAdmin && hasVault && (
        <details className="xiya-card p-4">
          <summary className="cursor-pointer font-medium text-[var(--text-secondary)]">
            高级维护：按分组批量重发加密资源（换密钥后使用）
          </summary>
          <div className="pt-3">
            <TeamBatchRepublish groups={publishGroups} onPublished={onRefreshCatalog} />
          </div>
        </details>
      )}
    </div>
  );
}
