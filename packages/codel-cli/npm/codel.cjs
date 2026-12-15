#!/usr/bin/env node
'use strict';

const { spawnSync } = require('node:child_process');
const platform = process.platform + '-' + process.arch;
const name = '@corint/codel-cli-' + platform;
const manifest = require('./package.json');

function fail(message) {
  console.error('codel: ' + message);
  process.exit(1);
}

if (!manifest.optionalDependencies[name]) {
  fail('Unsupported platform ' + platform + '. Use macOS or Linux (glibc) on x64 or ARM64.');
}

let executable;
try {
  executable = require.resolve(name + '/codel');
  if (require(name + '/package.json').version !== manifest.version) {
    fail('Mismatched ' + name + ' version. Reinstall @corint/codel-cli.');
  }
} catch {
  fail('Missing ' + name + '. On a supported system, reinstall with npm install -g --include=optional @corint/codel-cli.');
}

const result = spawnSync(executable, process.argv.slice(2), { stdio: 'inherit' });
if (result.error) fail(result.error.message);
if (result.signal) process.kill(process.pid, result.signal);
else process.exitCode = result.status;
