// Standalone frontend pure-helper tests for K30 (no extra npm dependencies).
// Uses the TypeScript compiler already installed in apps/desktop to transpile the
// two pure TS modules into a temp dir and runs assertions with node:test.
//
// Run from repo root:
//   node --test apps/desktop/scripts/test-k30-pure-helpers.mjs

import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import ts from 'typescript';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const desktopRoot = path.resolve(__dirname, '..');
const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xiya-k30-pure-'));

function transpileToTemp(relSource, outName) {
  const srcPath = path.join(desktopRoot, relSource);
  const source = fs.readFileSync(srcPath, 'utf8');
  const result = ts.transpileModule(source, {
    compilerOptions: {
      module: ts.ModuleKind.ESNext,
      target: ts.ScriptTarget.ES2021,
      isolatedModules: true
    },
    fileName: srcPath
  });
  // Barrels re-export/import sibling modules; point relative specifiers at the
  // transpiled .mjs files emitted into the same temp directory.
  const output = result.outputText.replace(
    /(from\s+['"])(\.\.?\/[^'"]+)(['"])/g,
    (_match, prefix, specifier, suffix) => `${prefix}${specifier}.mjs${suffix}`
  );
  const outPath = path.join(tmpDir, outName);
  fs.writeFileSync(outPath, output, 'utf8');
  return outPath;
}

// Emit split modules before importing the barrels that depend on them.
transpileToTemp('src/utils/vpnUriParser.ts', 'vpnUriParser.mjs');
transpileToTemp('src/utils/vpnClashYaml.ts', 'vpnClashYaml.mjs');
transpileToTemp('src/utils/readableError.ts', 'readableError.mjs');
transpileToTemp('src/utils/vpnSubscriptionHints.ts', 'vpnSubscriptionHints.mjs');
transpileToTemp('src/utils/localTeamUrls.ts', 'localTeamUrls.mjs');
transpileToTemp('src/utils/runningSessions.ts', 'runningSessions.mjs');
transpileToTemp('src/components/k30/edgeProxyPayload.ts', 'edgeProxyPayload.mjs');
transpileToTemp('src/components/k30/edgeHostMetrics.ts', 'edgeHostMetrics.mjs');
transpileToTemp('src/components/k30/edgeProbeQueue.ts', 'edgeProbeQueue.mjs');
transpileToTemp('src/components/k30/edgeProxyState.ts', 'edgeProxyState.mjs');
transpileToTemp('src/components/k30/edgeFormatters.ts', 'edgeFormatters.mjs');
transpileToTemp('src/components/k30/edgeFilters.ts', 'edgeFilters.mjs');
transpileToTemp('src/components/k30/edgeUiState.ts', 'edgeUiState.mjs');

const vpnParserFile = transpileToTemp('src/utils/vpnParser.ts', 'vpnParser.mjs');
const edgeUtilsFile = transpileToTemp('src/components/k30/edgeUtils.ts', 'edgeUtils.mjs');
const vpnParser = await import(pathToFileURL(vpnParserFile).href);
const edgeUtils = await import(pathToFileURL(edgeUtilsFile).href);
const edgeProxyState = await import(pathToFileURL(path.join(tmpDir, 'edgeProxyState.mjs')).href);
const readableError = await import(pathToFileURL(path.join(tmpDir, 'readableError.mjs')).href);
const vpnHints = await import(pathToFileURL(path.join(tmpDir, 'vpnSubscriptionHints.mjs')).href);
const localTeamUrls = await import(pathToFileURL(path.join(tmpDir, 'localTeamUrls.mjs')).href);
const runningSessions = await import(pathToFileURL(path.join(tmpDir, 'runningSessions.mjs')).href);
const edgeUiState = await import(pathToFileURL(path.join(tmpDir, 'edgeUiState.mjs')).href);

after(() => {
  try {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  } catch {
    // best-effort temp cleanup
  }
});

test('parseInlineYamlValue parses YAML null forms and keeps quoted strings', () => {
  assert.equal(vpnParser.parseInlineYamlValue('null'), null);
  assert.equal(vpnParser.parseInlineYamlValue('Null'), null);
  assert.equal(vpnParser.parseInlineYamlValue('NULL'), null);
  assert.equal(vpnParser.parseInlineYamlValue('~'), null);
  assert.equal(vpnParser.parseInlineYamlValue('"null"'), 'null');
  assert.equal(vpnParser.parseInlineYamlValue("'null'"), 'null');
  assert.equal(vpnParser.parseInlineYamlValue('"~"'), '~');
  assert.equal(vpnParser.parseInlineYamlValue('true'), true);
  assert.equal(vpnParser.parseInlineYamlValue('False'), false);
  assert.equal(vpnParser.parseInlineYamlValue('443'), 443);
  assert.equal(vpnParser.parseInlineYamlValue('"443"'), '443');
});

const multiLineYaml = [
  '# synthetic test fixture, no real credentials',
  'proxies:',
  '  - name: "US-01"',
  '    type: vless',
  '    server: edge.example.com',
  '    port: 443 # inline comment',
  '',
  '    uuid: 11111111-2222-3333-4444-555555555555',
  '    udp: true',
  '    tls: true',
  '    servername: edge.example.com',
  '    sni: null',
  '    skip-cert-verify: false',
  '    client-fingerprint: chrome',
  '    alpn:',
  '      - h2',
  '      - http/1.1',
  '    ws-opts:',
  '      path: /ws',
  '      headers:',
  '        Host: edge.example.com',
  '        User-Agent: "Mozilla/5.0"',
  '    reality-opts:',
  '      public-key: test-public-key',
  '      short-id: "abcd"',
  '    grpc-opts:',
  '      grpc-service-name: svc-name',
  '    flow: "null"',
  '  - {name: "SS-Inline", type: ss, server: 10.0.0.2, port: 8388, cipher: aes-128-gcm, password: "null", udp: false, alpn: [h2]}',
  '  - name: HY2-NoDashIndent',
  '    type: hysteria2',
  '    server: h.example.com',
  '    port: 8443',
  '    sni: edge-sni.example.com',
  '    alpn:',
  '    - h3',
  'proxy-groups:',
  '  - name: PROXY',
  '    type: select',
  '    proxies:',
  '      - US-01',
  'rules:',
  '  - MATCH,DIRECT'
].join('\r\n');

