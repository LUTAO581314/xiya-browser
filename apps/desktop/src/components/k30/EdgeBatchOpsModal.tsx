import { type ReactNode, useEffect, useState } from 'react';
import { api } from '../../api';
import { type K30InstanceView, parseK30Error } from './edgeUtils';
import { useEscapeToClose } from '../../hooks/useEscapeToClose';

export type BatchOpMode = 'shell' | 'gps' | 'prop' | 'apk' | 'upload' | 'clone';

type Res = { key: string; name: string; ok: boolean; msg: string };

const TITLES: Record<BatchOpMode, string> = {
  shell: '批量 Shell 命令',
  gps: '批量 GPS 注入',
  prop: '批量 属性配置',
  apk: '批量 安装 APK',
  upload: '批量 上传文件',
  clone: '克隆实例',
};

const SHELL_PRESETS = ['ip addr show', 'pm list packages -3', 'getprop ro.product.model'];

const CITIES: Array<[string, number, number]> = [
  ['新加坡', 1.3521, 103.8198],
  ['香港', 22.3193, 114.1694],
  ['东京', 35.6762, 139.6503],
  ['曼谷', 13.7563, 100.5018],
  ['胡志明', 10.8231, 106.6297],
  ['洛杉矶', 34.0522, -118.2437],
  ['上海', 31.2304, 121.4737],
];

const dbIdOf = (t: K30InstanceView) => t.dbId;
const nameOf = (t: K30InstanceView) => t.userName || t.dbId || '未命名';
const isHttp = (u: string) => /^https?:\/\/\S+$/i.test(u.trim());

const inputCls =
  'w-full rounded-md border border-zinc-300 bg-white px-2 py-1 text-sm outline-none focus:border-sky-500 dark:border-zinc-700 dark:bg-zinc-800';

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="mb-2 flex items-center gap-2 text-sm">
      <span className="w-20 shrink-0 text-zinc-500">{label}</span>
      {children}
    </div>
  );
}

function mapList(list: any, targets: K30InstanceView[], fallback: string): Res[] {
  const arr: any[] = Array.isArray(list) ? list : [];
  return targets.map((t, i) => {
    const id = dbIdOf(t);
    const item =
      arr.find((x) => String(x?.dbId) === String(id)) ??
      (arr.length === targets.length ? arr[i] : undefined);
    const code = item?.code == null ? '' : String(item.code);
    const ok = code === '' || code === '200';
    const msg =
      item?.msg ??
      item?.message ??
      item?.errMsg ??
      (code === '' ? fallback : ok ? '成功' : `失败（code ${code}）`);
    return { key: String(id ?? i), name: nameOf(t), ok, msg: String(msg) };
  });
}

