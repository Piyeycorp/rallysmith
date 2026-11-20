import { execFile } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { lstat, mkdtemp, realpath, rmdir } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';

const exec = promisify(execFile);
const prefix = 'rallysmith-setup-';
const windows = process.platform === 'win32';
const localWindowsPath = value => typeof value === 'string' && /^[a-z]:[\\/]/i.test(value);

// Directory.CreateDirectory takes the protected descriptor in the create operation.
// A later Set-Acl would leave a window where an inherited ACE could allow writes.
const windowsCreate = String.raw`
$ErrorActionPreference = 'Stop'
$target = $env:RALLYSMITH_SETUP_STAGE
$owner = [Security.Principal.WindowsIdentity]::GetCurrent().User
$trustedOwners = @($owner.Value, 'S-1-5-18', 'S-1-5-32-544')
$trusted = $trustedOwners + 'S-1-3-4'
$installer = 'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464'
$sections = [Security.AccessControl.AccessControlSections]'Owner,Access'

function Read-DirectoryDescriptor([IO.DirectoryInfo] $directory) {
    $attributes = [IO.File]::GetAttributes($directory.FullName)
    if (!($attributes -band [IO.FileAttributes]::Directory) -or
        ($attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Unsafe staging directory' }
    $acl = $directory.GetAccessControl($sections)
    return [Security.AccessControl.RawSecurityDescriptor]::new($acl.GetSecurityDescriptorBinaryForm(), 0)
}

$ancestors = [Collections.Generic.Stack[IO.DirectoryInfo]]::new()
for ($dir = [IO.Directory]::GetParent($target); $null -ne $dir; $dir = $dir.Parent) {
    $ancestors.Push($dir)
}
foreach ($dir in $ancestors) {
    $volumeRoot = $null -eq $dir.Parent
    $descriptor = Read-DirectoryDescriptor $dir
    if ($null -eq $descriptor.DiscretionaryAcl -or
        ($descriptor.Owner.Value -notin $trustedOwners -and !($volumeRoot -and $descriptor.Owner.Value -eq $installer))) {
        throw 'Unsafe staging ancestor owner or ACL'
    }
    # Read and traverse are safe on ancestors. Standard volume ACLs may also
    # permit creation on the root, but must never allow deletion of a child.
    $allowed = 0x1200a9 -bor 0x80000000 -bor 0x20000000
    if ($volumeRoot) { $allowed = $allowed -bor 0x6 }
    foreach ($ace in $descriptor.DiscretionaryAcl) {
        if ($ace -isnot [Security.AccessControl.CommonAce] -or $ace.IsCallback -or
            $ace.AceQualifier -notin @('AccessAllowed', 'AccessDenied')) { throw 'Unsupported staging ancestor ACL' }
        if ($ace.AceQualifier -eq 'AccessAllowed' -and
            !(([int]$ace.AceFlags) -band ([int][Security.AccessControl.AceFlags]::InheritOnly)) -and
            $ace.SecurityIdentifier.Value -notin $trusted -and
            ($ace.AccessMask -band (-bnot $allowed))) { throw 'Unsafe staging ancestor access' }
    }
}

if ([IO.Directory]::Exists($target) -or [IO.File]::Exists($target)) { throw 'Staging directory already exists' }
$security = [Security.AccessControl.DirectorySecurity]::new()
$security.SetOwner($owner)
$security.SetAccessRuleProtection($true, $false)
$inheritance = [Security.AccessControl.InheritanceFlags]'ContainerInherit,ObjectInherit'
$system = [Security.Principal.SecurityIdentifier]::new('S-1-5-18')
$expected = @($owner)
if (!$owner.Equals($system)) { $expected += $system }
foreach ($identity in $expected) {
    $rule = [Security.AccessControl.FileSystemAccessRule]::new($identity, 'FullControl', $inheritance, 'None', 'Allow')
    $security.AddAccessRule($rule)
}
$directory = [IO.Directory]::CreateDirectory($target, $security)
$descriptor = Read-DirectoryDescriptor $directory
if ($descriptor.Owner.Value -ne $owner.Value -or
    !($descriptor.ControlFlags -band [Security.AccessControl.ControlFlags]::DiscretionaryAclProtected) -or
    $null -eq $descriptor.DiscretionaryAcl -or $descriptor.DiscretionaryAcl.Count -ne $expected.Count) {
    throw 'Staging directory was not created with its private ACL'
}
$identities = @()
foreach ($ace in $descriptor.DiscretionaryAcl) {
    if ($ace -isnot [Security.AccessControl.CommonAce] -or $ace.IsCallback -or
        $ace.AceQualifier -ne 'AccessAllowed' -or $ace.AccessMask -ne 0x1f01ff -or
        $ace.AceFlags -ne ([Security.AccessControl.AceFlags]'ContainerInherit,ObjectInherit')) {
        throw 'Staging directory was not created with its private ACL'
    }
    $identities += $ace.SecurityIdentifier.Value
}
if ($owner.Value -notin $identities -or $system.Value -notin $identities) { throw 'Unexpected staging ACL principals' }
`;

