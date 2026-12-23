// Increment the patch version everywhere it is declared, so every pushed
// build gets a new version and the updater can see it.
import { readFileSync, writeFileSync } from 'node:fs';

const jsonFiles = ['package.json', 'src-tauri/tauri.conf.json'];

const pkg = JSON.parse(readFileSync('package.json', 'utf8'));
const current = pkg.version;
const parts = current.split('.').map((n) => Number.parseInt(n, 10) || 0);
while (parts.length < 3) parts.push(0);
parts[2] += 1;
const next = parts.join('.');

for (const file of jsonFiles) {
  const data = JSON.parse(readFileSync(file, 'utf8'));
  data.version = next;
  writeFileSync(file, `${JSON.stringify(data, null, 2)}\n`);
}

const cargoToml = 'src-tauri/Cargo.toml';
const toml = readFileSync(cargoToml, 'utf8');
const updatedToml = toml.replace(
  /(\[package\][\s\S]*?\nversion = ")[^"]+(")/,
  `$1${next}$2`
);
writeFileSync(cargoToml, updatedToml);

const cargoLock = 'src-tauri/Cargo.lock';
const lock = readFileSync(cargoLock, 'utf8');
const updatedLock = lock.replace(
  /(name = "webgames-store"\nversion = ")[^"]+(")/,
  `$1${next}$2`
);
writeFileSync(cargoLock, updatedLock);

console.log(`${current} -> ${next}`);
