import { useState } from 'react';
import { Boxes, KeyRound, Lock, Plug, ScrollText, Users } from 'lucide-react';
import type { LucideIcon } from 'lucide-react';
import type { TeamHealth, TeamStatus } from '../types';

export type TabId = 'connection' | 'resources' | 'devices' | 'members' | 'locks' | 'audit';
export type AuthMode = 'bootstrap' | 'login';
export type Role = 'owner' | 'admin' | 'operator' | 'viewer';
export type AuditSeverity = 'info' | 'warn' | 'danger';

export interface Message {
  tone: 'ok' | 'error';
  text: string;
}

export type ServerProbe = { url: string; health: TeamHealth } | { url: string; error: string };

export const TABS: { id: TabId; label: string; icon: LucideIcon }[] = [
  { id: 'connection', label: '连接与同步', icon: Plug },
  { id: 'resources', label: '团队资源', icon: Boxes },
  { id: 'devices', label: '设备授权', icon: KeyRound },
  { id: 'members', label: '成员与权限', icon: Users },
  { id: 'locks', label: '环境独占锁', icon: Lock },
  { id: 'audit', label: '责任追踪日志', icon: ScrollText }
];

export const ROLE_OPTIONS: { value: Role; label: string }[] = [
  { value: 'owner', label: 'Owner（所有者）' },
  { value: 'admin', label: 'Admin（管理员）' },
  { value: 'operator', label: 'Operator（运营）' },
  { value: 'viewer', label: 'Viewer（只读）' }
];

export const AUDIT_ACTION_META: Record<string, { label: string; severity: AuditSeverity }> = {
  lock_acquired: { label: '获取独占锁', severity: 'info' },
  session_opened: { label: '启动浏览器会话', severity: 'info' },
  snapshot_uploaded: { label: '上传会话快照', severity: 'info' },
  snapshot_downloaded: { label: '下载会话快照', severity: 'info' },
  lock_released: { label: '释放独占锁', severity: 'info' },
  session_closed: { label: '关闭浏览器会话', severity: 'info' },
  lock_force_released: { label: '强制解锁', severity: 'danger' },
  cookie_exported: { label: '导出 Cookie', severity: 'warn' },
  cookie_injected: { label: '注入 Cookie', severity: 'warn' },
  profile_credentials_updated: { label: '修改账号凭据', severity: 'warn' },
  remote_takeover_toggled: { label: '人工接管切换', severity: 'warn' },
  auth_login: { label: '账号登录', severity: 'info' },
  auth_login_failed: { label: '登录失败', severity: 'danger' },
  auth_logout: { label: '退出登录', severity: 'info' },
  auth_bootstrap: { label: '初始化 Owner', severity: 'warn' },
  profile_upserted: { label: '更新共享环境', severity: 'info' },
  profile_deleted: { label: '取消共享环境', severity: 'danger' },
  team_resource_published: { label: '发布共享资源', severity: 'info' },
  team_resource_downloaded: { label: '拉取共享资源', severity: 'info' },
  team_resource_deleted: { label: '删除共享资源', severity: 'danger' },
  member_created: { label: '创建团队成员', severity: 'warn' },
  member_updated: { label: '修改成员权限', severity: 'warn' },
  device_requested: { label: '申请设备密钥', severity: 'info' },
  device_approved: { label: '批准设备授权', severity: 'warn' },
  hub_post_created: { label: '发布协同作品', severity: 'info' },
  hub_post_status_changed: { label: '变更作品状态', severity: 'info' },
  hub_post_deleted: { label: '删除协同作品', severity: 'danger' },
  hub_media_uploaded: { label: '上传协同媒体', severity: 'info' },
  hub_media_purged: { label: '清理已发布媒体', severity: 'warn' }
};

export const FIELD_LABELS: Record<string, string> = {
  accountUsername: '平台账号',
  accountPassword: '平台密码',
  cookies: 'Cookie',
  totpSecret: '2FA 密钥'
};

