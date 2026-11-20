import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { chmod, lstat, mkdir, readdir, rm, symlink, writeFile } from 'node:fs/promises';
import path from 'node:path';
import test from 'node:test';
import { createSetupStage } from '../setup-stage.mjs';

const windows = process.platform === 'win32';

function powershell(target, script) {
  const shell = path.join(process.env.SystemRoot, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
  return execFileSync(shell, ['-NoLogo', '-NoProfile', '-NonInteractive', '-EncodedCommand',
    Buffer.from("$ErrorActionPreference = 'Stop'\n$ProgressPreference = 'SilentlyContinue'\n" + script, 'utf16le').toString('base64')], {
    encoding: 'utf8', env: { ...process.env, RALLYSMITH_STAGE_FIXTURE: target }, windowsHide: true, timeout: 5_000,
  });
}

test('setup staging creates unique directories with account-private access', async t => {
  const first = await createSetupStage();
  t.after(() => rm(first, { recursive: true, force: true }));
  const second = await createSetupStage();
  t.after(() => rm(second, { recursive: true, force: true }));
  assert.notEqual(first, second);
  assert.deepEqual(await readdir(first), []);
  const child = path.join(first, 'fixture.txt');
  await writeFile(child, 'synthetic setup fixture');
  if (!windows) {
    const info = await lstat(first);
    assert.equal(info.uid, process.geteuid());
    assert.equal(info.mode & 0o7777, 0o700);
    return;
  }
  const result = JSON.parse(powershell(first, `
    $directory = [IO.Directory]::GetAccessControl($env:RALLYSMITH_STAGE_FIXTURE)
    $file = [IO.File]::GetAccessControl([IO.Path]::Combine($env:RALLYSMITH_STAGE_FIXTURE, 'fixture.txt'))
    $user = [Security.Principal.WindowsIdentity]::GetCurrent().User
    $sid = [Security.Principal.SecurityIdentifier]
    ConvertTo-Json -Compress @{
      protected = $directory.AreAccessRulesProtected
      owned = $directory.GetOwner($sid).Equals($user)
      expected = @($user.Value, 'S-1-5-18')
      directory = @($directory.GetAccessRules($true, $true, $sid) | ForEach-Object { $_.IdentityReference.Value })
      file = @($file.GetAccessRules($true, $true, $sid) | ForEach-Object { $_.IdentityReference.Value })
    }
  `));
  assert.equal(result.protected, true);
  assert.equal(result.owned, true);
  assert.deepEqual(new Set(result.directory), new Set(result.expected));
  assert.deepEqual(new Set(result.file), new Set(result.expected));
});

test('setup staging checks every ancestor and uses only a protected fallback', async t => {
  const root = await createSetupStage();
  t.after(() => rm(root, { recursive: true, force: true }));
  const shared = path.join(root, 'shared');
  const leaf = path.join(shared, 'leaf');
  await mkdir(leaf, { recursive: true });
  if (windows) {
    powershell(shared, `
      $path = $env:RALLYSMITH_STAGE_FIXTURE
      $acl = [IO.Directory]::GetAccessControl($path)
      $everyone = [Security.Principal.SecurityIdentifier]::new('S-1-1-0')
      $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new($everyone, 'Modify', 'Allow'))
      [IO.Directory]::SetAccessControl($path, $acl)
    `);
  } else {
    await chmod(shared, 0o777);
  }
  await assert.rejects(createSetupStage({ temp: leaf, fallback: null }), /account-private npm staging directory/);
  assert.deepEqual(await readdir(leaf), []);
  const fallback = await createSetupStage({ temp: leaf, fallback: root });
  assert.equal(path.dirname(fallback), root);
});

test('Windows setup staging rejects a reparse-point ancestor', { skip: !windows }, async t => {
  const root = await createSetupStage();
  t.after(() => rm(root, { recursive: true, force: true }));
  const safe = path.join(root, 'safe');
  await mkdir(path.join(safe, 'nested'), { recursive: true });
  const alias = path.join(root, 'alias');
  await symlink(safe, alias, 'junction');
  await assert.rejects(createSetupStage({ temp: path.join(alias, 'nested'), fallback: null }),
    /account-private npm staging directory/);
  assert.deepEqual(await readdir(path.join(safe, 'nested')), []);
});
