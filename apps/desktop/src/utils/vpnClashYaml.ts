// 纯函数：简易 Clash / mihomo YAML proxies 段解析

import { isInfoNode, normalizeProtocol, simpleHash } from './vpnUriParser';
import type { K30VpnNode } from './vpnUriParser';

function splitTopLevelCommas(input: string): string[] {
  const parts: string[] = [];
  let current = '';
  let depth = 0;
  let quote: '"' | "'" | null = null;
  for (let i = 0; i < input.length; i++) {
    const ch = input[i];
    if (quote) {
      current += ch;
      if (quote === "'" && ch === "'" && input[i + 1] === "'") {
        current += input[i + 1];
        i++;
        continue;
      }
      if (ch === quote) {
        if (quote === '"' && input[i - 1] === '\\') continue;
        quote = null;
      }
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      current += ch;
      continue;
    }
    if (ch === '{' || ch === '[') depth++;
    else if (ch === '}' || ch === ']') depth = Math.max(0, depth - 1);
    if (ch === ',' && depth === 0) {
      if (current.trim()) parts.push(current.trim());
      current = '';
      continue;
    }
    current += ch;
  }
  if (current.trim()) parts.push(current.trim());
  return parts;
}

function isQuotedYamlScalar(s: string): boolean {
  return (
    s.length >= 2 &&
    ((s.startsWith('"') && s.endsWith('"')) || (s.startsWith("'") && s.endsWith("'")))
  );
}

function unquoteYamlScalar(raw: string): string {
  const s = raw.trim();
  if (s.length >= 2 && s.startsWith('"') && s.endsWith('"')) {
    return s.slice(1, -1).replace(/\\(["\\/bfnrt])/g, (_m, ch: string) => {
      switch (ch) {
        case 'n':
          return '\n';
        case 't':
          return '\t';
        case 'r':
          return '\r';
        case 'b':
          return '\b';
        case 'f':
          return '\f';
        case '"':
          return '"';
        case '\\':
          return '\\';
        case '/':
          return '/';
        default:
          return ch;
      }
    });
  }
  if (s.length >= 2 && s.startsWith("'") && s.endsWith("'")) {
    return s.slice(1, -1).replace(/''/g, "'");
  }
  return s;
}

export function parseInlineYamlValue(rawVal: string): unknown {
  const trimmed = (rawVal ?? '').trim();
  if (!trimmed) return '';
  if (trimmed.startsWith('{') && trimmed.endsWith('}')) {
    return parseInlineYamlObject(trimmed) ?? {};
  }
  if (trimmed.startsWith('[') && trimmed.endsWith(']')) {
    const inner = trimmed.slice(1, -1).trim();
    if (!inner) return [];
    return splitTopLevelCommas(inner).map((item) => parseInlineYamlValue(item));
  }
  // 带引号的 "null"/'null'/“~” 等一律保持字符串，只有未加引号的才按 YAML 标量解析
  if (isQuotedYamlScalar(trimmed)) {
    return unquoteYamlScalar(trimmed);
  }
  if (trimmed === '~' || trimmed === 'null' || trimmed === 'Null' || trimmed === 'NULL') {
    return null;
  }
  if (trimmed === 'true' || trimmed === 'True' || trimmed === 'TRUE') return true;
  if (trimmed === 'false' || trimmed === 'False' || trimmed === 'FALSE') return false;
  if (/^-?\d+$/.test(trimmed)) return Number(trimmed);
  if (/^-?(?:\d+\.\d+|\.\d+)$/.test(trimmed)) return Number(trimmed);
  return trimmed;
}

function findTopLevelYamlColon(input: string): number {
  let quote: '"' | "'" | null = null;
  let depth = 0;
  for (let i = 0; i < input.length; i++) {
    const ch = input[i];
    if (quote) {
      if (quote === "'" && ch === "'" && input[i + 1] === "'") {
        i++;
        continue;
      }
      if (ch === quote) {
        if (quote === '"' && input[i - 1] === '\\') continue;
        quote = null;
      }
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      continue;
    }
    if (ch === '{' || ch === '[') depth++;
    else if (ch === '}' || ch === ']') depth = Math.max(0, depth - 1);
    else if (ch === ':' && depth === 0) return i;
  }
  return -1;
}

function parseInlineYamlObject(raw: string): Record<string, unknown> | null {
  const trimmed = raw.trim();
  const start = trimmed.indexOf('{');
  const end = trimmed.lastIndexOf('}');
  if (start === -1 || end <= start) return null;
  const inner = trimmed.slice(start + 1, end).trim();
  if (!inner) return null;
  const obj: Record<string, unknown> = {};
  for (const pair of splitTopLevelCommas(inner)) {
    const colon = findTopLevelYamlColon(pair);
    if (colon === -1) continue;
    const rawKey = pair.slice(0, colon).trim();
    const k = isQuotedYamlScalar(rawKey) ? unquoteYamlScalar(rawKey) : rawKey;
    const v = parseInlineYamlValue(pair.slice(colon + 1));
    if (k) obj[k] = v;
  }
  return Object.keys(obj).length > 0 ? obj : null;
}

interface YamlLineToken {
  indent: number;
  text: string;
}

/** 移除 YAML 行内注释（仅在引号外且前一个字符为空白/行首时把 # 视作注释）。 */
function stripYamlLineComment(line: string): string {
  let quote: '"' | "'" | null = null;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (quote) {
      if (quote === "'" && ch === "'" && line[i + 1] === "'") {
        i++;
        continue;
      }
      if (ch === quote) {
        if (quote === '"' && line[i - 1] === '\\') continue;
        quote = null;
      }
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      continue;
    }
    if (ch === '#' && (i === 0 || /\s/.test(line[i - 1]))) {
      return line.slice(0, i).trimEnd();
    }
  }
  return line.trimEnd();
}

