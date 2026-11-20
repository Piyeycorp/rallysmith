import { createHash } from 'node:crypto';
import { readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { crc32, deflateRawSync } from 'node:zlib';
import { noticeFiles } from './prepare-npm.mjs';

// MCPB accepts an unsigned ZIP. These release entries fit in a standard single-disk ZIP.
function zip(entries) {
  const contents = [];
  const directory = [];
  let offset = 0;
  let directorySize = 0;
  for (const [filename, bytes] of entries) {
    const name = Buffer.from(filename);
    const compressed = deflateRawSync(bytes);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50);
    local.writeUInt16LE(20, 4); // ZIP 2.0
    local.writeUInt16LE(8, 8); // Deflate
    local.writeUInt16LE(0x21, 12); // January 1, 1980
    local.writeUInt32LE(crc32(bytes), 14);
    local.writeUInt32LE(compressed.length, 18);
    local.writeUInt32LE(bytes.length, 22);
    local.writeUInt16LE(name.length, 26);

    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50);
    central.writeUInt16LE(20, 4);
    local.copy(central, 6, 4); // Version needed through extra-field length
    central.writeUInt32LE(offset, 42);
    contents.push(local, name, compressed);
    directory.push(central, name);
    offset += local.length + name.length + compressed.length;
    directorySize += central.length + name.length;
  }

  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50);
  end.writeUInt16LE(entries.length, 8);
  end.writeUInt16LE(entries.length, 10);
  end.writeUInt32LE(directorySize, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...contents, ...directory, end]);
}

export async function packClaudeReview({ out, rootDirectory, platformDirectory, version, executable }) {
  const name = 'rallysmith-review';
  const entryPoint = 'bin/rallysmith.exe';
  const icon = 'assets/rallysmith-icon.png';
  const manifest = {
    manifest_version: '0.3',
    name,
    display_name: 'Rallysmith Review',
    version,
    description: 'Show and record owner decisions on Rallysmith approval cards in Claude Desktop.',
    author: { name: 'Piyeycorp' },
    icon,
    server: {
      type: 'binary',
      entry_point: entryPoint,
      mcp_config: {
        command: '${__dirname}/bin/rallysmith.exe',
        args: ['claude-review', '--mailbox-dir', '${user_config.mailbox_folder}'],
      },
    },
    user_config: {
      mailbox_folder: {
        type: 'directory',
        title: 'Mailbox folder',
        description: 'Choose the same Rallysmith mailbox folder as Claude Code. Leave blank to use your normal mailbox.',
        required: false,
      },
    },
    compatibility: { platforms: ['win32'] },
  };
  const entries = [
    ['manifest.json', Buffer.from(JSON.stringify(manifest, null, 2) + '\n')],
    [entryPoint, executable],
    [icon, await readFile(path.join(rootDirectory, icon))],
    ...await Promise.all(['LICENSE', ...noticeFiles].map(async file => [
      file, await readFile(path.join(platformDirectory, file)),
    ])),
  ];
  const bytes = zip(entries);
  const claudeReviewBundle = path.join(out, `${name}-${version}-win32-x64.mcpb`);
  await writeFile(claudeReviewBundle, bytes, { flag: 'wx' });
  return { claudeReviewBundle, claudeReviewSha256: createHash('sha256').update(bytes).digest('hex') };
}
