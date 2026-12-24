export type ThemeId = 'darkA' | 'lightD';
export type AccentId = 'indigo' | 'emerald' | 'sky' | 'amber';
export type DensityMode = 'table' | 'card';
export type MainTabId = 'profiles' | 'edge' | 'proxies' | 'extensions' | 'api' | 'team' | 'team-hub' | 'settings';

export interface AppUpdateStatus {
  currentVersion: string;
  latestVersion: string;
  updateAvailable: boolean;
  hasPlatformInstaller: boolean;
  canInstallUpdate: boolean;
}

export interface UpdateDownloadProgress {
  downloaded: number;
  total: number;
}

export interface GeoSourceVote {
  name: string;
  ip?: string | null;
  country?: string | null;
  timezone?: string | null;
}

export interface IpCheckResult {
  ok: boolean;
  exitIp?: string | null;
  country?: string | null;
  timezone?: string | null;
  latitude?: number | null;
  longitude?: number | null;
  latencyMs: number;
  checkedAt: string;
  error?: string | null;
  sources?: GeoSourceVote[];
  geoConflict?: boolean;
  geoNote?: string | null;
  viaRelay?: boolean;
  relayName?: string | null;
  sourcesCount?: number;
  geoConfidence?: 'full' | 'partial' | 'conflict' | 'unknown' | string;
  conflicts?: EgressConflict[];
}

export interface EgressConflict {
  kind: string;
  severity: string;
  message: string;
  endpoints?: string[];
  exitIp?: string | null;
  proxyId?: string | null;
}

export interface GeoWarning {
  code: string;
  message: string;
}

export interface ProxyRelayView {
  exitMode: 'relay' | 'chain' | string;
  primaryName: string;
  primaryServer: string;
  primaryPort: number;
  backupName?: string | null;
  backupServer?: string | null;
  backupPort?: number | null;
  hasPrimaryUri: boolean;
  hasBackupUri: boolean;
}

export interface ProxyRelayInput {
  primaryUri?: string;
  backupUri?: string;
  primaryName?: string;
  backupName?: string;
  exitMode?: 'relay' | 'chain' | string;
}

export interface ProfileGuardrails {
  enabled: boolean;
  maxActionsPerHour: number;
  maxActionsPerDay: number;
  maxLaunchesPerDay: number;
  quietHoursEnabled: boolean;
  activeHourStart: number;
  activeHourEnd: number;
  cooldownMinutesOnLimit: number;
  cooldownUntil?: string | null;
}

export interface ProfileActionLedger {
  hourBucket: string;
  hourlyActions: number;
  hourlyByKind: Record<string, number>;
  dayBucket: string;
  dailyActions: number;
  dailyLaunches: number;
  lastActionAt?: string | null;
}

export interface ProfileGuardrailsView {
  profileId: string;
  guardrails: ProfileGuardrails;
  actionLedger: ProfileActionLedger;
}

export interface ConsistencyReport {
  ok: boolean;
  warnings: string[];
  autoFixed: string[];
  errors: string[];
}

export interface ProxyView {
  id: string;
  label: string;
  proxyType: 'http' | 'socks5' | string;
  host: string;
  port: number;
  username: string;
  hasPassword: boolean;
  expectedCountry: string;
  lastCheck?: IpCheckResult | null;
  relay?: ProxyRelayView | null;
}

export interface ExtensionItem {
  id: string;
  name: string;
  version: string;
  description: string;
  path: string;
  scope: 'ALL' | 'FB' | 'TK' | 'WA' | 'MANUAL' | string;
  enabled: boolean;
}

