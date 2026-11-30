// Developer-only regeneration; never called by application packaging.
import { build, transform, version as esbuildVersion } from 'esbuild';
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync, mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { resolve, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { execFileSync } from 'node:child_process';

const root = resolve(fileURLToPath(new URL('..', import.meta.url)));
const out = join(root, 'apps/mobile/src/vendor/lyric-identity');
const previous = JSON.parse(readFileSync(join(out, 'provenance.json'), 'utf8'));
const scratch = mkdtempSync(join(tmpdir(), 'sda-lyric-identity-build-'));
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const specs = {
  wanakana: ['esm/index.js', 'toRomaji', 'wanakana.js', { LICENSE: 'WANAKANA-LICENSE.txt' }],
  'opencc-js': ['dist/esm/t2cn.js', 'Converter', 'opencc.js', { LICENSE: 'OPENCC-LICENSE.txt', 'LICENSES/Apache-2.0.txt': 'OPENCC-DATA-LICENSE.txt', 'THIRD_PARTY_LICENSES.md': 'THIRD_PARTY_LICENSES.md' }],
  'pinyin-pro': ['dist/esm/index.mjs', 'pinyin', 'pinyin.js', { LICENSE: 'PINYIN-LICENSE.txt' }],
};
const generated = {};
let bytes = 0;
const put = (name, data) => writeFileSync(join(out, name), data);
try {
  for (const pin of previous.packages) {
    const response = await fetch(pin.tarball);
    if (!response.ok) throw Error(`Cannot fetch ${pin.name}: ${response.status}`);
    const archive = Buffer.from(await response.arrayBuffer());
    if ('sha512-' + createHash('sha512').update(archive).digest('base64') !== pin.integrity) throw Error(`Integrity mismatch: ${pin.name}`);
    const dir = join(scratch, pin.name);
    mkdirSync(dir);
    const tarball = join(dir, 'source.tgz');
    writeFileSync(tarball, archive);
    execFileSync('tar', ['-xzf', tarball, '-C', dir]);
    const pkg = join(dir, 'package');
    const actual = JSON.parse(readFileSync(join(pkg, 'package.json'), 'utf8'));
    if (actual.name !== pin.name || actual.version !== pin.version) throw Error(`Package identity mismatch: ${pin.name}`);
    const [entry, name, output, notices] = specs[pin.name];
    const result = await build({ stdin: { contents: `export { ${name} } from ${JSON.stringify('./' + entry)};`, resolveDir: pkg }, bundle: true, platform: 'neutral', format: 'cjs', target: 'es2020', minify: true, write: false });
    const data = result.outputFiles[0].contents;
    put(output, data); generated[output] = sha(data); bytes += data.length;
    for (const [source, target] of Object.entries(notices)) put(target, readFileSync(join(pkg, source), 'utf8').replace(/\r\n/g, '\n').trimEnd() + '\n');
  }
  const input = readFileSync(join(root, 'scripts/lyric-identity-entry.mjs'));
  const wrapper = await transform(input.toString('utf8'), { format: 'cjs', target: 'es2020', minify: true });
  put('index.js', wrapper.code); generated['index.js'] = sha(wrapper.code); bytes += Buffer.byteLength(wrapper.code);
  put('provenance.json', JSON.stringify({ schema: 1, esbuildVersion, packages: previous.packages, generated, bytes, inputSha256: sha(input) }, null, 2) + '\n');
  console.log(`Generated ${Object.keys(generated).length} lazy modules (${bytes} bytes)`);
} finally {
  // mkdtemp created this exact directory inside the OS temporary directory.
  if (!scratch.startsWith(join(tmpdir(), 'sda-lyric-identity-build-'))) throw Error('Unexpected scratch directory');
  rmSync(scratch, { recursive: true, force: true });
}
