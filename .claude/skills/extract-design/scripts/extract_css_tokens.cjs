#!/usr/bin/env node
// extract_css_tokens.cjs
// 指定 URL の HTML と全 CSS を取得し、デザイントークンのインベントリ（頻度表）を出力する。
// 依存: Node 組み込みのみ（curl / grep / sed / awk / sort / uniq 不要）。
//
// 使い方:
//   node extract_css_tokens.cjs <URL> [outfile]
//     <URL>     : 対象ページの URL（必須）
//     [outfile] : 出力先（デフォルト: design-token-inventory.txt）
//
// Linux / macOS / Windows で同一に動作する。
// package.json に "type": "module" があっても CommonJS で動くよう .cjs にしている。

const fs = require('fs');
const http = require('http');
const https = require('https');
const zlib = require('zlib');

const URL_ARG = process.argv[2];
const OUT = process.argv[3] || 'design-token-inventory.txt';
const UA =
  'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36';
const configuredTimeout = Number(process.env.AGENT_CONTAINER_FETCH_TIMEOUT_MS);
const FETCH_TIMEOUT_MS = Number.isSafeInteger(configuredTimeout) && configuredTimeout >= 100
  ? configuredTimeout
  : 30000;

if (!URL_ARG) {
  process.stderr.write('usage: extract_css_tokens.cjs <URL> [outfile]\n');
  process.exit(1);
}

// ---------- 共通ヘルパ ----------

function fetchText(url, redirectCount = 0, deadlineAt = Date.now() + FETCH_TIMEOUT_MS) {
  return new Promise((resolve) => {
    let settled = false;
    let deadline;
    const finish = (value) => {
      if (settled) return;
      settled = true;
      clearTimeout(deadline);
      resolve(value);
    };
    let parsed;
    try { parsed = new URL(url); } catch { finish(null); return; }
    const client = parsed.protocol === 'https:' ? https : parsed.protocol === 'http:' ? http : null;
    if (!client) { finish(null); return; }

    const req = client.get(parsed, {
      headers: {
        'User-Agent': UA,
        'Accept-Encoding': 'gzip, deflate, br',
      },
    }, (res) => {
      const status = res.statusCode || 0;
      if (status >= 300 && status < 400 && res.headers.location && redirectCount < 5) {
        res.resume();
        let redirected;
        try { redirected = new URL(res.headers.location, parsed).toString(); } catch { finish(null); return; }
        fetchText(redirected, redirectCount + 1, deadlineAt).then(finish);
        return;
      }
      if (status < 200 || status >= 300) {
        res.resume();
        finish(null);
        return;
      }
      const chunks = [];
      res.on('data', (chunk) => chunks.push(chunk));
      res.on('end', async () => {
        const body = await decodeContent(Buffer.concat(chunks), res.headers['content-encoding']);
        if (body === null) { finish(null); return; }
        finish({ text: body.toString('utf8'), finalUrl: parsed.toString() });
      });
      res.on('error', () => finish(null));
      res.on('aborted', () => finish(null));
    });
    const remaining = Math.max(1, deadlineAt - Date.now());
    deadline = setTimeout(() => req.destroy(new Error('request deadline exceeded')), remaining);
    req.setTimeout(remaining, () => req.destroy(new Error('request timeout')));
    req.on('error', () => finish(null));
  });
}

function decodeWith(method, body, options) {
  return new Promise((resolve) => {
    method(body, options, (error, decoded) => resolve(error ? null : decoded));
  });
}

async function decodeContent(body, header) {
  const encodings = String(header || '')
    .split(',')
    .map((value) => value.trim().toLowerCase())
    .filter((value) => value && value !== 'identity');
  const supported = new Set(['gzip', 'x-gzip', 'deflate', 'br']);
  // Preserve fetch-compatible behaviour for encodings we did not advertise: expose raw bytes.
  if (encodings.some((encoding) => !supported.has(encoding))) return body;

  let decoded = body;
  for (const encoding of encodings.reverse()) {
    if (encoding === 'gzip' || encoding === 'x-gzip') {
      decoded = await decodeWith(zlib.gunzip, decoded, {
        flush: zlib.constants.Z_SYNC_FLUSH,
        finishFlush: zlib.constants.Z_SYNC_FLUSH,
      });
    } else if (encoding === 'br') {
      decoded = await decodeWith(zlib.brotliDecompress, decoded, {
        flush: zlib.constants.BROTLI_OPERATION_FLUSH,
        finishFlush: zlib.constants.BROTLI_OPERATION_FLUSH,
      });
    } else {
      const deflated = decoded;
      decoded = await decodeWith(zlib.inflate, deflated, {
        flush: zlib.constants.Z_SYNC_FLUSH,
        finishFlush: zlib.constants.Z_SYNC_FLUSH,
      });
      if (decoded === null) {
        decoded = await decodeWith(zlib.inflateRaw, deflated, {
          flush: zlib.constants.Z_SYNC_FLUSH,
          finishFlush: zlib.constants.Z_SYNC_FLUSH,
        });
      }
    }
    if (decoded === null) return null;
  }
  return decoded;
}

