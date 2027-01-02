// Numeric API checks. Supply a private empty working directory. Only these
// generated shaders are trusted. This command does not save or play media.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";

const [binary, input, folder] = process.argv.slice(2);
if (!folder) throw Error("node check-mme-offscreen.mjs M3WE PROJECT NEW_WORK_DIR");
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

const label = "Multiple color outputs";
const size = "int Width=256; int Height=192;";
const masks = "self=hide; Excluded*.x=hide; *=paint.fx;";
shader("paint", `
shared texture twin:RENDERCOLORTARGET<${size}>;
float4x4 Wvp:WORLDVIEWPROJECTION;
float2 viewport:VIEWPORTPIXELSIZE;
struct Out {float4 first:COLOR0;float4 other:COLOR1;};
struct Vertex {float4 clip:POSITION;float4 tint:TEXCOORD0;};
Vertex VS(float4 p:POSITION){
    Vertex v;
    v.clip=mul(p,Wvp);
    v.clip.z=0.5*v.clip.w;
    // Each sample must round up before the four samples are resolved.
    v.tint=float4(1,64.501/255.0,149.501/255.0,1);
    return v;
}
Out PS(Vertex input){
    Out v;
    v.first=input.tint;
    v.other=float4(0,1,0,all(viewport==float2(256,192))?1:0);
    return v;
}
${["object","object_ss"].map(role=>`
technique T${role}<string MMDPass="${role}";string Script="RenderColorTarget0=;RenderColorTarget1=twin;Pass=Both;";>{
    pass Both {
        CullMode=None; ZEnable=true; ZWriteEnable=true; ZFunc=Less;
        MultiSampleMask=3;
        AlphaBlendEnable=false;
        VertexShader=compile vs_3_0 VS();
        PixelShader=compile ps_3_0 PS();
    }
}`).join("")}
technique Edge<string MMDPass="edge";>{}
technique Shadow<string MMDPass="shadow";>{}
technique Depth<string MMDPass="zplot";>{}
`);
// Only two of four samples can pass. Both color attachments must be
// resolved, and the material viewport is the size of the offscreen image.
function draw(name, aa, z, expr) {
    const path = shader(name,screen(`
shared texture twin:RENDERCOLORTARGET<${size}>;
texture TestRT:OFFSCREENRENDERTARGET<${size}
    float4 ClearColor={0,0.250980392,0.584313725,0}; float ClearDepth=${z};
    ${aa?'bool AntiAlias=true;':''}
    string Description="${label}";
    string DefaultEffect="${masks}";
>;
sampler first=sampler_state{Texture=<TestRT>;AddressU=CLAMP;AddressV=CLAMP;MinFilter=POINT;MagFilter=POINT;MipFilter=NONE;};
sampler second=sampler_state{Texture=<twin>;AddressU=CLAMP;AddressV=CLAMP;MinFilter=POINT;MagFilter=POINT;MipFilter=NONE;};
float4 report(float2 uv) {
    float4 color=tex2D(first,uv);
    float a=color.a, b=tex2D(second,uv).a;
    return (${expr})?float4(0,1,0,1):float4(0,0,0,1);
}
`, "report(uv)"));
    const p = check(name,path).programs[0];
    assert.deepEqual(p.skippedTechniques,[]);
    assert.equal(p.offscreenCount,1);
    const t=p.offscreenTargets[0];
    assert.equal(t.description,label);
    assert.equal(t.defaultEffect,masks);
    assert.equal(t.antiAlias,aa);
    assert.equal(t.samples,aa?4:1);
    assert.equal(t.clearDepth,z);
    return results[name];
}
// Require at least one pixel with both enabled samples covered. The
// linear-light mean of 64/65 and 149/150 is just above the half byte.
// One covered sample rounds down to the clear color, two round up.
const visible=draw("visible",true,0.75,"a>0.49 && b>0.49");
assert.notEqual(visible,solid([0,0,0]));
assert.equal(draw("coverage",true,0.75,`
    abs(a-b)<0.01 && a<=0.51 &&
    all(abs(color.gb*255.0-(a>0.49?float2(65,150):float2(64,149)))<0.25)
`),solid([0,255,0]));
assert.equal(draw("blocked",false,0.25,"a>0 || b>0"),solid([0,0,0]));
// The parent must see the *current* result of a nested material. Draw every
// vertex at a known texel center, independent of the input camera or model.
const material = (decl, vertex, pixel, fill) => `
${decl}
float4 VS(float4 p:POSITION):POSITION { return ${vertex}; }
float4 PS():COLOR0 { return ${pixel}; }
technique T <string MMDPass="object";> {
  pass P { CullMode=None; FillMode=${fill}; ZEnable=false; AlphaBlendEnable=false;
    VertexShader=compile vs_3_0 VS(); PixelShader=compile ps_3_0 PS(); }
}`;
const sampleTarget = (name,rules) => `
texture ${name}:OFFSCREENRENDERTARGET<int Width=8;int Height=8;
  float4 ClearColor={0,0,0,1};string DefaultEffect="${rules}";>;
sampler tap=sampler_state{Texture=<${name}>;MinFilter=POINT; MagFilter=POINT; MipFilter=NONE;};`;
shader("dots",material("", "float4(0,0,0.5,1)", "float4(0,1,0,1)", "POINT"));
const readCenter = "tex2D(tap,float2(4.5/8,4.5/8))";
shader("outer",material(sampleTarget("Child","*=hide;"), "float4(0,0,0.5,1)", readCenter, "POINT"));
const parent = shader("parent",screen(sampleTarget("Parent","*=hide;"), readCenter));
const nested = check("nested",parent,[
    "--assign","Parent:*:outer.fx",
    "--assign","Parent/outer.fx/Child:*:hide",
    "--assign","Parent/outer.fx/Child[0]:*:dots.fx"
]);
assert.deepEqual(nested.programs[0].offscreenTargets.map(t=>t.name),["Parent","Parent/outer.fx/Child"]);
assert.deepEqual(nested.programs[0].skippedTechniques,[]);
assert.ok(nested.execution.effectDraws > 0);
assert.equal(nested.rgbaSha256,solid([0,255,0]));
console.log(JSON.stringify({dims,results}));
