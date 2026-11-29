#!/usr/bin/env node
const { spawn } = require('node:child_process');
const { constants } = require('node:os');

const target = process.platform + '-' + process.arch;
const pkg = '@luthiraa/xx-' + target;
const program = process.platform === 'win32' ? 'xx.exe' : 'xx';

if (!Object.hasOwn(require('../package.json').optionalDependencies, pkg)) {
  console.error('xx: unsupported platform ' + target);
  process.exit(1);
}

let binary;
try {
  binary = require.resolve(pkg + '/' + program);
} catch {
  console.error('xx: missing native package for ' + target + '. Reinstall with optional dependencies enabled. Linux requires glibc.');
  process.exit(1);
}

const args = process.argv.slice(2);
if (process.platform !== 'win32' && typeof process.execve === 'function') {
  process.execve(binary, [binary, ...args], process.env);
} else {
  const child = spawn(binary, args, { stdio: 'inherit' });
  for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) {
    process.on(signal, () => child.kill(signal));
  }
  child.once('error', (error) => {
    console.error('xx: ' + error.message);
    process.exitCode = 1;
  });
  child.once('exit', (code, signal) => {
    process.exitCode = code ?? (128 + constants.signals[signal]);
  });
}