export const REASON_LABELS: Record<string, string> = {
  invalid_credentials: '账号或密码错误',
  account_disabled: '账号已被停用'
};

export const RESOURCE_KIND_LABELS: Record<string, string> = {
  profile: '环境配置',
  proxy: '代理节点',
  extension: '浏览器扩展'
};

export const button = 'xiya-btn-secondary inline-flex items-center justify-center gap-1.5 px-3 py-1.5 text-xs';
export const primaryButton = 'xiya-btn-primary inline-flex items-center justify-center gap-1.5 px-3 py-1.5 text-xs font-medium';
export const field = 'xiya-input w-full px-2.5 py-1.5 text-xs';

export function roleMeta(role: string): { label: string; bg: string; fg: string } {
  if (role === 'owner') return { label: 'Owner', bg: 'rgba(139, 92, 246, 0.16)', fg: '#a78bfa' };
  if (role === 'admin') return { label: 'Admin', bg: 'rgba(59, 130, 246, 0.16)', fg: '#60a5fa' };
  if (role === 'operator') return { label: 'Operator', bg: 'var(--success-soft)', fg: 'var(--success)' };
  if (role === 'viewer') return { label: 'Viewer', bg: 'var(--bg-chip)', fg: 'var(--muted)' };
  return { label: role || '未知', bg: 'var(--bg-chip)', fg: 'var(--muted)' };
}

export function severityStyle(severity: AuditSeverity): { bg: string; fg: string; border: string } {
  if (severity === 'danger') {
    return { bg: 'var(--danger-soft)', fg: 'var(--danger)', border: 'rgba(239, 68, 68, 0.35)' };
  }
  if (severity === 'warn') {
    return { bg: 'var(--warning-soft)', fg: 'var(--warning)', border: 'rgba(245, 158, 11, 0.35)' };
  }
  return { bg: 'var(--accent-soft)', fg: 'var(--accent)', border: 'var(--accent-border)' };
}

export function isManager(status: TeamStatus | null): boolean {
  if (!status || !status.enabled || !status.loggedIn) return false;
  return status.role === 'owner' || status.role === 'admin';
}

export function canonicalLocalId(resourceId: string): string {
  return resourceId.split('__g_')[0] || resourceId;
}

export function formatTime(value: string): string {
  const timestamp = Date.parse(value);
  if (Number.isNaN(timestamp)) return value || '—';
  return new Date(timestamp).toLocaleString('zh-CN', { hour12: false });
}

export function formatDuration(secs: number): string {
  if (!Number.isFinite(secs) || secs < 0) return '0秒';
  const total = Math.floor(secs);
  const mins = Math.floor(total / 60);
  const rem = total % 60;
  return mins > 0 ? `${mins}分${rem}秒` : `${rem}秒`;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
}

export function remainingSeconds(expiresAt: string, now: number): number | null {
  const timestamp = Date.parse(expiresAt);
  if (Number.isNaN(timestamp)) return null;
  return Math.max(0, Math.floor((timestamp - now) / 1000));
}

export function toggleGroupSelection(current: string[], group: string, checked: boolean): string[] {
  if (group === '*') {
    return checked ? ['*'] : [];
  }
  const withoutWildcard = current.filter((item) => item !== '*');
  if (checked) {
    return withoutWildcard.includes(group) ? withoutWildcard : [...withoutWildcard, group];
  }
  return withoutWildcard.filter((item) => item !== group);
}

export function sameStringArray(a: string[], b: string[]): boolean {
  if (a.length !== b.length) return false;
  const sortedA = [...a].sort();
  const sortedB = [...b].sort();
  return sortedA.every((item, idx) => item === sortedB[idx]);
}

