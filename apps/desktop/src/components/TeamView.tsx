import { useEffect, useMemo, useRef, useState } from 'react';
import { LEASE_HEARTBEAT_INTERVAL_SEC, LEASE_TTL_SEC, METADATA_SYNC_INTERVAL_SEC } from '../syncContract';
import type { ComponentProps, FormEvent } from 'react';
import {
  AlertCircle,
  Boxes,
  CheckCircle2,
  Copy,
  Download,
  KeyRound,
  Lock,
  LogOut,
  Play,
  Plug,
  RefreshCw,
  ScrollText,
  Server,
  ShieldCheck,
  Sparkles,
  Square,
  Ticket,
  Unlock,
  UserPlus,
  Users,
  X
} from 'lucide-react';
import type { LucideIcon } from 'lucide-react';
import { TeamResourcesPanel } from './TeamResourcesPanel';
import { TeamDevicesPanel } from './TeamDevicesPanel';
import { api } from '../api';
import type {
  LocalTeamServerStatus,
  TeamAuditLog,
  TeamHealth,
  TeamInviteBundle,
  TeamLease,
  TeamStatus,
  TeamSyncAllResult,
  TeamUser
} from '../types';

interface Props {
  status: TeamStatus | null;
  onRefresh: () => Promise<void> | void;
  onSyncAll?: () => Promise<TeamSyncAllResult | null>;
  resourcePanel: Omit<ComponentProps<typeof TeamResourcesPanel>, 'status' | 'onConnect' | 'onSyncAll'>;
  onOpenHygiene?: () => void;
}

type TabId = 'connection' | 'resources' | 'devices' | 'members' | 'locks' | 'audit';
type AuthMode = 'bootstrap' | 'login';
type Role = 'owner' | 'admin' | 'operator' | 'viewer';
type AuditSeverity = 'info' | 'warn' | 'danger';

interface Message {
  tone: 'ok' | 'error';
  text: string;
}

type ServerProbe = { url: string; health: TeamHealth } | { url: string; error: string };

const TABS: { id: TabId; label: string; icon: LucideIcon }[] = [
  { id: 'connection', label: '连接与同步', icon: Plug },
  { id: 'resources', label: '团队资源', icon: Boxes },
  { id: 'devices', label: '设备授权', icon: KeyRound },
  { id: 'members', label: '成员与权限', icon: Users },
  { id: 'locks', label: '环境独占锁', icon: Lock },
  { id: 'audit', label: '责任追踪日志', icon: ScrollText }
];

const ROLE_OPTIONS: { value: Role; label: string }[] = [
  { value: 'owner', label: 'Owner（所有者）' },
  { value: 'admin', label: 'Admin（管理员）' },
  { value: 'operator', label: 'Operator（运营）' },
  { value: 'viewer', label: 'Viewer（只读）' }
];

const AUDIT_ACTION_META: Record<string, { label: string; severity: AuditSeverity }> = {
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

const FIELD_LABELS: Record<string, string> = {
  accountUsername: '平台账号',
  accountPassword: '平台密码',
  cookies: 'Cookie',
  totpSecret: '2FA 密钥'
};

const REASON_LABELS: Record<string, string> = {
  invalid_credentials: '账号或密码错误',
  account_disabled: '账号已被停用'
};

const RESOURCE_KIND_LABELS: Record<string, string> = {
  profile: '环境配置',
  proxy: '代理节点',
  extension: '浏览器扩展'
};

const button = 'xiya-btn-secondary inline-flex items-center justify-center gap-1.5 px-3 py-1.5 text-xs';
const primaryButton = 'xiya-btn-primary inline-flex items-center justify-center gap-1.5 px-3 py-1.5 text-xs font-medium';
const field = 'xiya-input w-full px-2.5 py-1.5 text-xs';

function roleMeta(role: string): { label: string; bg: string; fg: string } {
  if (role === 'owner') return { label: 'Owner', bg: 'rgba(139, 92, 246, 0.16)', fg: '#a78bfa' };
  if (role === 'admin') return { label: 'Admin', bg: 'rgba(59, 130, 246, 0.16)', fg: '#60a5fa' };
  if (role === 'operator') return { label: 'Operator', bg: 'var(--success-soft)', fg: 'var(--success)' };
  if (role === 'viewer') return { label: 'Viewer', bg: 'var(--bg-chip)', fg: 'var(--muted)' };
  return { label: role || '未知', bg: 'var(--bg-chip)', fg: 'var(--muted)' };
}

function severityStyle(severity: AuditSeverity): { bg: string; fg: string; border: string } {
  if (severity === 'danger') {
    return { bg: 'var(--danger-soft)', fg: 'var(--danger)', border: 'rgba(239, 68, 68, 0.35)' };
  }
  if (severity === 'warn') {
    return { bg: 'var(--warning-soft)', fg: 'var(--warning)', border: 'rgba(245, 158, 11, 0.35)' };
  }
  return { bg: 'var(--accent-soft)', fg: 'var(--accent)', border: 'var(--accent-border)' };
}

function isManager(status: TeamStatus | null): boolean {
  if (!status || !status.enabled || !status.loggedIn) return false;
  return status.role === 'owner' || status.role === 'admin';
}

function canonicalLocalId(resourceId: string): string {
  return resourceId.split('__g_')[0] || resourceId;
}

function formatTime(value: string): string {
  const timestamp = Date.parse(value);
  if (Number.isNaN(timestamp)) return value || '—';
  return new Date(timestamp).toLocaleString('zh-CN', { hour12: false });
}

function formatDuration(secs: number): string {
  if (!Number.isFinite(secs) || secs < 0) return '0秒';
  const total = Math.floor(secs);
  const mins = Math.floor(total / 60);
  const rem = total % 60;
  return mins > 0 ? `${mins}分${rem}秒` : `${rem}秒`;
}

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
}

function remainingSeconds(expiresAt: string, now: number): number | null {
  const timestamp = Date.parse(expiresAt);
  if (Number.isNaN(timestamp)) return null;
  return Math.max(0, Math.floor((timestamp - now) / 1000));
}

function toggleGroupSelection(current: string[], group: string, checked: boolean): string[] {
  if (group === '*') {
    return checked ? ['*'] : [];
  }
  const withoutWildcard = current.filter((item) => item !== '*');
  if (checked) {
    return withoutWildcard.includes(group) ? withoutWildcard : [...withoutWildcard, group];
  }
  return withoutWildcard.filter((item) => item !== group);
}

function sameStringArray(a: string[], b: string[]): boolean {
  if (a.length !== b.length) return false;
  const sortedA = [...a].sort();
  const sortedB = [...b].sort();
  return sortedA.every((item, idx) => item === sortedB[idx]);
}

