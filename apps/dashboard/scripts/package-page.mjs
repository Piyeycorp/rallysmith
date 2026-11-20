// Turns the Vite build into the two files the mailer embeds:
//   dist/page/runtime.html  the page shell, CSS inlined, with the mailer's placeholders
//   dist/page/runtime.js    the app bundle, inserted at <!--APP--> inside a nonce'd <script>
// Fails if the bundle could end its own <script> element early or collide with a placeholder.
import { readFileSync, readdirSync, writeFileSync, mkdirSync } from 'node:fs';

const css = readFileSync('dist/runtime.css', 'utf8');
let js = readFileSync('dist/runtime.js', 'utf8');
const template = readFileSync('page.template.html', 'utf8');

// Inside a classic <script>, "</script" ends the element and "<!--" can switch the parser
// into an escaped state. Both only occur inside string literals in practice, where "\x3C"
// is an identical "<".
js = js.replaceAll('</script', '\\x3C/script').replaceAll('<!--', '\\x3C!--');
for (const bad of ['</script', '<!--']) {
  if (js.toLowerCase().includes(bad)) throw new Error(`bundle still contains ${bad}`);
}
if (css.includes('</style')) throw new Error('stylesheet contains </style');
for (const placeholder of ['__NONCE__', '__CONNECT__', '<!--SESSION-->', '<!--SNAPSHOT-->', '<!--APP-->']) {
  if (css.includes(placeholder)) throw new Error(`stylesheet contains ${placeholder}`);
  if (template.split(placeholder).length - 1 < 1) throw new Error(`template lacks ${placeholder}`);
}

mkdirSync('dist/page', { recursive: true });
writeFileSync('dist/page/runtime.html', template.replace('/*STYLES*/', () => css));
writeFileSync('dist/page/runtime.js', js);

// The JavaScript and stylesheet dependencies recorded by vite.config.ts, with the
// license text each one ships, as Markdown for packaging/notices/THIRD-PARTY-NOTICES.md.
const ALLOWED = new Set(['MIT', '0BSD', 'ISC', 'BSD-2-Clause', 'BSD-3-Clause', 'Apache-2.0']);
// This npm version declares MIT but omits the license file. Use the maintainer's text from
// https://github.com/theKashey/react-remove-scroll-bar/blob/7301c160fda44cb8cf2b9fdfde61efad35736196/LICENSE
const upstreamLicense = new Map([
  ['react-remove-scroll-bar@2.3.8', new URL('../licenses/react-remove-scroll-bar-2.3.8.txt', import.meta.url)],
]);
const bundled = JSON.parse(readFileSync('dist/bundled-packages.json', 'utf8'));
const sections = bundled.map(pkg => {
  if (!ALLOWED.has(pkg.license)) throw new Error(`${pkg.name} has license ${pkg.license}; review it before shipping`);
  const licenseFile = readdirSync(pkg.dir).find(f => /^(licen[cs]e|copying)(\.|$)/i.test(f));
  const source = licenseFile ? `${pkg.dir}/${licenseFile}` : upstreamLicense.get(`${pkg.name}@${pkg.version}`);
  if (!source) throw new Error(`no license file for ${pkg.name}`);
  const text = readFileSync(source, 'utf8').trim();
  return `### ${pkg.name} ${pkg.version}\n\nLicense: ${pkg.license}\n\n\`\`\`text\n${text}\n\`\`\``;
});
writeFileSync('dist/page/bundled-notices.md', sections.join('\n\n') + '\n');
console.log(`notices: ${bundled.map(p => `${p.name}@${p.version}`).join(', ')}`);
console.log(`page: ${(css.length / 1024).toFixed(1)} KiB CSS, ${(js.length / 1024).toFixed(1)} KiB JS`);