test('parseClashYamlProxies parses multi-line Clash YAML with nested maps/lists and CRLF', () => {
  const nodes = vpnParser.parseClashYamlProxies(multiLineYaml, 'test-group');
  assert.equal(nodes.length, 3);

  const [vless, ss, hy2] = nodes;
  assert.equal(vless.name, 'US-01');
  assert.equal(vless.protocol, 'vless');
  assert.equal(vless.server, 'edge.example.com');
  assert.equal(vless.port, 443);
  assert.equal(vless.group, 'test-group');
  assert.match(vless.uri, /^vless:\/\/edge\.example\.com:443#/);
  assert.equal(vless.uri.includes('11111111'), false);

  const cfg = vless.rawConfig;
  assert.equal(cfg.uuid, '11111111-2222-3333-4444-555555555555');
  assert.equal(cfg.udp, true);
  assert.equal(cfg.tls, true);
  assert.equal(cfg.servername, 'edge.example.com');
  assert.equal(cfg.sni, null);
  assert.equal(cfg['skip-cert-verify'], false);
  assert.equal(cfg['client-fingerprint'], 'chrome');
  assert.deepEqual(cfg.alpn, ['h2', 'http/1.1']);
  assert.deepEqual(cfg['ws-opts'], {
    path: '/ws',
    headers: { Host: 'edge.example.com', 'User-Agent': 'Mozilla/5.0' }
  });
  assert.deepEqual(cfg['reality-opts'], {
    'public-key': 'test-public-key',
    'short-id': 'abcd'
  });
  assert.deepEqual(cfg['grpc-opts'], { 'grpc-service-name': 'svc-name' });
  assert.equal(cfg.flow, 'null');

  assert.equal(ss.name, 'SS-Inline');
  assert.equal(ss.protocol, 'shadowsocks');
  assert.equal(ss.rawConfig.type, 'ss');
  assert.equal(ss.rawConfig.port, 8388);
  assert.equal(ss.rawConfig.password, 'null');
  assert.equal(ss.rawConfig.udp, false);
  assert.deepEqual(ss.rawConfig.alpn, ['h2']);

  assert.equal(hy2.name, 'HY2-NoDashIndent');
  assert.equal(hy2.protocol, 'hysteria2');
  assert.equal(hy2.rawConfig.sni, 'edge-sni.example.com');
  assert.deepEqual(hy2.rawConfig.alpn, ['h3']);

  // proxy-groups / rules must not be parsed as proxy nodes
  assert.equal(nodes.some((n) => n.name === 'PROXY' || n.name === 'MATCH,DIRECT'), false);

  const viaInput = vpnParser.parseVpnInput(multiLineYaml, 'test-group');
  assert.equal(viaInput.length, 3);
  assert.equal(viaInput[0].name, 'US-01');
});

test('parseClashYamlProxies parses inline flow nested objects and scalar types', () => {
  const inlineYaml = [
    'proxies:',
    '  - {name: "Flow-VLESS", type: vless, server: flow.example.com, port: 443, uuid: "11111111-2222-3333-4444-555555555555", tls: true, flow: "null", "skip-cert-verify": false, ws-opts: { path: /ws, headers: { Host: flow.example.com, User-Agent: "Mozilla/5.0" } }, alpn: [h2, "http/1.1"], reality-opts: { public-key: "pub", short-id: "abcd" }}',
    'proxy-groups:',
    '  - name: PROXY',
    '    type: select'
  ].join('\n');
  const nodes = vpnParser.parseClashYamlProxies(inlineYaml, 'flow');
  assert.equal(nodes.length, 1);
  const cfg = nodes[0].rawConfig;
  assert.equal(nodes[0].protocol, 'vless');
  assert.equal(cfg.flow, 'null');
  assert.equal(cfg.tls, true);
  assert.equal(cfg['skip-cert-verify'], false);
  assert.deepEqual(cfg['ws-opts'], {
    path: '/ws',
    headers: { Host: 'flow.example.com', 'User-Agent': 'Mozilla/5.0' }
  });
  assert.deepEqual(cfg.alpn, ['h2', 'http/1.1']);
  assert.deepEqual(cfg['reality-opts'], { 'public-key': 'pub', 'short-id': 'abcd' });
});

test('parseVpnInput keeps URI and base64 subscription parsing intact', () => {
  const uri =
    'vless://11111111-2222-3333-4444-555555555555@edge.example.com:443?security=tls&type=ws&path=%2Fws&host=edge.example.com&sni=edge.example.com#Node-A';
  const direct = vpnParser.parseVpnInput(uri, 'g');
  assert.equal(direct.length, 1);
  assert.equal(direct[0].protocol, 'vless');
  assert.equal(direct[0].server, 'edge.example.com');
  assert.equal(direct[0].port, 443);

  const plain = `${uri}\nss://YWVzLTEyOC1nY206cGFzcw==@198.51.100.7:8388#Node-B`;
  const b64 = Buffer.from(plain, 'utf8').toString('base64');
  const decoded = vpnParser.parseVpnInput(b64, 'g');
  assert.equal(decoded.length, 2);
  assert.equal(decoded[1].protocol, 'shadowsocks');
  assert.equal(decoded[1].port, 8388);
});

test('buildK30ProxyRequestFromVpnNode sanitizes extra, maps udp, preserves nested fields', () => {
  const node = {
    name: 'VLESS-Test',
    protocol: 'vless',
    uri: '',
    rawConfig: {
      name: 'VLESS-Test',
      type: 'vless',
      server: 'edge.example.com',
      port: '443',
      uuid: '11111111-2222-3333-4444-555555555555',
      udp: true,
      flow: 'null',
      sni: 'undefined',
      servername: 'edge.example.com',
      'skip-cert-verify': true,
      'client-fingerprint': 'chrome',
      alpn: ['h2', '', 'null', 'http/1.1'],
      'ws-opts': {
        path: '/ws',
        headers: { Host: 'edge.example.com', 'X-Empty': '', 'X-None': 'None' }
      },
      'reality-opts': { 'public-key': 'test-public-key', 'short-id': 'abcd' },
      emptyStr: '',
      emptyNull: null,
      emptyUndef: undefined,
      literalNone: 'None'
    }
  };
  const req = edgeUtils.buildK30ProxyRequestFromVpnNode(node);
  assert.equal(req.proxyType, 'vless');
  assert.equal(req.server, 'edge.example.com');
  assert.equal(req.port, 443);
  assert.equal(req.udp, true);
  assert.equal('udp' in req.extra, false);
  assert.equal('flow' in req.extra, false);
  assert.equal('sni' in req.extra, false);
  assert.equal('emptyStr' in req.extra, false);
  assert.equal('emptyNull' in req.extra, false);
  assert.equal('emptyUndef' in req.extra, false);
  assert.equal('literalNone' in req.extra, false);
  assert.equal(req.extra.servername, 'edge.example.com');
  assert.equal(req.extra['skip-cert-verify'], true);
  assert.equal(req.extra['client-fingerprint'], 'chrome');
  assert.deepEqual(req.extra.alpn, ['h2', 'http/1.1']);
  assert.deepEqual(req.extra['ws-opts'], {
    path: '/ws',
    headers: { Host: 'edge.example.com' }
  });
  assert.deepEqual(req.extra['reality-opts'], {
    'public-key': 'test-public-key',
    'short-id': 'abcd'
  });
});

test('buildK30ProxyRequestFromVpnNode omits abnormal SNI values', () => {
  for (const bad of ['', '   ', '*.localhost', 'foo.localhost', '*.example.com', 'null', undefined]) {
    const req = edgeUtils.buildK30ProxyRequestFromVpnNode({
      name: 'bad-sni',
      protocol: 'vless',
      uri: '',
      rawConfig: {
        type: 'vless',
        server: 'edge.example.com',
        port: 443,
        uuid: 'test-uuid',
        sni: bad,
        servername: bad
      }
    });
    assert.equal('sni' in (req.extra ?? {}), false);
    assert.equal('servername' in (req.extra ?? {}), false);
  }
});

test('validateK30Sni accepts hostnames and rejects abnormal values', () => {
  assert.equal(edgeUtils.validateK30Sni('edge.example.com'), undefined);
  assert.equal(edgeUtils.validateK30Sni('sub.edge.example.com'), undefined);
  assert.ok(edgeUtils.validateK30Sni(''));
  assert.ok(edgeUtils.validateK30Sni('*.localhost'));
  assert.ok(edgeUtils.validateK30Sni('node.localhost'));
  assert.ok(edgeUtils.validateK30Sni('*.example.com'));
  assert.ok(edgeUtils.validateK30Sni('null'));
  assert.ok(edgeUtils.validateK30Sni('192.0.2.10'));
});

test('buildK30ProxyRequestFromVpnNode keeps VLESS URI TLS/REALITY/WS options', () => {
  const uri =
    'vless://11111111-2222-3333-4444-555555555555@edge.example.com:443?security=reality&type=ws&sni=edge.example.com&insecure=1&alpn=h2%2Chttp%2F1.1&path=%2Fws&host=edge.example.com&fp=chrome&pbk=test-public-key&sid=abcd#VLESS-URI';
  const req = edgeUtils.buildK30ProxyRequestFromVpnNode({
    name: 'VLESS-URI',
    protocol: 'vless',
    uri
  });
  assert.equal(req.proxyType, 'vless');
  assert.equal(req.server, 'edge.example.com');
  assert.equal(req.port, 443);
  assert.equal(req.extra.uuid, '11111111-2222-3333-4444-555555555555');
  assert.equal(req.extra.tls, true);
  assert.equal(req.extra.servername, 'edge.example.com');
  assert.equal(req.extra['skip-cert-verify'], true);
  assert.deepEqual(req.extra.alpn, ['h2', 'http/1.1']);
  assert.deepEqual(req.extra['ws-opts'], {
    path: '/ws',
    headers: { Host: 'edge.example.com' }
  });
  assert.equal(req.extra['client-fingerprint'], 'chrome');
  assert.deepEqual(req.extra['reality-opts'], {
    'public-key': 'test-public-key',
    'short-id': 'abcd'
  });

  const badSni = edgeUtils.buildK30ProxyRequestFromVpnNode({
    name: 'bad-sni-uri',
    protocol: 'vless',
    uri: 'vless://test-uuid@edge.example.com:443?sni=node.localhost&type=tcp#bad'
  });
  assert.equal('servername' in (badSni.extra ?? {}), false);
});

test('transit emits type (not proxyType) for both builders', () => {
  const req = edgeUtils.buildK30ProxyRequestFromVpnNode(
    {
      name: 'Exit',
      protocol: 'socks5',
      uri: '',
      rawConfig: {
        type: 'socks5',
        server: 'exit.example.com',
        port: 1080,
        username: 'test-user',
        password: 'test-pass'
      }
    },
    {
      label: 'Relay',
      protocol: 'socks5',
      host: 'relay.example.com',
      port: 1080,
      username: 'relay-user',
      password: 'relay-pass'
    }
  );
  assert.ok(req.transit);
  assert.equal(req.transit.type, 'socks5');
  assert.equal('proxyType' in req.transit, false);
  assert.equal(req.transit.name, 'Relay');
  assert.equal(req.transit.server, 'relay.example.com');
  assert.equal(req.transit.port, 1080);

  const xi = edgeUtils.buildK30ProxyRequestFromXiyaProxy(
    { label: 'Exit', protocol: 'socks5', host: 'exit.example.com', port: 1080 },
    { label: 'Relay', protocol: 'http', host: 'relay.example.com', port: 8080 }
  );
  assert.ok(xi.transit);
  assert.equal(xi.transit.type, 'http');
  assert.equal('proxyType' in xi.transit, false);
});

test('sanitizeK30Extra strips placeholder strings recursively and keeps false/0', () => {
  const cleaned = edgeUtils.sanitizeK30Extra({
    tilde: '~',
    none: 'None',
    empty: '',
    nul: null,
    undef: undefined,
    flag: false,
    zero: 0,
    nested: { keep: 'ok', drop: 'null', flag: false },
    list: ['~', '', 'null', false, 0, { keep: 1, drop: 'undefined' }]
  });
  assert.deepEqual(cleaned, {
    flag: false,
    zero: 0,
    nested: { keep: 'ok', flag: false },
    list: [false, 0, { keep: 1 }]
  });
});

test('normalizeK30VpnNodeExtra repairs cached malformed ws-opts/headers strings', () => {
  const normalized = edgeUtils.normalizeK30VpnNodeExtra({
    network: 'ws',
    flow: 'null',
    'ws-opts': '{ path: /3021/index',
    headers: '{ Host: sm-kr1.ilovecncertcc.bid } }',
    'skip-cert-verify': true,
    tls: true,
    alpn: ['h2', '~']
  });
  assert.deepEqual(normalized['ws-opts'], {
    path: '/3021/index',
    headers: { Host: 'sm-kr1.ilovecncertcc.bid' }
  });
  assert.equal('headers' in normalized, false);
  assert.equal('flow' in normalized, false);
  assert.equal(normalized.path, '/3021/index');
  assert.equal(normalized['skip-cert-verify'], true);
  assert.deepEqual(normalized.alpn, ['h2']);
});

test('buildK30ProxyRequestFromVpnNode uses repaired VLESS WS fields and VPN transit', () => {
  const exit = {
    name: 'VLESS-WS',
    protocol: 'vless',
    uri: '',
    rawConfig: {
      name: 'VLESS-WS',
      type: 'vless',
      server: 'edge.example.com',
      port: 443,
      uuid: '11111111-2222-3333-4444-555555555555',
      network: 'ws',
      tls: true,
      servername: 'sni.example.com',
      flow: 'null',
      'skip-cert-verify': true,
      'ws-opts': '{ path: /3021/index',
      headers: '{ Host: sm-kr1.ilovecncertcc.bid } }',
      'client-fingerprint': 'chrome'
    }
  };
  const transit = {
    id: 'vpn-hy2',
    name: 'HY2-Relay',
    protocol: 'hysteria2',
    uri: '',
    server: 'relay.example.com',
    port: 8443,
    rawConfig: {
      type: 'hysteria2',
      server: 'relay.example.com',
      port: 8443,
      password: 'relay-secret',
      sni: 'api.push.apple.com',
      'skip-cert-verify': true,
      obfs: 'salamander',
      'obfs-password': 'obfs-secret'
    }
  };
  const req = edgeUtils.buildK30ProxyRequestFromVpnNode(exit, transit);
  assert.deepEqual(req.extra['ws-opts'], {
    path: '/3021/index',
    headers: { Host: 'sm-kr1.ilovecncertcc.bid' }
  });
  assert.equal('flow' in req.extra, false);
  assert.equal(req.extra['skip-cert-verify'], true);
  assert.equal(req.extra['client-fingerprint'], 'chrome');
  assert.ok(req.transit);
  assert.equal(req.transit.type, 'hysteria2');
  assert.equal(req.transit.server, 'relay.example.com');
  assert.equal(req.transit.extra.password, 'relay-secret');
  assert.equal(req.transit.extra.sni, 'api.push.apple.com');
  assert.equal(req.transit.extra['skip-cert-verify'], true);
});

test('socks5/http builders carry account consistently and clear stale auth', () => {
  const withAuth = edgeUtils.buildK30ProxyRequestFromVpnNode({
    name: 'Auth-SOCKS',
    protocol: 'socks5',
    uri: '',
    rawConfig: {
      type: 'socks5',
      server: 'exit.example.com',
      port: 1080,
      username: 'proxy-user',
      password: 'proxy-pass'
    }
  });
  assert.deepEqual(withAuth.extra, {
    username: 'proxy-user',
    account: 'proxy-user',
    password: 'proxy-pass'
  });

  const noAuth = edgeUtils.buildK30ProxyRequestFromVpnNode({
    name: 'NoAuth-SOCKS',
    protocol: 'socks5',
    uri: '',
    rawConfig: {
      type: 'socks5',
      server: 'exit.example.com',
      port: 1080,
      password: 'stale-pass'
    }
  });
  assert.deepEqual(noAuth.extra, { account: '' });

  const xiya = edgeUtils.buildK30ProxyRequestFromXiyaProxy({
    label: 'TH-SOCKS5',
    protocol: 'socks5',
    host: 'exit.example.com',
    port: 1080,
    username: 'proxy-user',
    password: 'proxy-pass'
  });
  assert.equal(xiya.extra.username, 'proxy-user');
  assert.equal(xiya.extra.account, 'proxy-user');
  assert.equal(xiya.extra.password, 'proxy-pass');

  const fromUri = edgeUtils.buildK30ProxyRequestFromVpnNode({
    name: 'URI-SOCKS',
    protocol: 'socks5',
    uri: 'socks5://uri-user:uri-pass@exit.example.com:1080'
  });
  assert.equal(fromUri.proxyType, 'socks5');
  assert.equal(fromUri.server, 'exit.example.com');
  assert.equal(fromUri.port, 1080);
  assert.equal(fromUri.extra.username, 'uri-user');
  assert.equal(fromUri.extra.account, 'uri-user');
  assert.equal(fromUri.extra.password, 'uri-pass');
});

test('computeK30ProxyStatus flags unsupported protocols and missing fields as danger', () => {
  const anytls = edgeUtils.computeK30ProxyStatus(null, {
    protocol: 'anytls',
    proxyRaw: { proxyType: 'anytls', server: 'edge.example.com', port: 443 }
  });
  assert.equal(anytls.state, 'egress_failed');
  assert.equal(anytls.tone, 'danger');
  assert.equal(anytls.label, '当前绑定协议 K30 不支持，必断网，请更换节点');

  const trojan = edgeUtils.computeK30ProxyStatus(null, {
    proxyRaw: { proxyType: 'trojan', server: 'edge.example.com', port: 443 }
  });
  assert.equal(trojan.tone, 'danger');
  assert.equal(trojan.label, '当前绑定协议 K30 不支持，必断网，请更换节点');

  const missingPath = edgeUtils.computeK30ProxyStatus(null, {
    protocol: 'vless',
    proxyRaw: {
      proxyType: 'vless',
      server: 'edge.example.com',
      port: 443,
      uuid: 'test-uuid',
      network: 'ws'
    }
  });
  assert.equal(missingPath.tone, 'danger');
  assert.match(missingPath.label, /缺失必要字段/);

  const valid = edgeUtils.computeK30ProxyStatus(null, {
    protocol: 'vless',
    proxyRaw: {
      proxyType: 'vless',
      server: 'edge.example.com',
      port: 443,
      uuid: 'test-uuid',
      network: 'ws',
      path: '/ws'
    }
  });
  assert.equal(valid.state, 'unprobed');
  assert.equal(valid.tone, 'warning');
});

test('normalizeProxyProbeResult preserves protocol diagnostics and curl exit code', () => {
  const normalized = edgeUtils.normalizeProxyProbeResult({
    control_plane_healthy: true,
    engine_type: 1,
    applied_rev: 0,
    egress_ok: false,
    error_code: 'CURL_EXIT_28',
    curl_exit_code: 28,
    active_protocol: 'anytls',
    protocol_warning: 'unsupported',
    diagnostic: 'engineType=1; curl_exit=28; protocol=anytls'
  });
  assert.ok(normalized);
  assert.equal(normalized.curlExitCode, 28);
  assert.equal(normalized.activeProtocol, 'anytls');
  assert.equal(normalized.protocolWarning, 'unsupported');
  assert.equal(normalized.diagnostic, 'engineType=1; curl_exit=28; protocol=anytls');
});

test('defaultBypassIpsForHost derives /24 only for private LAN IPv4', () => {
  assert.deepEqual(edgeUtils.defaultBypassIpsForHost('http://192.168.1.106:18182'), [
    '192.168.1.0/24'
  ]);
  assert.deepEqual(edgeUtils.defaultBypassIpsForHost('http://10.20.30.40:18182'), [
    '10.20.30.0/24'
  ]);
  assert.deepEqual(edgeUtils.defaultBypassIpsForHost('http://172.16.5.9:18182'), [
    '172.16.5.0/24'
  ]);
  assert.deepEqual(edgeUtils.defaultBypassIpsForHost('http://172.31.255.1'), [
    '172.31.255.0/24'
  ]);
  assert.deepEqual(edgeUtils.defaultBypassIpsForHost('192.168.50.7:18182'), [
    '192.168.50.0/24'
  ]);
  assert.deepEqual(edgeUtils.defaultBypassIpsForHost('http://172.32.0.1'), []);
  assert.deepEqual(edgeUtils.defaultBypassIpsForHost('http://8.8.8.8:18182'), []);
  assert.deepEqual(edgeUtils.defaultBypassIpsForHost('http://localhost:18182'), []);
  assert.deepEqual(edgeUtils.defaultBypassIpsForHost('http://[::1]:18182'), []);
  assert.deepEqual(edgeUtils.defaultBypassIpsForHost(''), []);
});

test('protocol warnings reflect real-device matrix', () => {
  assert.equal(vpnParser.k30ProtocolWarning('anytls')?.level, 'unsupported');
  assert.match(vpnParser.k30ProtocolWarning('anytls')?.message ?? '', /healthy:true/);
  assert.equal(vpnParser.k30ProtocolWarning('trojan')?.level, 'unsupported');
  assert.match(vpnParser.k30ProtocolWarning('trojan')?.message ?? '', /必断网/);
  assert.equal(vpnParser.k30ProtocolWarning('hysteria2'), undefined);
  assert.equal(vpnParser.k30ProtocolWarning('hy2'), undefined);
  assert.equal(vpnParser.k30ProtocolWarning('shadowsocks'), undefined);
  assert.equal(vpnParser.k30ProtocolWarning('vless'), undefined);
  assert.equal(vpnParser.k30ProtocolWarning('socks5'), undefined);

  assert.equal(vpnParser.isK30SupportedProtocol('shadowsocks'), true);
  assert.equal(vpnParser.isK30SupportedProtocol('hysteria2'), true);
  assert.equal(vpnParser.isK30SupportedProtocol('vless'), true);
  assert.equal(vpnParser.isK30SupportedProtocol('trojan'), true);
  assert.equal(vpnParser.isK30SupportedProtocol('anytls'), true);
  assert.equal(vpnParser.getK30ProtocolSupport('anytls').usable, false);
  assert.equal(vpnParser.getK30ProtocolSupport('trojan').usable, false);
  assert.equal(vpnParser.getK30ProtocolSupport('hysteria2').usable, true);
  assert.equal(vpnParser.getK30ProtocolSupport('shadowsocks').usable, true);
  assert.equal(vpnParser.getK30ProtocolSupport('ssr').usable, false);
  assert.equal(vpnParser.isK30ProtocolUsable('anytls'), false);
  assert.equal(vpnParser.isK30ProtocolUsable('vless'), true);
});

test('computeK30ProxyStatus implements three-state proxy status', () => {
  const ok = edgeUtils.computeK30ProxyStatus({
    controlPlaneHealthy: true,
    engineType: 1,
    appliedRev: 0,
    egressOk: true,
    exitIp: '203.0.113.10',
    exitCountry: 'US',
    latencyMs: 42,
    error: null
  });
  assert.equal(ok.state, 'egress_ok');
  assert.equal(ok.tone, 'success');
  assert.equal(ok.label, '已通 · 203.0.113.10 · US · 42ms');
  assert.match(ok.warning ?? '', /legacy 引擎回读/);
  assert.match(ok.warning ?? '', /engineType=1/);

  const unprobed = edgeUtils.computeK30ProxyStatus(null, { engineType: 1, appliedRev: 0 });
  assert.equal(unprobed.state, 'unprobed');
  assert.equal(unprobed.tone, 'warning');
  assert.equal(unprobed.label, '已下发(未拨测)');
  assert.equal(unprobed.warning, 'legacy 引擎回读（engineType=1 / appliedRev=0）');

  const failed = edgeUtils.computeK30ProxyStatus({
    controlPlaneHealthy: true,
    engineType: 1,
    appliedRev: 0,
    egressOk: false,
    exitIp: null,
    latencyMs: 0,
    error: 'EGRESS_TIMEOUT'
  });
  assert.equal(failed.state, 'egress_failed');
  assert.equal(failed.tone, 'danger');
  assert.equal(failed.label, '出网不通 (EGRESS_TIMEOUT)');
});

test('normalizeProxyProbeResult handles camelCase, snake_case and envelopes', () => {
  const direct = edgeUtils.normalizeProxyProbeResult({
    controlPlaneHealthy: true,
    engineType: 1,
    appliedRev: 0,
    egressOk: true,
    exitIp: '198.51.100.5',
    exitCountry: 'US',
    exitCity: 'Los Angeles',
    latencyMs: 12,
    error: null
  });
  assert.ok(direct);
  assert.equal(direct.egressOk, true);
  assert.equal(direct.exitIp, '198.51.100.5');
  assert.equal(direct.engineType, 1);
  assert.equal(direct.appliedRev, 0);
  assert.equal(direct.exitCountry, 'US');
  assert.equal(direct.exitCity, 'Los Angeles');

  const wrapped = edgeUtils.normalizeProxyProbeResult({
    code: 200,
    data: {
      control_plane_healthy: false,
      engine_type: 2,
      applied_rev: 3,
      egress_ok: false,
      error: 'DNS_FAIL'
    }
  });
  assert.ok(wrapped);
  assert.equal(wrapped.egressOk, false);
  assert.equal(wrapped.engineType, 2);
  assert.equal(wrapped.appliedRev, 3);
  assert.equal(wrapped.error, 'DNS_FAIL');

  assert.equal(edgeUtils.normalizeProxyProbeResult({ foo: 1 }), null);
  assert.equal(edgeUtils.normalizeProxyProbeResult(null), null);
});

test('k30ProbeResultFromError preserves structured error code', () => {
  const failure = edgeUtils.k30ProbeResultFromError(
    JSON.stringify({ code: 'HTTP_STATUS', message: 'probe failed', httpStatus: 502 })
  );
  assert.equal(failure.egressOk, false);
  assert.equal(failure.error, 'HTTP_STATUS');
  assert.equal(edgeUtils.computeK30ProxyStatus(failure).label, '出网不通 (HTTP_STATUS)');
});

test('readK30SwapStatus grades swap pressure and keeps zram-safe wording', () => {
  const wrapped = edgeUtils.readK30SwapStatus({
    code: 200,
    data: { swap_percent: 99.8, swap_total: 4095, mem_percent: 80.5 }
  });
  assert.equal(wrapped.percent, 99.8);
  assert.equal(wrapped.memPercent, 80.5);
  assert.equal(wrapped.totalMb, 4095);
  assert.equal(wrapped.level, 'warning');
  assert.equal(
    wrapped.warning,
    'Swap 已满 (4.0 GB) · 内存 80.5%（若为 zram 且出现卡顿，建议优先停掉闲置云机；不建议盲目扩容 zram）'
  );

  const amber = edgeUtils.readK30SwapStatus({
    mem_percent: 80.4,
    swap_percent: 100,
    swap_total: 4095
  });
  assert.equal(amber.level, 'warning');
  assert.equal(
    amber.warning,
    'Swap 已满 (4.0 GB) · 内存 80.4%（若为 zram 且出现卡顿，建议优先停掉闲置云机；不建议盲目扩容 zram）'
  );

  const direct = edgeUtils.readK30SwapStatus({
    swap_percent: 40,
    swap_total: 1024,
    mem_percent: 50
  });
  assert.equal(direct.percent, 40);
  assert.equal(direct.level, 'none');
  assert.equal(direct.warning, null);

  const dangerByMem = edgeUtils.readK30SwapStatus({
    mem_percent: 90,
    swap_percent: 10,
    swap_total: 4095
  });
  assert.equal(dangerByMem.level, 'danger');
  assert.equal(
    dangerByMem.warning,
    '内存压力过高 (90%) 且 Swap 已满 · 建议立即停掉闲置云机避免卡顿或 OOM'
  );

  const dangerByMemAndSwap = edgeUtils.readK30SwapStatus({
    data: { mem_percent: 85, swap_percent: 95, swap_total: 4095 }
  });
  assert.equal(dangerByMemAndSwap.level, 'danger');

  const swapNotHighEnough = edgeUtils.readK30SwapStatus({
    mem_percent: 80,
    swap_percent: 89.9,
    swap_total: 4095
  });
  assert.equal(swapNotHighEnough.level, 'none');
  assert.equal(swapNotHighEnough.warning, null);

  assert.equal(edgeUtils.readK30SwapStatus(null).warning, null);
});

test('readK30StorageInfo distinguishes trial, mounted and pending extra disks', () => {
  const trial = edgeUtils.readK30StorageInfo(
    { code: 200, data: { ssd_total: '', ssd_use: '' } },
    { code: 200, data: { mode: 'trial', mounted: false, root: '/userdata/cbs_lv' } }
  );
  assert.equal(trial.mode, 'trial');
  assert.equal(
    trial.notice,
    '未挂载额外扩展数据盘（当前使用主盘 /userdata/cbs_lv，CBS mode: trial）。'
  );

  const pending = edgeUtils.readK30StorageInfo(
    { ssd_total: '' },
    {
      mode: 'new_ssd',
      mounted: false,
      root: '/userdata/cbs_lv',
      candidate: { model: 'BIWIN 256G', size: '238.5G' }
    }
  );
  assert.equal(pending.tone, 'warning');
  assert.match(pending.notice ?? '', /待挂载的额外扩展数据盘/);
  assert.match(pending.notice ?? '', /BIWIN 256G · 238.5G/);
  assert.match(pending.notice ?? '', /new_ssd/);

  const mounted = edgeUtils.readK30StorageInfo(
    { code: 200, data: { ssd_total: '475356', ssd_use: '9901' } },
    { mode: 'ssd', mounted: true, root: '/container_nswc_lv' }
  );
  assert.equal(mounted.tone, 'success');
  assert.match(mounted.notice ?? '', /额外扩展数据盘已挂载/);
  assert.match(mounted.notice ?? '', /464\.2 GB/);
  assert.match(mounted.notice ?? '', /已用 9\.7 GB/);

  const hardwareOnly = edgeUtils.readK30StorageInfo(
    { data: { ssd_total: '1024', ssd_use: '' } },
    { mode: 'trial', mounted: false }
  );
  assert.equal(hardwareOnly.tone, 'success');
  assert.match(hardwareOnly.notice ?? '', /1\.0 GB/);
});

function deferred() {
  let resolve;
  const promise = new Promise((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

async function flushMicrotasks(rounds = 6) {
  for (let i = 0; i < rounds; i++) {
    await Promise.resolve();
  }
}

test('BoundedProbeQueue caps batch probe concurrency at 2 across 8 tasks', async () => {
  const queue = new edgeUtils.BoundedProbeQueue(2);
  const gates = Array.from({ length: 8 }, () => deferred());
  const started = [];
  let active = 0;
  let maxActive = 0;
  const runs = gates.map((gate, index) =>
    queue.enqueue(
      `host-1\u0000db-${index}`,
      async () => {
        started.push(index);
        active++;
        maxActive = Math.max(maxActive, active);
        await gate.promise;
        active--;
      },
      { token: index + 1 }
    )
  );

  await flushMicrotasks();
  assert.deepEqual(started, [0, 1]);
  assert.equal(active, 2);
  assert.equal(queue.runningCount, 2);
  assert.equal(queue.pendingCount, 6);

  for (let i = 0; i < 8; i++) {
    gates[i].resolve();
    await flushMicrotasks();
  }
  await Promise.all(runs);
  assert.equal(maxActive, 2);
  assert.deepEqual(started, [0, 1, 2, 3, 4, 5, 6, 7]);
  assert.equal(queue.runningCount, 0);
  assert.equal(queue.pendingCount, 0);
});

test('BoundedProbeQueue defaults to concurrency 5 across 10 tasks', async () => {
  const queue = new edgeUtils.BoundedProbeQueue();
  const gates = Array.from({ length: 10 }, () => deferred());
  const started = [];
  let active = 0;
  let maxActive = 0;
  const runs = gates.map((gate, index) =>
    queue.enqueue(
      `host-1\u0000default-${index}`,
      async () => {
        started.push(index);
        active++;
        maxActive = Math.max(maxActive, active);
        await gate.promise;
        active--;
      },
      { token: index + 1 }
    )
  );

  await flushMicrotasks();
  assert.deepEqual(started, [0, 1, 2, 3, 4]);
  assert.equal(active, 5);
  assert.equal(queue.runningCount, 5);
  assert.equal(queue.pendingCount, 5);

  for (let i = 0; i < 10; i++) {
    gates[i].resolve();
    await flushMicrotasks();
  }
  await Promise.all(runs);
  assert.equal(maxActive, 5);
  assert.equal(queue.runningCount, 0);
  assert.equal(queue.pendingCount, 0);
});

test('BoundedProbeQueue starts pending tasks in FIFO order', async () => {
  const queue = new edgeUtils.BoundedProbeQueue(2);
  const gates = [deferred(), deferred(), deferred(), deferred()];
  const started = [];
  const runs = gates.map((gate, index) =>
    queue.enqueue(`key-${index}`, async () => {
      started.push(index);
      await gate.promise;
    })
  );

  await flushMicrotasks();
  assert.deepEqual(started, [0, 1]);
  // Finish the second task first; the next queued task (2) must still start next.
  gates[1].resolve();
  await flushMicrotasks();
  assert.deepEqual(started, [0, 1, 2]);
  gates[0].resolve();
  await flushMicrotasks();
  assert.deepEqual(started, [0, 1, 2, 3]);
  gates[2].resolve();
  gates[3].resolve();
  await Promise.all(runs);
  assert.deepEqual(started, [0, 1, 2, 3]);
});

test('BoundedProbeQueue dedupes same key/token and replaces pending on newer token', async () => {
  const queue = new edgeUtils.BoundedProbeQueue(2);
  const blockers = [deferred(), deferred()];
  const started = [];
  const blockerA = queue.enqueue('blocker-a', async () => {
    await blockers[0].promise;
  });
  const blockerB = queue.enqueue('blocker-b', async () => {
    await blockers[1].promise;
  });
  const first = queue.enqueue(
    'same-key',
    async () => {
      started.push('first');
    },
    { token: 1 }
  );
  const duplicate = queue.enqueue(
    'same-key',
    async () => {
      started.push('duplicate');
    },
    { token: 1 }
  );
  const replacement = queue.enqueue(
    'same-key',
    async () => {
      started.push('replacement');
    },
    { token: 2 }
  );

  await flushMicrotasks();
  assert.deepEqual(started, []);
  blockers[0].resolve();
  await flushMicrotasks();
  assert.deepEqual(started, ['replacement']);
  await Promise.all([first, duplicate, replacement]);
  blockers[1].resolve();
  await Promise.all([blockerA, blockerB]);
});

test('BoundedProbeQueue never runs two tasks for the same key concurrently', async () => {
  const queue = new edgeUtils.BoundedProbeQueue(2);
  const gates = [deferred(), deferred()];
  let activeSameKey = 0;
  let maxSameKey = 0;
  const makeRun = (gate) => async () => {
    activeSameKey++;
    maxSameKey = Math.max(maxSameKey, activeSameKey);
    await gate.promise;
    activeSameKey--;
  };
  const first = queue.enqueue('same-key', makeRun(gates[0]), { token: 1 });
  const second = queue.enqueue('same-key', makeRun(gates[1]), { token: 2 });

  await flushMicrotasks();
  assert.equal(activeSameKey, 1);
  gates[0].resolve();
  await flushMicrotasks();
  gates[1].resolve();
  await Promise.all([first, second]);
  assert.equal(maxSameKey, 1);
});

test('ProbeSequenceGuard discards stale results after newer sequence', () => {
  const guard = new edgeUtils.ProbeSequenceGuard();
  guard.setActiveHost('host-1');
  const first = guard.next('host-1', 'db-1');
  const second = guard.next('host-1', 'db-1');
  assert.ok(second > first);
  assert.equal(guard.isCurrent('host-1', 'db-1', first), false);
  assert.equal(guard.isCurrent('host-1', 'db-1', second), true);

  const invalidated = guard.invalidate('host-1', 'db-1');
  assert.ok(invalidated > second);
  assert.equal(guard.isCurrent('host-1', 'db-1', second), false);
  assert.equal(guard.isCurrent('host-1', 'db-1', invalidated), true);

  const otherDb = guard.next('host-1', 'db-2');
  assert.equal(guard.isCurrent('host-1', 'db-1', invalidated), true);
  assert.equal(guard.isCurrent('host-1', 'db-2', otherDb), true);
});

test('ProbeSequenceGuard discards in-flight results on host switch, including switch back', () => {
  const guard = new edgeUtils.ProbeSequenceGuard();
  guard.setActiveHost('host-a');
  const tokenA = guard.next('host-a', 'db-1');
  assert.equal(guard.isCurrent('host-a', 'db-1', tokenA), true);

  guard.setActiveHost('host-b');
  assert.equal(guard.isCurrent('host-a', 'db-1', tokenA), false);
  const tokenB = guard.next('host-b', 'db-1');
  assert.equal(guard.isCurrent('host-b', 'db-1', tokenB), true);

  guard.setActiveHost('host-a');
  assert.equal(guard.isCurrent('host-a', 'db-1', tokenA), false);
  const tokenA2 = guard.next('host-a', 'db-1');
  assert.ok(tokenA2 > tokenA);
  assert.equal(guard.isCurrent('host-a', 'db-1', tokenA), false);
  assert.equal(guard.isCurrent('host-a', 'db-1', tokenA2), true);
});

test('queued probe results are discarded per stale seq and kept per dbId', async () => {
  const guard = new edgeUtils.ProbeSequenceGuard();
  guard.setActiveHost('host-1');
  const queue = new edgeUtils.BoundedProbeQueue(2);
  const results = {};
  const gates = new Map();
  const tasks = [];

  for (let i = 0; i < 8; i++) {
    const dbId = `db-${i}`;
    const gate = deferred();
    gates.set(dbId, gate);
    const seq = guard.next('host-1', dbId);
    tasks.push(
      queue.enqueue(
        edgeUtils.probeKey('host-1', dbId),
        async () => {
          if (!guard.isCurrent('host-1', dbId, seq)) return;
          await gate.promise;
          if (!guard.isCurrent('host-1', dbId, seq)) return;
          results[dbId] = `ok-${dbId}`;
        },
        { token: seq }
      )
    );
  }

  // Simulate a newer bind/rebind/explicit probe for db-3 while the batch is queued.
  guard.next('host-1', 'db-3');
  for (const gate of gates.values()) gate.resolve();
  await Promise.all(tasks);

  assert.deepEqual(Object.keys(results).sort(), [
    'db-0',
    'db-1',
    'db-2',
    'db-4',
    'db-5',
    'db-6',
    'db-7'
  ]);
});

test('host switch cancels queued probes and discards in-flight results', async () => {
  const guard = new edgeUtils.ProbeSequenceGuard();
  const queue = new edgeUtils.BoundedProbeQueue(2);
  guard.setActiveHost('host-a');
  const results = [];
  const gates = [deferred(), deferred(), deferred()];
  const tasks = [];

  for (let i = 0; i < 3; i++) {
    const seq = guard.next('host-a', `db-${i}`);
    tasks.push(
      queue.enqueue(
        edgeUtils.probeKey('host-a', `db-${i}`),
        async () => {
          if (!guard.isCurrent('host-a', `db-${i}`, seq)) return;
          await gates[i].promise;
          if (!guard.isCurrent('host-a', `db-${i}`, seq)) return;
          results.push(i);
        },
        { token: seq }
      )
    );
  }

  await flushMicrotasks();
  assert.equal(queue.runningCount, 2);
  assert.equal(queue.pendingCount, 1);

  guard.setActiveHost('host-b');
  queue.clearPending();
  for (const gate of gates) gate.resolve();
  await Promise.all(tasks);
  assert.deepEqual(results, []);

  const seqB = guard.next('host-b', 'db-x');
  let applied = false;
  await queue.enqueue(
    edgeUtils.probeKey('host-b', 'db-x'),
    async () => {
      if (!guard.isCurrent('host-b', 'db-x', seqB)) return;
      applied = true;
    },
    { token: seqB }
  );
  assert.equal(applied, true);
});

test('formatReadableError unwraps structured IPC errors and keeps plain messages', () => {
  const payload = JSON.stringify({
    code: 'INVALID_INPUT',
    message: '订阅地址不允许指向回环、未指定或链路本地元数据地址'
  });
  assert.equal(
    readableError.formatReadableError(payload),
    '订阅地址不允许指向回环、未指定或链路本地元数据地址'
  );
  assert.equal(
    readableError.formatReadableError(new Error(payload)),
    '订阅地址不允许指向回环、未指定或链路本地元数据地址'
  );
  assert.equal(readableError.formatReadableError('网络错误'), '网络错误');
  assert.equal(readableError.formatReadableError(''), '操作失败');
  assert.equal(
    readableError.formatReadableError({ error: { message: '嵌套错误' } }),
    '嵌套错误'
  );
  assert.equal(
    readableError.formatReadableError('{"code":"INVALID_INPUT"}'),
    '操作失败'
  );
  assert.equal(
    readableError.formatReadableError(
      JSON.stringify({ code: 'INVALID_INPUT', message: JSON.stringify({ code: 'X', message: '内层错误' }) })
    ),
    '内层错误'
  );
});

test('isK30ImagesEmpty only reports missing images for online hosts', () => {
  assert.equal(edgeUtils.isK30ImagesEmpty({ online: false, images: [] }), false);
  assert.equal(edgeUtils.isK30ImagesEmpty({ online: true, images: [] }), true);
  assert.equal(edgeUtils.isK30ImagesEmpty({ online: true, images: ['img'] }), false);
  assert.equal(edgeUtils.isK30ImagesEmpty(null), false);
});

test('URI parsing populates structured rawConfig for manual VPN nodes', () => {
  const vless = vpnParser.parseVpnInput(
    'vless://11111111-2222-3333-4444-555555555555@edge.example.com:443?security=tls&type=ws&path=%2Fws&host=edge.example.com&sni=edge.example.com#Node-A',
    'manual'
  )[0];
  assert.ok(vless.rawConfig, 'VLESS URI should carry rawConfig');
  assert.equal(vless.rawConfig.type, 'vless');
  assert.equal(vless.rawConfig.server, 'edge.example.com');
  assert.equal(vless.rawConfig.port, 443);
  assert.equal(vless.rawConfig.uuid, '11111111-2222-3333-4444-555555555555');
  assert.equal(vless.rawConfig.tls, true);
  assert.equal(vless.rawConfig.servername, 'edge.example.com');
  assert.deepEqual(vless.rawConfig['ws-opts'], {
    path: '/ws',
    headers: { Host: 'edge.example.com' }
  });
  assert.equal(vpnHints.isLegacyVpnNode(vless), false);

  const hy2 = vpnParser.parseVpnInput(
    'hysteria2://qa-pass@example.com:8443?sni=example.com&insecure=1#HY2',
    'manual'
  )[0];
  assert.equal(hy2.rawConfig.type, 'hysteria2');
  assert.equal(hy2.rawConfig.password, 'qa-pass');
  assert.equal(hy2.rawConfig.sni, 'example.com');
  assert.equal(hy2.rawConfig['skip-cert-verify'], true);

  const socks = vpnParser.parseVpnInput(
    'socks5://qa-user:qa-pass@127.0.0.1:10818#SOCKS',
    'manual'
  )[0];
  assert.equal(socks.rawConfig.type, 'socks5');
  assert.equal(socks.rawConfig.username, 'qa-user');
  assert.equal(socks.rawConfig.account, 'qa-user');
  assert.equal(socks.rawConfig.password, 'qa-pass');

  const http = vpnParser.parseVpnInput(
    'http://qa-user:qa-pass@proxy.example.com:8080#HTTP',
    'manual'
  )[0];
  assert.equal(http.rawConfig.type, 'http');
  assert.equal(http.rawConfig.username, 'qa-user');
  assert.equal(http.rawConfig.password, 'qa-pass');
  assert.equal(http.rawConfig.port, 8080);

  const ss = vpnParser.parseVpnInput(
    'ss://YWVzLTEyOC1nY206cGFzcw==@198.51.100.7:8388#SS',
    'manual'
  )[0];
  assert.equal(ss.rawConfig.type, 'ss');
  assert.equal(ss.rawConfig.cipher, 'aes-128-gcm');
  assert.equal(ss.rawConfig.password, 'pass');

  const ssEncoded = vpnParser.parseVpnInput(
    'ss://aes-128-gcm%3Apass@198.51.100.8:8388#SS-Encoded',
    'manual'
  )[0];
  assert.equal(ssEncoded.rawConfig.cipher, 'aes-128-gcm');
  assert.equal(ssEncoded.rawConfig.password, 'pass');

  const ssBase64Encoded = vpnParser.parseVpnInput(
    'ss://YWVzLTEyOC1nY206cGFzcw%3D%3D@198.51.100.9:8388#SS-Base64-Encoded',
    'manual'
  )[0];
  assert.equal(ssBase64Encoded.rawConfig.cipher, 'aes-128-gcm');
  assert.equal(ssBase64Encoded.rawConfig.password, 'pass');

  const vlessReality = vpnParser.parseVpnInput(
    'vless://11111111-2222-3333-4444-555555555555@edge.example.com:443?security=reality&type=GRPC&serviceName=svc&sni=edge.example.com&pbk=pubkey&sid=abcd&fp=chrome#Reality',
    'manual'
  )[0];
  assert.equal(vlessReality.rawConfig.network, 'grpc');
  assert.deepEqual(vlessReality.rawConfig['grpc-opts'], { 'grpc-service-name': 'svc' });
  assert.equal(vlessReality.rawConfig.tls, true);
  assert.equal(vlessReality.rawConfig['client-fingerprint'], 'chrome');
  assert.deepEqual(vlessReality.rawConfig['reality-opts'], { 'public-key': 'pubkey', 'short-id': 'abcd' });

  const vmessPayload = Buffer.from(
    JSON.stringify({
      v: '2',
      ps: 'VMess-WS',
      add: 'vmess.example.com',
      port: '443',
      id: '11111111-2222-3333-4444-555555555555',
      aid: '0',
      scy: 'auto',
      net: 'WS',
      tls: true,
      host: 'cdn.example.com',
      path: '/vmess',
      sni: ''
    })
  ).toString('base64');
  const vmess = vpnParser.parseVpnInput(`vmess://${vmessPayload}#VMess`, 'manual')[0];
  assert.equal(vmess.rawConfig.type, 'vmess');
  assert.equal(vmess.rawConfig.network, 'ws');
  assert.equal(vmess.rawConfig.tls, true);
  assert.equal(vmess.rawConfig.servername, 'cdn.example.com');
  assert.deepEqual(vmess.rawConfig['ws-opts'], {
    path: '/vmess',
    headers: { Host: 'cdn.example.com' }
  });
});

test('manual VPN subscriptions never advertise a nonexistent refresh action', () => {
  const legacyNode = {
    id: 'legacy-1',
    name: 'Legacy-VLESS',
    protocol: 'vless',
    uri: 'vless://example.com:443',
    group: '手动',
    subscriptionId: 'sub-manual'
  };
  const manualSub = {
    id: 'sub-manual',
    name: '手动',
    url: '',
    updatedAt: 1,
    nodeCount: 1,
    trafficInfo: ''
  };
  const manualHint = vpnHints.getVpnLegacyHint([legacyNode], [manualSub]);
  assert.equal(manualHint.showWarning, true);
  assert.equal(manualHint.refreshableLegacyCount, 0);
  assert.equal(manualHint.refreshableSubscriptions.length, 0);
  assert.equal(manualHint.message.includes('刷新订阅'), false);
  assert.equal(manualHint.message.includes('自动补齐'), false);
  assert.equal(
    vpnHints.vpnSubscriptionSourceLabel(manualSub),
    '本地手动粘贴导入（无远端订阅链接）'
  );
  assert.equal(vpnHints.isLegacyVpnNode(legacyNode), true);

  const urlSub = { ...manualSub, id: 'sub-url', url: 'https://example.com/sub' };
  const urlNode = { ...legacyNode, id: 'legacy-2', subscriptionId: 'sub-url' };
  const urlHint = vpnHints.getVpnLegacyHint([urlNode], [urlSub]);
  assert.equal(urlHint.refreshableLegacyCount, 1);
  assert.equal(urlHint.refreshableSubscriptions.length, 1);
  assert.equal(urlHint.message.includes('刷新订阅后可一键补齐'), true);

  const mixedHint = vpnHints.getVpnLegacyHint([legacyNode, urlNode], [manualSub, urlSub]);
  assert.equal(mixedHint.refreshableLegacyCount, 1);
  assert.equal(mixedHint.refreshableSubscriptions.length, 1);
  assert.equal(mixedHint.message.includes('其中 1 个可通过刷新订阅一键补齐'), true);
  assert.equal(mixedHint.message.includes('其余 1 个节点不属于可刷新订阅'), true);
});

test('loopback Team Server bindHost suppresses LAN and Tailscale addresses', () => {
  const server = {
    bindHost: '127.0.0.1',
    port: 18900,
    networkAddresses: [
      { address: '192.0.2.10', label: 'LAN', kind: 'lan' },
      { address: '100.64.0.5', label: 'Tailscale', kind: 'tailscale' },
      { address: '127.0.0.1', label: 'Loopback', kind: 'loopback' }
    ],
    lanUrls: ['http://192.0.2.10:18900']
  };
  assert.deepEqual(localTeamUrls.cleanLocalTeamLanUrls(server), []);
  assert.equal(localTeamUrls.isLoopbackBindHost('127.0.0.1'), true);
  assert.equal(localTeamUrls.isLoopbackBindHost('localhost'), true);
  assert.equal(localTeamUrls.isLoopbackBindHost('::1'), true);
  assert.equal(localTeamUrls.isLoopbackBindHost('0.0.0.0'), false);

  const shared = localTeamUrls.cleanLocalTeamLanUrls({ ...server, bindHost: '0.0.0.0' });
  assert.deepEqual(shared, [
    { kind: 'lan', label: 'LAN', url: 'http://192.0.2.10:18900' },
    { kind: 'tailscale', label: 'Tailscale', url: 'http://100.64.0.5:18900' }
  ]);

  const specificBind = localTeamUrls.cleanLocalTeamLanUrls({
    ...server,
    bindHost: '192.0.2.44',
    lanUrls: ['http://192.0.2.44:18900']
  });
  assert.deepEqual(specificBind, [
    { kind: 'lan', label: 'http://192.0.2.44:18900', url: 'http://192.0.2.44:18900' }
  ]);
});

test('runningSessionsSignature ignores non-UI fields and detects UI changes', () => {
  const base = [
    {
      profileId: 'p1',
      pid: 101,
      mode: 'manual',
      needsHuman: false,
      cdpPort: 9222,
      startedAt: '2026-12-20T00:00:00Z',
      wsEndpoint: 'ws://old'
    },
    {
      profileId: 'p2',
      pid: 202,
      mode: 'agent',
      needsHuman: true,
      cdpPort: 9223,
      startedAt: '2026-12-20T00:00:01Z',
      wsEndpoint: 'ws://old2'
    }
  ];
  const sameUi = base
    .map((session, index) => ({
      ...session,
      startedAt: '2026-12-20T01:00:00Z',
      wsEndpoint: `ws://new${index}`,
      bridgePort: 5000 + index
    }))
    .reverse();

  assert.equal(
    runningSessions.runningSessionsSignature(base),
    runningSessions.runningSessionsSignature(sameUi)
  );
  assert.equal(runningSessions.areRunningSessionsUiEqual(base, sameUi), true);
  assert.equal(runningSessions.areRunningSessionsUiEqual(base, base.slice(0, 1)), false);
  assert.equal(
    runningSessions.areRunningSessionsUiEqual(base, [
      { ...base[0], needsHuman: true },
      base[1]
    ]),
    false
  );
  assert.equal(
    runningSessions.areRunningSessionsUiEqual(base, [
      { ...base[0], cdpPort: 9333 },
      base[1]
    ]),
    false
  );
  assert.equal(
    runningSessions.areRunningSessionsUiEqual(base, [
      { ...base[0], pid: 999 },
      base[1]
    ]),
    false
  );
  assert.equal(
    runningSessions.areRunningSessionsUiEqual(base, [
      { ...base[0], mode: 'agent' },
      base[1]
    ]),
    false
  );
  assert.equal(
    runningSessions.areRunningSessionsUiEqual(
      [{ ...base[0], cdpPort: null }],
      [{ ...base[0], cdpPort: undefined }]
    ),
    true
  );
});

test('empty thumbnail batches keep reference and auto attempt runs once per host', () => {
  const empty = {};
  assert.equal(edgeUiState.mergeEdgeThumbnails(empty, {}), empty);

  const prev = { edge1: 'data:image/jpeg;base64,AAA' };
  assert.equal(edgeUiState.mergeEdgeThumbnails(prev, {}), prev);
  assert.equal(edgeUiState.mergeEdgeThumbnails(prev, { edge1: prev.edge1 }), prev);

  const merged = edgeUiState.mergeEdgeThumbnails(prev, { edge2: 'data:image/jpeg;base64,BBB' });
  assert.notEqual(merged, prev);
  assert.deepEqual(merged, {
    edge1: prev.edge1,
    edge2: 'data:image/jpeg;base64,BBB'
  });

  assert.equal(edgeUiState.shouldAttemptAutoThumbnails('host-a', null, 2), true);
  assert.equal(edgeUiState.shouldAttemptAutoThumbnails('host-a', 'host-a', 2), false);
  assert.equal(edgeUiState.shouldAttemptAutoThumbnails('host-a', 'host-b', 2), true);
  assert.equal(edgeUiState.shouldAttemptAutoThumbnails('host-a', null, 0), false);
  assert.equal(edgeUiState.shouldAttemptAutoThumbnails('', null, 2), false);

  const hosts = [
    {
      id: 'host-a',
      name: 'A',
      baseUrl: 'http://192.0.2.10:18182',
      note: '',
      isDefault: true,
      shareViaRelay: false,
      mode: 'direct',
      supportsOrderedStream: undefined
    },
    {
      id: 'host-b',
      name: 'B',
      baseUrl: 'relay://shared',
      note: '',
      isDefault: false,
      shareViaRelay: true,
      mode: 'team_relay',
      supportsOrderedStream: true
    }
  ];
  assert.equal(
    edgeUiState.areEdgeHostListsEqual(
      hosts,
      hosts.map((host) => ({ ...host }))
    ),
    true
  );
  assert.equal(
    edgeUiState.areEdgeHostListsEqual(hosts, [
      { ...hosts[0], name: 'A changed' },
      hosts[1]
    ]),
    false
  );
  assert.equal(edgeUiState.selectEdgeActiveHostId('host-b', hosts), 'host-b');
  assert.equal(edgeUiState.selectEdgeActiveHostId('gone', hosts), 'host-a');
});

test('loadHosts is decoupled from notify and init effect only depends on stable loaders', () => {
  const source = fs.readFileSync(
    path.join(desktopRoot, 'src/components/k30/devices/useEdgeInstances.ts'),
    'utf8'
  );
  assert.match(source, /const notifyRef = useRef<EdgeNotify>\(notify\)/);
  assert.match(source, /notifyRef\.current = notify/);
  const start = source.indexOf('const loadHosts = useCallback');
  const end = source.indexOf('const loadOverview = useCallback', start);
  assert.ok(start > 0 && end > start, 'loadHosts block should exist');
  const loadHostsBlock = source.slice(start, end);
  assert.match(loadHostsBlock, /\},\s*\[\s*\]\s*\);/);
  assert.equal(loadHostsBlock.includes('[notify]'), false);
  assert.match(
    source,
    /void loadHosts\(\);\s*\n\s*void loadMeta\(\);\s*\n\s*\},\s*\[loadHosts,\s*loadMeta\]\)/
  );
});

