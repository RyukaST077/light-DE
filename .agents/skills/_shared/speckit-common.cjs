// speckit-common.cjs
//   Spec Kit のパス解決 / テンプレート解決の共通ロジック。
//   feature-clarify / feature-implement / feature-plan / feature-tasks の
//   各エントリポイントから require して使う。
//
// 【由来 / provenance】
//   元は上流 GitHub Spec Kit の `scripts/bash/common.sh`（同一内容が4スキルに
//   重複コピーされていた 646 行 × 4）と、それを手作業で部分移植した common.ps1
//   （4スキルで内容がバラバラにドリフトしていた）。両者を本モジュール1本に統合した。
//
//   上流とはこの時点でフォークしている。上流の common.sh に変更が入った場合は
//   自動では追随しないため、必要なら意識的に再移植すること。
//
//   移植したのは各エントリポイントが実際に呼んでいる関数のみ:
//     get_feature_paths / resolve_template / check_file / check_dir
//   （およびそれらが内部で使う補助関数）
//   未使用のため意図的に省いたもの:
//     resolve_template_content（プリセット合成戦略・PyYAML 依存, 約221行）
//     get_invoke_separator / format_speckit_command
//   上流の jq → python3 → grep/sed というフォールバック連鎖は、bash に JSON
//   パーサが無いことに由来する。Node では JSON.parse / JSON.stringify で足りる
//   ため、外部コマンド依存ごと削除した（git のみ最終フォールバックで使用）。
//
// Linux / macOS / Windows で同一に動作する。Node 組み込みのみ。

const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');

const isFile = (p) => { try { return fs.statSync(p).isFile(); } catch { return false; } };
const isDir = (p) => { try { return fs.statSync(p).isDirectory(); } catch { return false; } };

// ディレクトリが存在し、かつ空でない（bash の `-d X && -n $(ls -A X)` 相当）
function isNonEmptyDir(p) {
  try {
    return fs.statSync(p).isDirectory() && fs.readdirSync(p).length > 0;
  } catch {
    return false;
  }
}

