// Increment the patch version everywhere it is declared, so every pushed
// build gets a new version and the desktop updater can see it.
import { readFileSync, writeFileSync } from 'node:fs';

const jsonFiles = ['package.json', 'desktop/tauri.conf.json'];

const pkg = JSON.parse(readFileSync('package.json', 'utf8'));
const current = pkg.version;
const parts = current.split('.').map((n) => Number.parseInt(n, 10) || 0);
while (parts.length < 3) parts.push(0);
parts[2] += 1;
const next = parts.join('.');
// Android (versionCode) and iOS (CFBundleVersion) want a monotonic integer.
const buildNumber = parts[0] * 10000 + parts[1] * 100 + parts[2];

for (const file of jsonFiles) {
  const data = JSON.parse(readFileSync(file, 'utf8'));
  data.version = next;
  writeFileSync(file, `${JSON.stringify(data, null, 2)}\n`);
}

// Desktop (Rust / Tauri)
const cargoToml = 'desktop/Cargo.toml';
const toml = readFileSync(cargoToml, 'utf8');
writeFileSync(
  cargoToml,
  toml.replace(/(\[package\][\s\S]*?\nversion = ")[^"]+(")/, `$1${next}$2`)
);

const cargoLock = 'desktop/Cargo.lock';
const lock = readFileSync(cargoLock, 'utf8');
writeFileSync(
  cargoLock,
  lock.replace(/(name = "webgames-store"\nversion = ")[^"]+(")/, `$1${next}$2`)
);

// Android (Kotlin / Gradle)
const androidGradle = 'android/app/build.gradle.kts';
const gradle = readFileSync(androidGradle, 'utf8');
writeFileSync(
  androidGradle,
  gradle
    .replace(/versionCode = \d+/, `versionCode = ${buildNumber}`)
    .replace(/versionName = "[^"]+"/, `versionName = "${next}"`)
);

// iOS / iPadOS (Swift / XcodeGen project)
const iosProject = 'ios/project.yml';
const project = readFileSync(iosProject, 'utf8');
writeFileSync(
  iosProject,
  project
    .replace(/CFBundleShortVersionString: "[^"]+"/, `CFBundleShortVersionString: "${next}"`)
    .replace(/CFBundleVersion: "[^"]+"/, `CFBundleVersion: "${buildNumber}"`)
    .replace(/MARKETING_VERSION: "[^"]+"/, `MARKETING_VERSION: "${next}"`)
    .replace(/CURRENT_PROJECT_VERSION: "[^"]+"/, `CURRENT_PROJECT_VERSION: "${buildNumber}"`)
);

console.log(`${current} -> ${next} (build ${buildNumber})`);
