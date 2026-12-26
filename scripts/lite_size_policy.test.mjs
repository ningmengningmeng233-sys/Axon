import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {liteSizePolicy} from './lite_size_policy.mjs';
const cap=6*1024*1024;
for (const [label,args,env] of [
  ['flag',['--public-dist'],{}],
  ['old flags',['--public-dist','--allow-l3-size'],{ALLOW_L3_SIZE:'1'}],
  ['env1',['--allow-l3-size'],{VITE_PUBLIC_DIST:'1'}],
  ['envTrue',[],{VITE_PUBLIC_DIST:'true',ALLOW_L3_SIZE:'1'}],
]) test('public '+label,()=>{
  const rule=liteSizePolicy(args,env,cap);
  assert.equal(cap,6291456);
  assert.equal(rule.publicDistAudit,true);
  assert.equal(rule.privateOverride,false);
  for (const n of [0,-1,NaN,Infinity,1.5,cap+1]) assert.equal(rule.accepts(n),false);
  for (const n of [1,cap-1,cap]) assert.equal(rule.accepts(n),true);
});
test('private legacy behavior',()=>{
  assert.equal(liteSizePolicy([],{},cap).accepts(cap+1),false);
  assert.equal(liteSizePolicy(['--allow-l3-size'],{},cap).accepts(cap+1),true);
});
test('release scripts wire the guard before emitting lite SHA',()=>{
  const load=n=>readFileSync(new URL(n,import.meta.url),'utf8');
  const entry=load('./release_public.mjs');
  assert.doesNotMatch(entry,/--allow-l3-size|ALLOW_L3_SIZE/);
  assert.match(entry,/'--public-dist'/);
  const pkg=load('./package_release.mjs');
  assert.match(pkg,/liteSizePolicy\(process\.argv, process\.env, MAX_LITE_ZIP_BYTES\)/);
  assert.match(pkg,/assert\.ok\(\s*litePolicy\.accepts\(liteZipBytes\),/);
  assert.ok(pkg.indexOf('litePolicy.accepts(liteZipBytes)') < pkg.indexOf('writePerArtifactSha256(liteZip)'));
});
