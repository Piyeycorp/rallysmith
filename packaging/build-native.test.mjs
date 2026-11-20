import assert from 'node:assert/strict';
import test from 'node:test';
import { assertControlledFlags, assertNoBuildPaths, buildNative, remapConfiguration } from './build-native.mjs';

test('release remapping preserves Windows source roots containing spaces as separate Cargo arguments', () => {
  const config = remapConfiguration({ home: String.raw`C:\Users\Build User`,
    repository: String.raw`D:\Work Space\Rallysmith`, cargo: String.raw`E:\Cargo Cache`, rust: String.raw`F:\Rust Tools` }, 'win32');
  assert.ok(config.startsWith("target.'cfg(all())'.rustflags="));
  const flags = JSON.parse(config.slice(config.indexOf('=') + 1));
  for (const [source, destination] of [[String.raw`C:\Users\Build User`, '/build-home'],
      [String.raw`D:\Work Space\Rallysmith`, '/rallysmith'], [String.raw`E:\Cargo Cache`, '/cargo'], [String.raw`F:\Rust Tools`, '/rust']]) {
    assert.ok(flags.includes(`--remap-path-prefix=${source}=${destination}`));
    assert.ok(flags.includes(`--remap-path-prefix=${source.replaceAll('\\', '/')}=${destination}`));
  }
  assert.ok(!flags.includes('-C'), 'Existing target-specific CRT settings must be merged, not replaced');
});

test('specific POSIX and canonical alias roots follow their parents and retain neutral destinations', () => {
  const config = remapConfiguration({ home: '/home/builder', repository: '/home/builder/project=one',
    cargo: ['/var/cargo-cache', '/private/var/cargo-cache'], rust: '/opt/rust toolchain', target: '/home/builder/project=one/target' }, 'linux');
  const flags = JSON.parse(config.slice(config.indexOf('=') + 1));
  assert.ok(flags.includes('--remap-path-prefix=/var/cargo-cache=/cargo'));
  assert.ok(flags.includes('--remap-path-prefix=/private/var/cargo-cache=/cargo'));
  assert.ok(flags.includes('--remap-path-prefix=/opt/rust toolchain=/rust'));
  assert.ok(flags.indexOf('--remap-path-prefix=/home/builder/project=one/target=/build-target') > flags.indexOf('--remap-path-prefix=/home/builder=/build-home'));
});

test('invalid or overbroad source roots are rejected', () => {
  for (const value of ['', 'relative/path', '/', '/tmp/invalid\npath']) assert.throws(() => remapConfiguration({ home: value }, 'linux'));
  assert.throws(() => remapConfiguration({ home: 'C:\\' }, 'win32'));
  assert.throws(() => remapConfiguration({ unexpected: '/tmp/source' }, 'linux'));
});

test('ambient compiler flag overrides fail before any native build and values are not disclosed', async () => {
  for (const name of ['RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'CARGO_BUILD_RUSTFLAGS', 'CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS']) {
    const env = { [name]: 'private-option-value' };
    assert.throws(() => assertControlledFlags(env), error => error.message.includes(name) && !error.message.includes(env[name]));
    await assert.rejects(buildNative({ env }), /Clear/);
  }
  for (const name of ['RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'CARGO_BUILD_RUSTFLAGS', 'CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS']) {
    for (const value of ['', '  ']) assert.throws(() => assertControlledFlags({ [name]: value }), /Clear/);
  }
  assert.doesNotThrow(() => assertControlledFlags({ CARGO_TARGET_DIR: '/tmp/private target' }));
});

test('binary scans reject UTF-8, UTF-16 and odd-alignment paths without exposing them', () => {
  const roots = { home: String.raw`C:\Users\Build User`, cargo: String.raw`E:\Cargo Cache` };
  for (const text of [String.raw`c:\users\BUILD USER\.rustup\library\core.rs`, 'E:/Cargo Cache/registry/src/lib.rs']) {
    for (const encoding of ['utf8', 'utf16le']) {
      const bytes = Buffer.concat([Buffer.from([0x01]), Buffer.from(text, encoding)]);
      assert.throws(() => assertNoBuildPaths(bytes, roots, 'win32'), error => /local.*path/.test(error.message) && !error.message.includes(text));
    }
  }
  assert.doesNotThrow(() => assertNoBuildPaths(Buffer.from('/cargo/registry/src/lib.rs /rust/library/std.rs /rallysmith/mailer/src/main.rs'), roots, 'win32'));
});

test('a resource override fails before staging or invoking Cargo', async () => {
  for (const name of ['RALLYSMITH_NATIVE_RESOURCES', 'rallysmith_native_resources']) {
    assert.throws(() => assertControlledFlags({ [name]: '/private/old-resources' }),
      error => error.message.includes(name) && !error.message.includes('/private/old-resources'));
  }
});

test('packaging scans also reject another machine user cache in either encoding', () => {
  for (const text of [String.raw`C:\Users\Another Builder\.cargo\registry\src\lib.rs`, '/Users/another-builder/.rustup/toolchains/library/std.rs']) {
    for (const encoding of ['utf8', 'utf16le']) assert.throws(() => assertNoBuildPaths(Buffer.from(text, encoding), {}, 'linux'), /source path/);
  }
  assert.throws(() => assertNoBuildPaths(Buffer.from('/opt/custom-rust/library/core.rs'), { rust: '/opt/custom-rust' }, 'linux'), /local rust path/);
});


test('already-neutral source roots and trailing separators remain valid build locations', () => {
  const roots = { repository: '/rallysmith/', cargo: '/cargo', rust: '/rust/' };
  assert.doesNotThrow(() => assertNoBuildPaths(Buffer.from('/rallysmith/src/main.rs /cargo/registry/src/lib.rs /rust/library/core.rs'), roots, 'linux'));
  const config = remapConfiguration({ cargo: '/tmp/compiler-cache/' }, 'linux');
  const flags = JSON.parse(config.slice(config.indexOf('=') + 1));
  assert.ok(flags.includes('--remap-path-prefix=/tmp/compiler-cache=/cargo'));
});
