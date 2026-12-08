// 打 npm 包前的准备：把编译好的 diskwhy-cli.exe、给 AI 看的技能说明、LICENSE 放进 npm/，
// 并把 npm/package.json 的版本号同步成 Cargo.toml 里的 workspace 版本。
//
//   cargo build -p diskwhy-cli --release
//   node scripts/prepare-npm.mjs          # 然后：cd npm && npm pack / npm publish
//
// 可选参数：--exe <路径> 指定别处编译好的 exe；--version <x.y.z> 覆盖版本号（发版时用 tag 的版本）。
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const repo = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const npmDir = join(repo, 'npm');

function arg(name) {
  const i = process.argv.indexOf(name);
  return i > 0 ? process.argv[i + 1] : undefined;
}

function workspaceVersion() {
  const toml = readFileSync(join(repo, 'Cargo.toml'), 'utf8');
  const sec = toml.split(/^\[workspace\.package\]\s*$/m)[1] ?? '';
  const m = sec.match(/^version\s*=\s*"([^"]+)"/m);
  if (!m) throw new Error('Cargo.toml 里找不到 [workspace.package] version');
  return m[1];
}

function copy(from, to) {
  if (!existsSync(from)) throw new Error('缺少文件：' + from);
  mkdirSync(dirname(to), { recursive: true });
  copyFileSync(from, to);
  console.log('  ' + from + '  →  ' + to);
}

const exe = resolve(arg('--exe') ?? join(repo, 'target', 'release', 'diskwhy-cli.exe'));
let version = arg('--version') ?? workspaceVersion();
version = version.replace(/^v/, '');

copy(exe, join(npmDir, 'vendor', 'diskwhy-cli.exe'));
copy(join(repo, 'docs', 'agent-skill', 'diskwhy', 'SKILL.md'), join(npmDir, 'skill', 'diskwhy', 'SKILL.md'));
copy(join(repo, 'LICENSE'), join(npmDir, 'LICENSE'));

const pkgPath = join(npmDir, 'package.json');
const pkg = JSON.parse(readFileSync(pkgPath, 'utf8'));
pkg.version = version;
writeFileSync(pkgPath, JSON.stringify(pkg, null, 2) + '\n');
console.log('npm/package.json 版本 = ' + version);