function parseDetailObject(raw: string): Record<string, unknown> | null {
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

function formatAuditDetail(action: string, detailRaw: string): string {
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

function escapeCsvCell(value: string): string {
  const safe = value.replace(/\r?\n/g, ' ');
  return `"${safe.replace(/"/g, '""')}"`;
}

// 剪贴板优先使用 navigator.clipboard，非安全上下文下回退到 textarea + execCommand。
async function copyText(value: string): Promise<void> {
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

interface GroupPickerProps {
  selected: string[];
  knownGroups: string[];
  disabled?: boolean;
  onChange: (next: string[]) => void;
  onAddKnownGroup: (group: string) => void;
}

function GroupCheckboxPicker({ selected, knownGroups, disabled, onChange, onAddKnownGroup }: GroupPickerProps) {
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

export function TeamView({ status, onRefresh, onSyncAll, resourcePanel, onOpenHygiene }: Props) {
  const [tab, setTab] = useState<TabId>('connection');
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<Message | null>(null);

  // 1-click invite join (unconnected hero card)
  const [inviteText, setInviteText] = useState('');
  const [inviteUserOverride, setInviteUserOverride] = useState('');
  const [invitePassOverride, setInvitePassOverride] = useState('');

  // 本机内嵌 Team 服务
  const [localServer, setLocalServer] = useState<LocalTeamServerStatus | null>(null);
  const [localBindHost, setLocalBindHost] = useState('0.0.0.0');
  const [localPort, setLocalPort] = useState(18900);
  const [localBusy, setLocalBusy] = useState(false);

  // 连接与同步
  const [serverUrl, setServerUrl] = useState(status?.serverUrl ?? '');
  const [probe, setProbe] = useState<ServerProbe | null>(null);
  const [authModeOverride, setAuthModeOverride] = useState<AuthMode | null>(null);
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [confirm, setConfirm] = useState('');
  const [vaultKey, setVaultKey] = useState('');
  const [vaultReveal, setVaultReveal] = useState(false);
  const [vaultInput, setVaultInput] = useState('');
  const [syncSummary, setSyncSummary] = useState<{
    profilesSynced: number;
    resourcesImported: number;
    resourcesSkipped: number;
    locks: number;
  } | null>(null);

  // 成员与权限
  const [members, setMembers] = useState<TeamUser[]>([]);
  const [membersLoaded, setMembersLoaded] = useState(false);
  const [roleDrafts, setRoleDrafts] = useState<Record<string, string>>({});
  const [groupDrafts, setGroupDrafts] = useState<Record<string, string[]>>({});
  const [extraGroups, setExtraGroups] = useState<string[]>([]);
  const [savingMemberId, setSavingMemberId] = useState<string | null>(null);
  const [creatingOpen, setCreatingOpen] = useState(false);
  const [newUsername, setNewUsername] = useState('');
  const [newPassword, setNewPassword] = useState('');
  const [newRole, setNewRole] = useState<Role>('operator');
  const [newGroups, setNewGroups] = useState<string[]>(['*']);
  const [generatedInvite, setGeneratedInvite] = useState<TeamInviteBundle | null>(null);
  const [inviteTargetMember, setInviteTargetMember] = useState<TeamUser | null>(null);
  const [inviteMemberPassword, setInviteMemberPassword] = useState('');
  const [inviteResetPassword, setInviteResetPassword] = useState(false);

  // 环境独占锁
  const [localLocks, setLocalLocks] = useState<TeamLease[] | null>(null);
  const [now, setNow] = useState(() => Date.now());

  // 责任追踪日志
  const [audit, setAudit] = useState<TeamAuditLog[]>([]);
  const [auditLoaded, setAuditLoaded] = useState(false);
  const [auditActor, setAuditActor] = useState('');
  const [auditAction, setAuditAction] = useState('');
  const [auditTarget, setAuditTarget] = useState('');
  const [auditLimit, setAuditLimit] = useState(100);

  const membersInFlight = useRef(false);
  const auditInFlight = useRef(false);

  const connected = Boolean(status?.enabled && status.loggedIn);
  const connectedRole = connected && status ? roleMeta(status.role) : null;
  const manager = isManager(status);
  const savedHealth =
    status?.health && serverUrl.trim() === (status.serverUrl ?? '').trim() ? status.health : null;
  const currentProbe = probe?.url === serverUrl.trim() ? probe : null;
  const health = currentProbe ? ('health' in currentProbe ? currentProbe.health : null) : savedHealth;
  const healthKnown = health !== null;
  const authMode: AuthMode = health
    ? health.bootstrapped
      ? 'login'
      : 'bootstrap'
    : authModeOverride ?? 'login';
  const locks = localLocks ?? status?.locks ?? [];

  const step1Done = Boolean(connected || localServer?.running || healthKnown);
  const step2Done = connected;
  const step3Done = Boolean(status?.vaultKeySet);

  const knownGroups = useMemo(() => {
    const set = new Set<string>();
    for (const g of resourcePanel.groups) {
      if (g.trim() && g.trim() !== '*') set.add(g.trim());
    }
    for (const g of status?.allowedGroups ?? []) {
      if (g.trim() && g.trim() !== '*') set.add(g.trim());
    }
    for (const p of status?.profiles ?? []) {
      if (p.group.trim() && p.group.trim() !== '*') set.add(p.group.trim());
    }
    for (const m of members) {
      for (const g of m.allowedGroups) {
        if (g.trim() && g.trim() !== '*') set.add(g.trim());
      }
    }
    for (const g of extraGroups) {
      if (g.trim() && g.trim() !== '*') set.add(g.trim());
    }
    return [...set].sort();
  }, [resourcePanel.groups, status?.allowedGroups, status?.profiles, members, extraGroups]);

  const targetNameResolver = useMemo(() => {
    const map = new Map<string, string>();
    for (const p of resourcePanel.profiles) map.set(p.id, p.name);
    for (const px of resourcePanel.proxies) map.set(px.id, px.label);
    for (const ext of resourcePanel.extensions) map.set(ext.id, ext.name);
    for (const m of members) map.set(m.id, `@${m.username}`);
    return map;
  }, [resourcePanel.profiles, resourcePanel.proxies, resourcePanel.extensions, members]);

  const cleanLocalLanUrls = useMemo(() => {
    if (!localServer) return [];
    if (localServer.networkAddresses && localServer.networkAddresses.length > 0) {
      const valid = localServer.networkAddresses
        .filter((addr) => addr.kind !== 'virtual' && addr.kind !== 'loopback')
        .map((addr) => ({
          kind: addr.kind,
          label: addr.label,
          url: `http://${addr.address}:${localServer.port}`
        }));
      if (valid.length > 0) return valid;
    }
    return (localServer.lanUrls ?? []).map((url) => ({ kind: 'lan', label: url, url }));
  }, [localServer]);

  // 初始化加载本机内嵌 Team 服务状态。
  useEffect(() => {
    let cancelled = false;
    void api
      .getLocalTeamServer()
      .then((info) => {
        if (cancelled) return;
        setLocalServer(info);
        setLocalBindHost(info.bindHost || '0.0.0.0');
        setLocalPort(info.port || 18900);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    if (!status?.serverUrl) return;
    setServerUrl((current) => (current.trim() ? current : status.serverUrl));
  }, [status?.serverUrl]);

  // 首次进入成员或审计子页自动加载成员列表（用于责任人筛选与名称解析）。
  useEffect(() => {
    if (!connected || (tab !== 'members' && tab !== 'audit') || membersLoaded || membersInFlight.current) return;
    membersInFlight.current = true;
    void api
      .teamListMembers()
      .then((list) => applyMembers(list))
      .catch(() => {})
      .finally(() => {
        membersInFlight.current = false;
      });
  }, [connected, tab, membersLoaded]);

  useEffect(() => {
    if (!connected || tab !== 'audit' || auditLoaded || auditInFlight.current) return;
    auditInFlight.current = true;
    void loadAudit(auditActor, auditAction, auditTarget, auditLimit, false).finally(() => {
      auditInFlight.current = false;
    });
  }, [connected, tab, auditLoaded]);

  useEffect(() => {
    if (tab !== 'locks') return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [tab]);

  useEffect(() => {
    if (message?.tone !== 'ok') return;
    const timer = setTimeout(() => setMessage(null), 4000);
    return () => clearTimeout(timer);
  }, [message]);

  async function run(action: () => Promise<void>): Promise<void> {
    setBusy(true);
    setMessage(null);
    try {
      await action();
    } catch (failure) {
      setMessage({ tone: 'error', text: String(failure) });
    } finally {
      setBusy(false);
    }
  }

  function changeTab(next: TabId): void {
    setTab(next);
    setMessage(null);
  }

  function applyMembers(list: TeamUser[]): void {
    setMembers(list);
    setMembersLoaded(true);
    setRoleDrafts({});
    setGroupDrafts({});
  }

  async function copyServerUrl(url: string): Promise<void> {
    try {
      await copyText(url);
      setMessage({ tone: 'ok', text: `已复制连接地址：${url}` });
    } catch (failure) {
      setMessage({ tone: 'error', text: String(failure) });
    }
  }

  async function acceptInviteJoin(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    const raw = inviteText.trim();
    if (!raw) {
      setMessage({ tone: 'error', text: '请先粘贴管理员发来的微信邀请消息或 xiya-team://v1/... 接入码。' });
      return;
    }
    await run(async () => {
      const res = await api.teamAcceptInviteCode(raw, {
        usernameOverride: inviteUserOverride.trim() || undefined,
        passwordOverride: invitePassOverride || undefined
      });
      setSyncSummary({
        profilesSynced: res.profilesSynced,
        resourcesImported: res.resourcesImported,
        resourcesSkipped: res.resourcesSkipped,
        locks: res.status.locks.length
      });
      setLocalLocks(res.status.locks);
      setInviteText('');
      setInviteUserOverride('');
      setInvitePassOverride('');
      await onRefresh();
      setMessage({
        tone: res.errors.length ? 'error' : 'ok',
        text: res.errors.length
          ? `已接入团队并同步 ${res.profilesSynced} 个环境，但有部分提示：${res.errors[0]}`
          : `已一键加入团队并完成同步：环境 ${res.profilesSynced} 个，导入资源 ${res.resourcesImported} 项`
      });
    });
  }

  async function toggleLocalServer(enable: boolean): Promise<void> {
    if (enable && (!Number.isInteger(localPort) || localPort < 1024 || localPort > 65535)) {
      setMessage({ tone: 'error', text: '端口必须是 1024 - 65535 之间的整数。' });
      return;
    }
    setLocalBusy(true);
    setMessage(null);
    try {
      const next = await api.saveLocalTeamServer({
        enabled: enable,
        bindHost: localBindHost,
        port: localPort
      });
      setLocalServer(next);
      setLocalBindHost(next.bindHost || localBindHost);
      setLocalPort(next.port || localPort);
      if (enable && next.running) {
        setMessage({ tone: 'ok', text: `本机 Team 服务已启动：${next.localUrl}` });
        if (!connected) {
          setServerUrl(next.localUrl);
          setAuthModeOverride(null);
          try {
            const probed = await api.teamProbeServer(next.localUrl);
            setProbe({ url: next.localUrl, health: probed });
          } catch (failure) {
            setProbe({ url: next.localUrl, error: String(failure) });
          }
        }
      } else if (!enable) {
        setMessage({ tone: 'ok', text: '已停止本机 Team 服务。' });
      }
    } catch (failure) {
      setMessage({ tone: 'error', text: String(failure) });
    } finally {
      setLocalBusy(false);
    }
  }

  async function useLocalUrl(): Promise<void> {
    if (!localServer?.localUrl) return;
    const url = localServer.localUrl;
    setServerUrl(url);
    setAuthModeOverride(null);
    await run(async () => {
      try {
        const next = await api.teamProbeServer(url);
        setProbe({ url, health: next });
      } catch (failure) {
        setProbe({ url, error: String(failure) });
      }
    });
  }

  async function probeServer(): Promise<void> {
    const url = serverUrl.trim();
    if (!url) {
      setMessage({ tone: 'error', text: '请先填写 Team Server 地址。' });
      return;
    }
    await run(async () => {
      try {
        const next = await api.teamProbeServer(url);
        setProbe({ url, health: next });
        setAuthModeOverride(null);
      } catch (failure) {
        setProbe({ url, error: String(failure) });
      }
    });
  }

  async function submitAuth(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    const url = serverUrl.trim();
    const name = username.trim();
    if (!url || !name || !password) {
      setMessage({ tone: 'error', text: '请完整填写服务器地址、用户名与密码。' });
      return;
    }
    if (authMode === 'bootstrap' && [...password].length < 8) {
      setMessage({ tone: 'error', text: '初始密码至少需要 8 位字符。' });
      return;
    }
    if (authMode === 'bootstrap' && password !== confirm) {
      setMessage({ tone: 'error', text: '两次输入的密码不一致。' });
      return;
    }
    const mode = authMode;
    await run(async () => {
      const next =
        mode === 'bootstrap'
          ? await api.teamBootstrap(url, name, password)
          : await api.teamLogin(url, name, password);
      setServerUrl(next.serverUrl || url);
      setPassword('');
      setConfirm('');
      setProbe(next.health ? { url: next.serverUrl || url, health: next.health } : null);
      setAuthModeOverride(null);
      await onRefresh();
      setMessage({
        tone: 'ok',
        text: `${mode === 'bootstrap' ? '初始化并登录' : '登录'}成功：@${next.username}（${roleMeta(next.role).label}）`
      });
    });
  }

  async function generateVaultKey(): Promise<void> {
    if (status?.vaultKeySet && !window.confirm('生成新的团队密钥后，需要用新密钥重发资源并重新批准成员设备。继续生成？')) return;
    await run(async () => {
      const key = await api.teamGenerateVaultKey();
      setVaultKey(key);
      setVaultReveal(false);
      setVaultInput('');
      await onRefresh();
      setMessage({ tone: 'ok', text: '已生成新的 Team Vault Key，请立即复制保存；旧密钥加密的数据将无法解密。' });
    });
  }

  async function importVaultKey(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    const key = vaultInput.trim();
    if (!key) {
      setMessage({ tone: 'error', text: '请粘贴要导入的 Team Vault Key。' });
      return;
    }
    await run(async () => {
      await api.teamSetVaultKey(key);
      setVaultInput('');
      await onRefresh();
      setMessage({ tone: 'ok', text: 'Team Vault Key 已导入，本机将使用它解密团队环境。' });
    });
  }

  async function copyVaultKey(): Promise<void> {
    if (!vaultKey) return;
    await run(async () => {
      await copyText(vaultKey);
      setMessage({ tone: 'ok', text: 'Team Vault Key 已复制到剪贴板，请妥善保存。' });
    });
  }

  async function syncAllNow(): Promise<void> {
    await run(async () => {
      const res = onSyncAll ? await onSyncAll() : await api.teamSyncAll();
      if (!res) return;
      setSyncSummary({
        profilesSynced: res.profilesSynced,
        resourcesImported: res.resourcesImported,
        resourcesSkipped: res.resourcesSkipped,
        locks: res.status.locks.length
      });
      setLocalLocks(res.status.locks);
      if (!onSyncAll) await onRefresh();
      setMessage({
        tone: res.errors.length ? 'error' : 'ok',
        text: res.errors.length
          ? `同步完成（有警告）：环境 ${res.profilesSynced} 个，导入 ${res.resourcesImported} 项；${res.errors.join('；')}`
          : `全量同步成功：环境 ${res.profilesSynced} 个，导入资源 ${res.resourcesImported} 项，跳过 ${res.resourcesSkipped} 项，活跃锁 ${res.status.locks.length} 个`
      });
    });
  }

  async function logout(): Promise<void> {
    await run(async () => {
      await api.teamLogout();
      setProbe(null);
      setPassword('');
      setConfirm('');
      setVaultKey('');
      setVaultInput('');
      setSyncSummary(null);
      setMembers([]);
      setMembersLoaded(false);
      setRoleDrafts({});
      setGroupDrafts({});
      setCreatingOpen(false);
      setGeneratedInvite(null);
      setInviteTargetMember(null);
      setLocalLocks(null);
      setAudit([]);
      setAuditLoaded(false);
      setAuthModeOverride(null);
      membersInFlight.current = false;
      auditInFlight.current = false;
      await onRefresh();
      setMessage({ tone: 'ok', text: '已退出团队模式，当前回到单机模式。' });
    });
  }

  async function loadMembers(notify: boolean): Promise<void> {
    await run(async () => {
      const list = await api.teamListMembers();
      applyMembers(list);
      await onRefresh();
      if (notify) setMessage({ tone: 'ok', text: `成员列表已刷新，共 ${list.length} 人。` });
    });
  }

  async function createMember(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    const name = newUsername.trim();
    if (!name) {
      setMessage({ tone: 'error', text: '请填写新成员的用户名。' });
      return;
    }
    if (!newPassword || [...newPassword].length < 8) {
      setMessage({ tone: 'error', text: '成员的初始密码至少需要 8 位字符。' });
      return;
    }
    const createdPassword = newPassword;
    await run(async () => {
      const list = await api.teamCreateMember({
        username: name,
        password: createdPassword,
        role: newRole,
        allowedGroups: newGroups
      });
      applyMembers(list);
      let bundle: TeamInviteBundle | null = null;
      try {
        bundle = await api.teamCreateInviteCode({ username: name, password: createdPassword });
      } catch {
        bundle = null;
      }
      if (bundle) setGeneratedInvite(bundle);
      setNewUsername('');
      setNewPassword('');
      setNewRole('operator');
      setNewGroups(['*']);
      setCreatingOpen(false);
      await onRefresh();
      setMessage({
        tone: 'ok',
        text: bundle
          ? `已创建成员 @${name} 并生成微信一键接入邀请卡！`
          : `已创建成员 @${name}（${roleMeta(newRole).label}）。`
      });
    });
  }

  async function generateInviteForExistingMember(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    if (!inviteTargetMember) return;
    const target = inviteTargetMember;
    const pwd = inviteMemberPassword;
    if (inviteResetPassword && [...pwd].length < 8) {
      setMessage({ tone: 'error', text: '重设密码时至少需要 8 位字符。' });
      return;
    }
    await run(async () => {
      if (inviteResetPassword && pwd) {
        const list = await api.teamUpdateMember(target.id, { password: pwd });
        applyMembers(list);
      }
      const bundle = await api.teamCreateInviteCode({
        username: target.username,
        password: pwd || undefined
      });
      setGeneratedInvite(bundle);
      setInviteTargetMember(null);
      setInviteMemberPassword('');
      setInviteResetPassword(false);
      setMessage({ tone: 'ok', text: `已为 @${target.username} 生成一键接入邀请卡，可直接复制发微信。` });
    });
  }

  async function saveMember(member: TeamUser): Promise<void> {
    const nextRole = roleDrafts[member.id] ?? member.role;
    const nextGroups = groupDrafts[member.id] ?? member.allowedGroups;
    const input: { role?: string; allowedGroups?: string[] } = {};
    if (nextRole !== member.role) input.role = nextRole;
    if (!sameStringArray(nextGroups, member.allowedGroups)) input.allowedGroups = nextGroups;
    if (!Object.keys(input).length) {
      setMessage({ tone: 'ok', text: '没有需要保存的修改。' });
      return;
    }
    setSavingMemberId(member.id);
    await run(async () => {
      const list = await api.teamUpdateMember(member.id, input);
      applyMembers(list);
      await onRefresh();
      setMessage({
        tone: 'ok',
        text: `已更新成员 @${member.username}。成员在线客户端将在数秒内自动同步新角色与分组权限（无需重新登录）。`
      });
    });
    setSavingMemberId(null);
  }

  async function toggleMember(member: TeamUser): Promise<void> {
    setSavingMemberId(member.id);
    await run(async () => {
      const list = await api.teamUpdateMember(member.id, { disabled: !member.disabled });
      applyMembers(list);
      await onRefresh();
      setMessage({
        tone: 'ok',
        text: member.disabled ? `已启用成员 @${member.username}。` : `已停用成员 @${member.username}。`
      });
    });
    setSavingMemberId(null);
  }

  async function loadLocks(notify: boolean): Promise<void> {
    await run(async () => {
      const list = await api.teamListLocks();
      setLocalLocks(list);
      await onRefresh();
      if (notify) setMessage({ tone: 'ok', text: `已刷新独占锁，共 ${list.length} 个。` });
    });
  }

  async function forceUnlock(lease: TeamLease): Promise<void> {
    const profileName = targetNameResolver.get(lease.profileId) || lease.profileId;
    const confirmed = window.confirm(
      `确认强制解锁环境「${profileName}」？持有成员 @${lease.holderUsername || lease.holderUserId} 将立即失去该环境。`
    );
    if (!confirmed) return;
    await run(async () => {
      const list = await api.teamForceUnlock(lease.profileId);
      setLocalLocks(list);
      await onRefresh();
      setMessage({ tone: 'ok', text: `已强制解锁环境「${profileName}」。` });
    });
  }

  async function loadAudit(
    actor: string,
    action: string,
    targetId: string,
    limit: number,
    notify: boolean
  ): Promise<void> {
    await run(async () => {
      const list = await api.teamListAuditLogs({
        actor: actor.trim() || undefined,
        action: action.trim() || undefined,
        targetId: targetId.trim() || undefined,
        limit
      });
      setAudit(list);
      setAuditLoaded(true);
      if (notify) setMessage({ tone: 'ok', text: `已加载 ${list.length} 条责任追踪记录。` });
    });
  }

  function resolveAuditTarget(log: TeamAuditLog): { displayName: string; rawId: string } {
    const detail = parseDetailObject(log.detail);
    const fromDetail =
      (typeof detail?.profileName === 'string' && detail.profileName) ||
      (typeof detail?.targetUsername === 'string' && `@${detail.targetUsername}`) ||
      (typeof detail?.username === 'string' && `@${detail.username}`) ||
      '';
    const rawId = log.targetId || '';
    const canonical = canonicalLocalId(rawId);
    const resolved = targetNameResolver.get(rawId) || targetNameResolver.get(canonical) || fromDetail;
    return {
      displayName: resolved || rawId || '—',
      rawId
    };
  }

  function exportAuditCsv(): void {
    if (audit.length === 0) {
      setMessage({ tone: 'error', text: '当前没有可导出的审计日志，请先查询。' });
      return;
    }
    const headers = ['时间', '责任人', '操作设备', '来源IP', '操作动作', '动作代码', '目标名称', '目标ID', '审计详情'];
    const rows = audit.map((log) => {
      const meta = AUDIT_ACTION_META[log.action] ?? { label: log.action, severity: 'info' as AuditSeverity };
      const target = resolveAuditTarget(log);
      const summary = formatAuditDetail(log.action, log.detail);
      return [
        formatTime(log.createdAt),
        `@${log.actorUsername || log.actorId || '系统'}`,
        log.deviceName || '—',
        log.actorIp || '—',
        meta.label,
        log.action,
        target.displayName,
        target.rawId,
        summary
      ].map(escapeCsvCell).join(',');
    });
    const csvContent = '\uFEFF' + [headers.map(escapeCsvCell).join(','), ...rows].join('\r\n');
    const blob = new Blob([csvContent], { type: 'text/csv;charset=utf-8;' });
    const url = URL.createObjectURL(blob);
    const stamp = new Date().toISOString().slice(0, 16).replace(/[:T-]/g, '');
    const anchor = document.createElement('a');
    anchor.href = url;
    anchor.download = `xiya-audit-report-${stamp}.csv`;
    document.body.appendChild(anchor);
    anchor.click();
    document.body.removeChild(anchor);
    URL.revokeObjectURL(url);
    setMessage({ tone: 'ok', text: `已导出 ${audit.length} 条责任追踪报表 (CSV)` });
  }

  return (
    <>
      <div className="space-y-3 text-xs" aria-busy={busy}>
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--border)] pb-2.5">
          <nav aria-label="团队管理" className="xiya-segmented flex flex-wrap items-center">
            {TABS.map(({ id, label, icon: Icon }) => {
              const active = tab === id;
              return (
                <button
                  key={id}
                  type="button"
                  aria-pressed={active}
                  data-active={active}
                  className="xiya-segmented-item inline-flex items-center gap-1.5 text-xs cursor-pointer"
                  onClick={() => changeTab(id)}
                >
                  <Icon className="h-3.5 w-3.5" aria-hidden="true" />
                  {label}
                </button>
              );
            })}
          </nav>
          <span className="xiya-badge inline-flex items-center gap-1.5 bg-[var(--bg-elevated)] border border-[var(--border)] text-[var(--text-secondary)]">
            <span className={connected ? 'xiya-status-dot-live' : 'xiya-status-dot'} />
            {connected && status ? `@${status.username} · ${roleMeta(status.role).label}` : '单机模式'}
          </span>
        </div>

        {tab === 'resources' && (
          <TeamResourcesPanel
            {...resourcePanel}
            status={status}
            onConnect={() => changeTab('connection')}
            onSyncAll={onSyncAll}
          />
        )}
        {tab === 'devices' && (
          <TeamDevicesPanel key={`${status?.serverUrl ?? ''}|${status?.userId ?? ''}`} status={status} onCopy={copyText} />
        )}

        {/* ------------------------------ 连接与同步 ------------------------------ */}
        {tab === 'connection' && (
          <div className="space-y-3">
            {/* Visual 3-Step Setup Summary Indicator */}
            <section className="xiya-card-elevated p-3.5" aria-label="团队接入向导进度">
              <div className="grid grid-cols-1 md:grid-cols-3 gap-2.5">
                <div
                  className="xiya-subtle p-2.5 flex items-center justify-between gap-2 border"
                  style={{
                    borderColor: step1Done ? 'rgba(34, 197, 94, 0.35)' : 'var(--accent-border)',
                    background: step1Done ? 'var(--success-soft)' : 'var(--accent-soft)'
                  }}
                >
                  <div className="flex items-center gap-2 min-w-0">
                    <span
                      className="flex h-5 w-5 shrink-0 items-center justify-center rounded-full text-[11px] font-bold tabular-nums"
                      style={{
                        background: step1Done ? 'var(--success)' : 'var(--accent)',
                        color: 'var(--accent-fg)'
                      }}
                    >
                      {step1Done ? '✓' : '1'}
                    </span>
                    <span className="font-semibold truncate">1. 服务连接与本机开服</span>
                  </div>
                  <span
                    className="xiya-badge shrink-0 border"
                    style={
                      step1Done
                        ? { background: 'var(--bg-surface)', borderColor: 'rgba(34, 197, 94, 0.35)', color: 'var(--success)' }
                        : { background: 'var(--bg-surface)', borderColor: 'var(--accent-border)', color: 'var(--accent)' }
                    }
                  >
                    {connected ? '已连接服务' : localServer?.running ? '本机已开服' : healthKnown ? '服务可用' : '待配置'}
                  </span>
                </div>

                <div
                  className="xiya-subtle p-2.5 flex items-center justify-between gap-2 border"
                  style={{
                    borderColor: step2Done ? 'rgba(34, 197, 94, 0.35)' : step1Done ? 'var(--accent-border)' : 'var(--border)',
                    background: step2Done ? 'var(--success-soft)' : step1Done ? 'var(--accent-soft)' : 'var(--bg-subtle)'
                  }}
                >
                  <div className="flex items-center gap-2 min-w-0">
                    <span
                      className="flex h-5 w-5 shrink-0 items-center justify-center rounded-full text-[11px] font-bold tabular-nums"
                      style={{
                        background: step2Done ? 'var(--success)' : step1Done ? 'var(--accent)' : 'var(--bg-chip)',
                        color: step2Done || step1Done ? 'var(--accent-fg)' : 'var(--muted)'
                      }}
                    >
                      {step2Done ? '✓' : '2'}
                    </span>
                    <span className="font-semibold truncate">2. 成员认证与微信邀请码接入</span>
                  </div>
                  <span
                    className="xiya-badge shrink-0 border"
                    style={
                      step2Done
                        ? { background: 'var(--bg-surface)', borderColor: 'rgba(34, 197, 94, 0.35)', color: 'var(--success)' }
                        : { background: 'var(--bg-surface)', borderColor: 'var(--border)', color: 'var(--muted)' }
                    }
                  >
                    {connected && status ? `@${status.username}` : '待登录 / 邀请码'}
                  </span>
                </div>

                <div
                  className="xiya-subtle p-2.5 flex items-center justify-between gap-2 border"
                  style={{
                    borderColor: step3Done ? 'rgba(34, 197, 94, 0.35)' : step2Done ? 'var(--warning)' : 'var(--border)',
                    background: step3Done ? 'var(--success-soft)' : step2Done ? 'var(--warning-soft)' : 'var(--bg-subtle)'
                  }}
                >
                  <div className="flex items-center gap-2 min-w-0">
                    <span
                      className="flex h-5 w-5 shrink-0 items-center justify-center rounded-full text-[11px] font-bold tabular-nums"
                      style={{
                        background: step3Done ? 'var(--success)' : step2Done ? 'var(--warning)' : 'var(--bg-chip)',
                        color: step3Done || step2Done ? 'var(--accent-fg)' : 'var(--muted)'
                      }}
                    >
                      {step3Done ? '✓' : '3'}
                    </span>
                    <span className="font-semibold truncate">3. Team Vault 零知识密钥</span>
                  </div>
                  <span
                    className="xiya-badge shrink-0 border"
                    style={
                      step3Done
                        ? { background: 'var(--bg-surface)', borderColor: 'rgba(34, 197, 94, 0.35)', color: 'var(--success)' }
                        : { background: 'var(--bg-surface)', borderColor: 'var(--border)', color: step2Done ? 'var(--warning)' : 'var(--muted)' }
                    }
                  >
                    {step3Done ? '密钥已就绪' : '待配置密钥'}
                  </span>
                </div>
              </div>
            </section>

            {/* Hero Card for Unconnected Members */}
            {!connected && (
              <form
                onSubmit={(e) => void acceptInviteJoin(e)}
                className="xiya-card-elevated space-y-3 p-4 border-2"
                style={{ borderColor: 'var(--accent-border)' }}
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <Ticket className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
                    <strong className="text-sm">2. 成员认证与微信邀请码接入 — 收到接入码？一键粘贴加入</strong>
                  </div>
                  <span className="xiya-badge border" style={{ background: 'var(--accent-soft)', borderColor: 'var(--accent-border)', color: 'var(--accent)' }}>
                    推荐成员使用 · 自动登录 + 配密钥 + 全量同步
                  </span>
                </div>
                <p className="text-xs text-[var(--muted)]">
                  直接粘贴管理员发来的整段微信邀请消息或 <code className="font-mono">xiya-team://v1/...</code> 接入码，无需手动填服务器地址或导入 Vault Key。
                </p>
                <textarea
                  rows={3}
                  value={inviteText}
                  disabled={busy}
                  onChange={(e) => setInviteText(e.currentTarget.value)}
                  placeholder={'粘贴整段微信消息或 xiya-team://v1/... 接入码'}
                  className="xiya-textarea w-full p-2.5 text-xs font-mono resize-y"
                />
                <details className="text-xs">
                  <summary className="cursor-pointer text-[var(--muted)]">
                    若接入码不含密码或需指定账号密码，点此展开补充（选填）
                  </summary>
                  <div className="mt-2 grid grid-cols-1 gap-2 sm:grid-cols-2">
                    <input
                      type="text"
                      className={field}
                      value={inviteUserOverride}
                      disabled={busy}
                      placeholder="成员用户名（留空使用接入码内置账号）"
                      onChange={(e) => setInviteUserOverride(e.currentTarget.value)}
                    />
                    <input
                      type="password"
                      className={field}
                      value={invitePassOverride}
                      disabled={busy}
                      placeholder="成员密码（若接入码未附带密码时填写）"
                      onChange={(e) => setInvitePassOverride(e.currentTarget.value)}
                    />
                  </div>
                </details>
                <div className="flex flex-wrap items-center gap-2">
                  <button type="submit" className={primaryButton} disabled={busy || !inviteText.trim()}>
                    <RefreshCw className={`h-3.5 w-3.5 ${busy ? 'animate-spin' : ''}`} aria-hidden="true" />
                    {busy ? '正在连接并同步…' : '一键连接并同步全部资源'}
                  </button>
                </div>
              </form>
            )}

            <section className="xiya-card-interactive space-y-3 p-4">
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="space-y-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <ShieldCheck className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
                    <strong className="text-sm">
                      {connected ? '团队模式（E2EE 已启用）' : '单机模式（未连接 Team Server）'}
                    </strong>
                    {connectedRole && (
                      <span
                        className="xiya-badge font-semibold"
                        style={{ background: connectedRole.bg, color: connectedRole.fg }}
                      >
                        {connectedRole.label}
                      </span>
                    )}
                  </div>
                  <p className="text-xs text-[var(--muted)]">
                    {connected && status ? (
                      <>
                        当前账号 <span className="font-mono">@{status.username}</span>
                        。关闭浏览器会回传 Cookie / 历史快照，下次启动再拉取；每 <span className="tabular-nums">{METADATA_SYNC_INTERVAL_SEC}</span> 秒后台同步环境配置、代理与扩展（不含正在打开的会话快照）。敏感操作写入服务端责任追踪日志。
                      </>
                    ) : (
                      '所有环境数据保存在本机；连接 Team Server 后可共享 Cookie/历史快照、独占锁与全链路审计追踪。'
                    )}
                  </p>
                </div>
                <span
                  className="xiya-badge inline-flex items-center gap-1.5 border"
                  style={
                    connected
                      ? { background: 'var(--success-soft)', borderColor: 'rgba(34, 197, 94, 0.35)', color: 'var(--success)' }
                      : { background: 'var(--bg-chip)', borderColor: 'var(--border)', color: 'var(--muted)' }
                  }
                >
                  <span className={connected ? 'xiya-status-dot-live' : 'xiya-status-dot'} />
                  {connected ? '已连接' : '未连接'}
                </span>
              </div>
              {connected && status && (
                <div className="grid grid-cols-1 gap-2 text-xs sm:grid-cols-3">
                  <div className="xiya-subtle space-y-0.5 px-3 py-2">
                    <div className="text-[var(--muted)]">服务器</div>
                    <div className="break-all font-mono">{status.serverUrl || '—'}</div>
                  </div>
                  <div className="xiya-subtle space-y-0.5 px-3 py-2">
                    <div className="text-[var(--muted)]">授权分组</div>
                    <div className="break-all">{status.allowedGroups.length ? status.allowedGroups.join('、') : '无'}</div>
                  </div>
                  <div className="xiya-subtle space-y-0.5 px-3 py-2">
                    <div className="text-[var(--muted)]">设备名称</div>
                    <div className="break-all font-mono">{status.deviceName || '—'}</div>
                  </div>
                </div>
              )}
              {connected && (
                <div className="flex flex-wrap items-center gap-2 pt-1">
                  <button type="button" className={primaryButton} disabled={busy} onClick={() => void syncAllNow()}>
                    <RefreshCw className={`h-3.5 w-3.5 ${busy ? 'animate-spin' : ''}`} aria-hidden="true" />
                    同步环境配置、代理与扩展（Cookie / 历史在关闭时回传）
                  </button>
                  <button type="button" className={button} disabled={busy} onClick={() => void logout()}>
                    <LogOut className="h-3.5 w-3.5" aria-hidden="true" />
                    退出回单机模式
                  </button>
                </div>
              )}
              {connected && syncSummary && (
                <p className="text-xs text-[var(--muted)] tabular-nums">
                  最近一次同步：环境配置 {syncSummary.profilesSynced} 个 · 导入资源 {syncSummary.resourcesImported} 项 · 跳过 {syncSummary.resourcesSkipped} 项 · 活跃独占锁 {syncSummary.locks} 个
                </p>
              )}
            </section>

            {/* Local Team Server Card */}
            <section className="xiya-card-interactive space-y-3 p-4" data-testid="local-team-server-card">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="xiya-badge font-mono bg-[var(--accent-soft)] border border-[var(--accent-border)] text-[var(--accent)]">
                    步骤 1
                  </span>
                  <Server className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
                  <strong className="text-sm">1. 服务连接与本机开服（免命令行一键开服）</strong>
                  <span
                    className="xiya-badge inline-flex items-center gap-1.5 font-medium border"
                    style={
                      localServer?.running
                        ? { background: 'var(--success-soft)', borderColor: 'rgba(34, 197, 94, 0.35)', color: 'var(--success)' }
                        : { background: 'var(--bg-chip)', borderColor: 'var(--border)', color: 'var(--muted)' }
                    }
                  >
                    <span className={localServer?.running ? 'xiya-status-dot-live' : 'xiya-status-dot'} />
                    {localServer?.running ? `本机运行中 · v${localServer.version}` : '未运行'}
                  </span>
                </div>
                {onOpenHygiene && (
                  <button type="button" className={button} onClick={onOpenHygiene}>
                    <Sparkles className="h-3.5 w-3.5" aria-hidden="true" />
                    环境清洗与自检
                  </button>
                )}
              </div>

              <div className="flex flex-wrap items-end gap-2">
                <label className="grid min-w-[200px] gap-1 text-xs">
                  <span className="text-[var(--muted)]">监听范围</span>
                  <select
                    className="xiya-select px-2.5 py-1.5 text-xs"
                    value={localBindHost}
                    disabled={localBusy}
                    onChange={(event) => setLocalBindHost(event.currentTarget.value)}
                  >
                    <option value="0.0.0.0" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                      局域网 / Tailscale 共享 (0.0.0.0)
                    </option>
                    <option value="127.0.0.1" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                      仅本机访问 (127.0.0.1)
                    </option>
                  </select>
                </label>

                <label className="grid gap-1 text-xs">
                  <span className="text-[var(--muted)]">端口</span>
                  <input
                    type="number"
                    min={1024}
                    max={65535}
                    className="xiya-input w-24 px-2.5 py-1.5 text-xs tabular-nums"
                    value={localPort}
                    disabled={localBusy}
                    onChange={(event) => setLocalPort(Number(event.currentTarget.value))}
                  />
                </label>

                {localServer?.running ? (
                  <button
                    type="button"
                    data-testid="stop-local-team-btn"
                    className="xiya-btn-danger inline-flex items-center justify-center gap-1.5 px-3 py-1.5 text-xs font-medium"
                    disabled={localBusy}
                    onClick={() => void toggleLocalServer(false)}
                  >
                    <Square className="h-3.5 w-3.5" aria-hidden="true" />
                    停止本机 Team 服务
                  </button>
                ) : (
                  <button
                    type="button"
                    data-testid="start-local-team-btn"
                    className={primaryButton}
                    disabled={localBusy}
                    onClick={() => void toggleLocalServer(true)}
                  >
                    <Play className="h-3.5 w-3.5" aria-hidden="true" />
                    在本机运行 Team 服务
                  </button>
                )}
              </div>

              {localServer?.running && (
                <div className="space-y-2 border-t border-[var(--border)] pt-2.5 text-xs">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-[var(--muted)]">本机连接地址：</span>
                    <code className="xiya-subtle px-2 py-0.5 font-mono text-xs">{localServer.localUrl}</code>
                    <button
                      type="button"
                      className={button}
                      disabled={localBusy}
                      onClick={() => void copyServerUrl(localServer.localUrl)}
                    >
                      <Copy className="h-3 w-3" aria-hidden="true" />
                      复制
                    </button>
                    <button
                      type="button"
                      className={button}
                      disabled={busy || localBusy || connected}
                      onClick={() => void useLocalUrl()}
                    >
                      <RefreshCw className="h-3 w-3" aria-hidden="true" />
                      填入下方并检测
                    </button>
                  </div>

                  {cleanLocalLanUrls.length > 0 && (
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="text-[var(--muted)]">团队成员可用地址（Tailscale / 局域网）：</span>
                      {cleanLocalLanUrls.map((item) => (
                        <button
                          key={item.url}
                          type="button"
                          className="xiya-subtle inline-flex cursor-pointer items-center gap-1.5 px-2 py-0.5 font-mono text-xs transition hover:border-[var(--accent)]"
                          title={item.label}
                          onClick={() => void copyServerUrl(item.url)}
                        >
                          <span className="xiya-badge text-[10px]" style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}>
                            {item.kind === 'tailscale' ? 'Tailscale' : '局域网'}
                          </span>
                          {item.url}
                          <Copy className="h-3 w-3 text-[var(--muted)]" aria-hidden="true" />
                        </button>
                      ))}
                    </div>
                  )}

                  <div className="break-all text-[var(--muted)]">
                    数据存储目录：<span className="font-mono">{localServer.dataDir}</span>
                  </div>
                </div>
              )}

              {localServer?.error && (
                <p role="alert" className="break-words text-xs" style={{ color: 'var(--danger)' }}>
                  {localServer.error}
                </p>
              )}
            </section>

            {/* Owner Bootstrap / Login Card */}
            <section className="xiya-card-interactive space-y-3 p-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <span className="xiya-badge font-mono bg-[var(--accent-soft)] border border-[var(--accent-border)] text-[var(--accent)]">
                    步骤 2
                  </span>
                  <Server className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
                  <strong className="text-sm">Team Server 连接（Owner 初始化 / 账号密码登录）</strong>
                </div>
                {status?.deviceName && <span className="xiya-badge bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--muted)] font-mono">本机设备：{status.deviceName}</span>}
              </div>

              <div className="flex flex-wrap items-end gap-2">
                <label className="grid min-w-[220px] max-w-xl grow gap-1 text-xs">
                  <span className="text-[var(--muted)]">服务器地址</span>
                  <input
                    type="text"
                    className={field}
                    value={serverUrl}
                    disabled={busy || connected}
                    placeholder="http://127.0.0.1:18900"
                    onChange={(event) => {
                      setServerUrl(event.currentTarget.value);
                      setProbe(null);
                      setAuthModeOverride(null);
                    }}
                  />
                </label>
                <button type="button" className={button} disabled={busy} onClick={() => void probeServer()}>
                  <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                  检测服务
                </button>
              </div>

              {health ? (
                <p className="text-xs" style={{ color: 'var(--success)' }}>
                  服务可用 · 版本 {health.version} · {health.bootstrapped ? '已完成初始化' : '尚未初始化，需创建首个 Owner'}
                </p>
              ) : currentProbe && 'error' in currentProbe ? (
                <p role="alert" className="text-xs text-[var(--danger)]">{currentProbe.error}</p>
              ) : (
                <p className="text-xs text-[var(--muted)]">
                  尚未检测服务。连接前可先点击「检测服务」确认版本与初始化状态。
                </p>
              )}

              {connected ? (
                <p className="text-xs text-[var(--muted)]">
                  已连接。如需切换服务器或账号，请先在上方点击「退出回单机模式」。
                </p>
              ) : (
                <form className="space-y-3" onSubmit={(event) => void submitAuth(event)}>
                  <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
                    <label className="grid gap-1 text-xs">
                      <span className="text-[var(--muted)]">用户名</span>
                      <input
                        type="text"
                        className={field}
                        value={username}
                        autoComplete="username"
                        placeholder="owner"
                        disabled={busy}
                        required
                        onChange={(event) => setUsername(event.currentTarget.value)}
                      />
                    </label>
                    <label className="grid gap-1 text-xs">
                      <span className="text-[var(--muted)]">密码</span>
                      <input
                        type="password"
                        className={field}
                        value={password}
                        autoComplete={authMode === 'bootstrap' ? 'new-password' : 'current-password'}
                        placeholder={authMode === 'bootstrap' ? '至少 8 位密码' : '密码'}
                        disabled={busy}
                        required
                        onChange={(event) => setPassword(event.currentTarget.value)}
                      />
                    </label>
                    {authMode === 'bootstrap' && (
                      <label className="grid gap-1 text-xs">
                        <span className="text-[var(--muted)]">确认密码</span>
                        <input
                          type="password"
                          className={field}
                          value={confirm}
                          autoComplete="new-password"
                          disabled={busy}
                          required
                          onChange={(event) => setConfirm(event.currentTarget.value)}
                        />
                      </label>
                    )}
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    <button type="submit" className={primaryButton} disabled={busy}>
                      {authMode === 'bootstrap' ? '初始化并登录' : '登录'}
                    </button>
                    {!healthKnown && (
                      <button
                        type="button"
                        className={button}
                        disabled={busy}
                        onClick={() => setAuthModeOverride(authMode === 'bootstrap' ? 'login' : 'bootstrap')}
                      >
                        {authMode === 'bootstrap' ? '已有账号？改用登录' : '首次部署？初始化首个 Owner'}
                      </button>
                    )}
                  </div>
                </form>
              )}
            </section>

            {/* Vault Key Card */}
            <section className="xiya-card-interactive space-y-3 p-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <span className="xiya-badge font-mono bg-[var(--accent-soft)] border border-[var(--accent-border)] text-[var(--accent)]">
                    步骤 3
                  </span>
                  <KeyRound className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
                  <strong className="text-sm">3. Team Vault 零知识密钥（端到端加密密钥）</strong>
                </div>
                <span
                  className="xiya-badge font-medium border"
                  style={
                    status?.vaultKeySet
                      ? { background: 'var(--success-soft)', borderColor: 'rgba(34, 197, 94, 0.35)', color: 'var(--success)' }
                      : { background: 'var(--bg-chip)', borderColor: 'var(--border)', color: 'var(--muted)' }
                  }
                >
                  {status?.vaultKeySet ? '已配置' : '未配置'}
                </span>
              </div>
              <p className="text-xs text-[var(--muted)]">
                首次共享环境或生成团队接入码时会自动生成；成员通过接入码加入或「设备授权」获批即可自动获得。
              </p>
              <div className="flex flex-wrap items-center gap-2">
                {(status?.role === 'owner' || status?.role === 'admin') && (
                  <button type="button" className={button} disabled={busy} onClick={() => void generateVaultKey()}>
                    <KeyRound className="h-3.5 w-3.5" aria-hidden="true" />
                    生成新密钥
                  </button>
                )}
                <button type="button" className={button} onClick={() => changeTab('devices')}>前往设备授权</button>
              </div>
              {vaultKey && (
                <div className="xiya-subtle flex flex-wrap items-center gap-2 p-2">
                  <input
                    readOnly
                    type={vaultReveal ? 'text' : 'password'}
                    value={vaultKey}
                    aria-label="生成的 Team Vault Key"
                    className="min-w-[200px] grow bg-transparent px-1 py-1 font-mono text-xs outline-none"
                  />
                  <label className="inline-flex items-center gap-1 text-xs text-[var(--muted)]">
                    <input
                      type="checkbox"
                      checked={vaultReveal}
                      disabled={busy}
                      style={{ accentColor: 'var(--accent)' }}
                      onChange={(event) => setVaultReveal(event.currentTarget.checked)}
                    />
                    显示密钥
                  </label>
                  <button type="button" className={button} disabled={busy} onClick={() => void copyVaultKey()}>
                    <Copy className="h-3.5 w-3.5" aria-hidden="true" />
                    复制
                  </button>
                </div>
              )}
              <form className="flex flex-wrap items-end gap-2" onSubmit={(event) => void importVaultKey(event)}>
                <label className="grid min-w-[240px] grow gap-1 text-xs">
                  <span className="text-[var(--muted)]">手动导入已有密钥（Base64）</span>
                  <input
                    type="text"
                    className={field}
                    value={vaultInput}
                    disabled={busy}
                    placeholder="粘贴团队统一分配的 Vault Key"
                    onChange={(event) => setVaultInput(event.currentTarget.value)}
                  />
                </label>
                <button type="submit" className={button} disabled={busy}>
                  导入密钥
                </button>
              </form>
            </section>

            {/* Team Events */}
            <section className="xiya-card space-y-2 p-4">
              <div className="flex items-center gap-2">
                <ScrollText className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
                <strong className="text-sm">团队事件与错误</strong>
              </div>
              {status?.lastError && (
                <p role="alert" className="break-words text-xs text-[var(--danger)]">
                  最近错误：{status.lastError}
                </p>
              )}
              {status && status.events.length > 0 ? (
                <ul className="space-y-1 text-xs text-[var(--muted)]">
                  {status.events.slice(0, 8).map((event, index) => (
                    <li key={`${index}:${event}`} className="break-words">
                      • {event}
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="text-xs text-[var(--muted)]">暂无团队事件记录。</p>
              )}
            </section>
          </div>
        )}

        {/* ------------------------------ 成员与权限 ------------------------------ */}
        {tab === 'members' && !connected && (
          <section className="xiya-card space-y-3 p-8 text-center text-xs">
            <Users className="mx-auto h-6 w-6 text-[var(--muted)]" aria-hidden="true" />
            <div className="text-sm font-medium">连接 Team Server 后可用</div>
            <p className="text-[var(--muted)]">成员与权限管理需要已登录的团队账号，请先在「连接与同步」中连接服务。</p>
            <button type="button" className={button} onClick={() => changeTab('connection')}>
              前往连接与同步
            </button>
          </section>
        )}

        {tab === 'members' && connected && (
          <div className="space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <p className="text-xs text-[var(--muted)] tabular-nums">
                共 {members.length} 位成员
                {!manager && ` · 当前角色 ${roleMeta(status?.role ?? '').label}，仅 owner / admin 可管理成员`}
              </p>
              <div className="flex flex-wrap items-center gap-2">
                <button type="button" className={button} disabled={busy} onClick={() => void loadMembers(true)}>
                  <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                  刷新
                </button>
                {manager && (
                  <button type="button" className={primaryButton} disabled={busy} onClick={() => setCreatingOpen((current) => !current)}>
                    <UserPlus className="h-3.5 w-3.5" aria-hidden="true" />
                    新建成员并生成接入码
                  </button>
                )}
              </div>
            </div>

            {/* Copyable WeChat Invite Card */}
            {generatedInvite && (
              <section
                className="xiya-card-elevated space-y-2.5 p-4 border"
                style={{ borderColor: 'var(--success)' }}
                aria-label="微信邀请接入卡片"
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <Ticket className="h-4 w-4 text-[var(--success)]" aria-hidden="true" />
                    <strong className="text-sm">已生成 @{generatedInvite.username} 微信一键接入卡片</strong>
                  </div>
                  <button
                    type="button"
                    onClick={() => setGeneratedInvite(null)}
                    className="xiya-btn-ghost p-1 text-[var(--muted)] hover:text-[var(--text)]"
                  >
                    <X className="w-4 h-4" />
                  </button>
                </div>
                <pre className="xiya-subtle p-2.5 text-xs font-mono whitespace-pre-wrap break-all">
                  {generatedInvite.messageText}
                </pre>
                <div className="flex flex-wrap items-center gap-2">
                  <button
                    type="button"
                    className={primaryButton}
                    onClick={() => void copyText(generatedInvite.messageText).then(() => setMessage({ tone: 'ok', text: '已复制整段微信邀请消息，可直接粘贴发送给成员' }))}
                  >
                    <Copy className="h-3.5 w-3.5" aria-hidden="true" />
                    复制整段微信邀请
                  </button>
                  <button
                    type="button"
                    className={button}
                    onClick={() => void copyText(generatedInvite.inviteCode).then(() => setMessage({ tone: 'ok', text: '已复制 xiya-team://v1/... 接入码' }))}
                  >
                    <Copy className="h-3.5 w-3.5" aria-hidden="true" />
                    仅复制接入码
                  </button>
                </div>
              </section>
            )}

            {/* Existing Member Invite Code Prompt */}
            {inviteTargetMember && manager && (
              <form
                onSubmit={(e) => void generateInviteForExistingMember(e)}
                className="xiya-card-elevated space-y-2.5 p-3.5 border"
                style={{ borderColor: 'var(--accent-border)' }}
              >
                <div className="flex items-center justify-between gap-2">
                  <strong className="text-sm">为 @{inviteTargetMember.username} 生成一键接入码</strong>
                  <button
                    type="button"
                    className={button}
                    disabled={busy}
                    onClick={() => {
                      setInviteTargetMember(null);
                      setInviteMemberPassword('');
                      setInviteResetPassword(false);
                    }}
                  >
                    取消
                  </button>
                </div>
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                  <label className="grid gap-1 text-xs">
                    <span className="text-[var(--muted)]">成员密码（选填；留空则成员加入时需自填密码）</span>
                    <input
                      type="password"
                      className={field}
                      value={inviteMemberPassword}
                      disabled={busy}
                      placeholder="输入成员密码或新密码（至少 8 位）"
                      onChange={(e) => setInviteMemberPassword(e.currentTarget.value)}
                    />
                  </label>
                  <label className="flex items-center gap-2 pt-4 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={inviteResetPassword}
                      disabled={busy || !inviteMemberPassword}
                      onChange={(e) => setInviteResetPassword(e.currentTarget.checked)}
                      style={{ accentColor: 'var(--accent)' }}
                    />
                    <span>同时将服务端该成员密码重置为此密码</span>
                  </label>
                </div>
                <button type="submit" className={primaryButton} disabled={busy}>
                  <Ticket className="h-3.5 w-3.5" aria-hidden="true" />
                  生成微信邀请卡片
                </button>
              </form>
            )}

            {creatingOpen && manager && (
              <form className="xiya-card-elevated space-y-3 p-3.5" onSubmit={(event) => void createMember(event)}>
                <div className="flex items-center justify-between gap-2">
                  <strong className="text-sm">新建成员（创建后自动生成一键接入码）</strong>
                  <button type="button" className={button} disabled={busy} onClick={() => setCreatingOpen(false)}>
                    取消
                  </button>
                </div>
                <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-3">
                  <label className="grid gap-1 text-xs">
                    <span className="text-[var(--muted)]">用户名</span>
                    <input
                      type="text"
                      className={field}
                      value={newUsername}
                      disabled={busy}
                      required
                      onChange={(event) => setNewUsername(event.currentTarget.value)}
                    />
                  </label>
                  <label className="grid gap-1 text-xs">
                    <span className="text-[var(--muted)]">初始密码（至少 8 位）</span>
                    <input
                      type="password"
                      className={field}
                      value={newPassword}
                      autoComplete="new-password"
                      placeholder="至少 8 位密码"
                      disabled={busy}
                      required
                      onChange={(event) => setNewPassword(event.currentTarget.value)}
                    />
                  </label>
                  <label className="grid gap-1 text-xs">
                    <span className="text-[var(--muted)]">角色</span>
                    <select
                      className="xiya-select px-2 py-1.5 text-xs"
                      value={newRole}
                      disabled={busy}
                      onChange={(event) => setNewRole(event.currentTarget.value as Role)}
                    >
                      {ROLE_OPTIONS.map((option) => (
                        <option key={option.value} value={option.value} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                          {option.label}
                        </option>
                      ))}
                    </select>
                  </label>
                </div>
                <div className="space-y-1">
                  <div className="text-[var(--muted)]">授权分组（可视化勾选，无需手写 JSON）</div>
                  <GroupCheckboxPicker
                    selected={newGroups}
                    knownGroups={knownGroups}
                    disabled={busy}
                    onChange={setNewGroups}
                    onAddKnownGroup={(g) => setExtraGroups((prev) => (prev.includes(g) ? prev : [...prev, g]))}
                  />
                </div>
                <button type="submit" className={primaryButton} disabled={busy}>
                  <UserPlus className="h-3.5 w-3.5" aria-hidden="true" />
                  创建成员并生成微信邀请
                </button>
              </form>
            )}

            <div className="xiya-card overflow-hidden">
              <div className="overflow-x-auto">
                <table className="xiya-table w-full border-collapse text-left text-xs">
                  <thead>
                    <tr>
                      <th scope="col" className="px-3 py-2.5 font-medium">用户名</th>
                      <th scope="col" className="px-3 py-2.5 font-medium">角色</th>
                      <th scope="col" className="px-3 py-2.5 font-medium">授权分组</th>
                      <th scope="col" className="px-3 py-2.5 font-medium">状态</th>
                      <th scope="col" className="px-3 py-2.5 text-right font-medium">操作</th>
                    </tr>
                  </thead>
                  <tbody>
                    {members.map((member) => {
                      const roleValue = roleDrafts[member.id] ?? member.role;
                      const groupsValue = groupDrafts[member.id] ?? member.allowedGroups;
                      const dirty = roleValue !== member.role || !sameStringArray(groupsValue, member.allowedGroups);
                      const saving = savingMemberId === member.id;
                      return (
                        <tr key={member.id} className="align-top">
                          <td className="whitespace-nowrap px-3 py-2.5">
                            <div className="font-medium">@{member.username}</div>
                            <div className="text-[var(--muted)] tabular-nums">创建于 {formatTime(member.createdAt)}</div>
                          </td>
                          <td className="whitespace-nowrap px-3 py-2.5">
                            {manager ? (
                              <select
                                aria-label={`角色 ${member.username}`}
                                className="xiya-select px-2 py-1.5 text-xs"
                                value={roleValue}
                                disabled={busy}
                                onChange={(event) => {
                                  const value = event.currentTarget.value;
                                  setRoleDrafts((current) => ({ ...current, [member.id]: value }));
                                }}
                              >
                                {ROLE_OPTIONS.map((option) => (
                                  <option key={option.value} value={option.value} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                                    {option.label}
                                  </option>
                                ))}
                              </select>
                            ) : (
                              <span
                                className="xiya-badge font-semibold"
                                style={{ background: roleMeta(member.role).bg, color: roleMeta(member.role).fg }}
                              >
                                {roleMeta(member.role).label}
                              </span>
                            )}
                          </td>
                          <td className="px-3 py-2.5 min-w-[260px]">
                            {manager ? (
                              <GroupCheckboxPicker
                                selected={groupsValue}
                                knownGroups={knownGroups}
                                disabled={busy}
                                onChange={(next) => setGroupDrafts((current) => ({ ...current, [member.id]: next }))}
                                onAddKnownGroup={(g) => setExtraGroups((prev) => (prev.includes(g) ? prev : [...prev, g]))}
                              />
                            ) : (
                              <code className="break-all text-[var(--muted)]">
                                {member.allowedGroups.length ? member.allowedGroups.join(', ') : '无权限'}
                              </code>
                            )}
                          </td>
                          <td className="whitespace-nowrap px-3 py-2.5">
                            <span
                              className="xiya-badge border"
                              style={
                                member.disabled
                                  ? { background: 'var(--danger-soft)', borderColor: 'rgba(239, 68, 68, 0.35)', color: 'var(--danger)' }
                                  : { background: 'var(--success-soft)', borderColor: 'rgba(34, 197, 94, 0.35)', color: 'var(--success)' }
                              }
                            >
                              {member.disabled ? '已停用' : '正常'}
                            </span>
                          </td>
                          <td className="whitespace-nowrap px-3 py-2.5 text-right">
                            {manager ? (
                              <div className="inline-flex flex-wrap items-center justify-end gap-1.5">
                                <button
                                  type="button"
                                  className={dirty ? primaryButton : button}
                                  disabled={busy || !dirty}
                                  onClick={() => void saveMember(member)}
                                >
                                  {saving ? '保存中…' : '保存'}
                                </button>
                                <button
                                  type="button"
                                  className={button}
                                  disabled={busy}
                                  onClick={() => {
                                    setInviteTargetMember(member);
                                    setInviteMemberPassword('');
                                    setInviteResetPassword(false);
                                  }}
                                >
                                  <Ticket className="h-3 w-3" aria-hidden="true" />
                                  生成接入码
                                </button>
                                <button
                                  type="button"
                                  className={member.disabled ? button : 'xiya-btn-danger px-3 py-1.5 text-xs'}
                                  disabled={busy}
                                  onClick={() => void toggleMember(member)}
                                >
                                  {member.disabled ? '启用' : '停用'}
                                </button>
                              </div>
                            ) : (
                              <span className="text-[var(--muted)]">只读</span>
                            )}
                          </td>
                        </tr>
                      );
                    })}
                    {members.length === 0 && (
                      <tr>
                        <td colSpan={5} className="px-3 py-8 text-center text-[var(--muted)]">
                          {membersLoaded
                            ? '暂无成员数据，点击「刷新」重新加载。'
                            : busy
                              ? '正在加载成员…'
                              : '尚未加载成员列表。'}
                        </td>
                      </tr>
                    )}
                  </tbody>
                </table>
              </div>
            </div>
          </div>
        )}

        {/* ------------------------------ 环境独占锁 ------------------------------ */}
        {tab === 'locks' && !connected && (
          <section className="xiya-card space-y-3 p-8 text-center text-xs">
            <Lock className="mx-auto h-6 w-6 text-[var(--muted)]" aria-hidden="true" />
            <div className="text-sm font-medium">连接 Team Server 后可用</div>
            <p className="text-[var(--muted)]">独占锁由 Team Server 统一协调，请先在「连接与同步」中连接服务。</p>
            <button type="button" className={button} onClick={() => changeTab('connection')}>
              前往连接与同步
            </button>
          </section>
        )}

        {tab === 'locks' && connected && (
          <div className="space-y-3">
            <section className="xiya-card-interactive space-y-2 p-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Lock className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
                  <strong className="text-sm">环境独占锁</strong>
                  <span className="xiya-badge tabular-nums bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--muted)]">
                    {locks.length} 个活跃
                  </span>
                </div>
                <button type="button" className={button} disabled={busy} onClick={() => void loadLocks(true)}>
                  <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                  刷新
                </button>
              </div>
              <p className="text-xs text-[var(--muted)]">
                同一环境同一时间只允许一人启动。锁 TTL 默认 <span className="tabular-nums">{LEASE_TTL_SEC}</span> 秒，客户端每 <span className="tabular-nums">{LEASE_HEARTBEAT_INTERVAL_SEC}</span> 秒心跳续租；持有者断线后到期自动释放。
              </p>
            </section>

            <div className="xiya-card overflow-hidden">
              <div className="overflow-x-auto">
                <table className="xiya-table w-full border-collapse text-left text-xs">
                  <thead>
                    <tr>
                      <th scope="col" className="px-3 py-2.5 font-medium">环境</th>
                      <th scope="col" className="px-3 py-2.5 font-medium">持有成员</th>
                      <th scope="col" className="px-3 py-2.5 font-medium">设备</th>
                      <th scope="col" className="px-3 py-2.5 font-medium">到期时间</th>
                      <th scope="col" className="px-3 py-2.5 font-medium">剩余秒数</th>
                      {manager && <th scope="col" className="px-3 py-2.5 text-right font-medium">操作</th>}
                    </tr>
                  </thead>
                  <tbody>
                    {locks.map((lease) => {
                      const remaining = remainingSeconds(lease.expiresAt, now);
                      const group = status?.profiles.find((item) => item.profileId === lease.profileId)?.group;
                      const localName = targetNameResolver.get(lease.profileId);
                      const countdownColor =
                        remaining === null
                          ? 'var(--muted)'
                          : remaining > 20
                            ? 'var(--success)'
                            : 'var(--danger)';
                      return (
                        <tr key={lease.leaseId} className="align-top">
                          <td className="px-3 py-2.5">
                            <div className="font-medium">{localName || lease.profileId}</div>
                            <div className="text-[var(--muted)] font-mono">
                              {localName ? `${lease.profileId} · ` : ''}{group || '未分组'}
                            </div>
                          </td>
                          <td className="whitespace-nowrap px-3 py-2.5 font-mono">@{lease.holderUsername || lease.holderUserId}</td>
                          <td className="whitespace-nowrap px-3 py-2.5">
                            <span className="xiya-badge font-mono bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--text-secondary)]">
                              {lease.deviceName || '—'}
                            </span>
                          </td>
                          <td className="whitespace-nowrap px-3 py-2.5 text-[var(--muted)] font-mono tabular-nums">{formatTime(lease.expiresAt)}</td>
                          <td className="whitespace-nowrap px-3 py-2.5 font-mono tabular-nums font-semibold" style={{ color: countdownColor }}>
                            {remaining === null ? '—' : remaining > 0 ? `${remaining} 秒` : '已到期'}
                          </td>
                          {manager && (
                            <td className="whitespace-nowrap px-3 py-2.5 text-right">
                              <button type="button" className="xiya-btn-danger inline-flex items-center gap-1.5 px-2.5 py-1 text-xs" disabled={busy} onClick={() => void forceUnlock(lease)}>
                                <Unlock className="h-3.5 w-3.5" aria-hidden="true" />
                                强制解锁
                              </button>
                            </td>
                          )}
                        </tr>
                      );
                    })}
                    {locks.length === 0 && (
                      <tr>
                        <td colSpan={manager ? 6 : 5} className="px-3 py-8 text-center text-[var(--muted)]">
                          当前没有环境被占用。
                        </td>
                      </tr>
                    )}
                  </tbody>
                </table>
              </div>
            </div>
          </div>
        )}

        {/* ------------------------------ 责任追踪日志 ------------------------------ */}
        {tab === 'audit' && !connected && (
          <section className="xiya-card space-y-3 p-8 text-center text-xs">
            <ScrollText className="mx-auto h-6 w-6 text-[var(--muted)]" aria-hidden="true" />
            <div className="text-sm font-medium">连接 Team Server 后可用</div>
            <p className="text-[var(--muted)]">全链路责任追踪日志由服务端记录，请先在「连接与同步」中连接服务。</p>
            <button type="button" className={button} onClick={() => changeTab('connection')}>
              前往连接与同步
            </button>
          </section>
        )}

        {tab === 'audit' && connected && (
          <div className="space-y-3">
            <form
              className="xiya-card-elevated space-y-2.5 p-3.5"
              onSubmit={(event) => {
                event.preventDefault();
                void loadAudit(auditActor, auditAction, auditTarget, auditLimit, true);
              }}
            >
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-2 lg:grid-cols-5 items-end">
                <label className="grid gap-1 text-xs">
                  <span className="text-[var(--muted)]">责任人</span>
                  <div className="flex gap-1">
                    <input
                      list="xiya-audit-actors"
                      type="text"
                      className={field}
                      value={auditActor}
                      disabled={busy}
                      placeholder="全部成员 / 输入用户名"
                      onChange={(event) => setAuditActor(event.currentTarget.value)}
                    />
                    <datalist id="xiya-audit-actors">
                      {members.map((m) => (
                        <option key={m.id} value={m.username}>{m.username} ({roleMeta(m.role).label})</option>
                      ))}
                    </datalist>
                  </div>
                </label>

                <label className="grid gap-1 text-xs">
                  <span className="text-[var(--muted)]">目标环境 / 资源</span>
                  <input
                    list="xiya-audit-targets"
                    type="text"
                    className={field}
                    value={auditTarget}
                    disabled={busy}
                    placeholder="全部目标 / 选择或输入 ID"
                    onChange={(event) => setAuditTarget(event.currentTarget.value)}
                  />
                  <datalist id="xiya-audit-targets">
                    {resourcePanel.profiles.map((p) => (
                      <option key={p.id} value={p.id}>{p.name}</option>
                    ))}
                    {resourcePanel.proxies.map((px) => (
                      <option key={px.id} value={px.id}>{px.label}</option>
                    ))}
                  </datalist>
                </label>

                <label className="grid gap-1 text-xs">
                  <span className="text-[var(--muted)]">操作动作</span>
                  <select
                    className="xiya-select px-2 py-1.5 text-xs"
                    value={auditAction}
                    disabled={busy}
                    onChange={(event) => setAuditAction(event.currentTarget.value)}
                  >
                    <option value="" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>全部动作</option>
                    {Object.entries(AUDIT_ACTION_META).map(([key, meta]) => (
                      <option key={key} value={key} style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>
                        {meta.label} ({key})
                      </option>
                    ))}
                  </select>
                </label>

                <label className="grid gap-1 text-xs">
                  <span className="text-[var(--muted)]">条数</span>
                  <select
                    className="xiya-select px-2 py-1.5 text-xs tabular-nums"
                    value={String(auditLimit)}
                    disabled={busy}
                    onChange={(event) => setAuditLimit(Number(event.currentTarget.value))}
                  >
                    <option value="100" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>100 条</option>
                    <option value="200" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>200 条</option>
                    <option value="500" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>500 条</option>
                  </select>
                </label>

                <div className="flex flex-wrap items-center gap-1.5">
                  <button type="submit" className={primaryButton} disabled={busy}>
                    <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                    查询
                  </button>
                  <button type="button" className={button} disabled={busy || audit.length === 0} onClick={exportAuditCsv}>
                    <Download className="h-3.5 w-3.5" aria-hidden="true" />
                    导出 CSV 责任报表
                  </button>
                </div>
              </div>
              <p className="text-xs text-[var(--muted)]">
                记录操作时间、责任人、设备名、来源 IP 与详细操作审计；导出报表含 UTF-8 BOM 可直接用 Excel 打开。
              </p>
            </form>

            <div className="xiya-card overflow-hidden">
              <div className="max-h-[560px] overflow-auto">
                <table className="xiya-table w-full border-collapse text-left text-xs">
                  <thead>
                    <tr>
                      <th scope="col" className="whitespace-nowrap px-3 py-2.5 font-medium">时间</th>
                      <th scope="col" className="whitespace-nowrap px-3 py-2.5 font-medium">责任人</th>
                      <th scope="col" className="whitespace-nowrap px-3 py-2.5 font-medium">操作设备 &amp; 来源 IP</th>
                      <th scope="col" className="whitespace-nowrap px-3 py-2.5 font-medium">操作动作 &amp; 风险等级</th>
                      <th scope="col" className="px-3 py-2.5 font-medium">目标与审计详情</th>
                    </tr>
                  </thead>
                  <tbody>
                    {audit.map((log) => {
                      const meta = AUDIT_ACTION_META[log.action] ?? { label: log.action, severity: 'info' as AuditSeverity };
                      const badge = severityStyle(meta.severity);
                      const target = resolveAuditTarget(log);
                      const summary = formatAuditDetail(log.action, log.detail);
                      return (
                        <tr key={log.id} className="align-top">
                          <td className="whitespace-nowrap px-3 py-2.5 text-[var(--muted)] font-mono tabular-nums">
                            {formatTime(log.createdAt)}
                          </td>
                          <td className="whitespace-nowrap px-3 py-2.5 font-medium">
                            @{log.actorUsername || log.actorId || '系统'}
                          </td>
                          <td className="whitespace-nowrap px-3 py-2.5">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span className="xiya-badge font-mono bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--text-secondary)]">
                                {log.deviceName || '—'}
                              </span>
                              <span className="xiya-badge font-mono tabular-nums bg-[var(--bg-subtle)] border border-[var(--border)] text-[var(--muted)]">
                                {log.actorIp || '—'}
                              </span>
                            </div>
                          </td>
                          <td className="whitespace-nowrap px-3 py-2.5">
                            <span
                              className="xiya-badge inline-block border font-medium"
                              style={{ background: badge.bg, color: badge.fg, borderColor: badge.border }}
                            >
                              {meta.label}
                            </span>
                            <div className="mt-1 font-mono text-[10px] text-[var(--muted)]">{log.action}</div>
                          </td>
                          <td className="min-w-[240px] break-words px-3 py-2.5">
                            <div className="font-medium">
                              {target.displayName}
                              {target.rawId && target.displayName !== target.rawId && (
                                <span className="ml-1.5 font-mono text-[11px] text-[var(--muted)]">
                                  ({target.rawId})
                                </span>
                              )}
                            </div>
                            {summary && summary !== '—' && (
                              <div className="mt-0.5 text-[var(--muted)]">{summary}</div>
                            )}
                          </td>
                        </tr>
                      );
                    })}
                    {audit.length === 0 && (
                      <tr>
                        <td colSpan={5} className="px-3 py-8 text-center text-[var(--muted)]">
                          {auditLoaded ? '没有符合条件的责任追踪日志。' : busy ? '正在加载责任追踪日志…' : '尚未加载责任追踪日志。'}
                        </td>
                      </tr>
                    )}
                  </tbody>
                </table>
              </div>
            </div>

            {audit.length > 0 && <p className="text-xs text-[var(--muted)] tabular-nums">共 {audit.length} 条记录。</p>}
          </div>
        )}
      </div>

      {message && (
        <div className="pointer-events-none fixed inset-x-0 top-3 z-[70] flex justify-center px-4">
          <div
            role={message.tone === 'error' ? 'alert' : 'status'}
            className="pointer-events-auto max-w-lg rounded-xl px-3.5 py-2 text-xs font-medium border shadow-2xl flex items-start gap-2.5"
            style={{
              background: 'var(--bg-surface)',
              backdropFilter: 'blur(12px)',
              borderColor: message.tone === 'error' ? 'var(--danger)' : 'var(--success)',
              color: message.tone === 'error' ? 'var(--danger)' : 'var(--success)',
              boxShadow: 'var(--shadow-elevated)'
            }}
          >
            {message.tone === 'error' ? (
              <AlertCircle className="w-4 h-4 shrink-0 mt-0.5" aria-hidden="true" />
            ) : (
              <CheckCircle2 className="w-4 h-4 shrink-0 mt-0.5" aria-hidden="true" />
            )}
            <span className="whitespace-pre-wrap break-words">{message.text}</span>
            <button
              type="button"
              onClick={() => setMessage(null)}
              aria-label="关闭提示"
              className="ml-1 rounded p-0.5 opacity-70 hover:opacity-100 transition cursor-pointer shrink-0"
            >
              <X className="w-3.5 h-3.5" aria-hidden="true" />
            </button>
          </div>
        </div>
      )}
    </>
  );
}
