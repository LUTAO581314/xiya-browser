import { useEffect, useRef, useState } from 'react';
import type { ComponentProps, FormEvent } from 'react';
import {
  AlertCircle,
  Boxes,
  CheckCircle2,
  Copy,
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
  TeamLease,
  TeamResourceSyncResult,
  TeamStatus,
  TeamUser
} from '../types';

interface Props {
  status: TeamStatus | null;
  onRefresh: () => Promise<void> | void;
  resourcePanel: Omit<ComponentProps<typeof TeamResourcesPanel>, 'status' | 'onConnect'>;
  onOpenHygiene?: () => void;
}

type TabId = 'connection' | 'resources' | 'devices' | 'members' | 'locks' | 'audit';
type AuthMode = 'bootstrap' | 'login';
type Role = 'owner' | 'admin' | 'operator' | 'viewer';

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
  { id: 'audit', label: '审计日志', icon: ScrollText }
];

const ROLE_OPTIONS: { value: Role; label: string }[] = [
  { value: 'owner', label: 'Owner（所有者）' },
  { value: 'admin', label: 'Admin（管理员）' },
  { value: 'operator', label: 'Operator（运营）' },
  { value: 'viewer', label: 'Viewer（只读）' }
];

const button =
  'xiya-btn inline-flex items-center justify-center gap-1.5 border border-[var(--border)] bg-[var(--bg-subtle)] px-3 py-1.5 text-xs cursor-pointer disabled:opacity-50 disabled:cursor-default';
const primaryButton =
  'xiya-btn inline-flex items-center justify-center gap-1.5 bg-[var(--accent)] text-[var(--accent-fg)] px-3 py-1.5 text-xs font-medium cursor-pointer disabled:opacity-50 disabled:cursor-default';
const field = 'xiya-subtle w-full px-2.5 py-1.5 text-xs outline-none focus:border-[var(--accent)]';

function tabClass(active: boolean): string {
  return `xiya-btn inline-flex items-center gap-1.5 border px-3 py-1.5 text-xs font-medium cursor-pointer transition ${
    active
      ? 'border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent)]'
      : 'border-[var(--border)] bg-[var(--bg-subtle)] text-[var(--muted)]'
  }`;
}

function roleMeta(role: string): { label: string; bg: string; fg: string } {
  if (role === 'owner') return { label: 'Owner', bg: 'rgba(139, 92, 246, 0.16)', fg: '#a78bfa' };
  if (role === 'admin') return { label: 'Admin', bg: 'rgba(59, 130, 246, 0.16)', fg: '#60a5fa' };
  if (role === 'operator') return { label: 'Operator', bg: 'rgba(16, 185, 129, 0.16)', fg: '#34d399' };
  if (role === 'viewer') return { label: 'Viewer', bg: 'rgba(148, 163, 184, 0.16)', fg: '#94a3b8' };
  return { label: role || '未知', bg: 'var(--bg-chip)', fg: 'var(--muted)' };
}

function isManager(status: TeamStatus | null): boolean {
  if (!status || !status.enabled || !status.loggedIn) return false;
  return status.role === 'owner' || status.role === 'admin';
}

// 授权分组既支持 JSON 数组（["*"] / ["TK","FB"]），也支持逗号分隔（* / TK,FB）。
function parseGroups(raw: string): string[] {
  const text = raw.trim();
  if (!text) return [];
  if (text.startsWith('[')) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch {
      throw new Error('授权分组 JSON 格式无效，示例：["*"] 或 ["TK","FB"]');
    }
    if (!Array.isArray(parsed)) throw new Error('授权分组必须是字符串数组，例如 ["*"]');
    const items: unknown[] = parsed;
    if (items.some((item) => typeof item !== 'string')) {
      throw new Error('授权分组必须是字符串数组，例如 ["*"]');
    }
    return items
      .filter((item): item is string => typeof item === 'string')
      .map((item) => item.trim())
      .filter((item) => item.length > 0);
  }
  return text.split(/[,，、\s]+/).filter((item) => item.length > 0);
}

