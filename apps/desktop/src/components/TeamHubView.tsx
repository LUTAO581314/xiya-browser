import { formatReadableError } from '../utils/readableError';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  ArrowRight,
  Bot,
  CheckCircle2,
  ClipboardCopy,
  Clock,
  Copy,
  Download,
  ExternalLink,
  Film,
  HardDrive,
  Hash,
  Image as ImageIcon,
  MessageSquare,
  Plus,
  RefreshCw,
  Send,
  Sparkles,
  Trash2,
  Upload,
  UserCheck,
  X
} from 'lucide-react';
import { api } from '../api';
import type {
  HubDownloadedMedia,
  HubMediaMeta,
  HubMessage,
  HubOverview,
  HubPost,
  HubStats,
  Profile,
  TeamStatus
} from '../types';

interface Props {
  teamStatus: TeamStatus;
  profiles: Profile[];
  groups: string[];
  notify: (msg: string, kind?: 'ok' | 'err') => void;
  onStatsChange?: (stats: HubStats) => void;
}

type PostStatusFilter = 'all' | 'pending' | 'claimed' | 'published' | 'needs_review';

interface StagedMediaFile {
  localPath: string;
  fileName: string;
  state: 'uploading' | 'uploaded' | 'error';
  uploadedGroup?: string;
  media?: HubMediaMeta;
  error?: string;
}

const PLATFORMS = ['TikTok', 'Facebook', 'Instagram', '小红书', 'YouTube', '通用'] as const;