test('App uses stable child callbacks and skips unchanged runningSessions polling', () => {
  const appSource = fs.readFileSync(path.join(desktopRoot, 'src/App.tsx'), 'utf8');
  assert.match(appSource, /const handleViewNotify = useCallback/);
  assert.match(appSource, /const handleOpenRelay = useCallback/);
  assert.match(appSource, /onNotify=\{handleViewNotify\}/);
  assert.match(appSource, /onOpenRelay=\{handleOpenRelay\}/);
  assert.match(appSource, /if \(previous === signature\) return;/);
  assert.match(appSource, /areRunningSessionsUiEqual\(prev\.runningSessions, running\)/);
});

test('EdgeDevicesView has initial loading placeholder and team refresh onboarding', () => {
  const viewSource = fs.readFileSync(
    path.join(desktopRoot, 'src/components/k30/EdgeDevicesView.tsx'),
    'utf8'
  );
  assert.match(viewSource, /if \(initialLoadingHosts && hosts\.length === 0\)/);
  assert.match(viewSource, /正在读取宿主机配置/);
  assert.match(viewSource, /刷新团队共享/);
  assert.match(viewSource, /团队成员无需填写局域网 IP/);
  assert.match(viewSource, /relayHostsInfo\?\.upgradeRequired/);
  assert.match(viewSource, /void autoRefreshThumbnails\(instances\)/);
});