// .specify ディレクトリを上方向に探してリポジトリルートを特定する。
// Spec Kit プロジェクトの第一のマーカー。
function findSpecifyRoot(startDir) {
  let dir;
  try {
    dir = fs.realpathSync(path.resolve(startDir || process.cwd()));
  } catch {
    return null;
  }
  let prev = null;
  while (true) {
    if (isDir(path.join(dir, '.specify'))) return dir;
    if (dir === prev) break;
    prev = dir;
    const parent = path.dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  return null;
}

// SPECIFY_INIT_DIR による明示的なプロジェクト指定を解決する。
// 厳格に扱う: 存在しない / .specify を含まない場合はエラー。cwd への暗黙
// フォールバックはしない（誤ったプロジェクトへ書き込む事故を防ぐため）。
function resolveSpecifyInitDir(initDir) {
  let root;
  try {
    root = fs.realpathSync(path.resolve(initDir));
    if (!isDir(root)) throw new Error('not a directory');
  } catch {
    throw new Error(
      `ERROR: SPECIFY_INIT_DIR does not point to an existing directory: ${initDir}`
    );
  }
  if (!isDir(path.join(root, '.specify'))) {
    throw new Error(
      `ERROR: SPECIFY_INIT_DIR is not a Spec Kit project (no .specify/ directory): ${root}`
    );
  }
  return root;
}

// リポジトリルートを得る。.specify ディレクトリを最優先する
// （spec-kit がサブディレクトリで初期化されている場合に親リポジトリを
//   誤って使わないようにするため）。
function getRepoRoot() {
  if (process.env.SPECIFY_INIT_DIR) {
    return resolveSpecifyInitDir(process.env.SPECIFY_INIT_DIR);
  }

  const specifyRoot = findSpecifyRoot();
  if (specifyRoot) return specifyRoot;

  // 最終フォールバック: git のトップレベル、無ければカレントディレクトリ。
  // （スクリプト位置からの相対解決は、スキル同梱コピーでは深さが異なり
  //   誤ったディレクトリになるため行わない。）
  try {
    const out = execFileSync('git', ['rev-parse', '--show-toplevel'], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
    if (out) return out;
  } catch {
    /* git 無し or リポジトリ外 */
  }
  return process.cwd();
}

// 現在の feature 名。明示的に設定された状態からのみ取得する。
// 未設定なら空文字を返し、呼び出し側が feature.json 経由で解決する。
function getCurrentBranch() {
  return process.env.SPECIFY_FEATURE || '';
}

// .specify/feature.json の "feature_directory" を読む。
// 見つからない / パースできない場合は空文字（例外は投げない）。
function readFeatureJsonFeatureDirectory(repoRoot) {
  const fj = path.join(repoRoot, '.specify', 'feature.json');
  if (!isFile(fj)) return '';
  try {
    const v = JSON.parse(fs.readFileSync(fj, 'utf8')).feature_directory;
    return typeof v === 'string' && v ? v : '';
  } catch {
    return '';
  }
}

// feature_directory を .specify/feature.json に永続化する。
// 未作成時、または値が変化したときだけ書く。
// 呼び出し側は正規化前の（ユーザ指定そのままの）値を渡すこと。
function persistFeatureJson(repoRoot, featureDirValue) {
  let value = featureDirValue;

  // repoRoot 配下の絶対パスなら相対に変換する。単純な文字列前方一致だと
  // 区切り文字の混在（`C:/...` と `C:\...`）やドライブレターの大小文字差で
  // 一致せず、マシン固有の絶対パスをそのまま書き込んでしまう。win32 の
  // path.relative は大小文字を無視し区切りも正規化して比較するのでそれを使う。
  // repoRoot 外の絶対パスはそのまま保持する（上流 bash 版と同じ）。
  if (path.isAbsolute(value)) {
    const rel = path.relative(repoRoot, value);
    if (rel && rel !== '..' && !rel.startsWith('..' + path.sep) && !path.isAbsolute(rel)) {
      value = rel;
    }
  }

  // 保存形式は常にスラッシュ区切り（上流 bash 版と同じ）。バックスラッシュの
  // まま書くと、同じ feature.json を Linux / macOS で読んだときに壊れる。
  value = value.split(path.sep).join('/');

  if (readFeatureJsonFeatureDirectory(repoRoot) === value) return;

  const specifyDir = path.join(repoRoot, '.specify');
  if (!fs.existsSync(specifyDir)) {
    try { fs.mkdirSync(specifyDir); } catch (e) { if (!e || e.code !== 'EEXIST') throw e; }
  }
  fs.writeFileSync(
    path.join(repoRoot, '.specify', 'feature.json'),
    JSON.stringify({ feature_directory: value }) + '\n',
    'utf8'
  );
}

// feature 関連のパス一式を解決して返す。
//
// options.noPersist: 読み取り専用の呼び出し（check-prerequisites --paths-only 等）で
//   true にする。純粋な解決に feature.json への書き込み副作用を持たせないため
//   （作業ツリーを汚す / ピン留めした値を上書きするのを防ぐ）。
//
// feature ディレクトリの解決優先順位:
//   1. SPECIFY_FEATURE_DIRECTORY 環境変数（明示指定）
//   2. .specify/feature.json の "feature_directory"
//   3. どちらも無ければエラー
function getFeaturePaths(options) {
  const noPersist = !!(options && options.noPersist);
  const repoRoot = getRepoRoot();
  let currentBranch = getCurrentBranch();

  const envDir = process.env.SPECIFY_FEATURE_DIRECTORY;
  let featureDir;

  if (envDir) {
    featureDir = path.isAbsolute(envDir) ? envDir : path.join(repoRoot, envDir);
    // 環境変数が無い将来のセッションでも動くよう永続化する
    // （読み取り専用の呼び出しでは行わない）
    if (!noPersist) persistFeatureJson(repoRoot, envDir);
  } else if (isFile(path.join(repoRoot, '.specify', 'feature.json'))) {
    const fd = readFeatureJsonFeatureDirectory(repoRoot);
    if (!fd) {
      throw new Error(
        'ERROR: Feature directory not found. Set SPECIFY_FEATURE_DIRECTORY or ensure .specify/feature.json contains feature_directory.'
      );
    }
    featureDir = path.isAbsolute(fd) ? fd : path.join(repoRoot, fd);
  } else {
    throw new Error(
      'ERROR: Feature directory not found. Set SPECIFY_FEATURE_DIRECTORY or run the specify command to create .specify/feature.json.'
    );
  }

  // branch のコンテキストが無い場合（SPECIFY_FEATURE 未設定で、
  // SPECIFY_FEATURE_DIRECTORY か feature.json から解決した場合）は、
  // feature ディレクトリ名を識別子として使う。空文字よりは有用なため。
  if (!currentBranch) {
    currentBranch = path.basename(featureDir.replace(/[\\/]+$/, ''));
  }

  return {
    REPO_ROOT: repoRoot,
    CURRENT_BRANCH: currentBranch,
    FEATURE_DIR: featureDir,
    FEATURE_SPEC: path.join(featureDir, 'spec.md'),
    IMPL_PLAN: path.join(featureDir, 'plan.md'),
    TASKS: path.join(featureDir, 'tasks.md'),
    RESEARCH: path.join(featureDir, 'research.md'),
    DATA_MODEL: path.join(featureDir, 'data-model.md'),
    QUICKSTART: path.join(featureDir, 'quickstart.md'),
    CONTRACTS_DIR: path.join(featureDir, 'contracts'),
  };
}

const checkFile = (p, label) => (isFile(p) ? `  ✓ ${label}` : `  ✗ ${label}`);
const checkDir = (p, label) => (isNonEmptyDir(p) ? `  ✓ ${label}` : `  ✗ ${label}`);

// テンプレート名をファイルパスに解決する。優先順位:
//   1. .specify/templates/overrides/
//   2. .specify/presets/<preset-id>/templates/   (.registry の priority 順)
//   3. .specify/extensions/<ext-id>/templates/
//   4. .specify/templates/                        (core)
// 見つからない場合は null。
function resolveTemplate(templateName, repoRoot) {
  const base = path.join(repoRoot, '.specify', 'templates');

  // 優先度1: プロジェクトの override
  const override = path.join(base, 'overrides', `${templateName}.md`);
  if (isFile(override)) return override;

  // 優先度2: インストール済みプリセット（.registry の priority 昇順 = 優先度高）
  const presetsDir = path.join(repoRoot, '.specify', 'presets');
  if (isDir(presetsDir)) {
    let presetIds = null;
    const registry = path.join(presetsDir, '.registry');
    if (isFile(registry)) {
      try {
        const presets = JSON.parse(fs.readFileSync(registry, 'utf8')).presets || {};
        presetIds = Object.entries(presets)
          .filter(([, m]) => !(m && typeof m === 'object' && m.enabled === false))
          .sort((a, b) => {
            const pa = a[1] && typeof a[1] === 'object' && typeof a[1].priority === 'number' ? a[1].priority : 10;
            const pb = b[1] && typeof b[1] === 'object' && typeof b[1].priority === 'number' ? b[1].priority : 10;
            return pa - pb;
          })
          .map(([id]) => id);
      } catch {
        presetIds = null; // registry が壊れている → 無順序スキャンにフォールバック
      }
    }
    if (presetIds === null) {
      presetIds = fs
        .readdirSync(presetsDir, { withFileTypes: true })
        .filter((e) => e.isDirectory())
        .map((e) => e.name)
        .sort();
    }
    for (const id of presetIds) {
      const candidate = path.join(presetsDir, id, 'templates', `${templateName}.md`);
      if (isFile(candidate)) return candidate;
    }
  }

  // 優先度3: 拡張が提供するテンプレート（隠しディレクトリは除外）
  const extDir = path.join(repoRoot, '.specify', 'extensions');
  if (isDir(extDir)) {
    const exts = fs
      .readdirSync(extDir, { withFileTypes: true })
      .filter((e) => e.isDirectory() && !e.name.startsWith('.'))
      .map((e) => e.name)
      .sort();
    for (const ext of exts) {
      const candidate = path.join(extDir, ext, 'templates', `${templateName}.md`);
      if (isFile(candidate)) return candidate;
    }
  }

  // 優先度4: コアテンプレート
  const core = path.join(base, `${templateName}.md`);
  if (isFile(core)) return core;

  return null;
}

// 各エントリポイント共通: getFeaturePaths を呼び、失敗時は上流の bash 版と
// 同じ 2 行のエラー（個別理由 + 共通メッセージ）を出して exit 1 する。
function getFeaturePathsOrExit(options) {
  try {
    return getFeaturePaths(options);
  } catch (e) {
    process.stderr.write(`${e.message}\n`);
    process.stderr.write('ERROR: Failed to resolve feature paths\n');
    process.exit(1);
  }
}

module.exports = {
  isFile,
  isDir,
  isNonEmptyDir,
  findSpecifyRoot,
  resolveSpecifyInitDir,
  getRepoRoot,
  getCurrentBranch,
  readFeatureJsonFeatureDirectory,
  persistFeatureJson,
  getFeaturePaths,
  getFeaturePathsOrExit,
  checkFile,
  checkDir,
  resolveTemplate,
};
