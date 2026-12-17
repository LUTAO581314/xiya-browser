(() => {
  'use strict';
  if (typeof TextMetrics === 'undefined') return;
  const proto = TextMetrics.prototype;
  const fields = [
    'width',
    'actualBoundingBoxLeft',
    'actualBoundingBoxRight',
    'actualBoundingBoxAscent',
    'actualBoundingBoxDescent',
    'fontBoundingBoxAscent',
    'fontBoundingBoxDescent',
    'alphabeticBaseline',
    'hangingBaseline',
    'ideographicBaseline',
    'emHeightAscent',
    'emHeightDescent',
  ];
  const originals = [];
  for (const name of fields) {
    const desc = Object.getOwnPropertyDescriptor(proto, name);
    if (desc && typeof desc.get === 'function' && desc.configurable) {
      originals.push({ name, desc });
    }
  }
  if (!originals.length) return;
  const widthDesc = originals.find((x) => x.name === 'width');
  if (!widthDesc) return;

  let mode = 0; // 0 = not calibrated, 1 = native metrics are sane, 2 = scaled by broken kernel
  let factor = 0;
  let calibrationAttempts = 0;

  const WRONG_THRESHOLD = 0.01;
  const SAMPLE = 'mmmmmmmmmmlli The quick brown fox jumps over the lazy dog 0123456789 '.repeat(3);

  function calibrate() {
    if (calibrationAttempts >= 3) return;
    if (typeof document === 'undefined' || !document.documentElement) return;
    calibrationAttempts += 1;
    let host = null;
    try {
      const canvas = document.createElement('canvas');
      const ctx = canvas.getContext('2d');
      if (!ctx) return;
      ctx.font = '16px sans-serif';
      const metrics = ctx.measureText(SAMPLE);
      const rawWidth = Reflect.apply(widthDesc.desc.get, metrics, []);
      if (typeof rawWidth !== 'number' || !Number.isFinite(rawWidth)) return;

      host = document.createElement('span');
      host.setAttribute('aria-hidden', 'true');
      host.style.cssText = 'all: initial !important; position: fixed !important; left: -100000px !important; top: 0 !important; width: auto !important; height: auto !important; visibility: hidden !important; pointer-events: none !important; white-space: pre !important;';
      const root = host.attachShadow ? host.attachShadow({ mode: 'closed' }) : host;
      const span = document.createElement('span');
      span.style.cssText = 'all: initial !important; display: inline-block !important; white-space: pre !important; font: 16px sans-serif !important;';
      span.textContent = SAMPLE;
      if (root.append) root.append(span); else root.appendChild(span);
      document.documentElement.appendChild(host);
      const domWidth = span.getBoundingClientRect().width;
      host.remove();
      host = null;
      if (!(domWidth > 0)) return;

      const ratio = rawWidth / domWidth;
      if (ratio !== 0 && Number.isFinite(ratio) && Math.abs(ratio) < WRONG_THRESHOLD) {
        factor = ratio;
        mode = 2;
      } else {
        mode = 1;
      }
    } catch (_) {
      mode = 1;
    } finally {
      if (host && host.parentNode) host.parentNode.removeChild(host);
    }
  }

  function getFactor() {
    if (mode === 0) calibrate();
    return mode === 2 ? factor : 1;
  }

  for (const { name, desc } of originals) {
    const wrapped = new Proxy(desc.get, {
      apply(target, thisArg, args) {
        const value = Reflect.apply(target, thisArg, args);
        if (typeof value !== 'number') return value;
        const f = getFactor();
        if (f === 1) return value;
        return (value * (1 + f)) / f;
      },
    });
    try {
      Object.defineProperty(proto, name, {
        get: wrapped,
        set: desc.set,
        enumerable: desc.enumerable,
        configurable: desc.configurable,
      });
    } catch (_) {}
  }
})();