test('EdgeScreenPlayer updates rounded RTT only when value changes', () => {
  const playerSource = fs.readFileSync(
    path.join(desktopRoot, 'src/components/k30/EdgeScreenPlayer.tsx'),
    'utf8'
  );
  assert.match(playerSource, /const relayRttMsRef = useRef<number \| null>\(null\)/);
  assert.match(playerSource, /if \(relayRttMsRef\.current === next\) return;/);
  assert.match(playerSource, /Math\.round\(value\)/);
});

test('formatK30ProxyTag unifies node label, exit IP, latency and status', () => {
  const okProbe = {
    controlPlaneHealthy: true,
    engineType: 2,
    appliedRev: 5,
    egressOk: true,
    exitIp: '203.0.113.10',
    latencyMs: 42.4,
    error: null
  };
  const okStatus = edgeUtils.computeK30ProxyStatus(okProbe);
  assert.equal(
    edgeUtils.formatK30ProxyTag({
      proxyLabel: 'US-Residential-01',
      status: okStatus,
      probe: okProbe
    }),
    'US-Residential-01 · 203.0.113.10 · 42ms · 已通'
  );

  // Long node names stay in a single ordered tag; latency is rounded.
  const longLabel = 'LONG-NODE-NAME-香港-住宅专线-01-very-long-label';
  const longTag = edgeUtils.formatK30ProxyTag({
    proxyLabel: longLabel,
    status: okStatus,
    probe: { ...okProbe, exitIp: '198.51.100.200', latencyMs: 123.6 }
  });
  assert.equal(longTag, `${longLabel} · 198.51.100.200 · 124ms · 已通`);
  assert.equal(longTag.split(' · ').length, 4);

  // Empty exit IP and non-positive latency must use '-' instead of fabricating values.
  assert.equal(
    edgeUtils.formatK30ProxyTag({
      proxyLabel: 'No-IP',
      status: okStatus,
      probe: { ...okProbe, exitIp: '  ', latencyMs: 0 }
    }),
    'No-IP · - · - · 已通'
  );
  assert.equal(
    edgeUtils.formatK30ProxyTag({
      proxyLabel: 'No-Latency',
      status: okStatus,
      probe: { ...okProbe, exitIp: null, latencyMs: Number.NaN }
    }),
    'No-Latency · - · - · 已通'
  );

  // Not probed yet.
  assert.equal(
    edgeUtils.formatK30ProxyTag({
      proxyLabel: 'Unprobed-Node',
      status: edgeUtils.computeK30ProxyStatus(null),
      probe: null
    }),
    'Unprobed-Node · - · - · 未拨测'
  );

  // Failed probe collapses to the concise failed state.
  const failedProbe = {
    ...okProbe,
    egressOk: false,
    exitIp: null,
    latencyMs: 0,
    error: 'EGRESS_TIMEOUT'
  };
  assert.equal(
    edgeUtils.formatK30ProxyTag({
      proxyLabel: 'Failed-Node',
      status: edgeUtils.computeK30ProxyStatus(failedProbe),
      probe: failedProbe
    }),
    'Failed-Node · - · - · 出网不通'
  );
  // Probe-only input (no status object) also derives the failed state safely.
  assert.equal(
    edgeUtils.formatK30ProxyTag({ proxyLabel: 'Failed-Node', probe: failedProbe }),
    'Failed-Node · - · - · 出网不通'
  );

  // Unsupported protocol / config problems keep their fallback label instead of "出网不通".
  const anytlsRaw = { proxyType: 'anytls', server: 'edge.example.com', port: 443 };
  const anytlsProblem = edgeUtils.detectK30ProxyConfigProblem(anytlsRaw, 'anytls');
  assert.ok(anytlsProblem);
  assert.equal(
    edgeUtils.formatK30ProxyTag({
      proxyLabel: 'AnyTLS-Node',
      status: edgeUtils.computeK30ProxyStatus(null, { protocol: 'anytls', proxyRaw: anytlsRaw }),
      probe: null,
      fallbackLabel: anytlsProblem.message
    }),
    `AnyTLS-Node · - · - · ${anytlsProblem.message}`
  );

  // Missing label / unknown state degrade to safe defaults.
  assert.equal(
    edgeUtils.formatK30ProxyTag({ proxyLabel: '   ', status: null, probe: null }),
    '未绑定 · - · - · 未拨测'
  );
  assert.equal(edgeUtils.formatK30ProxyTag({}), '未绑定 · - · - · 未拨测');
  assert.equal(
    edgeUtils.formatK30ProxyTag({
      proxyLabel: 'Unknown-State',
      status: { state: 'mystery' },
      probe: null
    }),
    'Unknown-State · - · - · 未拨测'
  );
});