export interface Profile {
  id: string;
  uuid: string;
  name: string;
  group: string;
  platform: string;
  windowColor: string;
  tags: string[];
  note: string;
  accountUsername: string;
  accountPassword: string;
  cookies: string;
  seed: number;
  os: 'windows' | 'macos' | 'linux' | string;
  osVersion: string;
  brand: 'Chrome' | 'Edge' | 'Opera' | 'Vivaldi' | string;
  brandVersion: string;
  userAgent: string;
  cpuCores: number;
  deviceMemory: number;
  lang: string;
  acceptLang: string;
  timezone: string;
  autoTimezoneByIp: boolean;
  autoLangByIp: boolean;
  geolocationMode: 'prompt' | 'allow' | 'block' | string;
  screenWidth: number;
  screenHeight: number;
  hardwareAcceleration: boolean;
  proxyId?: string | null;
  extensionIds: string[];
  startUrl: string;
  defaultMode: 'manual' | 'agent' | string;
  clearOnClose: boolean;
  disableCanvasSpoof: boolean;
  disableWebglSpoof: boolean;
  disableAudioSpoof: boolean;
  disableClientRectsSpoof: boolean;
  disableFontSpoof: boolean;
  webrtcPolicy: 'disable_non_proxied_udp' | 'proxy_only' | 'default' | string;
  doNotTrack: 'default' | 'on' | 'off' | string;
  webgpuPolicy: 'disabled' | 'passthrough' | string;
  deviceScaleFactor: number;
  portScanProtection: boolean;
  diskEncrypted: boolean;
  totpSecret?: string | null;
  customArgs: string;
  spoofFocusVisibility?: boolean;
  guardrails?: ProfileGuardrails;
  actionLedger?: ProfileActionLedger;
  createdAt: string;
  lastLaunch?: string | null;
  sessions: number;
  runtimeMin: number;
  recentEvents: string[];
}

export interface AppSettings {
  theme: ThemeId;
  accent: AccentId;
  density: DensityMode;
  uiLang: string;
  kernelVersion: string;
  soundCaptchaAlert: boolean;
  soundMuteAuto: boolean;
  autoCloseIdle: boolean;
  defaultStartUrl: string;
  autoCheckUpdate: boolean;
  autoStartTray: boolean;
  launchRequireProxy: boolean;
  launchSingleLock: boolean;
  dnsBlocklist: boolean;
  guardWebrtc: boolean;
  localEncryption: boolean;
  zeroTelemetry: boolean;
  ephemeralDefault: boolean;
  trashDays: number;
  disableCanvasSpoof: boolean;
  useSystemFontFallback: boolean;
  debugLogLevel: string;
}

export interface RunningSessionView {
  needsHuman: boolean;
  profileId: string;
  mode: string;
  pid: number;
  cdpPort?: number | null;
  wsEndpoint?: string | null;
  bridgePort?: number | null;
  startedAt: string;
}

export interface LocalApiStatus {
  apiEnabled: boolean;
  apiPort: number;
  apiToken: string;
  allowProxyHosts: string[];
  allowProxyOrigins: string[];
  address: string | null;
  error: string | null;
  mcpToolCount?: number;
}

export interface SessionTabSummary {
  title: string;
  origin: string;
}

export interface LocalApiCheck {
  latencyMs: number;
  response: { ok: boolean; data: { version: string; kernelVersion: string; runningSessions: number } };
}

export interface KernelInfo {
  version: string;
  status: string;
  publishedAt: string;
  patchesPublic: boolean;
  notes: string;
  installed: boolean;
  executablePath?: string | null;
  isDefault: boolean;
}

export interface AppStateResponse {
  groups: string[];
  profiles: Profile[];
  proxies: ProxyView[];
  extensions: ExtensionItem[];
  settings: AppSettings;
  runningSessions: RunningSessionView[];
  kernels: KernelInfo[];
  dataDir: string;
  dpapiProtected: boolean;
  mcpToolCount?: number;
}

