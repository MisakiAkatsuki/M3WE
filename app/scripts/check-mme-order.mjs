// Numeric API checks. Supply a private empty working directory. Only these
// generated shaders are trusted. This command does not save or play media.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { deflateSync, inflateSync } from "node:zlib";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";

const [binary, input, folder] = process.argv.slice(2);
if (!folder) throw Error("node check-mme-order.mjs M3WE PROJECT NEW_WORK_DIR");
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
function check(name, file, more = [], frame = 30, project = input) {
    const args = ["--mme-check", resolve(project), "--fx", file, ...more, "--frame", String(frame), "--trust-fx"];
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

const post = shader("outer",screen(`
    shared texture2D StateTX:RENDERCOLORTARGET<int Width=4;int Height=2;int MipLevels=1;>;
    shared texture2D Feedback:RENDERCOLORTARGET;
    shared float Gain=1;
    float4 startValue={0,1,0,1};
    sampler S=sampler_state{Texture=<Feedback>; MinFilter=POINT; MagFilter=POINT;};`,
    "tex2D(S,uv)")
    .replace("RenderColorTarget0=source;", "RenderColorTarget0=StateTX;ClearSetColor=startValue;Clear=Color;RenderColorTarget0=source;")
);
const before = screen(`
    shared texture2D StateTX:RENDERCOLORTARGET;
    shared texture2D Feedback:RENDERCOLORTARGET<int Width=2; int Height=2;>;
    shared float Gain;
    sampler S=sampler_state{Texture=<StateTX>;MinFilter=POINT;MagFilter=POINT;};`,
    "float4(1,tex2D(S,uv).g,Gain,1)")
    .replace('string ScriptOrder="postprocess";','string ScriptOrder="preprocess";string Script="Technique=Technique?Show:Ignore;";')
    .replace('RenderColorTarget0=source;ScriptExternal=Color;RenderColorTarget0=;', 'RenderColorTarget0=Feedback;')
    .replace("technique Show", "technique Ignore {}\ntechnique Show");
const inner = shader("inner",before);
const reversed = check("reversed",post,["--fx", inner]);
const normal = check("normal",inner,["--fx",post]);
for (const r of [reversed,normal]) {
    assert.deepEqual(r.programs.map(p=>p.scriptOrder),["preprocess","postprocess"]);
    assert.deepEqual(r.programs.map(p=>p.unboundSharedInputs),[[],[]]);
    const size = (n,id)=>r.programs[n].renderTargets.find(t=>t.name===id);
    assert.deepEqual(size(0,"StateTX"),size(1,"StateTX"));
    assert.deepEqual(size(1,"Feedback"),size(0,"Feedback"));
    assert.equal(r.rgbaSha256,solid([255,255,255]));
}
assert.deepEqual(reversed.programs.map(p=>p.index),[2,1]);
const other = shader("other",before.replace("texture2D StateTX","texture StateTX"));
const typed = check("typed",post,["--fx",other]);
assert.deepEqual(typed.programs[0].unboundSharedInputs,["StateTX"]);
assert.equal(typed.rgbaSha256,solid([255,0,255]));

// A pre-process draw must survive the scene clear. No material, edge or
// ground pass draws anything in the second program, so all pixels stay green.
const backdrop = shader("background",screen("","float4(0,1,0,1)")
    .replace('string ScriptOrder="postprocess";','string ScriptOrder="preprocess";string Script="Technique=Show;";')
    .replace("RenderColorTarget0=source;ScriptExternal=Color;","")
    .replace("technique Show","technique Ignore {}\ntechnique Show"));
const invisible = shader("empty",["object","object_ss","edge","shadow","zplot"]
    .map(r=>'technique T'+r+' <string MMDPass="'+r+'";> {}').join("\n"));
const r = check("backdrop",invisible,["--fx",backdrop]);
assert.equal(r.rgbaSha256,solid([0,255,0]));
assert.deepEqual(r.programs.map(p=>p.scriptOrder),["preprocess","standard"]);

// Empty material techniques must remove the original mesh while retaining
// the project's plate. A pre-process drawing over it still takes priority.
const saved = join(dir,"original.m3we");
const copy = spawnSync(resolve(binary), ["--save-as", resolve(input), saved], { windowsHide:true, encoding:"utf8" });
if (copy.error) throw copy.error;
assert.equal(copy.status,0,copy.stderr);
const raw = readFileSync(saved);
const project = JSON.parse(inflateSync(raw.subarray(16)));
const job = project.settings.job;
const blue = [16,25,40];
Object.assign(job, { use_plate:true, background:blue, plate:null, still_plate:null });
const bytes = Buffer.from(JSON.stringify(project));
const header = Buffer.from(raw.subarray(0,16));
header.writeUInt32LE(bytes.length,12);
const scene = join(dir,"plate.m3we");
writeFileSync(scene,Buffer.concat([header,deflateSync(bytes)]),{flag:"wx"});
assert.equal(check("plate",invisible,[],30,scene).rgbaSha256,solid(blue));
assert.equal(check("preprocessOverPlate",invisible,["--fx",backdrop],30,scene).rgbaSha256,solid([0,255,0]));

// The outer effect owns the screen used by the inner one. Check a value
// above white, a negative value and a mid-tone, with and without an
// intervening normalized target. Use exact marker colors across GPUs.
const ramp = shader("ramp",screen("","float4(3,-0.5,0.25,1)"));
function readLayer(name, format, expected) {
    const src = screen(
        'sampler readScene=sampler_state{Texture=<source>;MinFilter=Point;MagFilter=Point;};',
        `all(abs(tex2D(readScene,uv).rgb-${expected})<0.003)?float4(0,1,0,1):float4(1,0,1,1)`
    ).replace('source:RENDERCOLORTARGET;',`source:RENDERCOLORTARGET<string Format="${format}";>;`);
    return shader(name,src);
}
const hdr = readLayer("floating","A16B16G16R16F","float3(3,-0.5,0.25)");
const ldr = readLayer("normalized","A8R8G8B8","float3(1,0,0.25)");
for (const [name, destination] of [["floatInput",hdr],["byteInput",ldr]]) {
    const out = check(name,ramp,["--fx",destination]);
    assert.equal(out.rgbaSha256,solid([0,255,0]),name);
}
console.log(JSON.stringify({dims,results}));