test('K30 proxy status is green only from verified egress, never control-plane healthy', () => {
  const failed = edgeProxyState.computeK30ProxyStatus({
    controlPlaneHealthy: true,
    engineType: 1,
    appliedRev: 0,
    egressOk: false,
    exitIp: null,
    latencyMs: 10,
    error: 'CURL_EXIT_7',
    status: 'egress_failed'
  });
  assert.notEqual(failed.state, 'egress_ok');
  assert.equal(failed.state, 'egress_failed');

  const unprobed = edgeProxyState.computeK30ProxyStatus(null);
  assert.equal(unprobed.state, 'unprobed');

  const verified = edgeProxyState.computeK30ProxyStatus({
    controlPlaneHealthy: false,
    engineType: 1,
    appliedRev: 0,
    egressOk: true,
    exitIp: '203.0.113.10',
    exitCountry: 'VN',
    latencyMs: 42,
    status: 'egress_verified'
  });
  assert.equal(verified.state, 'egress_ok');
  assert.match(verified.label, /203\.0\.113\.10/);
});

test('K30 geo warnings flag country/timezone/locale mismatch without auto-changing', () => {
  const probe = {
    egressOk: true,
    exitIp: '203.0.113.10',
    exitCountry: 'VN'
  };
  const warnings = edgeProxyState.computeK30GeoWarnings(probe, {
    country: 'SG',
    timezone: 'Asia/Singapore',
    locale: 'zh'
  });
  const codes = warnings.map((warning) => warning.code);
  assert.ok(codes.includes('GEO_COUNTRY_MISMATCH'));
  assert.ok(codes.includes('GEO_TIMEZONE_MISMATCH'));
  assert.ok(codes.includes('GEO_LOCALE_MISMATCH'));
  assert.ok(warnings.every((warning) => warning.message.includes('不会自动修改')));

  const aligned = edgeProxyState.computeK30GeoWarnings(probe, {
    country: 'VN',
    timezone: 'Asia/Ho_Chi_Minh',
    locale: 'vi-VN'
  });
  assert.deepEqual(aligned, []);

  // Failed probes must not trigger geo mismatch noise.
  assert.deepEqual(
    edgeProxyState.computeK30GeoWarnings({ egressOk: false, exitCountry: 'VN' }, {
      country: 'SG',
      timezone: 'Asia/Singapore',
      locale: 'zh'
    }),
    []
  );
});

test('K30 probe normalization parses persisted checkedAt and egress conflicts', () => {
  const probe = edgeProxyState.normalizeProxyProbeResult({
    egressOk: true,
    exitIp: '203.0.113.10',
    exitCountry: 'VN',
    latencyMs: 42,
    checkedAt: '1700000000',
    persisted: true,
    conflicts: [
      {
        kind: 'duplicate_exit_ip',
        severity: 'warning',
        message: 'shared exit',
        endpoints: ['k30:db-1', 'k30:db-2'],
        exitIp: '203.0.113.10'
      }
    ]
  });
  assert.ok(probe);
  assert.equal(probe.egressOk, true);
  assert.equal(probe.checkedAt, 1700000000);
  assert.equal(probe.persisted, true);
  assert.equal(probe.conflicts.length, 1);
  assert.equal(probe.conflicts[0].kind, 'duplicate_exit_ip');
  assert.deepEqual(probe.conflicts[0].endpoints, ['k30:db-1', 'k30:db-2']);
});
