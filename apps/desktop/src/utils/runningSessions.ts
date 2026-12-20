import type { RunningSessionView } from '../types';

type RunningSessionSignatureInput = Pick<
  RunningSessionView,
  'profileId' | 'pid' | 'mode' | 'needsHuman' | 'cdpPort'
>;

/**
 * Stable signature of the running-session fields rendered by the desktop UI.
 * Order-independent; ignores non-UI fields such as startedAt, wsEndpoint and
 * bridgePort, and treats null/undefined cdpPort identically.
 */
export function runningSessionsSignature<T extends RunningSessionSignatureInput>(
  sessions: readonly T[]
): string {
  const entries = sessions
    .map((session) => JSON.stringify([
      session.profileId,
      session.pid,
      session.mode,
      Boolean(session.needsHuman),
      session.cdpPort ?? null
    ]))
    .sort();
  return `${entries.length}:${JSON.stringify(entries)}`;
}

/** True when the UI-visible session set is unchanged (ignores non-UI fields). */
export function areRunningSessionsUiEqual<T extends RunningSessionSignatureInput>(
  previous: readonly T[],
  next: readonly T[]
): boolean {
  return (
    previous.length === next.length &&
    runningSessionsSignature(previous) === runningSessionsSignature(next)
  );
}