function isSafeHttpUrl(url?: string | null): url is string {
  return Boolean(url && /^https?:\/\//i.test(url.trim()));
}

const STATUS_TABS: { id: PostStatusFilter; label: string }[] = [
  { id: 'all', label: '全部' },
  { id: 'pending', label: '待发布' },
  { id: 'claimed', label: '发布中' },
  { id: 'published', label: '已发布' },
  { id: 'needs_review', label: '需复核' }
];

const STATUS_BADGE: Record<string, { label: string; bg: string; color: string; border: string }> = {
  pending: {
    label: '待发布',
    bg: 'var(--warning-soft)',
    color: 'var(--warning)',
    border: 'rgba(245, 158, 11, 0.35)'
  },
  claimed: {
    label: '发布中',
    bg: 'var(--accent-soft)',
    color: 'var(--accent)',
    border: 'var(--accent-border)'
  },
  published: {
    label: '已发布',
    bg: 'var(--success-soft)',
    color: 'var(--success)',
    border: 'rgba(34, 197, 94, 0.35)'
  },
  needs_review: {
    label: '需复核',
    bg: 'var(--danger-soft)',
    color: 'var(--danger)',
    border: 'rgba(239, 68, 68, 0.35)'
  }
};

const PLATFORM_BADGE: Record<string, string> = {
  TikTok: 'bg-pink-500/15 text-pink-400 border-pink-500/30',
  Facebook: 'bg-blue-500/15 text-blue-400 border-blue-500/30',
  Instagram: 'bg-purple-500/15 text-purple-400 border-purple-500/30',
  小红书: 'bg-rose-500/15 text-rose-400 border-rose-500/30',
  YouTube: 'bg-red-500/15 text-red-400 border-red-500/30',
  通用: 'bg-slate-500/15 text-slate-300 border-slate-500/30'
};

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function formatPoolLimitGb(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '5.0 GB';
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB`;
}

function baseFileName(filePath: string): string {
  const parts = filePath.split(/[/\\]/);
  return parts[parts.length - 1] || filePath;
}

function formatTimeShort(iso: string): string {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso.slice(0, 16).replace('T', ' ');
  return new Date(d.getTime() - d.getTimezoneOffset() * 60_000)
    .toISOString()
    .slice(5, 16)
    .replace('T', ' ');
}

function buildAiPublishPrompt(post: HubPost): string {
  const profileHint = post.targetProfileId
    ? `目标环境 ID：${post.targetProfileId}${post.targetProfileName ? `（${post.targetProfileName}）` : ''}`
    : '目标环境：请调用 list_profiles 选择对应平台账号环境';
  const activeMedia = post.media.filter((m) => !m.purged);
  const mediaHint =
    activeMedia.length > 0
      ? activeMedia.map((m) => `${m.id} (${m.fileName})`).join('、')
      : post.externalMediaUrl
        ? `外链素材：${post.externalMediaUrl}`
        : '无视频/图片附件（纯文案作品）';

  const copyParts = [post.title, post.body, post.hashtags].filter((v) => v.trim().length > 0).join('\n');

  return [
    `请使用 Xiya Browser MCP 自动完成团队作品发布（作品 ID: ${post.id}）：`,
    `- 目标平台：${post.platform}`,
    `- ${profileHint}`,
    `- 媒体素材：${mediaHint}`,
    `- 发布文案：\n${copyParts}`,
    '',
    '推荐 MCP 执行步骤：',
    `1) list_team_posts({ postId / status: "pending" }) 核对作品 ${post.id} 最新状态；`,
    activeMedia.length > 0
      ? `2) download_team_media({ postId: "${post.id}", mediaId: "${activeMedia[0].id}", claimForProfileId: "${post.targetProfileId || '<profileId>'}" }) 断点下载校验 SHA-256 并认领；`
      : `2) update_team_post_status({ postId: "${post.id}", status: "claimed", profileId: "${post.targetProfileId || '<profileId>'}" }) 认领作品；`,
    `3) launch_profile({ profileId: "${post.targetProfileId || '<profileId>'}", mode: "agent" }) 启动指纹浏览器；`,
    `4) page_navigate 前往 ${post.platform} 创作者发布页；`,
    activeMedia.length > 0
      ? '5) 使用 page_upload_files({ profileId, files: [localPath] }) 静默注入本地媒体文件；'
      : '5) page_snapshot 定位标题/正文输入框；',
    '6) 使用 human_type / human_click / human_scroll 完成文案填写、标签输入与发布提交（严禁硬绕过验证码，遇风控触发人工接管）；',
    `7) 发布成功后调用 update_team_post_status({ postId: "${post.id}", status: "published", profileId: "<profileId>", publishedUrl: "<已发布链接>" }) 回填结果；若需复核请标记 status: "needs_review" 并附 note。`
  ].join('\n');
}

export function TeamHubView({ teamStatus, profiles, groups, notify, onStatsChange }: Props) {
  const isViewer = teamStatus.role === 'viewer';
  const isAdminOrOwner = teamStatus.role === 'owner' || teamStatus.role === 'admin';
  const hasWildcard = isAdminOrOwner || teamStatus.allowedGroups.includes('*');

  const [activeChannel, setActiveChannel] = useState<string>('*');
  const [statusFilter, setStatusFilter] = useState<PostStatusFilter>('all');
  const [profileFilter, setProfileFilter] = useState<string>('ALL');

  const [overview, setOverview] = useState<HubOverview | null>(null);
  const [loading, setLoading] = useState<boolean>(true);
  const [refreshing, setRefreshing] = useState<boolean>(false);
  const [loadError, setLoadError] = useState<string | null>(null);

  // Composer state
  const [composerOpen, setComposerOpen] = useState<boolean>(false);
  const [composerPlatform, setComposerPlatform] = useState<string>('TikTok');
  const [composerGroup, setComposerGroup] = useState<string>('*');
  const [composerProfileId, setComposerProfileId] = useState<string>('');
  const [composerTitle, setComposerTitle] = useState<string>('');
  const [composerBody, setComposerBody] = useState<string>('');
  const [composerHashtags, setComposerHashtags] = useState<string>('');
  const [composerExternalUrl, setComposerExternalUrl] = useState<string>('');
  const [stagedFiles, setStagedFiles] = useState<StagedMediaFile[]>([]);
  const [submittingPost, setSubmittingPost] = useState<boolean>(false);

  // Per-post interactive states
  const [downloadingIds, setDownloadingIds] = useState<Record<string, boolean>>({});
  const [downloadedByMedia, setDownloadedByMedia] = useState<Record<string, HubDownloadedMedia>>({});
  const [updatingPostId, setUpdatingPostId] = useState<string | null>(null);
  const [publishEditorPostId, setPublishEditorPostId] = useState<string | null>(null);
  const [publishUrlDraft, setPublishUrlDraft] = useState<string>('');
  const [publishNoteDraft, setPublishNoteDraft] = useState<string>('');
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [purgingMedia, setPurgingMedia] = useState<boolean>(false);
  const [highlightedPostId, setHighlightedPostId] = useState<string | null>(null);

  // Chat state
  const [chatInput, setChatInput] = useState<string>('');
  const [sendingMessage, setSendingMessage] = useState<boolean>(false);

  const loadSeqRef = useRef(0);
  const chatEndRef = useRef<HTMLDivElement>(null);
  const postCardRefs = useRef<Map<string, HTMLElement>>(new Map());

  const authorizedGroups = useMemo(() => {
    const set = new Set<string>();
    if (hasWildcard) {
      for (const g of groups) {
        const trimmed = g.trim();
        if (trimmed && trimmed !== '*') set.add(trimmed);
      }
      for (const p of profiles) {
        const trimmed = p.group.trim();
        if (trimmed && trimmed !== '*') set.add(trimmed);
      }
      for (const post of overview?.posts ?? []) {
        const trimmed = post.group.trim();
        if (trimmed && trimmed !== '*') set.add(trimmed);
      }
    }
    for (const g of teamStatus.allowedGroups) {
      const trimmed = g.trim();
      if (trimmed && trimmed !== '*') set.add(trimmed);
    }
    return Array.from(set).sort((a, b) => a.localeCompare(b, 'zh-CN'));
  }, [groups, hasWildcard, overview?.posts, profiles, teamStatus.allowedGroups]);

  useEffect(() => {
    if (activeChannel !== '*' && !authorizedGroups.includes(activeChannel)) {
      setActiveChannel('*');
    }
  }, [activeChannel, authorizedGroups]);

  const fetchOverview = useCallback(
    async (silent: boolean) => {
      const seq = ++loadSeqRef.current;
      if (!silent) setRefreshing(true);
      try {
        const data = await api.teamHubOverview({
          group: activeChannel,
          status: null,
          sinceMessageId: null
        });
        if (seq !== loadSeqRef.current) return;
        setOverview(data);
        setLoadError(null);
        onStatsChange?.(data.stats);
      } catch (e) {
        if (seq !== loadSeqRef.current) return;
        const msg = formatReadableError(e);
        setLoadError(msg);
        if (!silent) notify(msg, 'err');
      } finally {
        if (seq === loadSeqRef.current) {
          setLoading(false);
          setRefreshing(false);
        }
      }
    },
    [activeChannel, notify, onStatsChange]
  );

  useEffect(() => {
    setLoading(true);
    void fetchOverview(true);
  }, [fetchOverview]);

  // 停留在团队协同页时每 5 秒自动刷新频道聊天与作品状态
  useEffect(() => {
    if (!api.isTauri()) return;
    const timer = setInterval(() => {
      void fetchOverview(true);
    }, 5_000);
    return () => clearInterval(timer);
  }, [fetchOverview]);

  const stats: HubStats = overview?.stats ?? {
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
  };

  const poolUsagePct =
    stats.mediaPoolMaxBytes > 0
      ? Math.min(100, Math.round((stats.activeMediaBytes / stats.mediaPoolMaxBytes) * 1000) / 10)
      : 0;
  const poolBarColor =
    poolUsagePct >= 90
      ? 'var(--danger)'
      : poolUsagePct >= 75
        ? 'var(--warning)'
        : 'var(--accent)';

  const filteredPosts = useMemo(() => {
    const list = overview?.posts ?? [];
    return list.filter((post) => {
      if (statusFilter !== 'all' && post.status !== statusFilter) return false;
      if (profileFilter !== 'ALL') {
        const matchesTarget = post.targetProfileId === profileFilter;
        const matchesClaimed = post.claimedProfileId === profileFilter;
        if (!matchesTarget && !matchesClaimed) return false;
      }
      return true;
    });
  }, [overview?.posts, profileFilter, statusFilter]);

  const statusTabCounts = useMemo(() => {
    const list = overview?.posts ?? [];
    return {
      all: list.length,
      pending: list.filter((p) => p.status === 'pending').length,
      claimed: list.filter((p) => p.status === 'claimed').length,
      published: list.filter((p) => p.status === 'published').length,
      needs_review: list.filter((p) => p.status === 'needs_review').length
    };
  }, [overview?.posts]);

  const messages: HubMessage[] = overview?.messages ?? [];

  const uploadSingleStagedFile = useCallback(
    async (localPath: string, targetGroup: string) => {
      setStagedFiles((prev) =>
        prev.map((item) =>
          item.localPath === localPath
            ? { ...item, state: 'uploading', error: undefined }
            : item
        )
      );
      try {
        const media = await api.teamUploadHubMedia(localPath, targetGroup);
        setStagedFiles((prev) =>
          prev.map((item) =>
            item.localPath === localPath
              ? { ...item, state: 'uploaded', uploadedGroup: targetGroup, media, error: undefined }
              : item
          )
        );
        return media;
      } catch (e) {
        const errText = formatReadableError(e);
        setStagedFiles((prev) =>
          prev.map((item) =>
            item.localPath === localPath
              ? { ...item, state: 'error', error: errText }
              : item
          )
        );
        throw e;
      }
    },
    []
  );

  const handleChooseMedia = async () => {
    if (isViewer) return;
    try {
      const selected = await api.chooseMediaFiles();
      if (selected.length === 0) return;

      const existing = new Set(stagedFiles.map((f) => f.localPath));
      const newPaths = selected.filter((p) => !existing.has(p));
      if (newPaths.length === 0) {
        notify('所选文件已在待传列表中');
        return;
      }

      const targetGroup = composerGroup || '*';
      setStagedFiles((prev) => [
        ...prev,
        ...newPaths.map((localPath) => ({
          localPath,
          fileName: baseFileName(localPath),
          state: 'uploading' as const
        }))
      ]);

      for (const localPath of newPaths) {
        try {
          await uploadSingleStagedFile(localPath, targetGroup);
        } catch (e) {
          notify(`上传 ${baseFileName(localPath)} 失败：${formatReadableError(e)}`, 'err');
        }
      }
    } catch (e) {
      notify(formatReadableError(e), 'err');
    }
  };

  const handleOpenComposer = () => {
    setComposerGroup(activeChannel || '*');
    setComposerOpen((open) => !open);
  };

  const handleCreatePost = async (e: React.FormEvent) => {
    e.preventDefault();
    if (isViewer || submittingPost) return;
    const title = composerTitle.trim();
    if (!title) {
      notify('请输入作品标题', 'err');
      return;
    }
    if (stagedFiles.some((f) => f.state === 'uploading')) {
      notify('请等待媒体文件流式上传完成', 'err');
      return;
    }
    if (stagedFiles.some((f) => f.state === 'error')) {
      notify('存在上传失败的文件，请重试或移除后再发布', 'err');
      return;
    }

    setSubmittingPost(true);
    try {
      const targetGroup = composerGroup || '*';
      const resolvedMediaIds: string[] = [];

      // 若用户上传媒体后切换了目标分组，自动按新分组对齐重新上传，防止服务端报 media_group_mismatch
      for (const item of stagedFiles) {
        if (item.media && item.uploadedGroup === targetGroup) {
          resolvedMediaIds.push(item.media.id);
        } else {
          const reuploaded = await uploadSingleStagedFile(item.localPath, targetGroup);
          resolvedMediaIds.push(reuploaded.id);
        }
      }

      const targetProfile = profiles.find((p) => p.id === composerProfileId) ?? null;
      await api.teamCreateHubPost({
        group: targetGroup,
        platform: composerPlatform,
        title,
        body: composerBody.trim(),
        hashtags: composerHashtags.trim(),
        targetProfileId: targetProfile ? targetProfile.id : null,
        targetProfileName: targetProfile ? targetProfile.name : null,
        externalMediaUrl: composerExternalUrl.trim() ? composerExternalUrl.trim() : null,
        scheduledAt: null,
        mediaIds: resolvedMediaIds
      });

      setComposerTitle('');
      setComposerBody('');
      setComposerHashtags('');
      setComposerExternalUrl('');
      setComposerProfileId('');
      setStagedFiles([]);
      setComposerOpen(false);
      notify(`已发布作品「${title}」到团队派单池`);
      await fetchOverview(true);
    } catch (err) {
      notify(formatReadableError(err), 'err');
    } finally {
      setSubmittingPost(false);
    }
  };

  const handleDownloadMedia = async (post: HubPost, media: HubMediaMeta) => {
    setDownloadingIds((prev) => ({ ...prev, [media.id]: true }));
    try {
      const result = await api.teamDownloadHubMedia(media.id, { postId: post.id });
      setDownloadedByMedia((prev) => ({ ...prev, [media.id]: result }));
      notify(`已缓存至本机（${formatBytes(result.sizeBytes)}）：${result.localPath}`);
    } catch (e) {
      notify(formatReadableError(e), 'err');
    } finally {
      setDownloadingIds((prev) => ({ ...prev, [media.id]: false }));
    }
  };

  const handleTransitionStatus = async (
    post: HubPost,
    nextStatus: string,
    extra?: { publishedUrl?: string | null; note?: string | null }
  ) => {
    if (isViewer || updatingPostId) return;
    setUpdatingPostId(post.id);
    try {
      await api.teamUpdateHubPostStatus(post.id, nextStatus, {
        profileId: post.claimedProfileId ?? post.targetProfileId ?? null,
        publishedUrl: extra?.publishedUrl,
        note: extra?.note
      });
      setPublishEditorPostId(null);
      setPublishUrlDraft('');
      setPublishNoteDraft('');
      notify(`作品「${post.title}」已更新为「${STATUS_BADGE[nextStatus]?.label ?? nextStatus}」`);
      await fetchOverview(true);
    } catch (e) {
      notify(formatReadableError(e), 'err');
    } finally {
      setUpdatingPostId(null);
    }
  };

  const handleDeletePost = async (post: HubPost) => {
    if (updatingPostId) return;
    setUpdatingPostId(post.id);
    try {
      await api.teamDeleteHubPost(post.id);
      setConfirmDeleteId(null);
      notify(`已删除作品「${post.title}」及关联媒体`);
      await fetchOverview(true);
    } catch (e) {
      notify(formatReadableError(e), 'err');
    } finally {
      setUpdatingPostId(null);
    }
  };

  const handlePurgePublished = async () => {
    if (!isAdminOrOwner || purgingMedia) return;
    setPurgingMedia(true);
    try {
      const res = await api.teamPurgePublishedMedia();
      notify(
        res.purgedFiles > 0
          ? `已释放 ${res.purgedFiles} 个已发布视频，共回收 ${formatBytes(res.freedBytes)} 空间`
          : '暂无可清理的已发布视频文件'
      );
      await fetchOverview(true);
    } catch (e) {
      notify(formatReadableError(e), 'err');
    } finally {
      setPurgingMedia(false);
    }
  };

  const handleCopyText = async (text: string, successMsg: string) => {
    try {
      await navigator.clipboard.writeText(text);
      notify(successMsg);
    } catch (e) {
      notify(`复制失败：${formatReadableError(e)}`, 'err');
    }
  };

  const handleSendChat = async () => {
    if (isViewer || sendingMessage) return;
    const body = chatInput.trim();
    if (!body) return;
    setSendingMessage(true);
    try {
      await api.teamSendHubMessage(activeChannel || '*', body, null);
      setChatInput('');
      await fetchOverview(true);
      setTimeout(() => {
        chatEndRef.current?.scrollIntoView({ behavior: 'smooth', block: 'end' });
      }, 60);
    } catch (e) {
      notify(formatReadableError(e), 'err');
    } finally {
      setSendingMessage(false);
    }
  };

  const jumpToPost = (postId: string) => {
    setStatusFilter('all');
    setProfileFilter('ALL');
    setHighlightedPostId(postId);
    setTimeout(() => {
      const el = postCardRefs.current.get(postId);
      el?.scrollIntoView({ behavior: 'smooth', block: 'center' });
    }, 60);
    setTimeout(() => {
      setHighlightedPostId((curr) => (curr === postId ? null : curr));
    }, 2500);
  };

  return (
    <div className="space-y-3 text-sm">
      {/* Top Channel Bar + 1H1G Media Pool Health Card */}
      <section className="xiya-card-elevated p-4 space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-1.5" role="tablist" aria-label="协同频道">
            <button
              type="button"
              role="tab"
              aria-selected={activeChannel === '*'}
              onClick={() => setActiveChannel('*')}
              className="xiya-btn px-3 py-1.5 text-xs font-medium border transition cursor-pointer"
              style={{
                background: activeChannel === '*' ? 'var(--accent-soft)' : 'var(--bg-elevated)',
                borderColor: activeChannel === '*' ? 'var(--accent-border)' : 'var(--border)',
                color: activeChannel === '*' ? 'var(--accent)' : 'var(--text-secondary)',
                boxShadow: activeChannel === '*' ? '0 0 0 1px var(--accent-ring)' : undefined
              }}
            >
              全员大厅 (*)
            </button>
            {authorizedGroups.map((grp) => {
              const active = activeChannel === grp;
              return (
                <button
                  key={grp}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  onClick={() => setActiveChannel(grp)}
                  className="xiya-btn px-3 py-1.5 text-xs font-medium border transition cursor-pointer"
                  style={{
                    background: active ? 'var(--accent-soft)' : 'var(--bg-elevated)',
                    borderColor: active ? 'var(--accent-border)' : 'var(--border)',
                    color: active ? 'var(--accent)' : 'var(--text-secondary)',
                    boxShadow: active ? '0 0 0 1px var(--accent-ring)' : undefined
                  }}
                >
                  #{grp}
                </button>
              );
            })}
          </div>

          <div className="flex items-center gap-2 text-xs">
            <span
              className="xiya-badge inline-flex items-center gap-1.5 border"
              style={{
                background: 'var(--bg-elevated)',
                borderColor: 'var(--border)',
                color: 'var(--text-secondary)'
              }}
            >
              <span className="xiya-status-dot-live" />
              <span>{teamStatus.username}</span>
              <span className="text-[var(--muted)]">({teamStatus.role})</span>
            </span>
            <button
              type="button"
              onClick={() => void fetchOverview(false)}
              disabled={refreshing}
              className="xiya-btn-secondary inline-flex items-center gap-1.5 px-2.5 py-1.5 text-xs"
            >
              <RefreshCw className={`w-3.5 h-3.5 ${refreshing ? 'animate-spin' : ''}`} />
              刷新
            </button>
          </div>
        </div>

        {/* 1H1G Media Pool Health KPI + Meter */}
        <div
          className="rounded-xl p-3 space-y-2.5 border"
          style={{ background: 'var(--bg-elevated)', borderColor: 'var(--border)' }}
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2 text-xs">
              <div
                className="flex h-7 w-7 items-center justify-center rounded-lg border"
                style={{
                  background: 'var(--accent-soft)',
                  borderColor: 'var(--accent-border)',
                  color: 'var(--accent)'
                }}
              >
                <HardDrive className="w-3.5 h-3.5" />
              </div>
              <div>
                <div className="flex items-center gap-2 font-semibold text-[var(--text)]">
                  <span>1H1G 媒体池健康度</span>
                  <span
                    className="xiya-badge inline-flex items-center gap-1 border text-[11px] font-medium tabular-nums"
                    style={{
                      background: 'var(--bg-chip)',
                      borderColor: 'var(--border)',
                      color: 'var(--text-secondary)'
                    }}
                  >
                    <Clock className="w-3 h-3 text-[var(--accent)]" />
                    {stats.mediaRetentionHours}h 自动清理
                  </span>
                </div>
              </div>
            </div>

            <div className="flex flex-wrap items-center gap-2 text-xs">
              <span className="tabular-nums font-semibold" style={{ color: poolBarColor }}>
                {formatBytes(stats.activeMediaBytes)} / {formatPoolLimitGb(stats.mediaPoolMaxBytes)} ({poolUsagePct}%)
              </span>
              {isAdminOrOwner && (
                <button
                  type="button"
                  onClick={() => void handlePurgePublished()}
                  disabled={purgingMedia || stats.publishedMediaBytes === 0}
                  className="xiya-btn-secondary inline-flex items-center gap-1.5 px-2.5 py-1 text-xs font-medium"
                >
                  <Trash2 className="w-3.5 h-3.5 text-[var(--warning)]" />
                  {purgingMedia ? '清理中…' : '一键释放已发布视频空间'}
                </button>
              )}
            </div>
          </div>

          <div className="h-2 w-full rounded-full overflow-hidden bg-[var(--bg-subtle)] border border-[var(--border)]">
            <div
              className="h-full transition-all duration-300 rounded-full"
              style={{
                width: `${poolUsagePct}%`,
                backgroundColor: poolBarColor
              }}
            />
          </div>

          <div className="grid grid-cols-2 sm:grid-cols-4 gap-2 text-[11px]">
            <div className="xiya-subtle px-2.5 py-1.5 flex items-center justify-between gap-2">
              <span className="text-[var(--muted)]">活跃占用</span>
              <span className="font-mono tabular-nums font-medium text-[var(--text)]">
                {formatBytes(stats.activeMediaBytes)}
              </span>
            </div>
            <div className="xiya-subtle px-2.5 py-1.5 flex items-center justify-between gap-2">
              <span className="text-[var(--muted)]">待发素材</span>
              <span className="font-mono tabular-nums font-medium text-[var(--text)]">
                {formatBytes(stats.pendingMediaBytes)}
              </span>
            </div>
            <div className="xiya-subtle px-2.5 py-1.5 flex items-center justify-between gap-2">
              <span className="text-[var(--muted)]">已发布待清</span>
              <span className="font-mono tabular-nums font-medium text-[var(--warning)]">
                {formatBytes(stats.publishedMediaBytes)}
              </span>
            </div>
            <div className="xiya-subtle px-2.5 py-1.5 flex items-center justify-between gap-2">
              <span className="text-[var(--muted)]">已自动释放</span>
              <span className="font-mono tabular-nums font-medium text-[var(--success)]">
                {stats.purgedMediaCount} 个
              </span>
            </div>
          </div>
        </div>
      </section>

      {loadError && (
        <div
          role="alert"
          className="xiya-card p-3 text-xs flex items-center gap-2 border"
          style={{
            background: 'var(--danger-soft)',
            borderColor: 'var(--danger)',
            color: 'var(--danger)'
          }}
        >
          <AlertTriangle className="w-4 h-4 shrink-0" />
          <span className="break-all">连接团队协同中心失败：{loadError}</span>
        </div>
      )}

      {/* Main 2-Column Workbench */}
      <div className="grid grid-cols-1 xl:grid-cols-12 gap-3 items-start">
        {/* Left: 待发视频与帖子派单池 */}
        <section className="xl:col-span-7 space-y-3 min-w-0">
          <div className="xiya-card p-3.5 space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <Film className="w-4 h-4 text-[var(--accent)]" />
                <h2 className="font-semibold text-sm">待发视频与帖子派单池</h2>
                <span className="xiya-badge tabular-nums bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--muted)]">
                  {filteredPosts.length} 项
                </span>
              </div>

              {!isViewer ? (
                <button
                  type="button"
                  onClick={handleOpenComposer}
                  className={composerOpen ? 'xiya-btn-secondary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium' : 'xiya-btn-primary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium'}
                >
                  {composerOpen ? <X className="w-3.5 h-3.5" /> : <Plus className="w-3.5 h-3.5" />}
                  {composerOpen ? '收起发布表单' : '+ 发布待发作品 / 视频素材'}
                </button>
              ) : (
                <span className="xiya-badge bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--muted)]">
                  当前为只读（Viewer）角色
                </span>
              )}
            </div>

            {/* Collapsible Composer */}
            {composerOpen && !isViewer && (
              <form
                onSubmit={handleCreatePost}
                className="rounded-xl p-3.5 space-y-3 border"
                style={{
                  background: 'var(--bg-elevated)',
                  borderColor: 'var(--accent-border)'
                }}
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-xs font-semibold text-[var(--accent)]">
                    新建团队待发作品（单文件上限 <span className="tabular-nums">{formatBytes(stats.maxMediaBytes)}</span> · 流式直传不占内存）
                  </span>
                  <button
                    type="button"
                    onClick={() => void handleChooseMedia()}
                    className="xiya-btn-secondary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium"
                  >
                    <Upload className="w-3.5 h-3.5 text-[var(--accent)]" />
                    选择视频 / 图片文件
                  </button>
                </div>

                {stagedFiles.length > 0 && (
                  <div className="flex flex-wrap gap-2">
                    {stagedFiles.map((file) => (
                      <div
                        key={file.localPath}
                        className="inline-flex items-center gap-2 px-2.5 py-1.5 rounded-lg text-xs border bg-[var(--bg-surface)] border-[var(--border)] max-w-full"
                      >
                        {file.media?.mimeType.startsWith('image/') ? (
                          <ImageIcon className="w-3.5 h-3.5 text-[var(--accent)] shrink-0" />
                        ) : (
                          <Film className="w-3.5 h-3.5 text-[var(--accent)] shrink-0" />
                        )}
                        <span className="truncate max-w-[180px]" title={file.localPath}>
                          {file.fileName}
                        </span>
                        {file.state === 'uploading' && (
                          <span className="text-[var(--accent)]">流式上传中…</span>
                        )}
                        {file.state === 'uploaded' && file.media && (
                          <span className="text-[var(--success)] tabular-nums">
                            已传 · {formatBytes(file.media.sizeBytes)}
                          </span>
                        )}
                        {file.state === 'error' && (
                          <button
                            type="button"
                            onClick={() =>
                              void uploadSingleStagedFile(file.localPath, composerGroup || '*')
                                .catch((err) => notify(formatReadableError(err), 'err'))
                            }
                            className="text-[var(--danger)] underline cursor-pointer"
                            title={file.error}
                          >
                            失败重试
                          </button>
                        )}
                        <button
                          type="button"
                          aria-label={`移除 ${file.fileName}`}
                          onClick={() =>
                            setStagedFiles((prev) =>
                              prev.filter((item) => item.localPath !== file.localPath)
                            )
                          }
                          className="text-[var(--muted)] hover:text-[var(--text)] cursor-pointer"
                        >
                          <X className="w-3.5 h-3.5" />
                        </button>
                      </div>
                    ))}
                  </div>
                )}

                <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5 text-xs">
                  <label className="grid gap-1">
                    <span className="text-[var(--muted)]">目标平台</span>
                    <select
                      value={composerPlatform}
                      onChange={(e) => setComposerPlatform(e.target.value)}
                      className="xiya-select px-2.5 py-1.5 text-xs"
                    >
                      {PLATFORMS.map((plat) => (
                        <option key={plat} value={plat}>
                          {plat}
                        </option>
                      ))}
                    </select>
                  </label>

                  <label className="grid gap-1">
                    <span className="text-[var(--muted)]">所属分组频道</span>
                    <select
                      value={composerGroup}
                      onChange={(e) => setComposerGroup(e.target.value)}
                      className="xiya-select px-2.5 py-1.5 text-xs"
                    >
                      {hasWildcard && <option value="*">全员大厅 (*)</option>}
                      {authorizedGroups.map((g) => (
                        <option key={g} value={g}>
                          #{g}
                        </option>
                      ))}
                    </select>
                  </label>

                  <label className="grid gap-1">
                    <span className="text-[var(--muted)]">指派目标环境（可选）</span>
                    <select
                      value={composerProfileId}
                      onChange={(e) => setComposerProfileId(e.target.value)}
                      className="xiya-select px-2.5 py-1.5 text-xs"
                    >
                      <option value="">不指定（任意账号认领）</option>
                      {profiles.map((p) => (
                        <option key={p.id} value={p.id}>
                          {p.name}
                          {p.group ? ` [${p.group}]` : ''}
                        </option>
                      ))}
                    </select>
                  </label>
                </div>

                <label className="grid gap-1 text-xs">
                  <span className="text-[var(--muted)]">作品标题 *</span>
                  <input
                    type="text"
                    required
                    maxLength={256}
                    value={composerTitle}
                    onChange={(e) => setComposerTitle(e.target.value)}
                    placeholder="例如：春季新品开箱短视频 #04"
                    className="xiya-input px-2.5 py-1.5 text-xs"
                  />
                </label>

                <label className="grid gap-1 text-xs">
                  <span className="text-[var(--muted)]">正文文案</span>
                  <textarea
                    rows={3}
                    maxLength={10000}
                    value={composerBody}
                    onChange={(e) => setComposerBody(e.target.value)}
                    placeholder="输入 AI / 运营直接复用的发布文案…"
                    className="xiya-textarea px-2.5 py-1.5 text-xs"
                  />
                </label>

                <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5 text-xs">
                  <label className="grid gap-1">
                    <span className="text-[var(--muted)]">话题标签（Hashtags）</span>
                    <input
                      type="text"
                      maxLength={1000}
                      value={composerHashtags}
                      onChange={(e) => setComposerHashtags(e.target.value)}
                      placeholder="#fyp #tiktokshop #crossborder"
                      className="xiya-input px-2.5 py-1.5 text-xs"
                    />
                  </label>
                  <label className="grid gap-1">
                    <span className="text-[var(--muted)]">外链素材 URL（可选，如 NAS/网盘链接）</span>
                    <input
                      type="url"
                      maxLength={2048}
                      value={composerExternalUrl}
                      onChange={(e) => setComposerExternalUrl(e.target.value)}
                      placeholder="https://..."
                      className="xiya-input px-2.5 py-1.5 text-xs"
                    />
                  </label>
                </div>

                <div className="flex justify-end gap-2 pt-1">
                  <button
                    type="button"
                    onClick={() => setComposerOpen(false)}
                    className="xiya-btn-secondary px-3 py-1.5 text-xs"
                  >
                    取消
                  </button>
                  <button
                    type="submit"
                    disabled={
                      submittingPost ||
                      stagedFiles.some((f) => f.state === 'uploading' || f.state === 'error')
                    }
                    className="xiya-btn-primary px-4 py-1.5 text-xs font-medium"
                  >
                    {submittingPost ? '发布中…' : '确认派单发布'}
                  </button>
                </div>
              </form>
            )}

            {/* Status Segmented Tabs & Profile Filter Bar */}
            <div className="flex flex-wrap items-center justify-between gap-2 pt-2 border-t border-[var(--border)]">
              <div className="xiya-segmented flex flex-wrap items-center" role="tablist" aria-label="作品状态筛选">
                {STATUS_TABS.map((t) => {
                  const active = statusFilter === t.id;
                  const count = statusTabCounts[t.id];
                  return (
                    <button
                      key={t.id}
                      type="button"
                      role="tab"
                      aria-selected={active}
                      data-active={active}
                      onClick={() => setStatusFilter(t.id)}
                      className="xiya-segmented-item inline-flex items-center gap-1.5 text-xs cursor-pointer"
                    >
                      <span>{t.label}</span>
                      <span
                        className="font-mono tabular-nums text-[11px] px-1.5 py-0.5 rounded-full"
                        style={{
                          background: active ? 'var(--accent-soft)' : 'var(--bg-chip)',
                          color: active ? 'var(--accent)' : 'var(--muted)'
                        }}
                      >
                        {count}
                      </span>
                    </button>
                  );
                })}
              </div>

              <select
                aria-label="按目标环境筛选"
                value={profileFilter}
                onChange={(e) => setProfileFilter(e.target.value)}
                className="xiya-select px-2.5 py-1.5 text-xs max-w-[200px]"
              >
                <option value="ALL">全部关联环境</option>
                {profiles.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                  </option>
                ))}
              </select>
            </div>
          </div>

          {/* Post Cards List */}
          {loading && !overview ? (
            <div className="xiya-card p-6 text-center text-xs text-[var(--muted)]">
              正在加载团队协同派单池…
            </div>
          ) : filteredPosts.length === 0 ? (
            <div className="xiya-card p-6 text-center text-xs text-[var(--muted)] space-y-1">
              <p>当前筛选条件下暂无待发作品或视频素材。</p>
              {!isViewer && <p>点击右上角「+ 发布待发作品 / 视频素材」即可上传视频并派单给团队或 AI。</p>}
            </div>
          ) : (
            <div className="space-y-3">
              {filteredPosts.map((post) => {
                const badge = STATUS_BADGE[post.status] ?? {
                  label: post.status,
                  bg: 'var(--bg-chip)',
                  color: 'var(--muted)',
                  border: 'var(--border)'
                };
                const platformClass =
                  PLATFORM_BADGE[post.platform] ??
                  'bg-indigo-500/15 text-indigo-300 border-indigo-500/30';
                const canDelete =
                  isAdminOrOwner || post.createdById === teamStatus.userId;
                const isEditingPublish = publishEditorPostId === post.id;
                const isBusy = updatingPostId === post.id;
                const copyPayload = [post.title, post.body, post.hashtags]
                  .filter((v) => v && v.trim())
                  .join('\n');
                const isHighlighted = highlightedPostId === post.id;

                return (
                  <article
                    key={post.id}
                    ref={(el) => {
                      if (el) postCardRefs.current.set(post.id, el);
                      else postCardRefs.current.delete(post.id);
                    }}
                    className={`xiya-card-interactive p-4 space-y-2.5 transition ${
                      isHighlighted ? 'ring-2 ring-[var(--accent)]' : ''
                    }`}
                    style={
                      isHighlighted
                        ? {
                            borderColor: 'var(--accent)',
                            boxShadow: '0 0 0 3px var(--accent-ring), var(--shadow-elevated)'
                          }
                        : undefined
                    }
                  >
                    {/* Header Row */}
                    <div className="flex flex-wrap items-start justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-1.5 min-w-0">
                        <span
                          className={`xiya-badge border font-medium ${platformClass}`}
                        >
                          {post.platform}
                        </span>
                        <span
                          className="xiya-badge border font-medium"
                          style={{
                            background: badge.bg,
                            color: badge.color,
                            borderColor: badge.border
                          }}
                        >
                          {badge.label}
                        </span>
                        <span className="xiya-badge bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--muted)]">
                          {post.group === '*' ? '全员大厅' : `#${post.group}`}
                        </span>
                        <h3 className="font-semibold text-sm text-[var(--text)] break-words">
                          {post.title}
                        </h3>
                      </div>

                      <div className="flex items-center gap-1.5 text-[11px] text-[var(--muted)] shrink-0 tabular-nums">
                        <span className="font-medium text-[var(--text-secondary)]">@{post.createdByUsername}</span>
                        <span>·</span>
                        <span>{formatTimeShort(post.createdAt)}</span>
                      </div>
                    </div>

                    {/* Assignment / Claim Info */}
                    {(post.targetProfileId || post.claimedBy || post.claimedProfileId) && (
                      <div className="flex flex-wrap gap-2 text-xs text-[var(--muted)]">
                        {post.targetProfileId && (
                          <span className="xiya-badge inline-flex items-center gap-1 bg-[var(--bg-subtle)] border border-[var(--border)] text-[var(--text-secondary)]">
                            指派环境：{post.targetProfileName || post.targetProfileId}
                          </span>
                        )}
                        {post.claimedBy && (
                          <span
                            className="xiya-badge inline-flex items-center gap-1 border"
                            style={{
                              background: 'var(--accent-soft)',
                              borderColor: 'var(--accent-border)',
                              color: 'var(--accent)'
                            }}
                          >
                            <UserCheck className="w-3 h-3" />
                            认领人：{post.claimedBy}
                            {post.claimedProfileId ? ` (${post.claimedProfileId})` : ''}
                          </span>
                        )}
                      </div>
                    )}

                    {/* Copywriting & Hashtags */}
                    {(post.body || post.hashtags) && (
                      <div
                        className="rounded-lg p-2.5 space-y-1.5 text-xs border"
                        style={{ background: 'var(--bg-elevated)', borderColor: 'var(--border)' }}
                      >
                        {post.body && (
                          <p className="whitespace-pre-wrap break-words text-[var(--text)] leading-relaxed">
                            {post.body}
                          </p>
                        )}
                        {post.hashtags && (
                          <div className="flex items-center gap-1 text-[var(--accent)] break-all">
                            <Hash className="w-3 h-3 shrink-0" />
                            <span>{post.hashtags}</span>
                          </div>
                        )}
                      </div>
                    )}

                    {/* Media Attachments */}
                    {post.media.length > 0 && (
                      <div className="space-y-1.5">
                        {post.media.map((m) => {
                          const downloaded = downloadedByMedia[m.id];
                          const isDownloading = Boolean(downloadingIds[m.id]);
                          if (m.purged) {
                            return (
                              <div
                                key={m.id}
                                className="xiya-subtle px-2.5 py-2 text-xs flex flex-wrap items-center justify-between gap-2 text-[var(--muted)]"
                              >
                                <div className="flex items-center gap-2 min-w-0">
                                  <Film className="w-3.5 h-3.5 shrink-0 opacity-60" />
                                  <span className="truncate line-through">{m.fileName}</span>
                                  <span className="xiya-badge bg-[var(--bg-surface)] border border-[var(--border)] text-[11px]">
                                    原视频已发布自动清理，已释放空间
                                  </span>
                                </div>
                                {m.purgedReason && (
                                  <span className="text-[11px]">{m.purgedReason}</span>
                                )}
                              </div>
                            );
                          }

                          return (
                            <div
                              key={m.id}
                              className="xiya-subtle px-2.5 py-2 text-xs space-y-1.5"
                            >
                              <div className="flex flex-wrap items-center justify-between gap-2">
                                <div className="flex flex-wrap items-center gap-2 min-w-0">
                                  {m.mimeType.startsWith('image/') ? (
                                    <ImageIcon className="w-3.5 h-3.5 text-[var(--accent)] shrink-0" />
                                  ) : (
                                    <Film className="w-3.5 h-3.5 text-[var(--accent)] shrink-0" />
                                  )}
                                  <span className="font-medium truncate max-w-[240px]">
                                    {m.fileName}
                                  </span>
                                  <span className="xiya-badge tabular-nums font-mono bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--text-secondary)]">
                                    {formatBytes(m.sizeBytes)}
                                  </span>
                                  <span className="xiya-badge font-mono bg-[var(--bg-chip)] border border-[var(--border)] text-[var(--muted)]">
                                    SHA256:{m.sha256.slice(0, 8)}
                                  </span>
                                  {downloaded && (
                                    <span
                                      className="xiya-badge inline-flex items-center gap-1 border"
                                      style={{
                                        background: 'var(--success-soft)',
                                        borderColor: 'rgba(34, 197, 94, 0.35)',
                                        color: 'var(--success)'
                                      }}
                                    >
                                      <CheckCircle2 className="w-3 h-3" />
                                      已缓存校验
                                    </span>
                                  )}
                                </div>
                                <button
                                  type="button"
                                  disabled={isDownloading}
                                  onClick={() => void handleDownloadMedia(post, m)}
                                  className="xiya-btn-secondary inline-flex items-center gap-1 px-2.5 py-1 text-xs"
                                >
                                  <Download className={`w-3.5 h-3.5 text-[var(--accent)] ${isDownloading ? 'animate-bounce' : ''}`} />
                                  {isDownloading ? '下载校验中…' : downloaded ? '重新校验下载' : '查看/下载到本机'}
                                </button>
                              </div>
                              {isDownloading && (
                                <div className="h-1 w-full rounded-full overflow-hidden bg-[var(--bg-surface)]">
                                  <div className="h-full w-2/3 rounded-full bg-[var(--accent)] animate-pulse" />
                                </div>
                              )}
                              {downloaded && (
                                <div className="flex flex-wrap items-center justify-between gap-2 pt-1.5 border-t border-[var(--border)] text-[11px] text-[var(--success)]">
                                  <span className="break-all font-mono">
                                    本机缓存：{downloaded.localPath}
                                  </span>
                                  <button
                                    type="button"
                                    onClick={() =>
                                      void handleCopyText(downloaded.localPath, '已复制本机媒体路径')
                                    }
                                    className="xiya-btn-ghost px-2 py-0.5 text-[11px] text-[var(--success)] underline shrink-0"
                                  >
                                    复制路径
                                  </button>
                                </div>
                              )}
                            </div>
                          );
                        })}
                      </div>
                    )}

                    {/* External Media URL / Published URL / Note */}
                    {(post.externalMediaUrl || post.publishedUrl || post.note) && (
                      <div className="space-y-1 text-xs">
                        {post.externalMediaUrl && (
                          <div className="flex items-center gap-1.5 text-[var(--muted)] break-all">
                            <ExternalLink className="w-3.5 h-3.5 shrink-0" />
                            <span>外链素材：</span>
                            {isSafeHttpUrl(post.externalMediaUrl) ? (
                              <a
                                href={post.externalMediaUrl.trim()}
                                target="_blank"
                                rel="noopener noreferrer"
                                className="text-[var(--accent)] underline"
                              >
                                {post.externalMediaUrl}
                              </a>
                            ) : (
                              <span>{post.externalMediaUrl}</span>
                            )}
                          </div>
                        )}
                        {post.publishedUrl && (
                          <div className="flex items-center gap-1.5 text-[var(--success)] break-all">
                            <CheckCircle2 className="w-3.5 h-3.5 shrink-0" />
                            <span>已发布 URL：</span>
                            {isSafeHttpUrl(post.publishedUrl) ? (
                              <a
                                href={post.publishedUrl.trim()}
                                target="_blank"
                                rel="noopener noreferrer"
                                className="underline"
                              >
                                {post.publishedUrl}
                              </a>
                            ) : (
                              <span>{post.publishedUrl}</span>
                            )}
                          </div>
                        )}
                        {post.note && (
                          <div className="text-[var(--muted)] break-words">
                            备注：{post.note}
                          </div>
                        )}
                      </div>
                    )}

                    {/* Inline Published URL Backfill Drawer */}
                    {isEditingPublish && !isViewer && (
                      <form
                        onSubmit={(e) => {
                          e.preventDefault();
                          void handleTransitionStatus(post, 'published', {
                            publishedUrl: publishUrlDraft.trim() || null,
                            note: publishNoteDraft.trim() || null
                          });
                        }}
                        className="rounded-xl p-3 space-y-2 border text-xs xiya-drawer-enter"
                        style={{
                          background: 'var(--success-soft)',
                          borderColor: 'rgba(34, 197, 94, 0.4)'
                        }}
                      >
                        <div className="font-semibold text-[var(--success)] flex items-center gap-1.5">
                          <CheckCircle2 className="w-3.5 h-3.5" />
                          回填已发布作品链接并标记为「已发布」
                        </div>
                        <input
                          type="url"
                          value={publishUrlDraft}
                          onChange={(e) => setPublishUrlDraft(e.target.value)}
                          placeholder="https://www.tiktok.com/@account/video/..."
                          className="xiya-input w-full px-2.5 py-1.5 text-xs"
                        />
                        <input
                          type="text"
                          value={publishNoteDraft}
                          onChange={(e) => setPublishNoteDraft(e.target.value)}
                          placeholder="可选备注（如发布时间、播放情况）"
                          className="xiya-input w-full px-2.5 py-1.5 text-xs"
                        />
                        <div className="flex justify-end gap-2">
                          <button
                            type="button"
                            onClick={() => setPublishEditorPostId(null)}
                            className="xiya-btn-secondary px-2.5 py-1 text-xs"
                          >
                            取消
                          </button>
                          <button
                            type="submit"
                            disabled={isBusy}
                            className="xiya-btn-primary px-3 py-1 text-xs font-medium"
                          >
                            {isBusy ? '提交中…' : '确认标记已发布'}
                          </button>
                        </div>
                      </form>
                    )}

                    {/* Card Action Toolbar */}
                    <div className="flex flex-wrap items-center justify-between gap-2 pt-2 border-t border-[var(--border)] text-xs">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <button
                          type="button"
                          onClick={() =>
                            void handleCopyText(
                              buildAiPublishPrompt(post),
                              '已复制 AI 自动发布 MCP 指令'
                            )
                          }
                          className="xiya-btn-primary inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium"
                        >
                          <Bot className="w-3.5 h-3.5" />
                          复制 AI 自动发布指令
                        </button>
                        <button
                          type="button"
                          onClick={() => void handleCopyText(copyPayload, '已复制作品标题与文案')}
                          className="xiya-btn-secondary inline-flex items-center gap-1 px-2.5 py-1.5 text-xs"
                        >
                          <Copy className="w-3.5 h-3.5" />
                          复制文案
                        </button>
                      </div>

                      <div className="flex flex-wrap items-center gap-1.5">
                        {!isViewer && post.status !== 'claimed' && post.status !== 'published' && (
                          <button
                            type="button"
                            disabled={isBusy}
                            onClick={() => void handleTransitionStatus(post, 'claimed')}
                            className="xiya-btn-secondary inline-flex items-center gap-1 px-2.5 py-1 text-xs"
                          >
                            <UserCheck className="w-3.5 h-3.5 text-[var(--accent)]" />
                            人工接手
                          </button>
                        )}
                        {!isViewer && post.status === 'claimed' && (
                          <>
                            <button
                              type="button"
                              disabled={isBusy}
                              onClick={() => void handleTransitionStatus(post, 'pending')}
                              className="xiya-btn-secondary px-2.5 py-1 text-xs"
                            >
                              退回待发
                            </button>
                            <button
                              type="button"
                              disabled={isBusy}
                              onClick={() => void handleTransitionStatus(post, 'needs_review')}
                              className="xiya-btn-danger px-2.5 py-1 text-xs"
                            >
                              标记需复核
                            </button>
                          </>
                        )}
                        {!isViewer && (
                          <button
                            type="button"
                            disabled={isBusy}
                            onClick={() => {
                              setPublishEditorPostId(
                                isEditingPublish ? null : post.id
                              );
                              setPublishUrlDraft(post.publishedUrl ?? '');
                              setPublishNoteDraft(post.note ?? '');
                            }}
                            className="xiya-btn-secondary inline-flex items-center gap-1 px-2.5 py-1 text-xs"
                            style={{ color: 'var(--success)', borderColor: 'rgba(34, 197, 94, 0.35)' }}
                          >
                            <CheckCircle2 className="w-3.5 h-3.5" />
                            {post.status === 'published' ? '修改发布链接' : '标记已发布'}
                          </button>
                        )}
                        {canDelete && (
                          confirmDeleteId === post.id ? (
                            <span className="inline-flex items-center gap-1">
                              <button
                                type="button"
                                disabled={isBusy}
                                onClick={() => void handleDeletePost(post)}
                                className="xiya-btn-danger px-2 py-1 text-xs font-medium"
                              >
                                确认删除
                              </button>
                              <button
                                type="button"
                                onClick={() => setConfirmDeleteId(null)}
                                className="xiya-btn-ghost px-2 py-1 text-xs"
                              >
                                取消
                              </button>
                            </span>
                          ) : (
                            <button
                              type="button"
                              onClick={() => setConfirmDeleteId(post.id)}
                              className="xiya-btn-ghost inline-flex items-center gap-1 px-2 py-1 text-[var(--muted)] hover:text-[var(--danger)]"
                              title="删除作品及关联媒体"
                            >
                              <Trash2 className="w-3.5 h-3.5" />
                            </button>
                          )
                        )}
                      </div>
                    </div>
                  </article>
                );
              })}
            </div>
          )}
        </section>

        {/* Right: IM-grade Team Channel Chat */}
        <section className="xl:col-span-5 xiya-card-elevated p-3.5 flex flex-col h-[640px] min-w-0">
          <div className="flex items-center justify-between gap-2 pb-2.5 border-b border-[var(--border)] shrink-0">
            <div className="flex items-center gap-2">
              <MessageSquare className="w-4 h-4 text-[var(--accent)]" />
              <h2 className="font-semibold text-sm">团队频道实时沟通</h2>
            </div>
            <span className="xiya-badge inline-flex items-center gap-1.5 border border-[var(--border)] bg-[var(--bg-subtle)] text-[11px] text-[var(--muted)] tabular-nums">
              <span className="xiya-status-dot-live" />
              {activeChannel === '*' ? '全员大厅 (*)' : `#${activeChannel}`} · 5s 同步
            </span>
          </div>

          <div className="flex-1 overflow-y-auto py-3 space-y-3 min-h-0 pr-1">
            {messages.length === 0 ? (
              <div className="h-full flex flex-col items-center justify-center text-center text-xs text-[var(--muted)] gap-1.5 px-4">
                <ClipboardCopy className="w-6 h-6 opacity-40" />
                <p className="font-medium text-[var(--text-secondary)]">当前频道暂无消息</p>
                <p>成员聊天、新派单发布、AI 认领与已发布回填通知会实时汇总在此处。</p>
              </div>
            ) : (
              messages.map((msg) => {
                if (msg.kind === 'post_notice') {
                  return (
                    <div
                      key={msg.id}
                      onClick={() => {
                        if (msg.postId) jumpToPost(msg.postId);
                      }}
                      className={`rounded-xl px-3 py-2.5 text-xs border space-y-1.5 transition ${
                        msg.postId ? 'cursor-pointer hover:brightness-105' : ''
                      }`}
                      style={{
                        background: 'var(--accent-soft)',
                        borderColor: 'var(--accent-border)'
                      }}
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className="inline-flex items-center gap-1.5 font-semibold text-[var(--accent)]">
                          <Sparkles className="w-3.5 h-3.5 shrink-0" />
                          派单动态 · @{msg.senderUsername}
                        </span>
                        <span className="text-[11px] text-[var(--muted)] tabular-nums">
                          {formatTimeShort(msg.createdAt)}
                        </span>
                      </div>
                      <p className="text-[var(--text)] break-words leading-relaxed">{msg.body}</p>
                      {msg.postId && (
                        <button
                          type="button"
                          onClick={(e) => {
                            e.stopPropagation();
                            jumpToPost(msg.postId!);
                          }}
                          className="inline-flex items-center gap-1 text-[11px] font-medium text-[var(--accent)] hover:underline cursor-pointer"
                        >
                          <span>定位并高亮对应作品卡片</span>
                          <ArrowRight className="w-3 h-3" />
                        </button>
                      )}
                    </div>
                  );
                }

                const isSelf = msg.senderId === teamStatus.userId;
                return (
                  <div
                    key={msg.id}
                    className={`flex flex-col ${isSelf ? 'items-end' : 'items-start'}`}
                  >
                    <div
                      className={`max-w-[88%] rounded-xl px-3 py-2 text-xs space-y-1 border ${
                        isSelf ? 'rounded-tr-sm' : 'rounded-tl-sm'
                      }`}
                      style={
                        isSelf
                          ? {
                              background: 'var(--accent-soft)',
                              borderColor: 'var(--accent-border)'
                            }
                          : {
                              background: 'var(--bg-elevated)',
                              borderColor: 'var(--border)'
                            }
                      }
                    >
                      <div className="flex items-center justify-between gap-3">
                        <span className="inline-flex items-center gap-1.5 font-semibold text-[var(--text)]">
                          <span>{msg.senderUsername}</span>
                          {isSelf && (
                            <span
                              className="px-1.5 py-0.5 rounded text-[10px] font-medium"
                              style={{ background: 'var(--accent)', color: 'var(--accent-fg)' }}
                            >
                              我
                            </span>
                          )}
                        </span>
                        <span className="text-[10px] text-[var(--muted)] tabular-nums">
                          {formatTimeShort(msg.createdAt)}
                        </span>
                      </div>
                      <p className="whitespace-pre-wrap break-words text-[var(--text)] leading-relaxed">
                        {msg.body}
                      </p>
                    </div>
                  </div>
                );
              })
            )}
            <div ref={chatEndRef} />
          </div>

          {/* Crisp Composer Bar */}
          <div className="pt-2.5 border-t border-[var(--border)] shrink-0">
            {isViewer ? (
              <p className="text-xs text-[var(--muted)] text-center py-1.5">
                只读（Viewer）成员不可在频道发言
              </p>
            ) : (
              <div
                className="flex items-end gap-2 rounded-xl p-1.5 border"
                style={{ background: 'var(--bg-subtle)', borderColor: 'var(--border)' }}
              >
                <textarea
                  rows={2}
                  maxLength={4000}
                  value={chatInput}
                  onChange={(e) => setChatInput(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                      e.preventDefault();
                      void handleSendChat();
                    }
                  }}
                  placeholder={`在 ${activeChannel === '*' ? '全员大厅' : `#${activeChannel}`} 发送消息（Enter 发送，Shift+Enter 换行）`}
                  className="xiya-textarea flex-1 px-2.5 py-1.5 text-xs resize-none border-0 bg-transparent focus:ring-0"
                />
                <button
                  type="button"
                  disabled={sendingMessage || !chatInput.trim()}
                  onClick={() => void handleSendChat()}
                  className="xiya-btn-primary inline-flex items-center gap-1.5 px-3 py-2 text-xs font-medium shrink-0"
                >
                  <Send className="w-3.5 h-3.5" />
                  发送
                </button>
              </div>
            )}
          </div>
        </section>
      </div>
    </div>
  );
}
