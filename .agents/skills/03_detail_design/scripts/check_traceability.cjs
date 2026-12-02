#!/usr/bin/env node
// 詳細設計のトレーサビリティチェック
//
// 機能一覧（05_Feature_List.md）に登場する ID（FNC/SCR/RPT/IF/BAT）が
// docs/02_Detailed_Design/ 配下の詳細設計でカバーされているかを検証する。
//
// 使い方:
//   node check_traceability.cjs [docsルート]   # デフォルト: ./docs
//
// 終了コード: 0=全カバー, 1=未カバーIDあり, 2=入力ファイル不足
//
// Linux / macOS / Windows で同一に動作する。Node 組み込みのみ（grep / wc 不要）。
// package.json に "type": "module" があっても CommonJS で動くよう .cjs にしている。

const fs = require('fs');
const path = require('path');

const docsRoot = process.argv[2] || './docs';
const featureList = path.join(docsRoot, '01_Project_Design/05_Feature_List.md');
const detailDir = path.join(docsRoot, '02_Detailed_Design');

const isFile = (p) => fs.existsSync(p) && fs.statSync(p).isFile();
const isDir = (p) => fs.existsSync(p) && fs.statSync(p).isDirectory();

if (!isFile(featureList)) {
  process.stderr.write(`ERROR: 機能一覧が見つかりません: ${featureList}\n`);
  process.exit(2);
}
if (!isDir(detailDir)) {
  process.stderr.write(`ERROR: 詳細設計ディレクトリが見つかりません: ${detailDir}\n`);
  process.exit(2);
}

// BOM を除去し CRLF を正規化して読む（プラットフォーム間で一致させるため）
const readText = (p) => fs.readFileSync(p, 'utf8').replace(/^﻿/, '').replace(/\r\n/g, '\n');

// detailDir 配下の *.md を再帰収集（出力順を安定させるためソート）
function collectMd(dir) {
  const out = [];
  for (const e of fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1))) {
    const full = path.join(dir, e.name);
    if (e.isDirectory()) out.push(...collectMd(full));
    else if (e.isFile() && e.name.endsWith('.md')) out.push(full);
  }
  return out;
}

const featureText = readText(featureList);
const detailFiles = collectMd(detailDir);
const allDetailText = detailFiles.map(readText).join('\n');

let missingTotal = 0;
const lines = [];
const say = (s) => lines.push(s);

// 機能一覧から ID を抽出（重複除去 + 辞書順ソート = sort -u 相当）
function getIds(prefix) {
  const m = featureText.match(new RegExp(`${prefix}-[0-9]+`, 'g')) || [];
  return [...new Set(m)].sort();
}

// --- 1. ID カバレッジ：機能一覧の各IDが詳細設計のどこかで参照されているか ---
function checkCoverage(prefix, label) {
  const ids = getIds(prefix);
  if (ids.length === 0) return;

  // 境界判定は JS の \b（ASCII 語境界）を意図的に採用する。ID が日本語の文に
  // 直接隣接する場合（例:「画面SCR-1は共通」）も参照ありとみなす。UTF-8
  // ロケールの grep -E "\b..\b" は漢字等を語構成文字として扱うため未参照と
  // 判定していたが、ID への言及であることに変わりはなく、こちらを正とする。
  // （grep 版はロケール依存で結果が変わっていた。本判定はロケール非依存。
  //   なお SCR-1 が SCR-12 に誤マッチしないことは両実装で共通に保証される。）
  const missing = ids.filter((id) => !new RegExp(`\\b${id}\\b`).test(allDetailText));

  const total = ids.length;
  if (missing.length === 0) {
    say(`OK   ${label} (${prefix}): ${total}/${total} カバー済み`);
  } else {
    say(`NG   ${label} (${prefix}): ${total - missing.length}/${total} カバー — 未参照: ${missing.join(' ')}`);
    missingTotal += missing.length;
  }
}

say('=== IDカバレッジ（機能一覧 → 詳細設計） ===');
checkCoverage('FNC', '機能');
checkCoverage('SCR', '画面');
checkCoverage('RPT', '帳票');
checkCoverage('IF', 'インターフェース');
checkCoverage('BAT', 'バッチ');

// --- 2. 個別ファイル存在チェック：SCR/IF はIDごとに個別ファイルがあるはず ---
say('');
say('=== 個別ファイル存在チェック ===');
function checkFiles(prefix, dir, label) {
  const ids = getIds(prefix);
  if (ids.length === 0) return;
  const sub = path.join(detailDir, dir);
  if (!isDir(sub)) {
    say(`WARN ${label}: ${sub} が存在しません`);
    return;
  }
  const entries = fs.readdirSync(sub, { withFileTypes: true }).filter((e) => e.isFile()).map((e) => e.name);
  for (const id of ids) {
    if (!entries.some((n) => n.startsWith(`${id}_`) && n.endsWith('.md'))) {
      say(`NG   ${label}: ${id} の個別ファイル（${dir}/${id}_*.md）がありません`);
      missingTotal += 1;
    }
  }
  say(`OK   ${label}: 個別ファイルチェック完了`);
}
checkFiles('SCR', '07_Screen_Design', '画面詳細');
checkFiles('IF', '08_Interface_Design', 'IF詳細');

// --- 3. 共通仕様ファイルの存在チェック ---
say('');
say('=== 共通仕様ファイル ===');
for (const f of [
  '06_Data_Design/00_Data_Common.md',
  '07_Screen_Design/00_Screen_Common.md',
  '08_Interface_Design/00_Interface_Common.md',
  '11_Module_Design/00_Module_Common.md',
]) {
  if (isFile(path.join(detailDir, f))) {
    say(`OK   ${f}`);
  } else {
    say(`NG   ${f} がありません`);
    missingTotal += 1;
  }
}

// --- 4. 未決事項（TBD）の検出 ---
say('');
say('=== 未決事項（TBD） ===');
const tbd = [];
for (const df of detailFiles) {
  // grep -rn 相当。パスは docsルート起点の相対 + スラッシュ区切りで固定する
  const rel = path.relative(process.cwd(), df).split(path.sep).join('/');
  readText(df).split('\n').forEach((ln, i) => {
    if (ln.includes('TBD')) tbd.push(`${rel}:${i + 1}:${ln}`);
  });
}
if (tbd.length > 0) {
  say(`WARN TBD が ${tbd.length} 件残っています:`);
  for (const t of tbd.slice(0, 20)) say(t);
} else {
  say('OK   TBD なし');
}

say('');
say(missingTotal > 0 ? `RESULT: NG（未カバー/欠落 ${missingTotal} 件）` : 'RESULT: OK（全IDカバー済み）');

process.stdout.write(lines.join('\n') + '\n');
// process.exit() は stdout の flush を待たないため、Linux でパイプ先に渡すと
// 出力が 64KiB で切り捨てられ RESULT 行が失われることがある。exitCode への
// 代入なら書き込み完了後に自然終了する。
process.exitCode = missingTotal > 0 ? 1 : 0;
