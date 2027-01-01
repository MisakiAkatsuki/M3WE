// Numeric API checks. Supply a private empty working directory. Only these
// generated shaders are trusted. This command does not save or play media.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";

const [binary, input, folder] = process.argv.slice(2);
if (!folder) throw Error("node check-mme-storage.mjs M3WE PROJECT NEW_WORK_DIR");
const dir = resolve(folder);
if (!existsSync(dir)) mkdirSync(dir, { recursive: true });
assert.deepEqual(readdirSync(dir), [], "select an empty directory");
const shader = (name, text) => {
    const file = join(dir, name + ".fx");
    writeFileSync(file, text, { flag: "wx" });
    return file;
};
let dims;
const results = {};
function check(name, file, more = [], frame = 30) {
    const args = ["--mme-check", resolve(input), "--fx", file, ...more, "--frame", String(frame), "--trust-fx"];
    const { stdout, stderr, status, error } = spawnSync(resolve(binary), args, { windowsHide:true, encoding:"utf8", timeout:180000 });
    if (error) throw error;
    if (status !== 0) throw Error(name + " " + stderr + stdout);
    const r = JSON.parse(stdout);
    assert.ok(r.ok && r.authorized && r.applied && r.status === "rendered", name);
    dims ??= [r.width,r.height];
    assert.deepEqual([r.width,r.height], dims);
    const digest = r.rgbaSha256;
    assert.match(digest,/^[a-f0-9]{64}$/);
    results[name] = digest;
    return r;
}
function solid(rgb) {
    return createHash("sha256").update(Buffer.alloc(dims[0]*dims[1]*4, Buffer.from([...rgb,255]))).digest("hex");
}
function screen(declarations, expression) {
    return `
float Script:STANDARDSGLOBAL<string ScriptClass="scene"; string ScriptOrder="postprocess";> = 0.8;
texture source:RENDERCOLORTARGET;
float2 size:VIEWPORTPIXELSIZE;
${declarations}
struct Output {float4 pos:POSITION;float2 uv:TEXCOORD0;};
Output VS(float4 p:POSITION,float2 uv:TEXCOORD0){ Output o; o.pos=p; o.uv=uv+0.5/size; return o; }
float4 PS(float2 uv:TEXCOORD0):COLOR0{return ${expression};}
technique Show<string Script="RenderColorTarget0=source;ScriptExternal=Color;RenderColorTarget0=;Pass=P;";>{
    pass P<string Script="Draw=Buffer;";>{
        AlphaBlendEnable=false; CullMode=None;
        VertexShader=compile vs_3_0 VS();
        PixelShader=compile ps_3_0 PS();
    }
}`;
}

// Each clause is checked in the fragment stage. The output must be green
// for every pixel, including reads of the last generated mip level.
const values = [60,156,195,115].map(x=>x/255);
const [r,g,b,a]=values;
const q=(v,n)=>Math.round(v*n)/n;
const expected = [
    ["A8", [0,0,0,a]],
    ["L8", [r,r,r,1]],
    ["A8L8", [r,r,r,a]],
    ["X8B8G8R8", [r,g,b,1]],
    ["R16F", [r,1,1,1]],
    ["G32R32F", [r,g,1,1]],
    ["G16R16", [r,g,1,1]],
    ["A4R4G4B4", values.map(x=>q(x,15))],
    ["R5G6B5", [q(r,31),q(g,63),q(b,31),1]],
    ["A1R5G5B5",[q(r,31),q(g,31),q(b,31),0]],
    ["V8U8", [q(r,127),q(g,127),1,1]],
    ["A16B16G16R16", values]
];
const decls=expected.map(([name],i)=>
    'texture2D rt'+i+':RENDERCOLORTARGET<int2 Dimensions={4,4}; int Levels=0; string Format="'+["","FMT_","D3DFMT_"][i%3]+name+'";>;\n'+
    'sampler2D readMap'+i+'=sampler_state{Texture=<rt'+i+'>;MinFilter=Point;MagFilter=Point;MipFilter=Point;};'
).join("\n");
const assignments=expected.map((_,i)=>'RenderColorTarget0=rt'+i+';Clear=Color;').join("");
const checks = expected.map(([,rgba],i)=>
    'all(abs(tex2Dlod(readMap'+i+',float4(0.5,0.5,0,2))-float4('+rgba.map(x=>x.toFixed(9)).join(',')+'))<0.00075)'
).join(" &&\n");
const src=screen('float4 ink=float4('+values.join(',')+');\n'+decls,
    '('+checks+') ? float4(0,1,0,1) : float4(1,0,0,1)')
    .replace("RenderColorTarget0=;Pass=P;","ClearSetColor=ink;"+assignments+"RenderColorTarget0=;Pass=P;");
const info=check("storage",shader("storage",src));
const targets=info.programs[0].renderTargets;
assert.deepEqual(info.programs[0].skippedTechniques,[]);
expected.forEach(([name],i)=>{
    const target=targets.find(t=>t.name==="rt"+i);
    assert.equal(target.format,name);
    assert.equal(target.levels,3);
});
assert.equal(info.rgbaSha256,solid([0,255,0]));
console.log(JSON.stringify({dims,results}));
