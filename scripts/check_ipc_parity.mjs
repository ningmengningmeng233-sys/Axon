import fs from 'node:fs';
import path from 'node:path';

const root = process.cwd();

function resolveFirst(candidates) {
  for (const rel of candidates) {
    const abs = path.join(root, rel);
    if (fs.existsSync(abs)) return { rel, abs };
  }
  return null;
}

function parseFrontendCommands(fileInfo) {
  const txt = fs.readFileSync(fileInfo.abs, 'utf8');
  const blockMatch = txt.match(/export const ipc\s*=\s*\{([\s\S]*?)\n\};/);
  if (!blockMatch) {
    throw new Error(`Could not find "export const ipc = { ... };" in ${fileInfo.rel}`);
  }
  const cmds = new Set();
  for (const m of blockMatch[1].matchAll(/(?:\b[zc]|\binvokeCmd|\binvoke)\s*<[^>]+>\s*\(\s*['"]([^'"]+)['"]/g)) {
    const cmd = m[1];
    if (!cmd.startsWith('plugin:')) cmds.add(cmd);
  }
  return cmds;
}

function parseBackendCommands(files) {
  const cmds = new Set();
  const duplicates = [];
  for (const fileInfo of files) {
    const txt = fs.readFileSync(fileInfo.abs, 'utf8');
    for (const m of txt.matchAll(/(?:sync_arm|async_arm)!\(\s*invoke\s*,\s*"([^"]+)"/g)) {
      if (cmds.has(m[1])) duplicates.push(`${m[1]} (${fileInfo.rel})`);
      cmds.add(m[1]);
    }
  }
  if (duplicates.length > 0) {
    throw new Error(`Duplicate backend IPC commands detected: ${duplicates.join(', ')}`);
  }
  return cmds;
}

const feFile = resolveFirst(['src/shared/ipc/client.ts', 'src/shared/ipc.ts']);
const beCoreFile = resolveFirst(['src-tauri/src/ipc.rs', 'src-tauri/src/lib.rs']);
const beExtFile = resolveFirst(['src-tauri/src/ext/real/ipc.rs']);
const beFiles = [beCoreFile, beExtFile].filter(Boolean);

if (!feFile || !beCoreFile) {
  console.error('IPC parity check failed: missing frontend or backend IPC source file');
  process.exit(1);
}

const feCmds = parseFrontendCommands(feFile);
const beCmds = parseBackendCommands(beFiles);
const beLabel = beFiles.map((f) => f.rel).join(' + ');

const missingInBackend = [...feCmds].filter((c) => !beCmds.has(c)).sort();
const missingInFrontend = [...beCmds].filter((c) => !feCmds.has(c)).sort();

if (feCmds.size === 0 || beCmds.size === 0 || missingInBackend.length > 0 || missingInFrontend.length > 0) {
  console.error(
    `IPC parity drift detected (${feFile.rel}: ${feCmds.size}, ${beLabel}: ${beCmds.size})`,
  );
  if (missingInBackend.length > 0) {
    console.error(`  Missing in backend (${missingInBackend.length}): ${missingInBackend.join(', ')}`);
  }
  if (missingInFrontend.length > 0) {
    console.error(`  Missing in frontend (${missingInFrontend.length}): ${missingInFrontend.join(', ')}`);
  }
  process.exit(1);
}

console.log(`OK: ${feCmds.size}/${beCmds.size} IPC commands matched (0 drift)`);
