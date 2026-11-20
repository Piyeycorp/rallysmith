#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import path from 'node:path';
import { prepareNativeResources, repository } from './prepare-native-resources.mjs';

const args = process.argv.slice(2);
if (!args.length) throw new Error('Usage: node packaging/run-native.mjs CARGO_COMMAND [OPTIONS]');
if (['build', 'test', 'run', 'check', 'clippy'].includes(args[0])) await prepareNativeResources();
const result = spawnSync('cargo', args, { cwd: path.join(repository, 'apps/server'), stdio: 'inherit', windowsHide: true });
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