export interface CreateProfileInput {
  name: string;
  group?: string;
  platform?: string;
  windowColor?: string;
  tags?: string[];
  note?: string;
  accountUsername?: string;
  accountPassword?: string;
  cookies?: string;
  totpSecret?: string;
  seed?: number;
  os?: string;
  osVersion?: string;
  brand?: string;
  brandVersion?: string;
  userAgent?: string;
  cpuCores?: number;
  deviceMemory?: number;
  lang?: string;
  acceptLang?: string;
  timezone?: string;
  autoTimezoneByIp?: boolean;
  autoLangByIp?: boolean;
  geolocationMode?: string;
  screenWidth?: number;
  screenHeight?: number;
  hardwareAcceleration?: boolean;
  proxyId?: string | null;
  extensionIds?: string[];
  startUrl?: string;
  defaultMode?: string;
  clearOnClose?: boolean;
  disableCanvasSpoof?: boolean;
  disableWebglSpoof?: boolean;
  disableAudioSpoof?: boolean;
  disableClientRectsSpoof?: boolean;
  disableFontSpoof?: boolean;
  webrtcPolicy?: string;
  doNotTrack?: string;
  webgpuPolicy?: string;
  deviceScaleFactor?: number;
  portScanProtection?: boolean;
  spoofFocusVisibility?: boolean;
}

export interface CreateProxyInput {
  label: string;
  proxyType: 'http' | 'socks5' | 'direct' | string;
  host: string;
  port: number;
  username?: string;
  password?: string;
  expectedCountry?: string;
  relay?: ProxyRelayInput | null;
  removeRelay?: boolean;
}

export interface ExportedCookies {
  profileId: string;
  count: number;
  cookiesJson: string;
  cookies: unknown[];
  saved: boolean;
}

export type CookieBotMode = 'warmup' | 'keepalive';

export interface CookieBotConfig {
  mode: CookieBotMode;
  profileIds: string[];
  sites?: string[];
  minDwellSecs?: number;
  maxDwellSecs?: number;
  inspectUrl?: string;
  successTitle?: string;
  keywords?: string[];
  holdSecs?: number;
}

export type CookieBotTargetState =
  | 'pending'
  | 'launching'
  | 'visiting'
  | 'waiting'
  | 'done'
  | 'needs_human'
  | 'failed'
  | 'cancelled'
  | string;

export interface CookieBotTarget {
  profileId: string;
  profileName: string;
  state: CookieBotTargetState;
  detail: string;
}

export interface CookieBotStatus {
  running: boolean;
  mode: string;
  startedAt?: string | null;
  current?: string | null;
  cancelRequested: boolean;
  targets: CookieBotTarget[];
  logs: string[];
}

export type TeamRole = 'owner' | 'admin' | 'operator' | 'viewer';

export interface TeamHealth {
  version: string;
  bootstrapped: boolean;
}

export interface TeamUser {
  id: string;
  username: string;
  role: TeamRole | string;
  allowedGroups: string[];
  disabled: boolean;
  createdAt: string;
}

export interface SnapshotConflict {
  profileId: string;
  profileName: string;
  kind: 'conflict' | 'pending' | string;
  localRevision: number;
  remoteRevision: number;
  remoteUpdatedBy: string;
  remoteUpdatedAt: string;
}

export interface TeamLease {
  leaseId: string;
  profileId: string;
  holderUserId: string;
  holderUsername: string;
  deviceName: string;
  acquiredAt: string;
  expiresAt: string;
}

export interface TeamProfileMeta {
  profileId: string;
  group: string;
  revision: number;
  encryptedMetadata: string;
  snapshotRevision: number;
  snapshotSize: number;
  updatedAt: string;
  updatedBy: string;
  /** 创建者 user.id（旧数据可能缺失；operator 归属判断需 fail-closed） */
  createdBy?: string;
  activeLock: TeamLease | null;
}

export interface TeamAuditLog {
  id: number;
  action: string;
  actorId: string;
  actorUsername: string;
  targetId: string;
  detail: string;
  actorIp: string;
  deviceName: string;
  createdAt: string;
}

export interface TeamInviteBundle {
  inviteCode: string;
  serverUrl: string;
  username: string;
  hasPassword: boolean;
  messageText: string;
}

export interface TeamShareResult {
  profilesShared: number;
  proxiesShared: number;
  extensionsShared: number;
  skipped: string[];
  errors: string[];
  status: TeamStatus;
}

