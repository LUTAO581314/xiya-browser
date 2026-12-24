import type { TeamProfileMeta, TeamResourceMeta, TeamStatus } from '../types';

function loggedInTeam(status: TeamStatus | null | undefined): TeamStatus | null {
  return status && status.enabled && status.loggedIn ? status : null;
}

function normalizeGroups(values: readonly string[] | null | undefined): string[] {
  const groups: string[] = [];
  for (const raw of values ?? []) {
    if (typeof raw !== 'string') continue;
    const group = raw.trim();
    if (!group || group === '*' || groups.includes(group)) continue;
    groups.push(group);
  }
  return groups;
}

function nonEmptyString(value: unknown): value is string {
  return typeof value === 'string' && value.trim() !== '';
}

export function isTeamAdmin(status: TeamStatus | null | undefined): boolean {
  const team = loggedInTeam(status);
  if (!team) return false;
  return team.role === 'owner' || team.role === 'admin';
}

/** Owner / Admin / Operator 可上传自己创建或尚未共享的环境与代理；Viewer 不可。 */
export function canUploadOwnStatus(status: TeamStatus | null | undefined): boolean {
  const team = loggedInTeam(status);
  if (!team) return false;
  return team.role === 'owner' || team.role === 'admin' || team.role === 'operator';
}

/** Admin 始终可用；Operator 必须至少被分配一个团队分组（含通配符 *）。 */
export function hasAllowedGroups(status: TeamStatus | null | undefined): boolean {
  const team = loggedInTeam(status);
  if (!team) return false;
  if (isTeamAdmin(team)) return true;
  if (team.role !== 'operator') return false;
  return Array.isArray(team.allowedGroups) && team.allowedGroups.some((entry) => nonEmptyString(entry));
}

/**
 * 可选择的上传分组：
 * - Owner / Admin：全部本地分组；
 * - Operator 含通配符 *：全部本地分组；
 * - Operator 指定分组：仅 allowedGroups 中的分组。
 */
export function allowedShareGroups(
  status: TeamStatus | null | undefined,
  localGroups: readonly string[]
): string[] {
  const team = loggedInTeam(status);
  if (!team) return [];
  const local = normalizeGroups(localGroups);
  if (isTeamAdmin(team)) return local;
  if (team.role !== 'operator') return [];
  const rawAllowed = Array.isArray(team.allowedGroups) ? team.allowedGroups : [];
  if (rawAllowed.some((entry) => typeof entry === 'string' && entry.trim() === '*')) {
    return local;
  }
  return normalizeGroups(rawAllowed);
}

/** Operator 分享前的统一门禁提示；Owner / Admin 与 Viewer 不产生提示。 */
export function teamShareBlockedReason(status: TeamStatus | null | undefined): string {
  if (!canUploadOwnStatus(status) || isTeamAdmin(status)) return '';
  if (!hasAllowedGroups(status)) return '当前账号未分配团队分组，请联系管理员';
  if (!status?.vaultKeySet) {
    return '当前账号尚未获得团队加密密钥，请通过团队接入码加入或联系 Owner/Admin 在「设备授权」中获批后再共享/上传';
  }
  return '';
}

/**
 * 团队环境归属：Owner / Admin 可管理全部环境；Operator 仅拥有 createdBy === userId
 * 的环境。旧环境缺少 createdBy 或 createdBy 为用户名时按 fail-closed 处理。
 */
export function ownsTeamProfile(
  status: TeamStatus | null | undefined,
  meta: TeamProfileMeta | null | undefined
): boolean {
  const team = loggedInTeam(status);
  if (!team) return false;
  if (isTeamAdmin(team)) return true;
  if (team.role !== 'operator') return false;
  if (!nonEmptyString(team.userId)) return false;
  if (!meta || !nonEmptyString(meta.createdBy)) return false;
  return meta.createdBy === team.userId;
}

/** 团队资源归属：Operator 仅拥有 createdBy === userId 的资源；旧资源用户名 createdBy 不放行。 */
export function ownsTeamResource(
  status: TeamStatus | null | undefined,
  resource: TeamResourceMeta | null | undefined
): boolean {
  const team = loggedInTeam(status);
  if (!team) return false;
  if (isTeamAdmin(team)) return true;
  if (team.role !== 'operator') return false;
  if (!nonEmptyString(team.userId)) return false;
  if (!resource || !nonEmptyString(resource.createdBy)) return false;
  return resource.createdBy === team.userId;
}