// base からの相対 href を絶対 URL に解決する（元実装のケース分岐と同等）
function resolveUrl(base, href) {
  if (/^https?:\/\//i.test(href)) return href;
  if (href.startsWith('//')) return `https:${href}`;
  if (href.startsWith('/')) {
    const m = base.match(/^https?:\/\/[^/]+/);
    return (m ? m[0] : '') + href;
  }
  return `${base.replace(/\/[^/]*$/, '')}/${href}`;
}

// 値の頻度表を作る（`sort | uniq -c | sort -rn | head -n N` 相当）。
// uniq -c の書式（カウントを幅 7 で右寄せ）を踏襲し、さらに全体を 2 スペース字下げする。
function freqTable(values, limit) {
  const counts = new Map();
  for (const v of values) counts.set(v, (counts.get(v) || 0) + 1);
  const rows = [...counts.entries()].map(([v, c]) => ({ v, c }));
  // カウント降順 → 同数は値の降順。`sort -rn` は最終比較で行全体を比べ、-r でそれも反転する
  // ため、同数グループ内は辞書順の逆順になる。その挙動に合わせている。
  rows.sort((a, b) => b.c - a.c || (a.v < b.v ? 1 : a.v > b.v ? -1 : 0));
  return rows.slice(0, limit).map((r) => `  ${String(r.c).padStart(7)} ${r.v}`);
}

const uniqSorted = (arr) => [...new Set(arr)].sort();
const matchAll = (text, re) => text.match(re) || [];
const lower = (s) => s.toLowerCase();

// ---------- 1. HTML 取得 ----------

(async () => {
  const htmlResult = await fetchText(URL_ARG);
  if (!htmlResult) {
    process.stderr.write(`ERROR: HTML の取得に失敗しました: ${URL_ARG}\n`);
    process.exit(1);
  }
  const html = htmlResult.text;
  const htmlBase = htmlResult.finalUrl;

  const cssParts = [];
  const sources = [];

  // ---------- 2. CSS 収集（<style> + <link rel=stylesheet> + @import 1段） ----------

  // inline <style>（元実装同様、改行をスペースに潰してから抽出する）
  const htmlFlat = html.replace(/\n/g, ' ');
  for (const block of matchAll(htmlFlat, /<style[^>]*>[^<]*<\/style>/gi)) {
    cssParts.push(block.replace(/<[^>]*>/g, ''));
  }
  sources.push('(inline <style>)');

  // <link rel=stylesheet>
  const hrefs = [];
  for (const tag of matchAll(htmlFlat, /<link[^>]+>/gi)) {
    if (!/rel\s*=\s*["']?[^"'>]*stylesheet/i.test(tag)) continue;
    const m = tag.match(/href\s*=\s*["']?([^"' >]+)/i);
    if (m) hrefs.push(m[1]);
  }
  for (const href of uniqSorted(hrefs)) {
    const abs = resolveUrl(htmlBase, href);
    const result = await fetchText(abs);
    if (result !== null) {
      cssParts.push(result.text);
      sources.push(abs);
    }
    cssParts.push('');
  }

  // @import を 1 段だけ解決
  let css = cssParts.join('\n');
  const imports = matchAll(css, /@import +(?:url\()?["']?[^"')\s;]+/g).map((s) =>
    s.replace(/@import +(?:url\()?["']?/, '')
  );
  for (const imp of uniqSorted(imports)) {
    const abs = resolveUrl(htmlBase, imp);
    const result = await fetchText(abs);
    if (result !== null) {
      cssParts.push(result.text);
      sources.push(`(import) ${abs}`);
    }
    cssParts.push('');
  }

  // style 属性
  for (const attr of matchAll(html, /style="[^"]+"/g)) {
    cssParts.push(attr.replace(/^style="/, '').replace(/"$/, ';'));
  }

  css = cssParts.join('\n');
  const cssBytes = Buffer.byteLength(css, 'utf8');

  // ---------- 3. インベントリ生成 ----------

  const COLOR_RE = /#[0-9a-fA-F]{3,8}|rgba?\([^)]+\)|hsla?\([^)]+\)|oklch\([^)]+\)/g;

  // プロパティ値の頻度表（count_prop 相当）
  function countProp(propRe, limit) {
    const re = new RegExp(`(?:${propRe})\\s*:\\s*[^;}{]+`, 'gi');
    const vals = matchAll(css, re).map((s) => lower(s.replace(/^[^:]+:\s*/, '')).replace(/\s+$/, ''));
    return freqTable(vals, limit);
  }

  const out = [];
  const push = (...xs) => out.push(...xs);

  push('== meta ==');
  push(`url: ${URL_ARG}`);
  push(`fetched_at: ${new Date().toISOString().replace(/\.\d+Z$/, '')}`);
  push(`stylesheets: ${sources.length}`);
  push(...sources.map((s) => `  - ${s}`));
  push(`css_bytes: ${cssBytes}`);
  if (cssBytes < 5000) {
    push(
      'WARNING: CSS が非常に少ない。JS レンダリング（SPA）の可能性。Playwright フォールバックを検討すること。'
    );
  }
  push('');

  push('== google_fonts (from HTML <link>) ==');
  {
    const fonts = uniqSorted(
      matchAll(html, /fonts\.googleapis\.com\/css2?\?family=[^&"' >]+/g).map((s) =>
        s.replace(/.*family=/, '').replace(/\+/g, ' ').replace(/%20/g, ' ')
      )
    );
    push(...(fonts.length ? fonts.map((f) => `  - ${f}`) : ['  (none)']));
  }
  push('');

  push('== css_variables (--name: value) ==');
  {
    const vars = uniqSorted(
      matchAll(css, /--[a-zA-Z0-9_-]+\s*:\s*[^;}{]+/g).map((s) => s.replace(/\s+/g, ' '))
    ).slice(0, 120);
    push(...(vars.length ? vars.map((v) => `  ${v}`) : ['  (none)']));
  }
  push('');

  push('== colors_by_property (property | color x count) ==');
  {
    const decls = matchAll(
      css,
      /(?:background(?:-color)?|color|border(?:-[a-z]+)*-color|border|outline|fill|stroke|box-shadow|accent-color)\s*:\s*[^;}{]+/gi
    ).map(lower);
    const pairs = [];
    for (const d of decls) {
      let prop = d.slice(0, d.indexOf(':')).replace(/\s/g, '');
      if (prop.startsWith('border')) prop = 'border';
      if (prop.startsWith('background')) prop = 'background';
      const rest = d.slice(d.indexOf(':') + 1);
      for (const c of matchAll(rest, COLOR_RE)) pairs.push(`${prop} | ${c}`);
    }
    push(...freqTable(pairs, 80));
  }
  push('');

  push('== all_colors ==');
  push(...freqTable(matchAll(css, COLOR_RE).map(lower), 60));
  push('');

  const sections = [
    ['font_family', 'font-family', 20],
    ['font_size', 'font-size', 30],
    ['font_weight', 'font-weight', 15],
    ['line_height', 'line-height', 20],
    ['letter_spacing', 'letter-spacing', 15],
    ['border_radius', 'border-radius', 25],
    ['box_shadow', 'box-shadow', 20],
    ['max_width', 'max-width', 20],
  ];
  for (const [label, prop, limit] of sections) {
    push(`== ${label} ==`);
    push(...countProp(prop, limit));
    push('');
  }

  push('== spacing_values (padding/margin/gap) ==');
  {
    const decls = matchAll(css, /(?:padding|margin|gap|row-gap|column-gap)(?:-[a-z]+)?\s*:\s*[^;}{]+/gi);
    const vals = [];
    for (const d of decls) for (const v of matchAll(d, /[0-9]+(?:\.[0-9]+)?(?:px|rem|em)/g)) vals.push(lower(v));
    push(...freqTable(vals, 40));
  }
  push('');

  push('== hover_effects (transform/shadow near :hover) ==');
  {
    const flat = css.replace(/\n/g, ' ');
    const rules = matchAll(flat, /:hover[^{]*\{[^}]*\}/g)
      .filter((r) => /transform|box-shadow|translate/i.test(r))
      .map((r) => r.replace(/\s+/g, ' ').slice(0, 160))
      .slice(0, 15);
    push(...(rules.length ? rules.map((r) => `  ${r}`) : ['  (none)']));
  }

  fs.writeFileSync(OUT, out.join('\n') + '\n', 'utf8');
  process.stdout.write(
    `inventory written: ${OUT} (${cssBytes} bytes of CSS from ${sources.length} sources)\n`
  );
})();
