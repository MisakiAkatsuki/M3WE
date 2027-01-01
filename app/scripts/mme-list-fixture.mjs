// Place small, local screen effects next to the isolated check.m3we.
// node scripts/mme-list-fixture.mjs <M3WE_CHECK_DIR>
import {readFileSync,writeFileSync} from 'node:fs'
import {join} from 'node:path'
import assert from 'node:assert/strict'

const dir=process.argv[2]
const sample=readFileSync(new URL('mme-sweep.fx',import.meta.url),'utf8')
const effects={
  Exposure:'source*1.06',
  Contrast:'(source-0.5)*1.12+0.5',
  Temperature:'source*float3(1.04,1.00,0.95)',
  Saturation:'lerp(float3(tone,tone,tone),source,1.18)',
  Vignette:'source*(1.0-0.7*dot(uv-0.5,uv-0.5))',
}
writeFileSync(join(dir,'mme-sweep.fx'),sample,{flag:'wx'})
for(const [name,formula] of Object.entries(effects)){
  const fx=sample.replace(/    float3 palette =[^}]+/, '    return float4(lerp(source,'+formula+',saturate(Mix)),1);\n')
  assert.notEqual(fx,sample)
  writeFileSync(join(dir,name+'.fx'),fx,{flag:'wx'})
}