function formatTime(value: string): string {
  const timestamp = Date.parse(value);
  if (Number.isNaN(timestamp)) return value || '—';
  return new Date(timestamp).toLocaleString('zh-CN', { hour12: false });
}

function remainingSeconds(expiresAt: string, now: number): number | null {
  const timestamp = Date.parse(expiresAt);
  if (Number.isNaN(timestamp)) return null;
  return Math.max(0, Math.floor((timestamp - now) / 1000));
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

export function TeamView({ status, onRefresh, resourcePanel, onOpenHygiene }: Props) {
  const [tab, setTab] = useState<TabId>('connection');
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<Message | null>(null);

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
  const [syncSummary, setSyncSummary] = useState<{ profiles: number; locks: number; imported?: number; skipped?: number } | null>(null);

  // 成员与权限
  const [members, setMembers] = useState<TeamUser[]>([]);
  const [membersLoaded, setMembersLoaded] = useState(false);
  const [roleDrafts, setRoleDrafts] = useState<Record<string, string>>({});
  const [groupDrafts, setGroupDrafts] = useState<Record<string, string>>({});
  const [savingMemberId, setSavingMemberId] = useState<string | null>(null);
  const [creatingOpen, setCreatingOpen] = useState(false);
  const [newUsername, setNewUsername] = useState('');
  const [newPassword, setNewPassword] = useState('');
  const [newRole, setNewRole] = useState<Role>('operator');
  const [newGroups, setNewGroups] = useState('');

  // 环境独占锁
  const [localLocks, setLocalLocks] = useState<TeamLease[] | null>(null);
  const [now, setNow] = useState(() => Date.now());

  // 审计日志
  const [audit, setAudit] = useState<TeamAuditLog[]>([]);
  const [auditLoaded, setAuditLoaded] = useState(false);
  const [auditAction, setAuditAction] = useState('');
  const [auditTarget, setAuditTarget] = useState('');
  const [auditLimit, setAuditLimit] = useState(50);

  const membersInFlight = useRef(false);
  const auditInFlight = useRef(false);

  const connected = Boolean(status?.enabled && status.loggedIn);
  const connectedRole = connected && status ? roleMeta(status.role) : null;
  const manager = isManager(status);
  // 只有已保存地址与输入框一致时，才把顶层的健康状态当作本次探测结果；
  // 用户刚改了地址（probe 被清空）时不要让旧状态锁定认证模式。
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
      .catch(() => {
        // 浏览器预览或初始化失败时不阻断页面展示
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // 顶层状态异步到达后，仅在地址仍为空时回填，避免覆盖用户输入。
  useEffect(() => {
    if (!status?.serverUrl) return;
    setServerUrl((current) => (current.trim() ? current : status.serverUrl));
  }, [status?.serverUrl]);

  // 首次进入成员子页自动加载（StrictMode 下用 ref 防止重复请求）。
  useEffect(() => {
    if (!connected || tab !== 'members' || membersLoaded || membersInFlight.current) return;
    membersInFlight.current = true;
    void loadMembers(false).finally(() => {
      membersInFlight.current = false;
    });
  }, [connected, tab, membersLoaded]);

  // 首次进入审计日志子页自动加载一次。
  useEffect(() => {
    if (!connected || tab !== 'audit' || auditLoaded || auditInFlight.current) return;
    auditInFlight.current = true;
    void loadAudit(auditAction, auditTarget, auditLimit, false).finally(() => {
      auditInFlight.current = false;
    });
  }, [connected, tab, auditLoaded]);

  // 锁列表每秒本地倒计时；离开子页时清理定时器。
  useEffect(() => {
    if (tab !== 'locks') return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [tab]);

  // 成功提示 4 秒后自动收起；错误提示保留至用户手动关闭或下一次操作。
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
        // 直接探测输入框里的地址（不依赖已保存的团队配置）。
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
    if (!url) {
      setMessage({ tone: 'error', text: '请填写 Team Server 地址。' });
      return;
    }
    if (!name) {
      setMessage({ tone: 'error', text: '请填写用户名。' });
      return;
    }
    if (!password) {
      setMessage({ tone: 'error', text: '请填写密码。' });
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

  async function syncPull(): Promise<void> {
    await run(async () => {
      const messages: string[] = [];
      const errors: string[] = [];
      let resources: TeamResourceSyncResult | undefined;
      try {
        resources = await resourcePanel.onSync();
        messages.push(`团队资源已应用 ${resources.imported} 项，跳过 ${resources.skipped} 项。`);
        errors.push(...resources.errors);
      } catch (error) {
        const detail = String(error);
        if (detail.includes('当前 Team Server 尚未支持团队资源')) messages.push(detail);
        else errors.push(`拉取团队资源失败。${detail}`);
      }

      try {
        const next = await api.teamSyncPull();
        setSyncSummary({ profiles: next.profiles.length, locks: next.locks.length, imported: resources?.imported, skipped: resources?.skipped });
        setLocalLocks(next.locks);
        messages.push(`已拉取 ${next.profiles.length} 个旧版团队环境目录和 ${next.locks.length} 个独占锁。`);
      } catch (error) {
        errors.push(`拉取旧版团队目录失败。${String(error)}`);
      }
      await onRefresh();
      setMessage({ tone: errors.length ? 'error' : 'ok', text: [...messages, ...errors].join('\n') });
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
    if (!newPassword) {
      setMessage({ tone: 'error', text: '请填写新成员的初始密码。' });
      return;
    }
    if ([...newPassword].length < 8) {
      setMessage({ tone: 'error', text: '成员的初始密码至少需要 8 位字符。' });
      return;
    }
    let groups: string[];
    try {
      groups = parseGroups(newGroups);
    } catch (failure) {
      setMessage({ tone: 'error', text: String(failure) });
      return;
    }
    await run(async () => {
      const list = await api.teamCreateMember({
        username: name,
        password: newPassword,
        role: newRole,
        allowedGroups: groups
      });
      applyMembers(list);
      setNewUsername('');
      setNewPassword('');
      setNewRole('operator');
      setNewGroups('');
      setCreatingOpen(false);
      await onRefresh();
      setMessage({ tone: 'ok', text: `已创建成员 @${name}（${roleMeta(newRole).label}）。` });
    });
  }

  async function saveMember(member: TeamUser): Promise<void> {
    const nextRole = roleDrafts[member.id] ?? member.role;
    const groupsText = groupDrafts[member.id] ?? member.allowedGroups.join(', ');
    let nextGroups: string[];
    try {
      nextGroups = parseGroups(groupsText);
    } catch (failure) {
      setMessage({ tone: 'error', text: String(failure) });
      return;
    }
    const input: { role?: string; allowedGroups?: string[] } = {};
    if (nextRole !== member.role) input.role = nextRole;
    if (nextGroups.join(',') !== member.allowedGroups.join(',')) input.allowedGroups = nextGroups;
    if (!Object.keys(input).length) {
      setMessage({ tone: 'ok', text: '没有需要保存的修改。' });
      return;
    }
    setSavingMemberId(member.id);
    await run(async () => {
      const list = await api.teamUpdateMember(member.id, input);
      applyMembers(list);
      await onRefresh();
      setMessage({ tone: 'ok', text: `已更新成员 @${member.username}。` });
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
    const confirmed = window.confirm(
      `确认强制解锁环境 ${lease.profileId}？持有成员 @${lease.holderUsername || lease.holderUserId} 将立即失去该环境。`
    );
    if (!confirmed) return;
    await run(async () => {
      const list = await api.teamForceUnlock(lease.profileId);
      setLocalLocks(list);
      await onRefresh();
      setMessage({ tone: 'ok', text: `已强制解锁环境 ${lease.profileId}。` });
    });
  }

  async function loadAudit(action: string, targetId: string, limit: number, notify: boolean): Promise<void> {
    await run(async () => {
      const list = await api.teamListAuditLogs({
        action: action.trim() || undefined,
        targetId: targetId.trim() || undefined,
        limit
      });
      setAudit(list);
      setAuditLoaded(true);
      if (notify) setMessage({ tone: 'ok', text: `已加载 ${list.length} 条审计日志。` });
    });
  }

  return (
    <>
      <div className="space-y-3 text-xs" aria-busy={busy}>
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--border)] pb-2.5">
        <nav aria-label="团队管理" className="flex flex-wrap items-center gap-1.5">
          {TABS.map(({ id, label, icon: Icon }) => (
            <button key={id} type="button" aria-pressed={tab === id} className={tabClass(tab === id)} onClick={() => changeTab(id)}>
              <Icon className="h-3.5 w-3.5" aria-hidden="true" />
              {label}
            </button>
          ))}
        </nav>
        <span className="text-xs text-[var(--muted)]">
          {connected && status ? `@${status.username} · ${roleMeta(status.role).label}` : '单机模式'}
        </span>
      </div>

      {tab === 'resources' && (
        <TeamResourcesPanel {...resourcePanel} status={status} onConnect={() => changeTab('connection')} />
      )}
      {tab === 'devices' && (
        <TeamDevicesPanel key={`${status?.serverUrl ?? ''}|${status?.userId ?? ''}`} status={status} onCopy={copyText} />
      )}

      {/* ------------------------------ 连接与同步 ------------------------------ */}
      {tab === 'connection' && (
        <div className="space-y-3">
          <section className="xiya-card space-y-3 p-4">
            <div className="flex flex-wrap items-start justify-between gap-3">
              <div className="space-y-1">
                <div className="flex flex-wrap items-center gap-2">
                  <ShieldCheck className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
                  <strong className="text-sm">
                    {status?.enabled && status.loggedIn ? '团队模式' : '单机模式（未连接 Team Server）'}
                  </strong>
                  {connectedRole && (
                    <span
                      className="rounded-full px-2 py-0.5 text-xs font-semibold"
                      style={{ background: connectedRole.bg, color: connectedRole.fg }}
                    >
                      {connectedRole.label}
                    </span>
                  )}
                </div>
                <p className="text-xs text-[var(--muted)]">
                  {status?.enabled && status.loggedIn ? (
                    <>
                      当前账号 <span className="font-mono">@{status.username}</span>
                      ，所有团队操作都会写入服务端审计日志。
                    </>
                  ) : (
                    '所有环境数据保存在本机；连接 Team Server 后可共享环境、独占锁与审计日志。'
                  )}
                </p>
              </div>
              <span
                className="rounded-full px-2.5 py-1 text-xs"
                style={{ background: 'var(--bg-chip)', color: connected ? 'var(--success)' : 'var(--muted)' }}
              >
                {connected ? '● 已连接' : '○ 未连接'}
              </span>
            </div>
            {status?.enabled && status.loggedIn && (
              <div className="grid grid-cols-1 gap-2 text-xs sm:grid-cols-3">
                <div className="xiya-subtle space-y-0.5 px-3 py-2">
                  <div className="text-[var(--muted)]">服务器</div>
                  <div className="break-all">{status.serverUrl || '—'}</div>
                </div>
                <div className="xiya-subtle space-y-0.5 px-3 py-2">
                  <div className="text-[var(--muted)]">授权分组</div>
                  <div className="break-all">{status.allowedGroups.length ? status.allowedGroups.join('、') : '无'}</div>
                </div>
                <div className="xiya-subtle space-y-0.5 px-3 py-2">
                  <div className="text-[var(--muted)]">设备名称</div>
                  <div className="break-all">{status.deviceName || '—'}</div>
                </div>
              </div>
            )}
          </section>

          <section className="xiya-card space-y-3 p-4" data-testid="local-team-server-card">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-2">
                <Server className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
                <strong className="text-sm">本机 Team 服务（免命令行一键开服）</strong>
                <span
                  className="rounded-full px-2 py-0.5 text-xs font-medium"
                  style={
                    localServer?.running
                      ? { background: 'rgba(16, 185, 129, 0.14)', color: 'var(--success)' }
                      : { background: 'var(--bg-chip)', color: 'var(--muted)' }
                  }
                >
                  {localServer?.running ? `● 本机运行中 · v${localServer.version}` : '○ 未运行'}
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
                  className="xiya-subtle cursor-pointer px-2.5 py-1.5 text-xs outline-none focus:border-[var(--accent)]"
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
                  className="xiya-subtle w-24 px-2.5 py-1.5 text-xs outline-none focus:border-[var(--accent)]"
                  value={localPort}
                  disabled={localBusy}
                  onChange={(event) => setLocalPort(Number(event.currentTarget.value))}
                />
              </label>

              {localServer?.running ? (
                <button
                  type="button"
                  data-testid="stop-local-team-btn"
                  className={button}
                  style={{ borderColor: 'var(--danger)', color: 'var(--danger)' }}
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

                {localServer.lanUrls.length > 0 && (
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="text-[var(--muted)]">团队成员连接地址（局域网 / Tailscale）：</span>
                    {localServer.lanUrls.map((url) => (
                      <button
                        key={url}
                        type="button"
                        className="xiya-subtle inline-flex cursor-pointer items-center gap-1 px-2 py-0.5 font-mono text-xs hover:border-[var(--accent)]"
                        title="点击复制连接地址"
                        onClick={() => void copyServerUrl(url)}
                      >
                        {url}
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

          <section className="xiya-card space-y-3 p-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <Server className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
                <strong className="text-sm">Team Server 连接</strong>
              </div>
              {status?.deviceName && <span className="text-xs text-[var(--muted)]">本机设备：{status.deviceName}</span>}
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
                尚未检测服务。连接前请先点击「检测服务」确认版本与初始化状态。
              </p>
            )}

            {connected ? (
              <p className="text-xs text-[var(--muted)]">
                已连接。如需切换服务器或账号，请先在下方「同步与设备」中退出团队模式。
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
                <p className="text-xs text-[var(--muted)]">
                  {authMode === 'bootstrap'
                    ? '初始化会在服务端创建第一个 Owner 账号，仅在全新部署时使用。'
                    : '登录后本机将使用 Team Vault Key 解密团队环境。'}
                </p>
              </form>
            )}
          </section>

          <section className="xiya-card space-y-3 p-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <KeyRound className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
                <strong className="text-sm">Team Vault Key</strong>
              </div>
              <span
                className="rounded-full px-2 py-0.5 text-xs font-medium"
                style={{
                  background: status?.vaultKeySet ? 'rgba(16, 185, 129, 0.14)' : 'var(--bg-chip)',
                  color: status?.vaultKeySet ? 'var(--success)' : 'var(--muted)'
                }}
              >
                {status?.vaultKeySet ? '已配置' : '未配置'}
              </span>
            </div>
            <p className="text-xs text-[var(--muted)]">
              成员可以在「设备授权」申请获取团队密钥。手动导入适用于已有密钥或备份恢复。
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
                <span className="text-[var(--muted)]">导入已有密钥（Base64）</span>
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

          <section className="xiya-card space-y-3 p-4">
            <div className="flex items-center gap-2">
              <RefreshCw className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
              <strong className="text-sm">同步与设备</strong>
            </div>
            <p className="text-xs text-[var(--muted)]">
              拉取团队资源、旧版环境目录和独占锁。会话快照在环境启动时下载。设备名
              <span className="font-mono">{status?.deviceName || '—'}</span>
            </p>
            <div className="flex flex-wrap items-center gap-2">
              <button type="button" className={primaryButton} disabled={busy || !connected} onClick={() => void syncPull()}>
                <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                立即同步团队环境
              </button>
              <button type="button" className={button} disabled={busy || !connected} onClick={() => void logout()}>
                <LogOut className="h-3.5 w-3.5" aria-hidden="true" />
                退出回单机模式
              </button>
            </div>
            {syncSummary && (
              <p className="text-xs text-[var(--muted)]">
                最近一次同步　{syncSummary.profiles} 个旧版环境 · {syncSummary.locks} 个独占锁
                {syncSummary.imported !== undefined && ` · 团队资源应用 ${syncSummary.imported} 项，跳过 ${syncSummary.skipped} 项`}
              </p>
            )}
            <p className="text-xs text-[var(--muted)]">退出后本机回到单机模式，已同步到本地的数据不会被删除。</p>
          </section>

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
            <p className="text-xs text-[var(--muted)]">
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
                  新建成员
                </button>
              )}
            </div>
          </div>

          {creatingOpen && manager && (
            <form className="xiya-card space-y-3 p-3.5" onSubmit={(event) => void createMember(event)}>
              <div className="flex items-center justify-between gap-2">
                <strong className="text-sm">新建成员</strong>
                <button type="button" className={button} disabled={busy} onClick={() => setCreatingOpen(false)}>
                  取消
                </button>
              </div>
              <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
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
                  <span className="text-[var(--muted)]">初始密码</span>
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
                    className="xiya-subtle cursor-pointer px-2 py-1.5 text-xs"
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
                <label className="grid gap-1 text-xs sm:col-span-2">
                  <span className="text-[var(--muted)]">授权分组（JSON 数组或逗号分隔，["*"] 表示全部，留空表示无权限）</span>
                  <input
                    type="text"
                    className={field}
                    value={newGroups}
                    disabled={busy}
                    placeholder='例如 ["*"] 或 TK,FB'
                    onChange={(event) => setNewGroups(event.currentTarget.value)}
                  />
                </label>
              </div>
              <button type="submit" className={primaryButton} disabled={busy}>
                <UserPlus className="h-3.5 w-3.5" aria-hidden="true" />
                创建成员
              </button>
            </form>
          )}

          <div className="xiya-card overflow-hidden">
            <div className="overflow-x-auto">
              <table className="w-full border-collapse text-left text-xs">
                <thead>
                  <tr className="border-b border-[var(--border)] text-[var(--muted)]">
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
                    const groupsText = member.allowedGroups.join(', ');
                    const groupsValue = groupDrafts[member.id] ?? groupsText;
                    const dirty = roleValue !== member.role || groupsValue !== groupsText;
                    const saving = savingMemberId === member.id;
                    return (
                      <tr key={member.id} className="border-b border-[var(--border)] align-top last:border-0">
                        <td className="whitespace-nowrap px-3 py-2.5">
                          <div className="font-medium">{member.username}</div>
                          <div className="text-[var(--muted)]">创建于 {formatTime(member.createdAt)}</div>
                        </td>
                        <td className="whitespace-nowrap px-3 py-2.5">
                          {manager ? (
                            <select
                              aria-label={`角色 ${member.username}`}
                              className="xiya-subtle cursor-pointer px-2 py-1.5 text-xs"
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
                              className="rounded-full px-2 py-0.5 text-xs font-semibold"
                              style={{ background: roleMeta(member.role).bg, color: roleMeta(member.role).fg }}
                            >
                              {roleMeta(member.role).label}
                            </span>
                          )}
                        </td>
                        <td className="px-3 py-2.5">
                          {manager ? (
                            <input
                              type="text"
                              aria-label={`授权分组 ${member.username}`}
                              className={`${field} min-w-[180px]`}
                              value={groupsValue}
                              disabled={busy}
                              placeholder='["*"] 表示全部，留空表示无权限'
                              onChange={(event) => {
                                const value = event.currentTarget.value;
                                setGroupDrafts((current) => ({ ...current, [member.id]: value }));
                              }}
                            />
                          ) : (
                            <code className="break-all text-[var(--muted)]">
                              {member.allowedGroups.length ? member.allowedGroups.join(', ') : '无权限'}
                            </code>
                          )}
                        </td>
                        <td className="whitespace-nowrap px-3 py-2.5">
                          <span style={{ color: member.disabled ? 'var(--danger)' : 'var(--success)' }}>
                            {member.disabled ? '已停用' : '正常'}
                          </span>
                        </td>
                        <td className="whitespace-nowrap px-3 py-2.5 text-right">
                          {manager ? (
                            <div className="inline-flex items-center gap-1.5">
                              <button
                                type="button"
                                className={button}
                                disabled={busy || !dirty}
                                onClick={() => void saveMember(member)}
                              >
                                {saving ? '保存中…' : '保存'}
                              </button>
                              <button type="button" className={button} disabled={busy} onClick={() => void toggleMember(member)}>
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
          <section className="xiya-card space-y-2 p-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <Lock className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
                <strong className="text-sm">环境独占锁</strong>
              </div>
              <button type="button" className={button} disabled={busy} onClick={() => void loadLocks(true)}>
                <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                刷新
              </button>
            </div>
            <p className="text-xs text-[var(--muted)]">
              同一环境同一时间只允许一人启动。锁 TTL 默认 90 秒，客户端每 30 秒心跳续租；持有者断线后到期自动释放。
            </p>
          </section>

          <div className="xiya-card overflow-hidden">
            <div className="overflow-x-auto">
              <table className="w-full border-collapse text-left text-xs">
                <thead>
                  <tr className="border-b border-[var(--border)] text-[var(--muted)]">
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
                    const countdownColor =
                      remaining === null
                        ? 'var(--muted)'
                        : remaining > 20
                          ? 'var(--success)'
                          : 'var(--danger)';
                    return (
                      <tr key={lease.leaseId} className="border-b border-[var(--border)] align-top last:border-0">
                        <td className="px-3 py-2.5">
                          <div className="font-mono">{lease.profileId}</div>
                          <div className="text-[var(--muted)]">{group || '未分组'}</div>
                        </td>
                        <td className="whitespace-nowrap px-3 py-2.5">@{lease.holderUsername || lease.holderUserId}</td>
                        <td className="whitespace-nowrap px-3 py-2.5 text-[var(--muted)]">{lease.deviceName || '—'}</td>
                        <td className="whitespace-nowrap px-3 py-2.5 text-[var(--muted)]">{formatTime(lease.expiresAt)}</td>
                        <td className="whitespace-nowrap px-3 py-2.5 font-mono" style={{ color: countdownColor }}>
                          {remaining === null ? '—' : remaining > 0 ? `${remaining} 秒` : '已到期'}
                        </td>
                        {manager && (
                          <td className="whitespace-nowrap px-3 py-2.5 text-right">
                            <button type="button" className={button} disabled={busy} onClick={() => void forceUnlock(lease)}>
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

      {/* ------------------------------ 审计日志 ------------------------------ */}
      {tab === 'audit' && !connected && (
        <section className="xiya-card space-y-3 p-8 text-center text-xs">
          <ScrollText className="mx-auto h-6 w-6 text-[var(--muted)]" aria-hidden="true" />
          <div className="text-sm font-medium">连接 Team Server 后可用</div>
          <p className="text-[var(--muted)]">审计日志由服务端记录，请先在「连接与同步」中连接服务。</p>
          <button type="button" className={button} onClick={() => changeTab('connection')}>
            前往连接与同步
          </button>
        </section>
      )}

      {tab === 'audit' && connected && (
        <div className="space-y-3">
          <form
            className="xiya-card space-y-2.5 p-3.5"
            onSubmit={(event) => {
              event.preventDefault();
              void loadAudit(auditAction, auditTarget, auditLimit, true);
            }}
          >
            <div className="flex flex-wrap items-end gap-2">
              <label className="grid min-w-[150px] grow gap-1 text-xs">
                <span className="text-[var(--muted)]">操作类型</span>
                <input
                  type="text"
                  className={field}
                  value={auditAction}
                  disabled={busy}
                  placeholder="如 member.create"
                  onChange={(event) => setAuditAction(event.currentTarget.value)}
                />
              </label>
              <label className="grid min-w-[180px] grow gap-1 text-xs">
                <span className="text-[var(--muted)]">目标 ID</span>
                <input
                  type="text"
                  className={field}
                  value={auditTarget}
                  disabled={busy}
                  placeholder="环境 / 成员 ID"
                  onChange={(event) => setAuditTarget(event.currentTarget.value)}
                />
              </label>
              <label className="grid gap-1 text-xs">
                <span className="text-[var(--muted)]">条数</span>
                <select
                  className="xiya-subtle cursor-pointer px-2 py-1.5 text-xs"
                  value={String(auditLimit)}
                  disabled={busy}
                  onChange={(event) => setAuditLimit(Number(event.currentTarget.value))}
                >
                  <option value="50" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>50 条</option>
                  <option value="100" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>100 条</option>
                  <option value="200" style={{ background: 'var(--bg-surface)', color: 'var(--text)' }}>200 条</option>
                </select>
              </label>
              <button type="submit" className={primaryButton} disabled={busy}>
                <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                查询
              </button>
            </div>
            <p className="text-xs text-[var(--muted)]">按服务端返回顺序（时间倒序）展示；筛选留空时读取最近记录。</p>
          </form>

          <div className="xiya-card overflow-hidden">
            <div className="overflow-x-auto">
              <table className="w-full border-collapse text-left text-xs">
                <thead>
                  <tr className="border-b border-[var(--border)] text-[var(--muted)]">
                    <th scope="col" className="whitespace-nowrap px-3 py-2.5 font-medium">时间</th>
                    <th scope="col" className="px-3 py-2.5 font-medium">操作</th>
                    <th scope="col" className="whitespace-nowrap px-3 py-2.5 font-medium">成员</th>
                    <th scope="col" className="px-3 py-2.5 font-medium">目标</th>
                    <th scope="col" className="px-3 py-2.5 font-medium">详情</th>
                  </tr>
                </thead>
                <tbody>
                  {audit.map((log) => (
                    <tr key={log.id} className="border-b border-[var(--border)] align-top last:border-0">
                      <td className="whitespace-nowrap px-3 py-2.5 text-[var(--muted)]">{formatTime(log.createdAt)}</td>
                      <td className="whitespace-nowrap px-3 py-2.5">
                        <code>{log.action}</code>
                      </td>
                      <td className="whitespace-nowrap px-3 py-2.5">@{log.actorUsername || log.actorId}</td>
                      <td className="break-all px-3 py-2.5 font-mono text-[var(--muted)]">{log.targetId || '—'}</td>
                      <td className="min-w-[200px] break-words px-3 py-2.5">{log.detail || '—'}</td>
                    </tr>
                  ))}
                  {audit.length === 0 && (
                    <tr>
                      <td colSpan={5} className="px-3 py-8 text-center text-[var(--muted)]">
                        {auditLoaded ? '没有符合条件的审计日志。' : busy ? '正在加载审计日志…' : '尚未加载审计日志。'}
                      </td>
                    </tr>
                  )}
                </tbody>
              </table>
            </div>
          </div>

          {audit.length > 0 && <p className="text-xs text-[var(--muted)]">共 {audit.length} 条记录。</p>}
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
              boxShadow: '0 10px 28px rgba(0, 0, 0, 0.38)'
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