export function EdgeBatchOpsModal({
  mode,
  hostId,
  targets,
  onClose,
  onDone,
  onNotify,
}: {
  mode: BatchOpMode | null;
  hostId: string | undefined;
  targets: K30InstanceView[];
  onClose: () => void;
  onDone: () => void;
  onNotify: (msg: string, tone?: 'success' | 'error' | 'info') => void;
}) {
  const [cmd, setCmd] = useState('ip addr show');
  const [lat, setLat] = useState('1.3521');
  const [lng, setLng] = useState('103.8198');
  const [alt, setAlt] = useState('');
  const [speed, setSpeed] = useState('');
  const [bearing, setBearing] = useState('');
  const [accuracy, setAccuracy] = useState('');
  const [propJson, setPropJson] = useState('{\n  "ro.product.model": "Pixel 7"\n}');
  const [restart, setRestart] = useState(false);
  const [url, setUrl] = useState('');
  const [path, setPath] = useState('/storage/emulated/0/Download');
  const [count, setCount] = useState(1);
  const [boolStart, setBoolStart] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [results, setResults] = useState<Res[]>([]);
  useEscapeToClose(Boolean(mode), busy, onClose);

  useEffect(() => {
    setError('');
    setResults([]);
  }, [mode]);

  const run = async () => {
    if (!mode || !hostId || busy) return;
    const hid = hostId;
    const dbIds = targets.map(dbIdOf);
    setError('');
    setResults([]);
    setBusy(true);
    try {
      if (mode === 'shell') {
        const c = cmd.trim();
        if (!c) throw new Error('请输入要执行的命令');
        const acc: Res[] = [];
        for (const t of targets) {
          const id = dbIdOf(t);
          try {
            const r: any = await api.k30ExecShell(hid, id, c);
            const out = r?.data?.message ?? r?.data?.output ?? r?.data?.result ?? r?.data ?? r;
            acc.push({
              key: String(id),
              name: nameOf(t),
              ok: true,
              msg: typeof out === 'string' ? out : JSON.stringify(out ?? 'done'),
            });
          } catch (e) {
            acc.push({ key: String(id), name: nameOf(t), ok: false, msg: parseK30Error(e).message });
          }
          setResults([...acc]);
        }
      } else if (mode === 'gps') {
        const la = Number(lat);
        const lo = Number(lng);
        if (!isFinite(la) || !isFinite(lo)) throw new Error('经纬度无效');
        const payload: {
          latitude: number;
          longitude: number;
          altitude?: number;
          speed?: number;
          bearing?: number;
          horizontalAccuracyMeters?: number;
        } = { latitude: la, longitude: lo };
        if (alt.trim()) payload.altitude = Number(alt);
        if (speed.trim()) payload.speed = Number(speed);
        if (bearing.trim()) payload.bearing = Number(bearing);
        if (accuracy.trim()) payload.horizontalAccuracyMeters = Number(accuracy);
        const acc: Res[] = [];
        for (const t of targets) {
          const id = dbIdOf(t);
          try {
            await api.k30GpsInject(hid, id, payload);
            acc.push({ key: String(id), name: nameOf(t), ok: true, msg: `${la}, ${lo}` });
          } catch (e) {
            acc.push({ key: String(id), name: nameOf(t), ok: false, msg: parseK30Error(e).message });
          }
          setResults([...acc]);
        }
      } else if (mode === 'prop') {
        let obj: any;
        try {
          obj = JSON.parse(propJson);
        } catch {
          throw new Error('JSON 格式错误');
        }
        if (!obj || typeof obj !== 'object' || Array.isArray(obj)) throw new Error('配置必须是 JSON 对象');
        await api.k30UpdateUserProp(hid, dbIds, obj, restart);
        setResults(
          targets.map((t, i) => ({
            key: String(dbIdOf(t) ?? i),
            name: nameOf(t),
            ok: true,
            msg: restart ? '已下发并重启' : '已下发',
          })),
        );
      } else if (mode === 'apk') {
        if (!isHttp(url)) throw new Error('请输入 HTTP(S) 开头的 APK 地址');
        const r: any = await api.k30InstallApkBatch(hid, dbIds, url.trim());
        setResults(mapList(r?.data?.list, targets, '已提交安装'));
      } else if (mode === 'upload') {
        if (!isHttp(url)) throw new Error('请输入 HTTP(S) 开头的文件地址');
        const p = path.trim() || '/storage/emulated/0/Download';
        const r: any = await api.k30UploadFileBatch(hid, dbIds, url.trim(), p);
        setResults(mapList(r?.data?.list, targets, '已提交上传'));
      } else {
        const src = targets[0];
        if (!src) throw new Error('请先选择实例');
        const n = Math.min(10, Math.max(1, Math.floor(Number(count) || 1)));
        const r: any = await api.k30CloneInstance(hid, {
          dbId: dbIdOf(src),
          userName: `${nameOf(src)}-copy`,
          count: n,
          updateProp: boolStart
        });
        const list = Array.isArray(r?.data?.list) ? r.data.list : [];
        setResults(
          list.length
            ? list.map((x: any, i: number) => ({
                key: String(x?.dbId ?? i),
                name: String(x?.phoneName ?? x?.name ?? x?.dbId ?? `新实例 ${i + 1}`),
                ok: true,
                msg: boolStart ? '克隆并启动' : '克隆完成',
              }))
            : [{ key: 'src', name: nameOf(src), ok: true, msg: `已克隆 ${n} 个实例` }],
        );
      }
      onNotify('操作已提交', 'success');
      onDone();
    } catch (e) {
      const msg = parseK30Error(e).message;
      setError(msg);
      onNotify(msg, 'error');
    } finally {
      setBusy(false);
    }
  };

  if (!mode) return null;

  const cityPick = (name: string, a: number, b: number) => {
    setLat(String(a));
    setLng(String(b));
    onNotify(`已选择 ${name}`, 'info');
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4">
      <div className="max-h-[85vh] w-full max-w-xl overflow-y-auto rounded-xl bg-white p-5 shadow-xl dark:bg-zinc-900">
        <div className="mb-3 flex items-center justify-between">
          <h3 className="text-base font-semibold">{TITLES[mode]}</h3>
          <button
            type="button"
            disabled={busy}
            onClick={onClose}
            className="rounded-md px-2 py-1 text-sm text-zinc-500 hover:bg-zinc-100 disabled:opacity-50 dark:hover:bg-zinc-800"
          >
            关闭
          </button>
        </div>

        <div className="mb-3 rounded-md bg-zinc-50 p-2 text-xs text-zinc-600 dark:bg-zinc-800 dark:text-zinc-400">
          目标实例（{targets.length}）：{targets.map(nameOf).join('、') || '无'}
        </div>

        {mode === 'shell' && (
          <>
            <textarea
              className={inputCls + ' h-24 font-mono'}
              value={cmd}
              onChange={(e) => setCmd(e.target.value)}
              placeholder="输入要执行的命令"
            />
            <div className="mt-2 flex flex-wrap gap-1">
              {SHELL_PRESETS.map((p) => (
                <button
                  key={p}
                  type="button"
                  onClick={() => setCmd(p)}
                  className="rounded-full border border-zinc-300 px-2 py-0.5 font-mono text-xs hover:bg-zinc-100 dark:border-zinc-600 dark:hover:bg-zinc-800"
                >
                  {p}
                </button>
              ))}
            </div>
          </>
        )}

        {mode === 'gps' && (
          <>
            <div className="grid grid-cols-2 gap-2">
              <Field label="纬度">
                <input className={inputCls} value={lat} onChange={(e) => setLat(e.target.value)} />
              </Field>
              <Field label="经度">
                <input className={inputCls} value={lng} onChange={(e) => setLng(e.target.value)} />
              </Field>
            </div>
            <div className="grid grid-cols-2 gap-2">
              <Field label="海拔">
                <input className={inputCls} value={alt} onChange={(e) => setAlt(e.target.value)} placeholder="可选" />
              </Field>
              <Field label="速度">
                <input className={inputCls} value={speed} onChange={(e) => setSpeed(e.target.value)} placeholder="可选" />
              </Field>
              <Field label="方位角">
                <input className={inputCls} value={bearing} onChange={(e) => setBearing(e.target.value)} placeholder="可选" />
              </Field>
              <Field label="精度">
                <input className={inputCls} value={accuracy} onChange={(e) => setAccuracy(e.target.value)} placeholder="可选" />
              </Field>
            </div>
            <div className="mt-1 flex flex-wrap gap-1">
              {CITIES.map(([n, a, b]) => (
                <button
                  key={n}
                  type="button"
                  onClick={() => cityPick(n, a, b)}
                  className="rounded-full border border-zinc-300 px-2 py-0.5 text-xs hover:bg-zinc-100 dark:border-zinc-600 dark:hover:bg-zinc-800"
                >
                  {n}
                </button>
              ))}
            </div>
          </>
        )}

        {mode === 'prop' && (
          <>
            <textarea
              className={inputCls + ' h-40 font-mono'}
              value={propJson}
              onChange={(e) => setPropJson(e.target.value)}
              spellCheck={false}
            />
            <label className="mt-2 flex items-center gap-2 text-sm text-zinc-600 dark:text-zinc-400">
              <input type="checkbox" checked={restart} onChange={(e) => setRestart(e.target.checked)} />
              应用后自动重启实例
            </label>
          </>
        )}

        {mode === 'apk' && (
          <Field label="APK 地址">
            <input
              className={inputCls}
              value={url}
              onChange={(e) => setUrl(e.target.value)}
              placeholder="https://example.com/app.apk"
            />
          </Field>
        )}

        {mode === 'upload' && (
          <>
            <Field label="文件地址">
              <input
                className={inputCls}
                value={url}
                onChange={(e) => setUrl(e.target.value)}
                placeholder="https://example.com/file.zip"
              />
            </Field>
            <Field label="目标路径">
              <input className={inputCls} value={path} onChange={(e) => setPath(e.target.value)} />
            </Field>
          </>
        )}

        {mode === 'clone' && (
          <>
            <div className="mb-2 text-sm text-zinc-600 dark:text-zinc-400">
              源实例：{targets[0] ? nameOf(targets[0]) : '未选择'}
            </div>
            <Field label="数量">
              <input
                type="number"
                min={1}
                max={10}
                className={inputCls}
                value={count}
                onChange={(e) => setCount(Number(e.target.value))}
              />
            </Field>
            <label className="mt-1 flex items-center gap-2 text-sm text-zinc-600 dark:text-zinc-400">
              <input type="checkbox" checked={boolStart} onChange={(e) => setBoolStart(e.target.checked)} />
              克隆完成后自动启动
            </label>
          </>
        )}

        {error && (
          <div className="mt-3 rounded-md bg-rose-50 px-2 py-1 text-sm text-rose-600 dark:bg-rose-950/40 dark:text-rose-400">
            {error}
          </div>
        )}

        {results.length > 0 && (
          <div className="mt-3 max-h-48 space-y-1 overflow-y-auto rounded-md border border-zinc-200 p-2 text-xs dark:border-zinc-700">
            {results.map((r) => (
              <div key={r.key} className="flex gap-2">
                <span className={r.ok ? 'text-emerald-600' : 'text-rose-600'}>{r.ok ? '✓' : '✕'}</span>
                <span className="shrink-0 font-medium">{r.name}</span>
                <span className="truncate whitespace-pre-wrap break-all text-zinc-500">{r.msg}</span>
              </div>
            ))}
          </div>
        )}

        <div className="mt-4 flex items-center justify-end gap-2">
          {busy && <span className="h-4 w-4 animate-spin rounded-full border-2 border-sky-500 border-t-transparent" />}
          <button
            type="button"
            disabled={busy}
            onClick={onClose}
            className="rounded-md border border-zinc-300 px-3 py-1.5 text-sm disabled:opacity-50 dark:border-zinc-700"
          >
            取消
          </button>
          <button
            type="button"
            disabled={busy || !hostId || targets.length === 0}
            onClick={run}
            className="rounded-md bg-sky-600 px-3 py-1.5 text-sm text-white hover:bg-sky-700 disabled:opacity-50"
          >
            {busy ? '执行中…' : '执行'}
          </button>
        </div>
      </div>
    </div>
  );
}
