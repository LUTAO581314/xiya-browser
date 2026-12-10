import { useState, type FormEvent } from 'react';
import { Download, RefreshCw, Upload } from 'lucide-react';
import type { ExtensionItem, Profile, ProxyView, TeamResourceMeta, TeamResourceSyncResult, TeamStatus } from '../types';
import { TeamBatchRepublish } from './TeamBatchRepublish';

type Kind = TeamResourceMeta['kind'];

const TYPES: Record<Kind, string> = { profile: '环境配置', proxy: '代理节点', extension: '浏览器扩展' };
const SCOPE: Record<Kind, string> = {
  profile: '共享环境配置。账号凭据、Cookie、自定义启动参数和浏览会话保留在本机。请先发布关联代理和手动绑定的扩展到同一分组，再发布环境。',
  proxy: '向授权分组加密共享代理节点和连接所需的认证信息。',
  extension: '向授权分组加密共享扩展。成员收到后可在「插件扩展」手动启用。'
};

const button = 'xiya-btn inline-flex items-center justify-center gap-1.5 border border-[var(--border)] bg-[var(--bg-subtle)] px-3 py-1.5 text-xs cursor-pointer disabled:opacity-50 disabled:cursor-default';
const primary = 'xiya-btn inline-flex items-center justify-center gap-1.5 bg-[var(--accent)] text-[var(--accent-fg)] px-3 py-1.5 text-xs font-medium cursor-pointer disabled:opacity-50 disabled:cursor-default';
const field = 'xiya-subtle min-w-0 w-full px-2.5 py-1.5 text-xs outline-none focus:border-[var(--accent)] [&_option]:bg-[var(--bg-surface)]';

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
}

