// Numeric API checks. Supply a private empty working directory. Only these
// generated shaders are trusted. This command does not save or play media.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";

const [binary, input, folder] = process.argv.slice(2);
if (!folder) throw Error("node check-mme-stages.mjs M3WE PROJECT NEW_WORK_DIR");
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

// Match the omitted pixel/vertex shader independently. A standard
// fallback for the entire pass would lose the explicitly supplied stage.
const roles = ["object","object_ss","edge","shadow","zplot"];
function fixture(mode){
    const effect = `
        float4x4 W:WORLDVIEWPROJECTION;
        float4 Base(float4 p:POSITION):POSITION{return mul(p,W);}
        float4 Outside(float4 p:POSITION):POSITION{return float4(3,3,3,1);}
        float4 Green():COLOR0{return float4(0,1,0,1);}
    `;
    const pass = role => {
        if(mode==="all" || mode==="ss")return "pass Std{}";
        if(role!=="object" && role!=="object_ss")return "";
        const vertex = mode==="fragment"?"": "VertexShader=compile vs_3_0 "+(mode==="vertex"?"Outside":"Base")+"();";
        const fragment = mode==="vertex"?"":"PixelShader=compile ps_3_0 Green();";
        return "pass Main{CullMode=None;AlphaBlendEnable=false;"+vertex+fragment+"}";
    };
    return effect+roles.map((role,i)=>
        mode==="ss" && role!=="object_ss"?"":`technique T${i}<string MMDPass="${role}";>{${pass(role)}}`
    ).join("\n");
}
const skipped = {};
for (const kind of ["ss","all","both","fragment","vertex"]){
    const r=check(kind,shader(kind,fixture(kind)));
    if(r.programs[0].skippedTechniques.length)skipped[kind]=r.programs[0].skippedTechniques;
}
// Check the camera and depth passes together on a scene with an X stage.
// Back-facing stage surfaces must not shadow the whole set when the default
// zplot is synthesized. Compare against the same light projected by an FX.
const surface = 'technique Main <string MMDPass="object";> { pass MainPass {} }';
const zplot = `
float4x4 vp : WORLDVIEWPROJECTION < string Object = "Light"; >;
float4 paint : DIFFUSE;
texture base : MATERIALTEXTURE;
sampler image = sampler_state { Texture = <base>; MinFilter = Linear; };
struct DepthOut { float4 clip : POSITION; float2 uv : TEXCOORD0; float2 depth : TEXCOORD1; };
DepthOut VS(float4 p:POSITION, float2 uv:TEXCOORD0) {
    DepthOut v; v.clip=mul(p,vp); v.uv=uv; v.depth=v.clip.zw; return v;
}
float4 PS(DepthOut v):COLOR0 {
    clip(tex2D(image,v.uv).a*paint.a-0.01);
    return float4(v.depth.x/v.depth.y,0,0,1);
}
technique Plot <string MMDPass="zplot";> { pass Depth {
    AlphaBlendEnable=false;
    VertexShader=compile vs_3_0 VS();
    PixelShader=compile ps_3_0 PS();
} }`;
for (const [name,src] of [
    ["defaultDepth",surface],
    ["explicitDepth",surface+'technique Lit <string MMDPass="object_ss";> { pass LitPass {} }'+zplot]
]) {
    const r=check(name,shader(name,src));
    assert.deepEqual(r.programs[0].skippedTechniques,[]);
}
assert.notEqual(results.defaultDepth,solid([255,255,255]));
assert.equal(results.defaultDepth,results.explicitDepth);
console.log(JSON.stringify({dims,results,skipped}));
assert.deepEqual(skipped,{});
assert.notEqual(results.all,solid([255,255,255]));
assert.equal(results.ss,results.all);
assert.notEqual(results.both,results.all);
assert.notEqual(results.both,solid([255,255,255]));
assert.equal(results.fragment,results.both);
assert.equal(results.vertex,solid([255,255,255]));