function tokenizeYamlLines(text: string): YamlLineToken[] {
  const tokens: YamlLineToken[] = [];
  const normalized = (text ?? '').replace(/^\uFEFF/, '');
  for (const rawLine of normalized.split(/\r?\n/)) {
    const line = stripYamlLineComment(rawLine);
    if (!line.trim()) continue;
    const leading = line.match(/^[ \t]*/)?.[0] ?? '';
    const indent = leading.replace(/\t/g, '  ').length;
    const content = line.trim();
    if (!content || content === '---' || content === '...') continue;
    tokens.push({ indent, text: content });
  }
  return tokens;
}

/** 拆分块级 YAML 键值（冒号后必须有空白或行尾，避免把 URL/标量里的冒号当分隔符）。 */
function splitYamlKeyValue(text: string): { key: string; value: string } | null {
  let quote: '"' | "'" | null = null;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (quote) {
      if (quote === "'" && ch === "'" && text[i + 1] === "'") {
        i++;
        continue;
      }
      if (ch === quote) {
        if (quote === '"' && text[i - 1] === '\\') continue;
        quote = null;
      }
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      continue;
    }
    if (ch === ':' && (i === text.length - 1 || /\s/.test(text[i + 1]))) {
      const rawKey = text.slice(0, i).trim();
      if (!rawKey) return null;
      const key = isQuotedYamlScalar(rawKey) ? unquoteYamlScalar(rawKey) : rawKey;
      return { key, value: text.slice(i + 1).trim() };
    }
  }
  return null;
}

interface YamlBlockParseResult {
  value: unknown;
  next: number;
}

function parseYamlBlock(
  tokens: YamlLineToken[],
  idx: number,
  indent: number
): YamlBlockParseResult {
  const first = tokens[idx];
  if (first && (first.text === '-' || first.text.startsWith('- '))) {
    return parseYamlSequence(tokens, idx, indent);
  }
  return parseYamlMapping(tokens, idx, indent);
}

function parseYamlMapEntryValue(
  rawValue: string,
  tokens: YamlLineToken[],
  idx: number,
  keyIndent: number
): YamlBlockParseResult {
  if (rawValue === '') {
    if (idx < tokens.length) {
      const nextTok = tokens[idx];
      if (nextTok.indent > keyIndent) {
        return parseYamlBlock(tokens, idx, nextTok.indent);
      }
      if (
        nextTok.indent === keyIndent &&
        (nextTok.text === '-' || nextTok.text.startsWith('- '))
      ) {
        // YAML 允许映射键下的序列与键同缩进（indentless sequence）
        return parseYamlSequence(tokens, idx, keyIndent);
      }
    }
    return { value: null, next: idx };
  }
  return { value: parseInlineYamlValue(rawValue), next: idx };
}

function parseYamlMapping(
  tokens: YamlLineToken[],
  startIdx: number,
  indent: number
): YamlBlockParseResult {
  const map: Record<string, unknown> = {};
  let idx = startIdx;
  while (idx < tokens.length) {
    const tok = tokens[idx];
    if (tok.indent < indent) break;
    if (tok.indent > indent) {
      idx++;
      continue;
    }
    if (tok.text === '-' || tok.text.startsWith('- ')) break;
    const entry = splitYamlKeyValue(tok.text);
    if (!entry) {
      idx++;
      continue;
    }
    idx++;
    const parsed = parseYamlMapEntryValue(entry.value, tokens, idx, indent);
    map[entry.key] = parsed.value;
    idx = parsed.next;
  }
  return { value: map, next: idx };
}