export function TeamResourcesPanel({ status, groups, profiles, proxies, extensions, resources, onConnect, onRefreshCatalog, onPublish, onSync }: Props) {
  const [kind, setKind] = useState<Kind>('profile');
  const [selectedId, setSelectedId] = useState('');
  const [selectedGroup, setSelectedGroup] = useState('');
  const [busy, setBusy] = useState<'refresh' | 'publish' | 'sync' | null>(null);
  const [notice, setNotice] = useState<{ text: string; errors?: string[] } | null>(null);

  const connected = Boolean(status?.enabled && status.loggedIn);
  const canPublish = status?.role === 'owner' || status?.role === 'admin';
  const hasVault = Boolean(status?.vaultKeySet);
  const publishGroups = groups.filter((group) => group.trim() && group.trim() !== '*');
  const local = {
    profile: profiles.map(({ id, name }) => ({ id, name })),
    proxy: proxies.map(({ id, label }) => ({ id, name: label })),
    extension: extensions.map(({ id, name }) => ({ id, name }))
  };
  const selected = local[kind].find(({ id }) => id === selectedId);

  async function run(operation: NonNullable<typeof busy>, action: () => Promise<void>) {
    setBusy(operation);
    setNotice(null);
    try {
      await action();
    } catch (error) {
      const title = { publish: '发布失败', refresh: '刷新目录失败', sync: '拉取团队资源失败' }[operation];
      setNotice({ text: title, errors: [String(error)] });
    } finally {
      setBusy(null);
    }
  }

  async function publish(event: FormEvent) {
    event.preventDefault();
    if (busy || !canPublish || !hasVault || !selected || !publishGroups.includes(selectedGroup)) return;
    await run('publish', async () => {
      const resource = await onPublish(kind, selected.id, selectedGroup);
      setNotice({ text: `已发布「${selected.name}」到「${resource.group}」` });
      setSelectedId('');
    });
  }

  if (!connected) {
    return (
      <section className="xiya-card space-y-3 p-4">
        <p>连接 Team Server 并登录后，即可获取授权分组的团队资源。</p>
        <button type="button" className={button} onClick={onConnect}>前往连接与同步</button>
      </section>
    );
  }

  return (
    <div className="space-y-3" aria-busy={busy !== null}>
      {!hasVault && (
        <div className="xiya-subtle p-3 flex flex-wrap items-center justify-between gap-2">
          <span>在「设备授权」申请并获批后，可直接拉取团队资源。</span>
          <button type="button" className={button} onClick={onConnect}>前往连接与同步</button>
        </div>
      )}

      {canPublish && hasVault && <TeamBatchRepublish groups={publishGroups} onPublished={onRefreshCatalog} />}

      {canPublish && (
        <form className="xiya-card space-y-3 p-4" onSubmit={(event) => void publish(event)}>
          <h2 className="text-sm font-semibold">发布本机资源</h2>
          <div className="grid gap-2.5 sm:grid-cols-3">
            <label className="grid gap-1">
              <span>资源类型</span>
              <select className={field} value={kind} disabled={busy !== null} onChange={(event) => {
                setKind(event.currentTarget.value as Kind);
                setSelectedId('');
              }}>
                {Object.entries(TYPES).map(([value, label]) => <option key={value} value={value}>{label}</option>)}
              </select>
            </label>
            <label className="grid min-w-0 gap-1">
              <span>本机资源</span>
              <select className={field} value={selectedId} required disabled={busy !== null} onChange={(event) => setSelectedId(event.currentTarget.value)}>
                <option value="">请选择</option>
                {local[kind].map(({ id, name }) => <option key={id} value={id}>{name}</option>)}
              </select>
            </label>
            <label className="grid min-w-0 gap-1">
              <span>授权分组</span>
              <select className={field} value={selectedGroup} required disabled={busy !== null} onChange={(event) => setSelectedGroup(event.currentTarget.value)}>
                <option value="">请选择已有分组</option>
                {publishGroups.map((group) => <option key={group} value={group}>{group}</option>)}
              </select>
            </label>
          </div>
          <p className="text-[var(--muted)]">{SCOPE[kind]}</p>
          {publishGroups.length === 0 && <p className="text-[var(--muted)]">请先在「环境配置」创建授权分组。</p>}
          <button type="submit" className={primary} disabled={busy !== null || !hasVault || !selected || !publishGroups.includes(selectedGroup)}>
            <Upload className="size-3.5" aria-hidden="true" />
            {busy === 'publish' ? '发布中…' : '发布到团队'}
          </button>
        </form>
      )}

      <section aria-label="团队资源目录" className="xiya-card space-y-3 p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="text-sm font-semibold">团队资源目录</h2>
            <p className="text-[var(--muted)]">已授权的加密资源，可手动拉取到本机。</p>
          </div>
          <div className="flex flex-wrap gap-1.5">
            <button type="button" className={button} disabled={busy !== null} onClick={() => void run('refresh', async () => {
              const next = await onRefreshCatalog();
              setNotice({ text: `已刷新目录，共 ${next.length} 项资源` });
            })}>
              <RefreshCw className="size-3.5" aria-hidden="true" />
              {busy === 'refresh' ? '刷新中…' : '刷新目录'}
            </button>
            <button type="button" className={primary} disabled={busy !== null} onClick={() => void run('sync', async () => {
              const result = await onSync();
              setNotice({ text: `已应用 ${result.imported} 项，跳过 ${result.skipped} 项`, errors: result.errors });
            })}>
              <Download className="size-3.5" aria-hidden="true" />
              {busy === 'sync' ? '拉取中…' : '拉取团队资源'}
            </button>
          </div>
        </div>

        {notice && (
          <div role={notice.errors?.length ? 'alert' : 'status'} className="xiya-subtle space-y-1 p-2.5 break-words">
            <p>{notice.text}</p>
            {Boolean(notice.errors?.length) && (
              <ul className="list-disc ps-5 text-[var(--danger)]">
                {notice.errors?.map((message, index) => <li key={index}>{message}</li>)}
              </ul>
            )}
          </div>
        )}

        {resources.length > 0 ? (
          <div className="overflow-x-auto">
            <table className="w-full text-left">
              <thead>
                <tr className="border-b border-[var(--border)] text-[var(--muted)]">
                  <th scope="col" className="px-2.5 py-2 font-medium">资源</th>
                  <th scope="col" className="px-2.5 py-2 font-medium">授权分组</th>
                  <th scope="col" className="px-2.5 py-2 font-medium" title="首次将资源发布到此团队的账号">团队创建者</th>
                  <th scope="col" className="px-2.5 py-2 font-medium">本机状态</th>
                </tr>
              </thead>
              <tbody>
                {resources.map((resource) => {
                  const item = local[resource.kind].find(({ id }) => id === resource.resourceId);
                  const extension = resource.kind === 'extension' ? extensions.find(({ id }) => id === resource.resourceId) : undefined;
                  return (
                    <tr key={`${resource.kind}:${resource.resourceId}`} className="border-b border-[var(--border)] last:border-0">
                      <td className="px-2.5 py-2 break-all">
                        <span className="font-medium">{item?.name || resource.resourceId}</span>
                        <span className="block text-[var(--muted)]">{TYPES[resource.kind]}</span>
                      </td>
                      <td className="px-2.5 py-2">{resource.group}</td>
                      <td className="px-2.5 py-2 break-all">@{resource.createdBy}</td>
                      <td className="px-2.5 py-2 text-[var(--muted)]">
                        {extension ? (extension.enabled ? '已启用' : '待手动启用') : item ? '本机已有' : '待拉取'}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        ) : (
          <p className="py-3 text-[var(--muted)]">当前目录无可见资源。可刷新目录查看最新授权。</p>
        )}
      </section>
    </div>
  );
}
