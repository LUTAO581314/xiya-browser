import { useCallback, useEffect, useRef, useState, type PointerEvent } from 'react';
import {
  AndroidKeyCode,
  VmosEdgeClient,
  VmosEdgeClientEvents,
  type VmosEdgeClientConfig,
  type VmosEdgeVideoDecoderStats
} from '@vmosedge/web-sdk';
import {
  ArrowLeft,
  Circle,
  Copy,
  Download,
  Loader2,
  Power,
  Radio,
  RefreshCw,
  RotateCw,
  Send,
  Smartphone,
  Sparkles,
  Square,
  Volume1,
  Volume2,
  Wifi,
  X
} from 'lucide-react';
import { api } from '../../api';
import {
  parseK30Error,
  type K30InstanceAction,
  type K30InstanceView,
  type K30ProxyStatusView,
  type K30StreamSessionInfo
} from './edgeUtils';

export interface EdgeScreenPlayerProps {
  hostId: string;
  instance: K30InstanceView;
  /** 是否作为群控主控机 */
  isMaster?: boolean;
  /** 群控从机列表（仅当 isMaster=true 时生效，从机只建立 touch 通道，不占视频解码） */
  groupSlaves?: K30InstanceView[];
  /** 是否紧凑模式（多窗并排时） */
  compact?: boolean;
  onClose: () => void;
  onAction: (action: K30InstanceAction, dbId: string) => Promise<void>;
  onOpenProxy: (instance: K30InstanceView) => void;
  onNotify: (msg: string, tone?: 'info' | 'success' | 'error') => void;
  onGroupJoinedChange?: (slaveIds: string[]) => void;
  /** 真实出网拨测状态（来自 EdgeDevicesView 的 k30_proxy_probe_egress 结果）；缺省时中性展示 */
  proxyStatus?: K30ProxyStatusView | null;
}

type StreamMode = 'live' | 'fallback';
type ConnStatus = 'connecting' | 'connected' | 'reconnecting' | 'error' | 'fallback';
type StreamFailureStage = 'open_stream_session' | 'ws_disconnected' | 'webcodecs_decode';