function parseYamlSequence(
  tokens: YamlLineToken[],
  startIdx: number,
  indent: number
): YamlBlockParseResult {
  const items: unknown[] = [];
  let idx = startIdx;
  while (idx < tokens.length) {
    const tok = tokens[idx];
    if (tok.indent < indent) break;
    if (tok.indent > indent) break;
    if (!(tok.text === '-' || tok.text.startsWith('- '))) break;
    const afterDash = tok.text.slice(1);
    if (!afterDash.trim()) {
      idx++;
      if (idx < tokens.length && tokens[idx].indent > indent) {
        const child = parseYamlBlock(tokens, idx, tokens[idx].indent);
        items.push(child.value);
        idx = child.next;
      } else {
        items.push(null);
      }
      continue;
    }
    const leadingSpaces = afterDash.match(/^[ \t]*/)?.[0].length ?? 0;
    const itemIndent = indent + 1 + leadingSpaces;
    const itemText = afterDash.trim();
    if (itemText.startsWith('{') || itemText.startsWith('[')) {
      items.push(parseInlineYamlValue(itemText));
      idx++;
      continue;
    }
    const firstEntry = splitYamlKeyValue(itemText);
    if (firstEntry) {
      const map: Record<string, unknown> = {};
      idx++;
      const firstVal = parseYamlMapEntryValue(firstEntry.value, tokens, idx, itemIndent);
      map[firstEntry.key] = firstVal.value;
      idx = firstVal.next;
      while (idx < tokens.length) {
        const nextTok = tokens[idx];
        if (nextTok.indent < itemIndent) break;
        if (nextTok.indent > itemIndent) {
          idx++;
          continue;
        }
        if (nextTok.text === '-' || nextTok.text.startsWith('- ')) break;
        const entry = splitYamlKeyValue(nextTok.text);
        if (!entry) {
          idx++;
          continue;
        }
        idx++;
        const parsed = parseYamlMapEntryValue(entry.value, tokens, idx, itemIndent);
        map[entry.key] = parsed.value;
        idx = parsed.next;
      }
      items.push(map);
      continue;
    }
    items.push(parseInlineYamlValue(itemText));
    idx++;
  }
  return { value: items, next: idx };
}

function clashObjectToVpnNode(
  rawObj: Record<string, unknown>,
  group: string
): K30VpnNode | null {
  const rawType = typeof rawObj.type === 'string' ? rawObj.type.trim() : '';
  const type = normalizeProtocol(rawType);
  const server = String(rawObj.server ?? '').trim();
  const port = Number(rawObj.port ?? 0);
  if (!type || !server || !Number.isFinite(port) || port <= 0) return null;
  const rawName =
    rawObj.name !== undefined && rawObj.name !== null ? String(rawObj.name).trim() : '';
  const name = rawName || `${server}:${port}`;
  // 合成 URI 仅包含协议/地址/备注，不携带 uuid/password 等凭据
  const syntheticUri = `${type}://${server}:${port}#${encodeURIComponent(name)}`;
  return {
    id: `vpn-${simpleHash(JSON.stringify(rawObj))}`,
    name,
    protocol: type,
    uri: syntheticUri,
    group: group.trim(),
    rawConfig: rawObj,
    server,
    port,
    isInfo: isInfoNode(name)
  };
}

export function parseClashYamlProxies(text: string, group = ''): K30VpnNode[] {
  const tokens = tokenizeYamlLines(text ?? '');
  if (tokens.length === 0) return [];

  let proxiesIdx = tokens.findIndex(
    (tok) => tok.indent === 0 && /^proxies\s*:/i.test(tok.text)
  );
  if (proxiesIdx === -1) {
    proxiesIdx = tokens.findIndex((tok) => /^proxies\s*:/i.test(tok.text));
  }
  if (proxiesIdx === -1) return [];

  const proxiesTok = tokens[proxiesIdx];
  const proxiesIndent = proxiesTok.indent;
  const inlineColon = proxiesTok.text.indexOf(':');
  const inlineRaw = inlineColon >= 0 ? proxiesTok.text.slice(inlineColon + 1).trim() : '';
  const rawItems: unknown[] = [];

  if (inlineRaw) {
    const inlineValue = parseInlineYamlValue(inlineRaw);
    if (Array.isArray(inlineValue)) rawItems.push(...inlineValue);
    else if (inlineValue && typeof inlineValue === 'object') rawItems.push(inlineValue);
  } else {
    // 只收集 proxies 段（直到下一个同/更浅缩进的顶层键），避免误吃 proxy-groups/rules 等段
    let endIdx = tokens.length;
    let idx = proxiesIdx + 1;
    while (idx < tokens.length) {
      const tok = tokens[idx];
      if (tok.indent > proxiesIndent) {
        idx++;
        continue;
      }
      if (
        tok.indent === proxiesIndent &&
        (tok.text === '-' || tok.text.startsWith('- '))
      ) {
        idx++;
        continue;
      }
      endIdx = idx;
      break;
    }
    if (proxiesIdx + 1 < endIdx) {
      const sectionTokens = tokens.slice(proxiesIdx + 1, endIdx);
      const firstIndent = sectionTokens[0].indent;
      const parsed = parseYamlBlock(sectionTokens, 0, firstIndent);
      if (Array.isArray(parsed.value)) rawItems.push(...parsed.value);
      else if (parsed.value && typeof parsed.value === 'object') rawItems.push(parsed.value);
    }
  }

  const out: K30VpnNode[] = [];
  for (const item of rawItems) {
    if (!item || typeof item !== 'object' || Array.isArray(item)) continue;
    const node = clashObjectToVpnNode(item as Record<string, unknown>, group);
    if (node) out.push(node);
  }
  return out;
}
