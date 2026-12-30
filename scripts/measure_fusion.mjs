#!/usr/bin/env node
// 智枢 v2.5.0 融合体积检查。Node.js 20+。不联网，不打包，不改文件，不执行被测程序。
// plan 保留历史 v2.2.0 预算演算基线，measure 仅判字节（core dist <= 1,200 KiB [1,228,800 B]；英文懒加载包门禁见 check_release_bundle.mjs <= 180 KiB [184,320 B]；Lite ZIP 历史硬限 5 MiB，发布包硬顶严守 <= 6 MiB [6,291,456 B]）。
import { createHash } from 'node:crypto';
import { lstat, readdir, realpath, open } from 'node:fs/promises';
import { join, relative, sep, isAbsolute } from 'node:path';
import assert from 'node:assert/strict';

const B = { zip: 5226635, dist: 838248 };
// HARD.zip 维持历史 5 MiB 严限（严低于发布脚本 6 MiB [6,291,456 B] 硬顶）；HARD.dist 按 v2.5.0 放宽至 1,200 KiB (1,228,800 B)
const HARD = { zip: 5242880, dist: 1228800 };
const KEEP = { zip: 4096, dist: 2048 };
const TARGET = { zip: HARD.zip - KEEP.zip, dist: HARD.dist - KEEP.dist };
const SLICES = [
  ['P0', 3072 + 3072, 0],
  ['L0', 8192, 1024],
  ['adapter', 4096, 1024],
  ['L1', 3072, 6144],
  ['L2', 3072, 6144],
  ['L3', 14336 + 4096, 4096]
];
const sha = () => createHash('sha256');
function check(ok, error) { if (!ok) throw new Error(error); }
function sample(zip, dist) { return {zip, dist}; }
function plan(saving = 0) {
  check(Number.isSafeInteger(saving) && saving >= 0 && saving < B.zip, 'INVALID_SAVING');
  let z = B.zip, d = B.dist;
  return SLICES.map(([variant, dz, dd]) => {
    z += dz; d += dd;
    return {variant, zip: z - saving, dist: d, zipRoom: HARD.zip - z + saving, distRoom: HARD.dist - d,
      totalSavingsNeededForHardZip: Math.max(0, z - HARD.zip),
      totalSavingsNeededForTargetZip: Math.max(0, z - TARGET.zip),
      remainingSavingsNeededForTargetZip: Math.max(0, z - saving - TARGET.zip),
      targetDistRoom: TARGET.dist - d};
  });
}
function decide(runs) {
  check(runs.length === 3, 'NEED_THREE_RUNS');
  const reasons = [], metrics = {};
  let over = false;
  for (const k of ['zip','dist']) {
    const v = runs.map(r => r[k]);
    check(v.every(n => Number.isSafeInteger(n) && n > 0), 'SIZE_INVALID');
    const max = Math.max(...v), min = Math.min(...v);
    metrics[k] = {min, max, spread: max - min, hardRoom: HARD[k]-max, targetRoom: TARGET[k]-max};
    if (max > HARD[k]) { over = true; reasons.push(k + '_HARD_LIMIT'); }
    else if (max > TARGET[k]) reasons.push(k + '_IN_RESERVE');
    if (max-min > KEEP[k]) reasons.push(k + '_SPREAD');
  }
  const code = over ? 1 : reasons.length ? 2 : 0;
  return {code, result: ['SIZE_OK_ONLY','HARD_FAIL','HOLD_FOR_REVIEW'][code], metrics, reasons};
}
function same(a,b) {
  return ['dev','ino','size','mtimeNs','ctimeNs'].every(k=>a[k]===b[k]);
}
const stat = p => lstat(p, {bigint:true});
async function inspect(p, zip = false) {
  const s = await stat(p);
  check(s.isFile() && !s.isSymbolicLink(), 'NONREGULAR_INPUT');
  const fd = await open(p, 'r');
  try {
    check(same(s, await fd.stat({bigint:true})), 'CHANGED_INPUT');
    if (zip) {
      const head = Buffer.alloc(4);
      check(s.size > 22n && (await fd.read(head,0,4,0)).bytesRead === 4 &&
        head.readUInt32LE() === 0x04034b50, 'ZIP_HEADER_INVALID');
    }
    const h = sha();
    for await (const block of fd.createReadStream({start:0,autoClose:false})) h.update(block);
    check(same(s, await fd.stat({bigint:true})) && same(s,await stat(p)), 'CHANGED_INPUT');
    return {bytes: Number(s.size), sha256: h.digest('hex'), id: s.dev + '/' + s.ino};
  } finally {await fd.close();}
}
async function tree(root) {
  const lines = [];
  let bytes = 0;
  async function visit(dir) {
    const before = await stat(dir);
    check(before.isDirectory() && !before.isSymbolicLink(), 'NOT_A_DIST_DIRECTORY');
    for (const name of (await readdir(dir)).sort()) {
      const p = join(dir, name), s = await stat(p);
      check(!s.isSymbolicLink(), 'SYMLINK_INPUT');
      if (s.isDirectory()) await visit(p);
      else {
        const f = await inspect(p);
        bytes += f.bytes;
        lines.push(JSON.stringify([relative(root,p).split(sep).join('/'),f.bytes,f.sha256]));
      }
    }
    check(same(before, await stat(dir)), 'CHANGED_DIRECTORY');
  }
  await visit(root);
  check(bytes > 0 && Number.isSafeInteger(bytes), 'EMPTY_OR_INVALID_DIST');
  return {bytes, files:lines.length, sha256:sha().update(lines.join('\n')).digest('hex')};
}
function inside(root,p) {
  const rel = relative(root,p);
  return !isAbsolute(rel) && rel !== '..' && !rel.startsWith('..'+sep);
}
async function measure(paths) {
  check(paths.length === 6, 'NEED_THREE_PAIRS');
  const real = await Promise.all(paths.map(p=>realpath(p)));
  for (let i=0; i<6; i++) for (let j=0; j<i; j++) {
    check(!inside(real[i],real[j]) && !inside(real[j],real[i]), 'DUPLICATE_OR_NESTED_INPUT');
  }
  const runs = [], zipIds = new Set();
  for(let i=0;i<6;i+=2) {
    const d = await tree(paths[i]), z = await inspect(paths[i+1],true);
    check(!zipIds.has(z.id),'DUPLICATE_ZIP_OBJECT');
    zipIds.add(z.id);
    runs.push({run:i/2+1,zip:z.bytes,dist:d.bytes,distFiles:d.files,zipSha256:z.sha256,distManifestSha256:d.sha256});
  }
  return {...decide(runs), runs};
}
function tests() {
  let count=0;
  const eq = (a,b) => {assert.deepEqual(a,b); count++;};
  const base = sample(B.zip,B.dist);
  for(const k of ['zip','dist']) {
    for (const [threshold, expected] of [[HARD[k],[2,2,1]],[TARGET[k],[0,0,2]]]) {
      [-1,0,1].forEach((delta,j)=>{
        const r = {...base,[k]:threshold+delta};
        eq(decide([r,r,r]).code,expected[j]);
      });
    }
    const low = {...base,[k]:base[k]-KEEP[k]};
    eq(decide([base,low,base]).code,0);
    eq(decide([base,{...low,[k]:low[k]-1},base]).code,2);
  }
  const result = decide([sample(HARD.zip+1,1),sample(1,HARD.dist),base]);
  eq([result.code,result.metrics.zip.max,result.metrics.dist.max],[1,HARD.zip+1,HARD.dist]);
  eq(plan().map(r=>[r.variant,r.zip,r.dist,r.totalSavingsNeededForTargetZip]),[
    ['P0',5232779,838248,0],['L0',5240971,839272,2187],['adapter',5245067,840296,6283],
    ['L1',5248139,846440,9355],['L2',5251211,852584,12427],['L3',5269643,856680,30859]]);
  eq(plan(30720).at(-1).remainingSavingsNeededForTargetZip,139);
  eq(plan(30859).at(-1).zip,TARGET.zip);
  eq(plan(26763).at(-1).zip,HARD.zip);
  for (const bad of [[base],[base,base,sample(0,2)],[base,base,sample(1,1.2)]]) {
    assert.throws(()=>decide(bad)); count++;
  }
  return {selfTestsPassed:count};
}
const [mode, ...args] = process.argv.slice(2);
const show = value => console.log(JSON.stringify(value,null,2));
try {
  if (mode === '--self-test' && args.length === 0) show(tests());
  else if (mode === 'plan' && args.length <= 1 && /^[0-9]+$/.test(args[0] ?? '0'))
    show({type:'BUDGET_ONLY', hard:HARD, internal:TARGET, baseline:B, savings:Number(args[0]??0), rows:plan(Number(args[0]??0))});
  else if (mode === 'measure') {
    const r = await measure(args);
    show({type:'SIZE_ONLY', hard:HARD, internal:TARGET, ...r}); process.exitCode=r.code;
  } else if (mode === '--help' && !args.length) {
    console.log('node fusion-size-gate.mjs --self-test | plan [zipSavingsBytes] | measure dist1 lite1.zip dist2 lite2.zip dist3 lite3.zip');
  } else throw new Error('BAD_ARGUMENTS');
} catch(e) {
  const error = /^[A-Z][A-Z0-9_]{1,50}$/.test(e?.code??'') ? e.code :
    /^[A-Z][A-Z0-9_]{1,50}$/.test(e?.message??'') ? e.message : 'INPUT_OR_TEST_ERROR';
  console.error(JSON.stringify({result:'INVALID',error,code:3})); process.exitCode=3;
}
