import { LEASE_HEARTBEAT_INTERVAL_SEC, LEASE_TTL_SEC, METADATA_SYNC_INTERVAL_SEC } from '../syncContract';

export interface GuideStep {
  id: string;
  badge: string;
  navLabel: string;
  title: string;
  subtitle: string;
  image: string;
  imageAlt: string;
  points: string[];
  tip: string;
}

export const CONTACT_EMAIL = 'lutao581314@gmail.com';

export const SHORTCUTS: { keys: string; label: string }[] = [
  { keys: 'Ctrl+N', label: '新建环境' },
  { keys: 'Ctrl+K', label: '快速搜索' },
  { keys: 'Esc', label: '关闭弹窗' }
];

export const GUIDE_STEPS: GuideStep[] = [
  {
    id: 'profiles',
    badge: '01',
    navLabel: '01 · 环境与护栏',
    title: '环境隔离、指纹一致性体检与 AI 防风控护栏',
    subtitle: 'KPI 快捷筛选 + 右侧 7 标签粘性配置抽屉，兼顾高熵防关联与自动化安全配额',
    image: '/guide/guide-profiles.png',
    imageAlt: 'Xiya Browser 环境配置与 AI 防风控护栏界面截图',
    points: [
      '顶部 KPI 快捷筛选条（全部环境 / 运行中 / 待人工接管 / 团队共享）配合 Ctrl+N 新建环境、Ctrl+K 快速搜索，高频切号一目了然；点击行内右侧即展开 7 标签粘性 ProfileDrawer（概览、指纹、网络、启动、数据、安全、活动）。',
      '内置「按绑定代理自动生成指纹」与 Kernel 148 高熵跨平台一致性体检（check_profile_consistency），自动校验 OS / UA / WebGL / 语言 / 时区对齐；开启「后台失焦/可见性保活欺骗（Focus/Visibility Spoof）」防止挂机被平台降权。',
      '「安全」标签页提供实时配额消耗台账进度条（小时动作 / 今日动作 / 今日启动上限）、按环境时区生效的静默休息时段（Circadian Quiet Hours），以及遇风控自动触发 NEEDS_HUMAN_TAKEOVER 人工接管与一键重置冷却。'
    ],
    tip: '外贸实操建议：主力 B2B 与社媒账号务必保持「一环境一独立种子 + 独享代理」，并开启静默休息时段贴近目标市场作息。'
  },
  {
    id: 'proxies',
    badge: '02',
    navLabel: '02 · 代理、VPN与双跳',
    title: '海外代理、VPN 订阅导入与「高速中转 + 静态落地」双跳代理',
    subtitle: '一环境一代理、断流硬熔断，以及云手机专属的 transit 双跳透明代理',
    image: '/guide/guide-proxies.png',
    imageAlt: 'Xiya Browser 网络代理健康看板、VPN 订阅导入与国别测活界面截图',
    points: [
      '顶部 5 卡代理健康 KPI（代理节点 / 测活可用 / 平均延迟 / VPN 订阅节点 / 国家 / 已绑云机）与「全部 / 可用 / 失败 / 未测」筛选条实时呈现节点质量；批量粘贴导入自动解析 socks5:// / http:// 及多种账号密码格式，支持「按代理 IP 自动同步时区 / 语言 / 地理坐标」及期望国家防串线校验。',
      '支持粘贴 VPN / 机场订阅链接（仅允许 http:// 或 https://，拒绝 file:// 与回环地址）、明文 URI、Base64、Clash 单行/多行块级 YAML；节点加密保存在本机。PC Chromium 支持 HTTP / SOCKS5 代理桥与统一 Relay + Exit（VLESS + Reality 经受管 sing-box，零本机 VPN/TUN），其余订阅协议（hysteria2 / shadowsocks / vmess）仅用于云手机内置 mihomo。',
      '「网络代理」行内可把代理 / VPN 节点批量绑定到多台云手机并默认附带局域网直连白名单；在云手机场景可配置「高速中转 transit + 静态住宅落地 exit」双跳：VPN 订阅节点作为中转、静态 SOCKS5 作为出口，K30 自动注入 dialer-proxy，落地 IP 更干净、链路更稳。v0.5.2 起提供统一的 Relay + Exit 出口模型（Relay 节点可选 relay 直出或 chain 链式本地落地），浏览器与云手机共用同一套出口配置。',
      '内置 Proxy Kill-Switch（断流硬熔断）与「无有效代理禁止启动」门禁：内置 Rust 本地代理桥在运行前或运行中检测到出口失效时硬阻断流量，严防真实本地 IP 暴露给海外平台；云手机代理为 fail-close，失败时不回退宿主机直连。'
    ],
    tip: '外贸实操建议：高价值店铺与开发号建议填写「期望出口国家代码」，并优先采用「订阅中转 + 静态住宅 SOCKS5 落地」双跳；注意 anytls / trojan 在当前 K30 CBS 固件不兼容，界面会红标提示，请更换为 vless / hysteria2 / shadowsocks / vmess / socks5 / http。'
  },
  {
    id: 'cloud-phone',
    badge: '03',
    navLabel: '03 · 云手机与投屏群控',
    title: 'VMOS Edge K30 物理云手机、H.264 投屏群控与一机一双跳代理',
    subtitle: '真安卓物理机群、实时投屏与群控、双跳透明代理、真实出网拨测与宿主机运维',
    image: '/guide/guide-cloud-phone.png',
    imageAlt: 'Xiya Browser 云手机主视图：K30 宿主机指标、主存储、Swap 告警、双跳代理与批量测出网界面截图',
    points: [
      '在左侧栏「云手机」添加局域网内的 VMOS Edge K30（示例：http://198.51.100.10:18182），即可查看在线心跳、CPU / 内存 / 主存储（/userdata）/ 温度 / 实例数，创建、启停、重启、克隆、一键新机、重置与复制 ADB 命令。',
      'H.264 实时投屏工作台支持 1~4 路并排、原生多指触控与一键群控，经本地 Loopback WS 桥安全透传；无需把 K30 的 18182 / 18185 暴露到公网。',
      '团队共享云手机（v0.5.0 新增，强烈建议 Team Server v0.8.2，最低 v0.8.0）：在宿主机配置里勾选「通过 Team Server 反向中继共享给团队成员」并连接反向中继后，成员在自己桌面端的「云手机」页选择「团队中继共享（经 Team Server）」宿主即可零配置使用 H.264 实时投屏与触控；网关层强制 Bearer 鉴权与 RBAC，`viewer` 默认只读观看且触控/输入被拒 403，`operator` 通过 90s 独占锁防撞车，断开自动释放。1 路 H.264 建议带宽 ≥2 Mbps，`ws_bin_v2` 有序无损通道采用 256 帧 / 8 MiB 有界 FIFO，慢消费者队列满时以 WebSocket 1013 关闭并提示一键切换低带宽截图模式。',
      '一机一 IP 的 K30 内置 mihomo TPROXY 透明代理（每实例独立 FFI mihomo，fail-close、容器禁 IPv6），在「代理节点（点击快选）」中切换单跳或双跳代理：先用「VPN 订阅节点」作为 transit 高速中转，再用静态住宅 SOCKS5 作为落地出口；批量绑定时可一键应用到多台。',
      '通过 `k30_proxy_probe_egress` 做真实出网拨测，结果显示出口 IP、归属国家/地区/城市、延迟与失败原因；工具栏「批量测出网」按队列并发 5 自动轮询，区分「已下发(未拨测) / 正常 / 失败」，并把固件 `engineType=1 / appliedRev=0` 的 legacy 回读保留为黄色诊断提示（以真实拨测为准）。',
      '宿主机运维提示：CBS 的 `mmc_*` 字段在主存储卡片上展示，标注为「主存储 (/userdata)」，可能是系统 NVMe SSD 或板载 eMMC；未挂载额外扩展盘时显示 trial 提示，挂载后显示扩展数据盘状态。Swap 满时按内存水位分级提示：zram 场景优先停掉闲置云机，不建议盲目扩容 zram。'
    ],
    tip: '安全与实操：切勿将 K30 的 18182 / 18185 端口映射到公网；远程查看请走 Tailscale 私有网络或 Team Server 反向中继。切换代理节点请在界面中使用「代理节点 / 测出网」完成，不要手动点「停止代理」——停止代理会恢复宿主机直连（fail-open）；遇到旧版代理 409 冲突时请按弹窗确认后再清理切换。'
  },
  {
    id: 'hygiene',
    badge: '04',
    navLabel: '04 · 清洗与自检',
    title: '六项环境自检与无损清洗（完整保留登录态）',
    subtitle: '一键排查重复指纹种子、残留锁与磁盘冗余缓存，不丢 Cookie 与会话数据',
    image: '/guide/guide-hygiene.png',
    imageAlt: 'Xiya Browser 六项环境自检与无损清洗界面截图',
    points: [
      '从「环境配置」或「团队管理」打开「环境清洗与自检」，即刻展示 4 项汇总 KPI 与 6 张检测卡片：FingerprintChromium 148 内核门禁、本地加密状态、指纹种子冲突、代理/扩展失效引用、SingletonLock 残留锁与缓存体积。',
      '勾选清洗项执行无损清理时，系统自动跳过正在运行中的浏览器窗口，安全释放 Cache / Code Cache / GPUCache 与崩溃转储文件。',
      '严格保留 Cookies、Local Storage、IndexedDB 与 2FA 登录状态；若检出克隆或异常导致的重复指纹种子，可勾选「自动修复重复指纹种子」一键重分配。'
    ],
    tip: '外贸实操建议：每周定时或在批量克隆环境后运行一次六项体检，既能释放数 GB 空间，也能确保多号指纹种子零碰撞。'
  },
  {
    id: 'team',
    badge: '05',
    navLabel: '05 · 团队与审计',
    title: '本机一键 Team 服务、1H1G 部署与 29 类责任追踪审计',
    subtitle: '微信邀请码秒接入、全量有状态同步、独占锁防撞号与 29 类责任追踪审计',
    image: '/guide/guide-team.png',
    imageAlt: 'Xiya Browser 本机 Team 服务与团队管理界面截图',
    points: [
      '零门槛开服：在「团队管理 → 连接与同步」点击「在本机运行 Team 服务」即可拉起内置 Team Server（v0.8.2，默认 18900 端口），也支持通过 install-linux-1c1g.sh 在 1核1G Linux VPS 一键部署静态二进制服务端。',
      '管理员创建成员后自动生成微信 1-Click 邀请消息（xiya-team://v1/...），同事整段粘贴即可自动登录、写入零知识 Team Vault Key 并拉取授权分组资源；Team Server v0.8.2 中 `GET /api/v1/audit-logs` 仅限 owner/admin 查看。',
      `有状态同步涵盖 Cookies、历史记录（History）、书签、站点存储、绑定代理与扩展：v0.5.4 起团队快照采用 zstd（level 3）压缩并向下兼容读取旧版 gzip 快照（团队共享建议全员升级至 v0.5.4+），关闭浏览器（含窗口 [X]、删除环境或退出应用）自动回传会话快照，另一台设备下次启动时拉起。每 ${METADATA_SYNC_INTERVAL_SEC} 秒后台同步的是环境配置、代理与扩展，不包含正在打开的 Cookie/历史快照。环境档案中的账号会随配置加密同步；浏览器里保存的密码数据库（Login Data / Web Data）不会进入团队快照，并保留在本机。Linux Cookie 密钥由桌面 Secret Service 保护；服务不可用时不会降级到 basic 密码存储。配合环境独占锁（TTL ${LEASE_TTL_SEC}s / ${LEASE_HEARTBEAT_INTERVAL_SEC}s 心跳续租）与 29 类责任追踪审计表（含 UTF-8 BOM CSV 报表导出），减少多人撞号与操作扯皮。`
    ],
    tip: '外贸团队建议：1 台主力主机开服 + Tailscale 组网，或 1 台百元级 1H1G 轻量服务器即可支撑全团队端到端加密协同。'
  },
  {
    id: 'team-hub',
    badge: '06',
    navLabel: '06 · 团队协同派单',
    title: '团队协同中心：1H1G 媒体池与 AI 发布派单闭环',
    subtitle: '动态侧栏协同台、断点续传大视频分发、一键生成 AI 指令与群聊同步',
    image: '/guide/guide-team-hub.png',
    imageAlt: 'Xiya Browser 团队协同中心与 1H1G 媒体池界面截图',
    points: [
      '登录 Team Server 后左侧栏动态显现「团队协同」入口（带待发计数徽标）：顶部 1H1G 媒体池健康度仪表盘实时监控 5GB 配额水位，支持 72h 自动清理过期文件与「一键释放已发布视频空间」。',
      '支持 64 KiB 分块流式上传多路成片，以及 Range 断点续传 + SHA-256 校验缓存下载至本机；每条待发作品卡片均提供「复制 AI 发布指令」一键按钮，直接喂给 Claude / Cursor / MCP Agent 自动领单发片。',
      '右侧集成 # 全员大厅 与按业务分组划分的实时 IM 协同频道，自动广播作品状态变更并支持点击直达对应卡片，运营剪辑与 AI 发片无缝配合。'
    ],
    tip: '矩阵提效技巧：剪辑同学在后端批量上传视频并指派目标环境后，运营或 AI Agent 可直接通过 MCP 拉取媒体并回填已发布链接。'
  },
  {
    id: 'remote',
    badge: '07',
    navLabel: '07 · MCP与远控',
    title: '闭环 MCP 工具、隐身拟人 SDK 与远程监工台 3.0',
    subtitle: '无 Runtime.enable 隐身控页、VMOS 原生云机 MCP、Webhook 告警与双端零边框反向中继接管',
    image: '/guide/guide-remote.png',
    imageAlt: 'Xiya Browser 本地 API、MCP 工具、远程监工与 Team Server 反向中继界面截图',
    points: [
      '「API → 本地 API 与 MCP」提供 Local REST API 与闭环 MCP 端点：浏览器 / 团队 / AI 拟人化工具与云手机 `edge_*` 工具（含真实出网拨测、H.264 截图、ADB、Shell、GPS 注入、批量 APK/文件上传、系统属性修改），并自动附带官方 VMOS 原生 Control MCP SSE 地址；在线工具总数以本地 API 状态返回为准。',
      '官方零依赖 SDK `tools/local-api/xiya-agent-sdk.mjs` 与闭环 MCP：支持无 Runtime.enable 的 AXTree 采集、沙盒目录文件上传、含 IndexedDB 的 StorageState 迁徙、WindMouse / 高斯点击 / 对数正态打字 / 全键位输入以及 Cookie Bot 养号巡检。',
      '当 AI 自动化触发验证码或风控时，自动标记 NEEDS_HUMAN_TAKEOVER 并通过飞书 / 企业微信 / Telegram / Bark Webhook 秒级推送含直达链接的手机告警。',
      '「API → 远程监工」提供 PC 浏览器缩略图巡检墙与云手机（边缘实机）面板（/remote/api/edge/*：截图、启停、绑定代理），配合「经 Team Server 反向中继」（/relay/<hostId>/remote）与远程监工台 3.0，出门用手机浏览器即可实时接管，无需在公网暴露任何端口。'
    ],
    tip: '安全提示：公网无暴露架构下推荐优先使用「经 Team Server 反向中继」，并定期重置远程访问口令，非必要保持「允许远程复制凭据」关闭。'
  }
];