export interface TeamSyncAllResult {
  status: TeamStatus;
  resources: TeamResourceMeta[];
  profilesSynced: number;
  resourcesImported: number;
  resourcesSkipped: number;
  errors: string[];
}

export type TeamResourceKind = 'profile' | 'proxy' | 'extension';

export interface TeamResourceMeta {
  kind: TeamResourceKind;
  resourceId: string;
  group: string;
  revision: number;
  createdBy: string;
  updatedBy: string;
  updatedAt: string;
}

export interface TeamResourceSyncResult {
  resources: TeamResourceMeta[];
  imported: number;
  skipped: number;
  errors: string[];
}

export interface TeamDevice {
  id: string;
  userId: string;
  username: string;
  label: string;
  requestedAt: string;
  revision: number;
  approvedBy: string | null;
}

export interface TeamDeviceStatus {
  device: TeamDevice | null;
  pairingCode: string;
  appliedRevision: number;
}

export interface TeamBatchSelection {
  kind: TeamResourceKind;
  resourceId: string;
}

export interface TeamBatchRow extends TeamBatchSelection {
  name: string;
  selected: boolean;
}

export interface TeamBatchResult {
  published: TeamResourceMeta[];
  errors: string[];
}

export interface TeamStatus {
  enabled: boolean;
  loggedIn: boolean;
  serverUrl: string;
  username: string;
  userId: string;
  role: TeamRole | string;
  allowedGroups: string[];
  deviceName: string;
  vaultKeySet: boolean;
  health: TeamHealth | null;
  locks: TeamLease[];
  profiles: TeamProfileMeta[];
  events: string[];
  lastError: string | null;
}

export interface CreateTeamMemberInput {
  username: string;
  password: string;
  role: string;
  allowedGroups: string[];
}

export interface UpdateTeamMemberInput {
  role?: string;
  allowedGroups?: string[];
  disabled?: boolean;
  password?: string;
}

export interface TeamAuditQuery {
  action?: string;
  targetId?: string;
  actor?: string;
  limit?: number;
}

// ---- M4 远程监工与手机告警推送 ----

export type RemoteAddressKind = 'loopback' | 'lan' | 'tailscale' | 'other' | 'virtual';

export interface RemoteAccessUrlItem {
  label: string;
  kind: RemoteAddressKind | string;
  url: string;
}

export interface NetworkAddress {
  address: string;
  label: string;
  kind: RemoteAddressKind;
}

export interface RemoteConsoleConfig {
  enabled: boolean;
  bindHost: string;
  port: number;
  /** 由后端首次自动生成，前端只读展示 / 复制 / 重置。 */
  accessToken: string;
  publicBaseUrl: string;
  allowCredentialCopy: boolean;
}

export interface RemoteConsoleStatus extends RemoteConsoleConfig {
  running: boolean;
  online: number;
  accessUrl: string | null;
  accessUrls: RemoteAccessUrlItem[];
  error: string | null;
  networkAddresses: NetworkAddress[];
}

export type WebhookProvider = 'feishu' | 'wecom' | 'telegram' | 'bark' | 'custom';

export interface WebhookConfig {
  enabled: boolean;
  provider: string;
  url: string;
  chatId: string;
  secret: string;
}

// ---- 经 Team Server 反向中继 ----

export interface RelayConfig {
  enabled: boolean;
  hostId: string;
}

export interface RelayStatus {
  enabled: boolean;
  hostId: string;
  /** 中继客户端后台任务是否在运行 */
  running: boolean;
  /** 是否已连上 team-server 隧道 */
  connected: boolean;
  /** 是否启用原生二进制流转发 */
  binaryMode?: boolean;
  /** 累计重连次数 */
  reconnects: number;
  /** 最近一次错误，无错误为 null */
  lastError: string | null;
  /** 形如 https://team.example.com/relay/my-pc/remote，未配置时为 null */
  relayUrl: string | null;
}

// ---- 本机内嵌 Team Server ----