export function parseDetailObject(raw: string): Record<string, unknown> | null {
  const trimmed = raw.trim();
  if (!trimmed || (!trimmed.startsWith('{') && !trimmed.startsWith('['))) return null;
  try {
    const parsed = JSON.parse(trimmed) as unknown;
    return parsed && typeof parsed === 'object' && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

export function formatAuditDetail(action: string, detailRaw: string): string {
  const detail = parseDetailObject(detailRaw);
  if (!detail) return detailRaw || '—';

  const parts: string[] = [];
  if (typeof detail.mode === 'string') {
    parts.push(`模式: ${detail.mode === 'agent' ? '自动化 CDP' : detail.mode === 'manual' ? '人工模式' : detail.mode}`);
  }
  if (typeof detail.durationSecs === 'number') {
    parts.push(`运行时长 ${formatDuration(detail.durationSecs)}`);
  }
  if (typeof detail.snapshotUploaded === 'boolean') {
    parts.push(detail.snapshotUploaded ? '已回传快照' : '未上传快照');
  }
  const sizeVal =
    typeof detail.snapshotSize === 'number'
      ? detail.snapshotSize
      : typeof detail.size === 'number'
        ? detail.size
        : typeof detail.bytes === 'number'
          ? detail.bytes
          : null;
  if (sizeVal !== null) {
    parts.push(`大小 ${formatBytes(sizeVal)}`);
  }
  if (typeof detail.revision === 'number') {
    parts.push(`版本 v${detail.revision}`);
  }
  if (typeof detail.snapshotRevision === 'number') {
    parts.push(`快照 v${detail.snapshotRevision}`);
  }
  if (typeof detail.proxyLabel === 'string' && detail.proxyLabel) {
    parts.push(`代理 ${detail.proxyLabel}`);
  }
  if (typeof detail.exitIp === 'string' && detail.exitIp) {
    const country = typeof detail.exitCountry === 'string' && detail.exitCountry ? ` (${detail.exitCountry})` : '';
    parts.push(`出口 ${detail.exitIp}${country}`);
  }
  if (typeof detail.kind === 'string') {
    parts.push(`类型 ${RESOURCE_KIND_LABELS[detail.kind] || detail.kind}`);
  }
  if (typeof detail.group === 'string' && detail.group) {
    parts.push(`分组 ${detail.group}`);
  }
  if (Array.isArray(detail.changedFields) && detail.changedFields.length > 0) {
    const mapped = detail.changedFields.map((f) => FIELD_LABELS[String(f)] || String(f)).join('、');
    parts.push(`变更字段: ${mapped}`);
  }
  if (typeof detail.count === 'number') {
    parts.push(`数量 ${detail.count}`);
  }
  if (typeof detail.savedToProfile === 'boolean') {
    parts.push(detail.savedToProfile ? '已写回环境档案' : '仅导出');
  }
  if (typeof detail.needsHuman === 'boolean') {
    parts.push(detail.needsHuman ? '标记需要人工接管' : '解除人工接管');
  }
  if (typeof detail.reason === 'string' && detail.reason) {
    parts.push(`原因: ${REASON_LABELS[detail.reason] || detail.reason}`);
  }
  if (typeof detail.username === 'string' && detail.username && action === 'auth_login_failed') {
    parts.push(`尝试账号 @${detail.username}`);
  }
  if (typeof detail.targetUsername === 'string' && detail.targetUsername) {
    parts.push(`目标成员 @${detail.targetUsername}`);
  }
  if (typeof detail.role === 'string' && detail.role) {
    parts.push(`角色 ${detail.role}`);
  }
  if (Array.isArray(detail.allowedGroups)) {
    parts.push(`分组权限 [${detail.allowedGroups.join(', ') || '无'}]`);
  }
  if (typeof detail.disabled === 'boolean') {
    parts.push(detail.disabled ? '停用账号' : '启用账号');
  }
  if (typeof detail.label === 'string' && detail.label) {
    parts.push(`设备标签 ${detail.label}`);
  }
  if (typeof detail.deviceId === 'string' && detail.deviceId) {
    parts.push(`设备ID ${detail.deviceId.slice(0, 12)}`);
  }

  if (parts.length > 0) return parts.join(' · ');
  return detailRaw;
}

export function escapeCsvCell(value: string): string {
  const safe = value.replace(/\r?\n/g, ' ');
  return `"${safe.replace(/"/g, '""')}"`;
}

// 剪贴板优先使用 navigator.clipboard，非安全上下文下回退到 textarea + execCommand。
export async function copyText(value: string): Promise<void> {
  if (navigator.clipboard) {
    await navigator.clipboard.writeText(value);
    return;
  }
  const area = document.createElement('textarea');
  area.value = value;
  area.style.position = 'fixed';
  area.style.top = '0';
  area.style.left = '0';
  area.style.opacity = '0';
  document.body.appendChild(area);
  area.focus();
  area.select();
  const copied = document.execCommand('copy');
  document.body.removeChild(area);
  if (!copied) throw new Error('当前环境不支持剪贴板，请手动选择并复制。');
}

export interface GroupPickerProps {
  selected: string[];
  knownGroups: string[];
  disabled?: boolean;
  onChange: (next: string[]) => void;
  onAddKnownGroup: (group: string) => void;
}

export function GroupCheckboxPicker({ selected, knownGroups, disabled, onChange, onAddKnownGroup }: GroupPickerProps) {
  const [customGroup, setCustomGroup] = useState('');
  const allGranted = selected.includes('*');

  const addCustom = () => {
    const trimmed = customGroup.trim();
    if (!trimmed || trimmed === '*') return;
    onAddKnownGroup(trimmed);
    onChange(toggleGroupSelection(selected, trimmed, true));
    setCustomGroup('');
  };

  return (
    <div className="space-y-1.5">
      <div className="flex flex-wrap items-center gap-1.5">
        <label
          className="inline-flex items-center gap-1 rounded-md border px-2 py-1 text-xs cursor-pointer transition"
          style={{
            borderColor: allGranted ? 'var(--accent-border)' : 'var(--border)',
            background: allGranted ? 'var(--accent-soft)' : 'var(--bg-subtle)',
            color: allGranted ? 'var(--accent)' : 'var(--text)'
          }}
        >
          <input
            type="checkbox"
            checked={allGranted}
            disabled={disabled}
            onChange={(e) => onChange(toggleGroupSelection(selected, '*', e.currentTarget.checked))}
            style={{ accentColor: 'var(--accent)' }}
          />
          <span>全部授权 (*)</span>
        </label>
        {knownGroups.map((g) => {
          const checked = !allGranted && selected.includes(g);
          return (
            <label
              key={g}
              className="inline-flex items-center gap-1 rounded-md border px-2 py-1 text-xs cursor-pointer transition"
              style={{
                borderColor: checked ? 'var(--accent-border)' : 'var(--border)',
                background: checked ? 'var(--accent-soft)' : 'var(--bg-subtle)',
                color: checked ? 'var(--accent)' : 'var(--muted)'
              }}
            >
              <input
                type="checkbox"
                checked={checked}
                disabled={disabled || allGranted}
                onChange={(e) => onChange(toggleGroupSelection(selected, g, e.currentTarget.checked))}
                style={{ accentColor: 'var(--accent)' }}
              />
              <span>{g}</span>
            </label>
          );
        })}
      </div>
      <div className="flex items-center gap-1.5">
        <input
          type="text"
          value={customGroup}
          disabled={disabled}
          onChange={(e) => setCustomGroup(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') {
              e.preventDefault();
              addCustom();
            }
          }}
          placeholder="输入新分组名快速添加（如 TK / FB）"
          className="xiya-input w-48 px-2 py-1 text-xs"
        />
        <button
          type="button"
          disabled={disabled || !customGroup.trim() || customGroup.trim() === '*'}
          onClick={addCustom}
          className="xiya-btn-secondary px-2 py-1 text-xs"
        >
          + 添加分组
        </button>
      </div>
    </div>
  );
}