async function createWindowsStage(parent) {
  const windowsRoot = process.env.SystemRoot;
  if (!localWindowsPath(parent) || !localWindowsPath(windowsRoot)) throw new Error('Expected a local absolute path.');
  const stage = path.join(parent, prefix + randomUUID());
  const shell = path.join(windowsRoot, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
  await exec(shell, ['-NoLogo', '-NoProfile', '-NonInteractive', '-EncodedCommand',
    Buffer.from(windowsCreate, 'utf16le').toString('base64')], {
    cwd: path.dirname(shell), env: { ...process.env, RALLYSMITH_SETUP_STAGE: stage }, windowsHide: true, timeout: 10_000,
  });
  return stage;
}

async function checkDarwinAcl(directory) {
  const { stdout } = await exec('/bin/ls', ['-lde', directory], { env: { LC_ALL: 'C' }, timeout: 5_000 });
  // macOS extended ACLs can grant access beyond the POSIX mode bits.
  if (stdout.trimEnd().split('\n').slice(1).some(line => !/^\s*\d+: .+ deny /.test(line))) {
    throw new Error('Unexpected macOS ACL on the staging path.');
  }
}

async function createPosixStage(parent) {
  if (!path.isAbsolute(parent)) throw new Error('Expected an absolute path.');
  const root = await realpath(parent);
  const uid = process.geteuid();
  const ancestors = [];
  for (let dir = root; ; dir = path.dirname(dir)) {
    ancestors.unshift(dir);
    if (dir === path.dirname(dir)) break;
  }
  for (const dir of ancestors) {
    const info = await lstat(dir);
    // A root-owned sticky directory such as /tmp protects the existing
    // children of each user from replacement by other accounts.
    const rootSticky = info.uid === 0 && (info.mode & 0o1000) !== 0;
    if (!info.isDirectory() || ![uid, 0].includes(info.uid) || (info.mode & 0o6000) !== 0 ||
        ((info.mode & 0o022) !== 0 && !rootSticky)) throw new Error('Unsafe staging ancestor.');
    if (process.platform === 'darwin') await checkDarwinAcl(dir);
  }
  const stage = await mkdtemp(path.join(root, prefix));
  try {
    const info = await lstat(stage);
    if (!info.isDirectory() || info.uid !== uid || (info.mode & 0o7777) !== 0o700) {
      throw new Error('Staging directory is not account-private.');
    }
    if (process.platform === 'darwin') await checkDarwinAcl(stage);
  } catch (error) {
    await rmdir(stage);
    throw error;
  }
  return stage;
}

export async function createSetupStage({
  temp = tmpdir(),
  fallback = windows ? process.env.LOCALAPPDATA : '/tmp',
} = {}) {
  const create = windows ? createWindowsStage : createPosixStage;
  for (const parent of new Set([temp, fallback])) {
    if (typeof parent !== 'string' || !parent || /[\u0000-\u001f]/.test(parent)) continue;
    try {
      return await create(parent);
    } catch {
      // Try the next protected location. Never stage beneath an unsafe parent.
    }
  }
  throw new Error('Cannot create an account-private npm staging directory. Set TEMP or TMPDIR to a protected local directory.');
}