export interface LocalTeamServerConfig {
  enabled: boolean;
  bindHost: string;
  port: number;
}

export interface LocalTeamServerStatus extends LocalTeamServerConfig {
  running: boolean;
  version: string;
  localUrl: string;
  lanUrls: string[];
  dataDir: string;
  error: string | null;
  networkAddresses: NetworkAddress[];
}

// ---- 环境清洗与自检 ----

export type HealthCheckLevel = 'ok' | 'warn' | 'error';

export interface HealthCheckItem {
  id: string;
  title: string;
  level: HealthCheckLevel | string;
  summary: string;
  details: string[];
}

export interface EnvironmentHealthReport {
  checkedAt: string;
  overall: HealthCheckLevel | string;
  totalProfiles: number;
  runningProfiles: number;
  reclaimableBytes: number;
  duplicateSeedCount: number;
  staleLockCount: number;
  orphanDirCount: number;
  brokenRefCount: number;
  items: HealthCheckItem[];
}

export interface HygieneCleanOptions {
  clearBrowserCache: boolean;
  clearStaleLocksAndTemp: boolean;
  removeOrphanDirsAndRefs: boolean;
  repairDuplicateSeeds: boolean;
}

export interface HygieneCleanResult {
  freedBytes: number;
  cleanedProfiles: number;
  clearedLocks: number;
  removedOrphanDirs: number;
  repairedRefs: number;
  repairedSeeds: number;
  skippedRunning: number;
  report: EnvironmentHealthReport;
}

// ---- 团队协同中心（频道沟通 & 待发作品/视频派单池）----

export type HubPostStatus = 'pending' | 'claimed' | 'published' | 'needs_review' | string;

export interface HubMessage {
  id: number;
  channelGroup: string;
  senderId: string;
  senderUsername: string;
  kind: 'chat' | 'post_notice' | string;
  body: string;
  postId?: string | null;
  createdAt: string;
}

export interface HubMediaMeta {
  id: string;
  postId?: string | null;
  group: string;
  fileName: string;
  mimeType: string;
  sizeBytes: number;
  sha256: string;
  uploadedById: string;
  uploadedByUsername: string;
  createdAt: string;
  purged: boolean;
  purgedReason?: string | null;
  purgedAt?: string | null;
}

export interface HubPost {
  id: string;
  group: string;
  platform: string;
  title: string;
  body: string;
  hashtags: string;
  status: HubPostStatus;
  targetProfileId?: string | null;
  targetProfileName?: string | null;
  externalMediaUrl?: string | null;
  scheduledAt?: string | null;
  claimedBy?: string | null;
  claimedProfileId?: string | null;
  claimedAt?: string | null;
  publishedUrl?: string | null;
  publishedAt?: string | null;
  note?: string | null;
  createdById: string;
  createdByUsername: string;
  createdAt: string;
  updatedAt: string;
  media: HubMediaMeta[];
}

export interface HubStats {
  activeMediaBytes: number;
  activeMediaCount: number;
  pendingMediaBytes: number;
  publishedMediaBytes: number;
  purgedMediaCount: number;
  mediaPoolMaxBytes: number;
  maxMediaBytes: number;
  mediaRetentionHours: number;
  pendingPostCount: number;
  claimedPostCount: number;
  publishedPostCount: number;
  needsReviewPostCount: number;
}

export interface HubOverview {
  messages: HubMessage[];
  posts: HubPost[];
  stats: HubStats;
}

export interface CreateHubPostInput {
  group: string;
  platform: string;
  title: string;
  body: string;
  hashtags: string;
  targetProfileId?: string | null;
  targetProfileName?: string | null;
  externalMediaUrl?: string | null;
  scheduledAt?: string | null;
  mediaIds: string[];
}

export interface HubDownloadedMedia {
  localPath: string;
  fileName: string;
  mimeType: string;
  sizeBytes: number;
  sha256: string;
}

export interface HubPurgeResult {
  purgedFiles: number;
  freedBytes: number;
}
