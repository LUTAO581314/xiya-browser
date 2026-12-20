// Format backend errors (including Rust IPC JSON error strings) for humans.

interface StructuredErrorLike {
  message?: unknown;
  error?: unknown;
  code?: unknown;
}

function readMessageFromObject(value: unknown): string | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return null;
  const obj = value as StructuredErrorLike;
  if (typeof obj.message === 'string' && obj.message.trim()) return obj.message.trim();
  if (typeof obj.error === 'string' && obj.error.trim()) return obj.error.trim();
  if (obj.error && typeof obj.error === 'object') {
    return readMessageFromObject(obj.error);
  }
  return null;
}

interface ParsedErrorPayload {
  matched: boolean;
  message: string | null;
}

function parseErrorPayload(text: string): ParsedErrorPayload {
  const trimmed = text.trim();
  if (!trimmed.startsWith('{') || !trimmed.endsWith('}')) {
    return { matched: false, message: null };
  }
  try {
    const parsed = JSON.parse(trimmed);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return { matched: false, message: null };
    }
    return { matched: true, message: readMessageFromObject(parsed) };
  } catch {
    return { matched: false, message: null };
  }
}

/**
 * Unwrap `{"code":"...","message":"..."}` style errors (and normal Error
 * objects) to their readable message. Structured payloads without a message
 * fall back instead of exposing raw JSON to the UI.
 */
export function formatReadableError(err: unknown, fallback = '操作失败'): string {
  let raw = '';
  if (typeof err === 'string') raw = err;
  else if (err instanceof Error) raw = err.message;
  else if (err && typeof err === 'object') {
    raw = readMessageFromObject(err) ?? '';
  } else if (err !== null && err !== undefined) {
    raw = String(err);
  }
  const trimmed = raw.trim();
  if (!trimmed) return fallback;
  const payload = parseErrorPayload(trimmed);
  if (!payload.matched) return trimmed;
  if (!payload.message) return fallback;
  const nested = parseErrorPayload(payload.message);
  if (nested.matched) return nested.message ?? fallback;
  return payload.message;
}