export function EdgeScreenPlayer({
  hostId,
  instance,
  isMaster = false,
  groupSlaves = [],
  compact = false,
  onClose,
  onAction,
  onOpenProxy,
  onNotify,
  onGroupJoinedChange,
  proxyStatus = null
}: EdgeScreenPlayerProps) {
  const dbId = instance.dbId;
  const [mode, setMode] = useState<StreamMode>(() =>
    VmosEdgeClient.isWebCodecsSupported() ? 'live' : 'fallback'
  );
  const [connStatus, setConnStatus] = useState<ConnStatus>('connecting');
  const [errorText, setErrorText] = useState<string>('');
  const [failureStage, setFailureStage] = useState<StreamFailureStage | null>(null);
  const [stats, setStats] = useState<VmosEdgeVideoDecoderStats | null>(null);
  const [rotation, setRotation] = useState<0 | 1>(0);
  const [textInput, setTextInput] = useState('');
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [adbCmd, setAdbCmd] = useState<string>('');
  const [copiedAdb, setCopiedAdb] = useState(false);
  const [syncedSlaves, setSyncedSlaves] = useState<string[]>([]);
  const [relayMeta, setRelayMeta] = useState<{
    relayMode: boolean;
    readOnly: boolean;
    readOnlyReason: string | null;
    lockHolder: string | null;
    sessionId: string | null;
  } | null>(null);
  const [relayRttMs, setRelayRttMs] = useState<number | null>(null);
  const relayRttMsRef = useRef<number | null>(null);
  // 仅在取整后的 RTT 真正变化时写入状态，避免 1Hz 轮询在数值不变时触发无意义重渲染
  const updateRelayRttMs = useCallback((next: number | null) => {
    if (relayRttMsRef.current === next) return;
    relayRttMsRef.current = next;
    setRelayRttMs(next);
  }, []);

  // 降级截图模式状态
  const [fallbackImg, setFallbackImg] = useState<string>('');
  const [fallbackLoading, setFallbackLoading] = useState(false);
  const [fallbackDeviceSize, setFallbackDeviceSize] = useState<{ w: number; h: number }>({
    w: 720,
    h: 1280
  });
  const fallbackImgRef = useRef<HTMLImageElement>(null);
  const dragStartRef = useRef<{ x: number; y: number; clientX: number; clientY: number } | null>(
    null
  );

  const stageRef = useRef<HTMLDivElement>(null);
  const clientRef = useRef<VmosEdgeClient | null>(null);
  const masterSessionRef = useRef<K30StreamSessionInfo | null>(null);
  const slaveSessionsRef = useRef<Map<string, { session: K30StreamSessionInfo; cfg: VmosEdgeClientConfig }>>(
    new Map()
  );
  const onNotifyRef = useRef(onNotify);
  const onGroupJoinedRef = useRef(onGroupJoinedChange);
  onNotifyRef.current = onNotify;
  onGroupJoinedRef.current = onGroupJoinedChange;

  const [reconnectNonce, setReconnectNonce] = useState(0);

  // 拉取 ADB 信息
  useEffect(() => {
    let active = true;
    if (hostId && hostId.startsWith('relay::')) {
      setAdbCmd('');
      return () => {
        active = false;
      };
    }
    api
      .k30AdbInfo(hostId, dbId)
      .then((res) => {
        if (!active) return;
        const inner = (res?.data as Record<string, unknown> | undefined) ?? res;
        const cmd =
          (typeof inner?.command === 'string' && inner.command) ||
          (typeof inner?.adb_command === 'string' && inner.adb_command) ||
          (typeof inner?.serial === 'string' && `adb connect ${inner.serial}`) ||
          '';
        setAdbCmd(cmd);
      })
      .catch(() => {
        // ADB 信息为辅助展示，失败不阻断投屏
      });
    return () => {
      active = false;
    };
  }, [hostId, dbId]);

  // 清理所有从机桥接会话
  const closeAllSlaveSessions = useCallback(async () => {
    const entries = Array.from(slaveSessionsRef.current.values());
    slaveSessionsRef.current.clear();
    if (clientRef.current && entries.length > 0) {
      try {
        clientRef.current.leaveGroupControl(entries.map((e) => e.cfg));
      } catch {
        // 忽略客户端已停止时的退出异常
      }
    }
    await Promise.all(
      entries.map((e) => api.k30CloseStreamSession(e.session.sessionId).catch(() => false))
    );
    setSyncedSlaves([]);
    onGroupJoinedRef.current?.([]);
  }, []);

  // 实时流模式：通过 Rust 本地 WS 桥接启动 @vmosedge/web-sdk
  useEffect(() => {
    if (mode !== 'live') {
      setConnStatus('fallback');
      return;
    }

    let cancelled = false;
    setConnStatus('connecting');
    setErrorText('');
    setFailureStage(null);
    setStats(null);
    setRelayMeta(null);

    const boot = async () => {
      try {
        let session: K30StreamSessionInfo;
        try {
          session = await api.k30OpenStreamSession(hostId, dbId, false);
        } catch (err) {
          if (cancelled) return;
          const parsed = parseK30Error(err);
          setFailureStage('open_stream_session');
          setErrorText(`阶段 open_stream_session 失败：${parsed.message}`);
          setConnStatus('error');
          return;
        }
        if (cancelled) {
          void api.k30CloseStreamSession(session.sessionId);
          return;
        }
        if (!session.videoPort || !session.touchPort) {
          void api.k30CloseStreamSession(session.sessionId);
          setFailureStage('open_stream_session');
          setErrorText(
            '阶段 open_stream_session 失败：未获取到有效投屏端口（请确认云手机处于运行中状态）'
          );
          setConnStatus('error');
          return;
        }
        setRelayMeta({
          relayMode: Boolean(session.relayMode),
          readOnly: Boolean(session.readOnly),
          readOnlyReason: session.readOnlyReason ?? null,
          lockHolder: session.lockHolder ?? null,
          sessionId: session.sessionId
        });
        masterSessionRef.current = session;

        const container = stageRef.current;
        if (!container) return;
        container.innerHTML = '';

        const client = new VmosEdgeClient({
          container,
          mediaType: 1,
          isGroupControl: isMaster,
          retryCount: 6,
          retryInterval: 2500,
          videoCodecPreference: 'prefer-hardware',
          renderPreference: 'low-power',
          scrollSpeedRatio: 200,
          enableRightClickBack: true,
          enableMiddleClickHome: true,
          onInternalError: (error, info) => {
            if (cancelled) return;
            const detail =
              info?.errorMessage || (error instanceof Error ? error.message : String(error));
            if (info?.source === 'video_recovery' || info?.source === 'audio_recovery') {
              setFailureStage('webcodecs_decode');
              setErrorText(`阶段 WebCodecs 解码失败：${detail || info.source}`);
              setConnStatus('error');
              return;
            }
            if (
              info?.source === 'channel_close' ||
              info?.source === 'channel_error' ||
              info?.source === 'connect_failed'
            ) {
              setFailureStage('ws_disconnected');
              setErrorText(`阶段 WebSocket 断连：${detail || info.source}`);
              setConnStatus('error');
            }
          },
          config: {
            ip: session.ip,
            deviceId: session.deviceId,
            ports: {
              video: session.videoPort,
              touch: session.touchPort
            }
          }
        });

        client.on(VmosEdgeClientEvents.STARTED, () => {
          if (cancelled) return;
          setConnStatus('connected');
          setErrorText('');
        });

        client.on(VmosEdgeClientEvents.CHANNEL_CONNECTED, (ev) => {
          if (cancelled) return;
          if (
            ev.allChannelsStatus?.video === 'connected' &&
            ev.allChannelsStatus?.touch === 'connected'
          ) {
            setConnStatus('connected');
            setErrorText('');
          }
        });

        client.on(VmosEdgeClientEvents.VIDEO_DECODER_STATS, (s) => {
          if (!cancelled) setStats(s);
        });

        client.on(VmosEdgeClientEvents.CLIPBOARD_CHANGED, (text) => {
          if (!cancelled && text) {
            void navigator.clipboard?.writeText(text).catch(() => {});
          }
        });

        client.on(VmosEdgeClientEvents.RECONNECTING, () => {
          if (!cancelled) setConnStatus('reconnecting');
        });

        client.on(VmosEdgeClientEvents.ERROR, (err) => {
          if (cancelled) return;
          const code = String(err?.code ?? '');
          const msg = err?.message || code || '实时投屏通道异常';
          if (err?.type === 'decoder' || err?.type === 'renderer' || /DECODER|RENDERER|VIDEO_STREAM|VIDEO_PIPELINE/i.test(code)) {
            setFailureStage('webcodecs_decode');
            setErrorText(`阶段 WebCodecs 解码失败：${code ? `[${code}] ` : ''}${msg}`);
          } else if (/CONNECTION|CHANNEL/i.test(code) || err?.type === 'connection') {
            setFailureStage('ws_disconnected');
            setErrorText(`阶段 WebSocket 断连：${code ? `[${code}] ` : ''}${msg}`);
          } else {
            setFailureStage('ws_disconnected');
            setErrorText(`阶段 WebSocket 断连：${code ? `[${code}] ` : ''}${msg}`);
          }
          setConnStatus('error');
        });

        client.on(VmosEdgeClientEvents.GROUP_CONTROL_JOINED, (cfg) => {
          if (cancelled) return;
          setSyncedSlaves((prev) => {
            const next = prev.includes(cfg.deviceId) ? prev : [...prev, cfg.deviceId];
            onGroupJoinedRef.current?.(next);
            return next;
          });
        });

        client.on(VmosEdgeClientEvents.GROUP_CONTROL_LEAVE, (cfg) => {
          if (cancelled) return;
          setSyncedSlaves((prev) => {
            const next = prev.filter((id) => id !== cfg.deviceId);
            onGroupJoinedRef.current?.(next);
            return next;
          });
        });

        clientRef.current = client;
        try {
          await client.start();
        } catch (err) {
          if (cancelled) return;
          const parsed = parseK30Error(err);
          setFailureStage('ws_disconnected');
          setErrorText(`阶段 WebSocket 断连：${parsed.message}`);
          setConnStatus('error');
        }
      } catch (err) {
        if (cancelled) return;
        const parsed = parseK30Error(err);
        setFailureStage('ws_disconnected');
        setErrorText(`阶段 WebSocket 断连：${parsed.message}`);
        setConnStatus('error');
      }
    };

    void boot();

    return () => {
      cancelled = true;
      void closeAllSlaveSessions();
      if (clientRef.current) {
        try {
          clientRef.current.stop();
        } catch {
          // 忽略卸载时清理异常
        }
        clientRef.current = null;
      }
      if (masterSessionRef.current) {
        const sid = masterSessionRef.current.sessionId;
        masterSessionRef.current = null;
        void api.k30CloseStreamSession(sid).catch(() => false);
      }
    };
  }, [hostId, dbId, mode, reconnectNonce, closeAllSlaveSessions]);

  useEffect(() => {
    if (
      mode !== 'live' ||
      connStatus !== 'connected' ||
      !relayMeta?.relayMode ||
      !relayMeta.sessionId
    ) {
      updateRelayRttMs(null);
      return;
    }
    let cancelled = false;
    const sessionId = relayMeta.sessionId;
    const poll = async () => {
      try {
        const value = await api.k30StreamRelayRtt(sessionId);
        if (!cancelled) {
          updateRelayRttMs(
            typeof value === 'number' && Number.isFinite(value) ? Math.round(value) : null
          );
        }
      } catch {
        if (!cancelled) updateRelayRttMs(null);
      }
    };
    void poll();
    const timer = window.setInterval(() => void poll(), 1000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [mode, connStatus, relayMeta?.relayMode, relayMeta?.sessionId, updateRelayRttMs]);

  // 群控主从同步：仅在已连接的 live 模式下动态维护从机 touch 桥接
  const slaveIdsKey = groupSlaves
    .filter((s) => s.dbId !== dbId && s.status === 'running')
    .map((s) => s.dbId)
    .sort()
    .join(',');

  useEffect(() => {
    const client = clientRef.current;
    if (mode !== 'live' || connStatus !== 'connected' || !client) {
      return;
    }

    if (relayMeta?.readOnly) {
      try {
        client.setGroupControlMode(false);
      } catch {
        // ignore
      }
      void closeAllSlaveSessions();
      return;
    }

    if (!isMaster) {
      try {
        client.setGroupControlMode(false);
      } catch {
        // ignore
      }
      void closeAllSlaveSessions();
      return;
    }

    let cancelled = false;
    try {
      client.setGroupControlMode(true);
    } catch {
      // ignore
    }

    const desiredIds = slaveIdsKey ? slaveIdsKey.split(',') : [];
    const desiredSet = new Set(desiredIds);

    const syncSlaves = async () => {
      // 1. 移除不再勾选的从机
      const toRemove: Array<{ id: string; session: K30StreamSessionInfo; cfg: VmosEdgeClientConfig }> =
        [];
      for (const [id, entry] of slaveSessionsRef.current.entries()) {
        if (!desiredSet.has(id)) {
          toRemove.push({ id, ...entry });
        }
      }
      if (toRemove.length > 0) {
        try {
          client.leaveGroupControl(toRemove.map((r) => r.cfg));
        } catch {
          // ignore
        }
        for (const r of toRemove) {
          slaveSessionsRef.current.delete(r.id);
          void api.k30CloseStreamSession(r.session.sessionId).catch(() => false);
        }
      }

      // 2. 为新加入的从机建立 touch-only 本地桥接并加入群控
      const newlyJoined: VmosEdgeClientConfig[] = [];
      for (const slaveId of desiredIds) {
        if (cancelled) return;
        if (slaveSessionsRef.current.has(slaveId)) continue;
        try {
          const sess = await api.k30OpenStreamSession(hostId, slaveId, true);
          if (cancelled || !sess.touchPort) {
            void api.k30CloseStreamSession(sess.sessionId).catch(() => false);
            continue;
          }
          const cfg: VmosEdgeClientConfig = {
            ip: sess.ip,
            deviceId: sess.deviceId,
            ports: { touch: sess.touchPort }
          };
          slaveSessionsRef.current.set(slaveId, { session: sess, cfg });
          newlyJoined.push(cfg);
        } catch {
          // 单台从机建链失败不影响主控与其他从机
        }
      }

      if (!cancelled && newlyJoined.length > 0) {
        try {
          client.joinGroupControl(newlyJoined);
        } catch {
          // ignore
        }
      }

      if (!cancelled) {
        const activeIds = Array.from(slaveSessionsRef.current.keys());
        setSyncedSlaves(activeIds);
        onGroupJoinedRef.current?.(activeIds);
      }
    };

    void syncSlaves();

    return () => {
      cancelled = true;
    };
  }, [hostId, dbId, mode, connStatus, isMaster, slaveIdsKey, closeAllSlaveSessions, relayMeta?.readOnly]);

  // 降级截图模式轮询
  const fetchFallbackShot = useCallback(async () => {
    setFallbackLoading(true);
    try {
      const res = await api.k30Screenshot(hostId, dbId);
      const url = typeof res?.dataUrl === 'string' ? res.dataUrl : '';
      if (url) setFallbackImg(url);
    } catch {
      // ignore
    } finally {
      setFallbackLoading(false);
    }
  }, [hostId, dbId]);

  useEffect(() => {
    if (mode !== 'fallback') return;
    void fetchFallbackShot();
    api
      .k30ControlForward(hostId, dbId, 'GET', 'display/info')
      .then((res) => {
        const inner = (res?.data as Record<string, unknown> | undefined) ?? res;
        const w = Number(inner?.width);
        const h = Number(inner?.height);
        if (Number.isFinite(w) && w > 0 && Number.isFinite(h) && h > 0) {
          setFallbackDeviceSize({ w, h });
        }
      })
      .catch(() => {});
    const timer = window.setInterval(() => {
      void fetchFallbackShot();
    }, 2000);
    return () => window.clearInterval(timer);
  }, [mode, hostId, dbId, fetchFallbackShot]);

  // Team relay sessions use the guarded /input endpoint for fallback
  // screenshot controls; direct hosts keep the existing loopback shell path.
  const sendFallbackInput = async (
    payload: Record<string, unknown>,
    shellCmd: string
  ) => {
    if (hostId && hostId.startsWith('relay::')) {
      await api.k30RelayInput(hostId, dbId, payload);
    } else {
      await api.k30ExecShell(hostId, dbId, shellCmd);
    }
  };

  // 通用按键动作（优先走实时流 SDK，降级走受控 input；直连宿主保留原 shell 路径）
  const sendNavKey = async (kind: 'back' | 'home' | 'menu' | 'volUp' | 'volDown' | 'power') => {
    if (mode === 'live' && clientRef.current && connStatus === 'connected') {
      const c = clientRef.current;
      if (kind === 'back') c.back();
      else if (kind === 'home') c.home();
      else if (kind === 'menu') c.menu();
      else if (kind === 'volUp') c.volumeUp();
      else if (kind === 'volDown') c.volumeDown();
      else if (kind === 'power') c.clickKey(AndroidKeyCode.Power);
      return;
    }
    const keyMap: Record<typeof kind, number> = {
      back: 4,
      home: 3,
      menu: 187,
      volUp: 24,
      volDown: 25,
      power: 26
    };
    try {
      await sendFallbackInput(
        { kind: 'keyevent', keyCode: keyMap[kind] },
        `input keyevent ${keyMap[kind]}`
      );
      window.setTimeout(() => void fetchFallbackShot(), 350);
    } catch (err) {
      onNotify(parseK30Error(err).message, 'error');
    }
  };

  const handleSendText = async () => {
    const text = textInput.trim();
    if (!text) return;
    if (mode === 'live' && clientRef.current && connStatus === 'connected') {
      clientRef.current.sendText(text);
      setTextInput('');
      return;
    }
    const escaped = text.replace(/'/g, "'\\''").replace(/ /g, '%s');
    try {
      await sendFallbackInput({ kind: 'text', text }, `input text '${escaped}'`);
      setTextInput('');
      window.setTimeout(() => void fetchFallbackShot(), 350);
    } catch (err) {
      onNotify(parseK30Error(err).message, 'error');
    }
  };

  const handleToggleRotate = () => {
    const next: 0 | 1 = rotation === 0 ? 1 : 0;
    setRotation(next);
    if (clientRef.current) {
      try {
        clientRef.current.setRotation(next);
      } catch {
        // ignore
      }
    }
  };

  const handleDownloadShot = async () => {
    try {
      const res = await api.k30Screenshot(hostId, dbId);
      const url = typeof res?.dataUrl === 'string' ? res.dataUrl : fallbackImg;
      if (!url) {
        onNotify('暂未获取到截图数据', 'error');
        return;
      }
      const a = document.createElement('a');
      a.href = url;
      a.download = `${instance.userName || dbId}-${Date.now()}.jpg`;
      a.click();
      onNotify('截图已保存', 'success');
    } catch (err) {
      onNotify(parseK30Error(err).message, 'error');
    }
  };

  const handleCopyAdb = async () => {
    if (hostId && hostId.startsWith('relay::')) {
      onNotify('团队中继模式不支持 ADB 连接，请由宿主机本机或局域网内使用', 'error');
      return;
    }
    const text = adbCmd || (instance.adbPort ? `adb connect ${instance.hostIp || ''}:${instance.adbPort}` : '');
    if (!text) {
      onNotify('暂未获取到 ADB 连接命令', 'error');
      return;
    }
    try {
      await navigator.clipboard.writeText(text);
      setCopiedAdb(true);
      onNotify('已复制 ADB 命令', 'success');
      window.setTimeout(() => setCopiedAdb(false), 1800);
    } catch {
      onNotify('复制失败，请手动复制', 'error');
    }
  };

  const handleQuickAction = async (action: K30InstanceAction) => {
    setBusyAction(action);
    try {
      await onAction(action, dbId);
    } finally {
      setBusyAction(null);
    }
  };

  // 降级模式点击/滑动
  const handleFallbackPointerDown = (e: PointerEvent<HTMLImageElement>) => {
    const el = fallbackImgRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const x = Math.round(((e.clientX - rect.left) / rect.width) * fallbackDeviceSize.w);
    const y = Math.round(((e.clientY - rect.top) / rect.height) * fallbackDeviceSize.h);
    dragStartRef.current = { x, y, clientX: e.clientX, clientY: e.clientY };
  };

  const handleFallbackPointerUp = async (e: PointerEvent<HTMLImageElement>) => {
    const start = dragStartRef.current;
    dragStartRef.current = null;
    const el = fallbackImgRef.current;
    if (!start || !el) return;
    const rect = el.getBoundingClientRect();
    const endX = Math.round(((e.clientX - rect.left) / rect.width) * fallbackDeviceSize.w);
    const endY = Math.round(((e.clientY - rect.top) / rect.height) * fallbackDeviceSize.h);
    const dist = Math.hypot(e.clientX - start.clientX, e.clientY - start.clientY);
    const cmd =
      dist > 14
        ? `input swipe ${start.x} ${start.y} ${endX} ${endY} 280`
        : `input tap ${endX} ${endY}`;
    const payload =
      dist > 14
        ? { kind: 'swipe', x: start.x, y: start.y, x2: endX, y2: endY, durationMs: 280 }
        : { kind: 'tap', x: endX, y: endY };
    try {
      await sendFallbackInput(payload, cmd);
      window.setTimeout(() => void fetchFallbackShot(), 350);
    } catch (err) {
      onNotify(parseK30Error(err).message, 'error');
    }
  };

  const statusBadge = (() => {
    if (mode === 'fallback') {
      return { text: '截图兜底', color: 'var(--warning)' };
    }
    if (connStatus === 'connected') {
      const fpsText = stats?.renderFps || stats?.fps ? `${Math.round(stats.renderFps || stats.fps)}fps` : '实时流';
      return { text: fpsText, color: 'var(--success)' };
    }
    if (connStatus === 'reconnecting') {
      return { text: '重连中…', color: 'var(--warning)' };
    }
    if (connStatus === 'error') {
      return { text: '连接异常', color: 'var(--danger)' };
    }
    return { text: '建链中…', color: 'var(--muted)' };
  })();
  const readOnly = Boolean(relayMeta?.readOnly);

  return (
    <div
      style={{
        display: 'flex',
        flexDirection: 'column',
        background: 'var(--panel)',
        border: isMaster ? '1px solid var(--accent)' : '1px solid var(--border)',
        borderRadius: 14,
        overflow: 'hidden',
        minWidth: compact ? 290 : 340,
        height: '100%',
        boxShadow: isMaster ? '0 0 0 1px rgba(99,102,241,0.35)' : undefined
      }}
    >
      {/* 顶部设备栏 */}
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: 8,
          padding: '8px 10px',
          borderBottom: '1px solid var(--border)',
          background: 'var(--panel-2)'
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0 }}>
          <Smartphone size={14} style={{ color: 'var(--accent)', flexShrink: 0 }} />
          <div style={{ minWidth: 0 }}>
            <div
              style={{
                fontSize: 13,
                fontWeight: 600,
                display: 'flex',
                alignItems: 'center',
                gap: 6,
                whiteSpace: 'nowrap',
                overflow: 'hidden',
                textOverflow: 'ellipsis'
              }}
            >
              <span>{instance.userName || dbId}</span>
              {isMaster && (
                <span
                  style={{
                    fontSize: 10,
                    padding: '1px 6px',
                    borderRadius: 999,
                    background: 'rgba(99,102,241,0.18)',
                    color: 'var(--accent)',
                    display: 'inline-flex',
                    alignItems: 'center',
                    gap: 3
                  }}
                >
                  <Radio size={10} /> 主控 · 同步 {syncedSlaves.length} 台
                </span>
              )}
              {relayMeta?.relayMode && (
                <span
                  style={{
                    fontSize: 10,
                    padding: '1px 6px',
                    borderRadius: 999,
                    background: 'rgba(34,197,94,0.16)',
                    color: 'var(--success)',
                    display: 'inline-flex',
                    alignItems: 'center',
                    gap: 3,
                    flexShrink: 0
                  }}
                >
                  中继投屏
                </span>
              )}
              {relayMeta?.relayMode && !readOnly && (
                <span
                  style={{
                    fontSize: 10,
                    padding: '1px 6px',
                    borderRadius: 999,
                    background: 'rgba(99,102,241,0.18)',
                    color: 'var(--accent)',
                    flexShrink: 0
                  }}
                >
                  你正在操控
                </span>
              )}
              {relayMeta?.relayMode && readOnly && (
                <span
                  style={{
                    fontSize: 10,
                    padding: '1px 6px',
                    borderRadius: 999,
                    background: 'rgba(245,158,11,0.18)',
                    color: 'var(--warning)',
                    flexShrink: 0
                  }}
                  title={
                    relayMeta.readOnlyReason === 'viewer'
                      ? '当前角色仅可观看画面'
                      : `该云机正被 @${relayMeta.lockHolder || '其他成员'} 使用`
                  }
                >
                  {relayMeta.readOnlyReason === 'viewer'
                    ? '只读观看 · 当前角色仅可观看画面'
                    : `只读观看 · 正被 @${relayMeta.lockHolder || '其他成员'} 使用`}
                </span>
              )}
            </div>
            <div style={{ fontSize: 10.5, color: 'var(--muted)', display: 'flex', gap: 6 }}>
              <span style={{ color: statusBadge.color, fontWeight: 600 }}>● {statusBadge.text}</span>
              {stats?.decoderType && <span>{stats.decoderType}</span>}
              {relayMeta?.relayMode && mode === 'live' && (
                <span
                  title="成员端本地桥接 ↔ Team Server 的 WebSocket 往返时延（RTT），不含宿主机/K30 与浏览器解码渲染"
                >
                  中继延迟 {relayRttMs !== null ? `${relayRttMs} ms` : '— ms'}
                </span>
              )}
              {instance.proxyLabel && (
                <span
                  title={`${instance.proxyLabel}${
                    proxyStatus ? ` · ${proxyStatus.label}` : ' · 未拨测（仅表示配置已下发）'
                  }`}
                  style={{
                    color:
                      proxyStatus?.tone === 'success'
                        ? 'var(--success)'
                        : proxyStatus?.tone === 'danger'
                          ? 'var(--danger)'
                          : proxyStatus?.tone === 'warning'
                            ? 'var(--warning)'
                            : 'var(--muted)',
                    maxWidth: 110,
                    overflow: 'hidden',
                    textOverflow: 'ellipsis',
                    whiteSpace: 'nowrap'
                  }}
                >
                  {instance.proxyLabel}
                </span>
              )}
            </div>
          </div>
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: 4, flexShrink: 0 }}>
          <button
            type="button"
            className="btn-ghost"
            title={mode === 'live' ? '切换为截图兜底模式' : '切回 WebCodecs 实时投屏'}
            style={{ fontSize: 11, padding: '3px 7px' }}
            onClick={() => setMode((m) => (m === 'live' ? 'fallback' : 'live'))}
          >
            {mode === 'live' ? '截图模式' : '实时投屏'}
          </button>
          <button
            type="button"
            className="btn-ghost"
            title="重连画面"
            style={{ padding: 5 }}
            onClick={() =>
              mode === 'live' ? setReconnectNonce((n) => n + 1) : void fetchFallbackShot()
            }
          >
            <RefreshCw size={13} />
          </button>
          <button
            type="button"
            className="btn-ghost"
            title="关闭此窗口"
            style={{ padding: 5 }}
            onClick={onClose}
          >
            <X size={14} />
          </button>
        </div>
      </div>

      {/* 主画面区 */}
      <div
        style={{
          flex: 1,
          position: 'relative',
          background: '#090b10',
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'center',
          overflow: 'hidden',
          minHeight: 360
        }}
      >
        {mode === 'live' ? (
          <>
            <div
              ref={stageRef}
              style={{
                width: '100%',
                height: '100%',
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'center',
                cursor: readOnly ? 'default' : 'pointer',
                pointerEvents: readOnly ? 'none' : 'auto'
              }}
            />
            {connStatus === 'connecting' && (
              <div
                style={{
                  position: 'absolute',
                  inset: 0,
                  display: 'flex',
                  flexDirection: 'column',
                  alignItems: 'center',
                  justifyContent: 'center',
                  gap: 8,
                  background: 'rgba(9,11,16,0.75)',
                  color: '#e5e7eb',
                  fontSize: 12
                }}
              >
                <Loader2 size={22} className="spin" />
                <span>正在建立本地 H.264 实时投屏通道…</span>
              </div>
            )}
            {connStatus === 'error' && (
              <div
                style={{
                  position: 'absolute',
                  inset: 16,
                  display: 'flex',
                  flexDirection: 'column',
                  alignItems: 'center',
                  justifyContent: 'center',
                  gap: 10,
                  background: 'rgba(15,18,26,0.92)',
                  border: '1px solid var(--border)',
                  borderRadius: 12,
                  padding: 16,
                  textAlign: 'center',
                  color: '#e5e7eb',
                  fontSize: 12
                }}
              >
                <div style={{ color: 'var(--danger)', fontWeight: 600 }}>实时投屏连接失败</div>
                <div style={{ color: 'var(--muted)', maxWidth: 260 }}>
                  {errorText}
                  {failureStage && (
                    <div style={{ marginTop: 4, fontSize: 10.5 }}>
                      失败阶段：{failureStage === 'open_stream_session' ? 'open_stream_session 建链' : failureStage === 'ws_disconnected' ? 'WebSocket 断连' : 'WebCodecs 解码'}
                    </div>
                  )}
                </div>
                {relayMeta?.relayMode && (
                  <div style={{ color: 'var(--warning)', maxWidth: 280, fontSize: 11 }}>
                    中继链路可能带宽不足或触发了慢消费者保护；可一键切换低带宽截图模式继续操作。
                  </div>
                )}
                <div style={{ display: 'flex', gap: 8 }}>
                  <button
                    type="button"
                    className="btn-primary"
                    style={{ fontSize: 12, padding: '5px 12px' }}
                    onClick={() => setReconnectNonce((n) => n + 1)}
                  >
                    重试实时流
                  </button>
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ fontSize: 12, padding: '5px 12px' }}
                    onClick={() => setMode('fallback')}
                  >
                    一键切换低带宽截图模式
                  </button>
                </div>
              </div>
            )}
          </>
        ) : (
          <div
            style={{
              width: '100%',
              height: '100%',
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'center',
              position: 'relative'
            }}
          >
            {fallbackImg ? (
              <img
                ref={fallbackImgRef}
                src={fallbackImg}
                alt={instance.userName || dbId}
                draggable={false}
                onPointerDown={handleFallbackPointerDown}
                onPointerUp={(e) => void handleFallbackPointerUp(e)}
                style={{
                  maxWidth: '100%',
                  maxHeight: '100%',
                  objectFit: 'contain',
                  cursor: readOnly ? 'default' : 'crosshair',
                  pointerEvents: readOnly ? 'none' : 'auto',
                  userSelect: 'none'
                }}
              />
            ) : (
              <div style={{ color: 'var(--muted)', fontSize: 12 }}>
                {fallbackLoading ? '正在加载画面…' : '暂无截图'}
              </div>
            )}
          </div>
        )}
      </div>

      {/* 文本输入 + 实体按键栏 */}
      <div
        style={{
          padding: '8px 10px',
          borderTop: '1px solid var(--border)',
          background: 'var(--panel-2)',
          display: 'flex',
          flexDirection: 'column',
          gap: 7
        }}
      >
        <div
          style={{
            display: 'flex',
            gap: 6,
            pointerEvents: readOnly ? 'none' : 'auto',
            opacity: readOnly ? 0.5 : 1
          }}
        >
          <input
            type="text"
            value={textInput}
            placeholder="输入文字发送到手机（实时流支持直接键盘打字）"
            onChange={(e) => setTextInput(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                e.preventDefault();
                void handleSendText();
              }
            }}
            style={{
              flex: 1,
              fontSize: 12,
              padding: '5px 9px',
              borderRadius: 7,
              border: '1px solid var(--border)',
              background: 'var(--bg)',
              color: 'var(--text)'
            }}
          />
          <button
            type="button"
            className="btn-primary"
            style={{ padding: '5px 10px', fontSize: 12, display: 'inline-flex', alignItems: 'center', gap: 4 }}
            onClick={() => void handleSendText()}
          >
            <Send size={12} /> 发送
          </button>
        </div>

        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 4 }}>
          <div
            style={{
              display: 'flex',
              alignItems: 'center',
              gap: 3,
              pointerEvents: readOnly ? 'none' : 'auto',
              opacity: readOnly ? 0.5 : 1
            }}
          >
            <button type="button" className="btn-ghost" title="返回" style={{ padding: 5 }} onClick={() => void sendNavKey('back')}>
              <ArrowLeft size={13} />
            </button>
            <button type="button" className="btn-ghost" title="主页" style={{ padding: 5 }} onClick={() => void sendNavKey('home')}>
              <Circle size={12} />
            </button>
            <button type="button" className="btn-ghost" title="多任务" style={{ padding: 5 }} onClick={() => void sendNavKey('menu')}>
              <Square size={12} />
            </button>
            <button type="button" className="btn-ghost" title="音量-" style={{ padding: 5 }} onClick={() => void sendNavKey('volDown')}>
              <Volume1 size={13} />
            </button>
            <button type="button" className="btn-ghost" title="音量+" style={{ padding: 5 }} onClick={() => void sendNavKey('volUp')}>
              <Volume2 size={13} />
            </button>
            <button type="button" className="btn-ghost" title="电源" style={{ padding: 5 }} onClick={() => void sendNavKey('power')}>
              <Power size={13} />
            </button>
            <button type="button" className="btn-ghost" title="旋转画面" style={{ padding: 5 }} onClick={handleToggleRotate}>
              <RotateCw size={13} />
            </button>
          </div>

          <div style={{ display: 'flex', alignItems: 'center', gap: 3 }}>
            <button type="button" className="btn-ghost" title="保存截图" style={{ padding: 5 }} onClick={() => void handleDownloadShot()}>
              <Download size={13} />
            </button>
            <button type="button" className="btn-ghost" title={copiedAdb ? '已复制 ADB' : '复制 ADB'} style={{ padding: 5 }} onClick={() => void handleCopyAdb()}>
              <Copy size={13} />
            </button>
            <button
              type="button"
              className="btn-ghost"
              title="配置代理"
              disabled={readOnly}
              style={{ padding: 5, opacity: readOnly ? 0.4 : 1 }}
              onClick={() => onOpenProxy(instance)}
            >
              <Wifi size={13} />
            </button>
            <button
              type="button"
              className="btn-ghost"
              title="一键新机"
              disabled={busyAction !== null || readOnly}
              style={{ padding: 5 }}
              onClick={() => void handleQuickAction('replace_devinfo')}
            >
              <Sparkles size={13} />
            </button>
            <button
              type="button"
              className="btn-ghost"
              title="重启云机"
              disabled={busyAction !== null}
              style={{ padding: 5 }}
              onClick={() => void handleQuickAction('reboot')}
            >
              <RefreshCw size={13} />
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
