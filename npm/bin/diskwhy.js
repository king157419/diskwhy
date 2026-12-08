#!/usr/bin/env node
// npm 入口：把参数原样交给随包附带的 diskwhy-cli.exe（Rust 编译的命令行，所有逻辑都在里面）。
// 只多管两件事：install-skill / uninstall-skill —— 把给 AI 看的使用说明装进 Claude Code / Codex 的技能目录。
'use strict';

const { spawnSync } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');

const ROOT = path.join(__dirname, '..');
const EXE = path.join(ROOT, 'vendor', 'diskwhy-cli.exe');
const SKILL_SRC = path.join(ROOT, 'skill', 'diskwhy', 'SKILL.md');

// 各家 AI 工具读取用户级技能的目录（父目录存在才装，说明装了那个工具）。
function skillTargets() {
  const home = os.homedir();
  return [
    { name: 'Claude Code', parent: path.join(home, '.claude') },
    { name: 'Codex', parent: path.join(home, '.codex') },
    { name: 'Agents (通用)', parent: path.join(home, '.agents') },
  ].map((t) => ({ ...t, dir: path.join(t.parent, 'skills', 'diskwhy') }));
}

function installSkill() {
  if (!fs.existsSync(SKILL_SRC)) {
    console.error('安装包里缺少技能说明文件：' + SKILL_SRC);
    return 1;
  }
  let n = 0;
  for (const t of skillTargets()) {
    if (!fs.existsSync(t.parent)) continue;
    try {
      fs.mkdirSync(t.dir, { recursive: true });
      fs.copyFileSync(SKILL_SRC, path.join(t.dir, 'SKILL.md'));
      console.log('已装进 ' + t.name + '：' + t.dir);
      n++;
    } catch (e) {
      console.error('装进 ' + t.name + ' 失败：' + e.message);
    }
  }
  if (n === 0) {
    console.log('没找到 Claude Code / Codex 的配置目录，技能说明在这里，可以手动复制：' + SKILL_SRC);
  } else {
    console.log('以后在这些 AI 里说一句「C 盘满了」就会用 DiskWhy。');
  }
  return 0;
}

function uninstallSkill() {
  for (const t of skillTargets()) {
    const f = path.join(t.dir, 'SKILL.md');
    if (!fs.existsSync(f)) continue;
    try {
      fs.rmSync(t.dir, { recursive: true, force: true });
      console.log('已从 ' + t.name + ' 移除：' + t.dir);
    } catch (e) {
      console.error('从 ' + t.name + ' 移除失败：' + e.message);
    }
  }
  return 0;
}

function main() {
  const args = process.argv.slice(2);
  if (process.platform !== 'win32') {
    console.error('DiskWhy 目前只支持 Windows。');
    return 1;
  }
  if (args[0] === 'install-skill') return installSkill();
  if (args[0] === 'uninstall-skill') return uninstallSkill();
  if (!fs.existsSync(EXE)) {
    console.error('找不到 diskwhy-cli.exe（' + EXE + '），安装包可能不完整，请重新安装：npm i -g diskwhy');
    return 1;
  }
  const r = spawnSync(EXE, args, { stdio: 'inherit' });
  if (r.error) {
    console.error('启动 diskwhy-cli.exe 失败：' + r.error.message);
    return 1;
  }
  if (r.status === null) return 1; // 被信号结束
  return r.status;
}

process.exitCode = main();
