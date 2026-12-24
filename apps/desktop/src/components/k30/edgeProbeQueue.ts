// K30 拨测有界并发队列与 (hostId, dbId) 序号守卫（经 edgeUtils barrel 统一导出）。

/** 生成拨测队列/序号表的复合 key，避免 hostId 与 dbId 拼接歧义。 */
export function probeKey(hostId: string, dbId: string): string {
  return `${hostId}\u0000${dbId}`;
}

/**
 * 拨测序号守卫：按 (hostId, dbId) 单调递增分配 token，并记录当前活动宿主机。
 * - 每次绑定/重绑/停止/显式拨测调用 next()/invalidate() 生成新 token，旧 token 立即失效；
 * - 切换宿主机时清空 token 表，即使之后切回旧宿主机，旧请求也无法重新命中；
 * - isCurrent 同时校验宿主机仍为当前活动宿主机且 token 未被更新。
 */
export class ProbeSequenceGuard {
  private activeHostId = '';
  private seqCounter = 0;
  private readonly latest = new Map<string, number>();

  setActiveHost(hostId: string): void {
    if (this.activeHostId === hostId) return;
    this.activeHostId = hostId;
    this.latest.clear();
  }

  getActiveHostId(): string {
    return this.activeHostId;
  }

  /** 推进 (hostId, dbId) 的序号并返回新 token，旧 token 立即失效。 */
  next(hostId: string, dbId: string): number {
    const seq = ++this.seqCounter;
    this.latest.set(probeKey(hostId, dbId), seq);
    return seq;
  }

  /** 仅使旧 token 失效（清空/停止代理等）。 */
  invalidate(hostId: string, dbId: string): number {
    return this.next(hostId, dbId);
  }

  isCurrent(hostId: string, dbId: string, seq: number): boolean {
    if (!hostId || !dbId || !Number.isFinite(seq)) return false;
    if (this.activeHostId !== hostId) return false;
    return this.latest.get(probeKey(hostId, dbId)) === seq;
  }
}

interface ProbeQueueEntry {
  key: string;
  token: string | number | null;
  run: () => Promise<void>;
  resolve: () => void;
  reject: (err: unknown) => void;
  promise: Promise<void>;
  cancelled: boolean;
}

export interface ProbeQueueEnqueueOptions {
  /** 相同 key+token 的重复入队是否可复用已有任务；force=true 时总是排新任务（显式点击）。 */
  force?: boolean;
  /** 任务标识（通常为拨测序号）；相同 key 下新 token 会取消尚未执行的旧排队任务。 */
  token?: string | number | null;
}

/**
 * K30 拨测有界并发队列：
 * - 最大并发数默认 5，将 8 台云机拨测耗时由串行/低并发大幅缩短，同时避免瞬时打满宿主机；
 * - 不同 key 的排队任务按 FIFO 启动，同一 key 不会同时执行两个任务；
 * - 同一 key 出现更新的 token 时取消旧排队任务，正在运行的旧任务仍会结束但由序号守卫丢弃结果；
 * - 相同 key + token 的重复入队会复用已有任务（除非 force=true）。
 */
export class BoundedProbeQueue {
  private readonly maxConcurrency: number;
  private running = 0;
  private readonly pending: ProbeQueueEntry[] = [];
  private readonly pendingByKey = new Map<string, ProbeQueueEntry>();
  private readonly runningByKey = new Map<string, ProbeQueueEntry>();

  constructor(maxConcurrency = 5) {
    this.maxConcurrency = Math.max(1, Math.floor(maxConcurrency));
  }

  get runningCount(): number {
    return this.running;
  }

  get pendingCount(): number {
    return this.pending.length;
  }

  hasPendingOrRunning(key: string): boolean {
    return this.pendingByKey.has(key) || this.runningByKey.has(key);
  }

  enqueue(
    key: string,
    run: () => Promise<void>,
    options: ProbeQueueEnqueueOptions = {}
  ): Promise<void> {
    const token = options.token ?? null;
    const force = options.force === true;
    const pendingEntry = this.pendingByKey.get(key);
    if (pendingEntry) {
      if (!force && pendingEntry.token === token) return pendingEntry.promise;
      this.cancelEntry(pendingEntry);
    }
    const runningEntry = this.runningByKey.get(key);
    if (runningEntry && !force && runningEntry.token === token) {
      return runningEntry.promise;
    }
    let resolveFn!: () => void;
    let rejectFn!: (err: unknown) => void;
    const promise = new Promise<void>((resolve, reject) => {
      resolveFn = resolve;
      rejectFn = reject;
    });
    const entry: ProbeQueueEntry = {
      key,
      token,
      run,
      resolve: resolveFn,
      reject: rejectFn,
      promise,
      cancelled: false
    };
    this.pending.push(entry);
    this.pendingByKey.set(key, entry);
    this.pump();
    return promise;
  }

  /** 取消所有尚未执行的任务（切换宿主机/卸载时调用）；正在运行的任务不中断。 */
  clearPending(): void {
    const entries = [...this.pending];
    this.pending.length = 0;
    this.pendingByKey.clear();
    for (const entry of entries) {
      if (entry.cancelled) continue;
      entry.cancelled = true;
      entry.resolve();
    }
  }

  private cancelEntry(entry: ProbeQueueEntry): void {
    if (entry.cancelled) return;
    entry.cancelled = true;
    const index = this.pending.indexOf(entry);
    if (index >= 0) this.pending.splice(index, 1);
    if (this.pendingByKey.get(entry.key) === entry) this.pendingByKey.delete(entry.key);
    entry.resolve();
  }

  private pump(): void {
    while (this.running < this.maxConcurrency) {
      const index = this.pending.findIndex((entry) => !this.runningByKey.has(entry.key));
      if (index < 0) return;
      const [entry] = this.pending.splice(index, 1);
      if (this.pendingByKey.get(entry.key) === entry) this.pendingByKey.delete(entry.key);
      if (entry.cancelled) continue;
      this.running++;
      this.runningByKey.set(entry.key, entry);
      void this.execute(entry);
    }
  }

  private async execute(entry: ProbeQueueEntry): Promise<void> {
    try {
      await entry.run();
      entry.resolve();
    } catch (err) {
      entry.reject(err);
    } finally {
      this.running--;
      if (this.runningByKey.get(entry.key) === entry) this.runningByKey.delete(entry.key);
      this.pump();
    }
  }
}
