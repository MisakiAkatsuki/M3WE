// Numeric API checks. Supply a private empty working directory. Only these
// generated shaders are trusted. This command does not save or play media.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";

const [binary, input, folder] = process.argv.slice(2);
if (!folder) throw Error("node check-mme-state.mjs M3WE PROJECT NEW_WORK_DIR");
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

const green = [0,255,0];
const tint = shader("color",screen(`
float4 amb : AMBIENT <string Object="Light";>;
texture cleared:RENDERCOLORTARGET;
sampler smp=sampler_state{Texture=<cleared>;MinFilter=POINT;MagFilter=POINT;};
bool owner:CONTROLOBJECT<string name="(OffscreenOwner)";>;
`, "(!owner && amb.r>0 && all(abs(tex2D(smp,uv)-amb)<0.005))?float4(0,1,0,1):float4(1,0,0,1)")
    .replace("RenderColorTarget0=source;", "RenderColorTarget0=cleared;ClearSetColor=amb;Clear=Color;RenderColorTarget0=source;"));
const color = check("color",tint);
assert.equal(color.rgbaSha256,solid(green));

// On frame 30 a depth of 0.5 is above the frame duration, but below the
// timeline position in seconds. Reset depth before both draws.
const z = shader("depth",screen(`
float dt:ELAPSEDTIME<bool SyncInEditMode=true;>;
float now:TIME<bool SyncInEditMode=true;>;
texture depthSurface:RENDERDEPTHSTENCILTARGET;
`, "float4(0,1,0,1)")
    .replace("o.pos=p;","o.pos=p; o.pos.z=0.5;")
    .replace("Pass=P;", "RenderDepthStencilTarget=depthSurface;ClearSetDepth=dt;Clear=Depth;Pass=P;ClearSetDepth=now;Clear=Depth;Pass=Q;")
    .replace("pass P", `pass Q<string Script="Draw=Buffer;";>{
        AlphaBlendEnable=false; ZEnable=true; ZFunc=Greater; CullMode=None;
        VertexShader=compile vs_3_0 VS(); PixelShader=compile ps_3_0 Red();
    }
    pass P`)
    .replace("technique Show", "float4 Red(float2 uv:TEXCOORD0):COLOR0{return float4(1,0,0,1);}\ntechnique Show")
    .replace("AlphaBlendEnable=false; CullMode=None;","AlphaBlendEnable=false; ZEnable=true; ZFunc=Greater; CullMode=None;"));
assert.equal(check("depth",z).rgbaSha256,solid(green));

// UseToon excludes accessories. Compare selection in the technique and in
// the runtime loop. Two indices in one iteration must both resolve to 0.
function objectTest(useLoop) {
    const roles = ["object","object_ss"].map(r => `
technique Draw${r}<string MMDPass="${r}"; ${useLoop ?
    'string Script="LoopByCount=active;LoopByCount=use_toon;LoopGetIndex=idx1;LoopGetIndex=idx2;Pass=P;LoopEnd=;LoopEnd=;";' :
    'bool UseToon=true;'}> {
    pass P { CullMode=None; AlphaBlendEnable=false;
        VertexShader=compile vs_3_0 VS(); PixelShader=compile ps_3_0 PS(); }
}
technique Fallback${r}<string MMDPass="${r}";>{}
`).join("\n");
    return `
float4x4 Wvp:WORLDVIEWPROJECTION;
bool active:CONTROLOBJECT<string name="(self)";>;
bool use_toon;
int idx1=${useLoop?1:0}; int idx2=${useLoop?1:0};
struct V{float4 p:POSITION;float id:TEXCOORD0;};
V VS(float4 p:POSITION,int index:_index){V v; v.p=mul(p,Wvp);v.id=(float)(index%2);return v;}
float4 PS(V v):COLOR0{return float4(v.id,idx1+idx2,active?1:0,1);}
${roles}
technique Shadow<string MMDPass="shadow";>{}
technique Edge<string MMDPass="edge";>{}
technique Depth<string MMDPass="zplot";>{}
`;
}
const fixed=check("filter",shader("filter",objectTest(false)));
const loop=check("loop",shader("loop",objectTest(true)));
assert.notEqual(fixed.rgbaSha256,solid([255,255,255]));
assert.equal(loop.rgbaSha256,fixed.rgbaSha256);

// Each child declares a texture with the same local name. Only the two
// matching shared declarations may see the parent's green clear.
function material(id, declaration, expected) {
    shader(id,`
${declaration} carry:OFFSCREENRENDERTARGET;
sampler mapA=sampler_state{Texture=<carry>;MinFilter=POINT;MagFilter=POINT;};
bool owner:CONTROLOBJECT<string name="(OffscreenOwner)";>;
float4x4 Wvp:WORLDVIEWPROJECTION;
float4 VS(float4 p:POSITION):POSITION{return mul(p,Wvp);}
float4 PS():COLOR0{
  bool ok=owner && (tex2D(mapA,float2(.5,.5)).g ${expected});
  return ok?float4(0,1,0,1):float4(1,0,0,1);
}
${["object","object_ss"].map(r=>'technique T'+r+'<string MMDPass="'+r+'";>{pass P{CullMode=None; AlphaBlendEnable=false; VertexShader=compile vs_3_0 VS(); PixelShader=compile ps_3_0 PS();}}').join("\n")}
technique Shadow<string MMDPass="shadow";>{}
technique Edge<string MMDPass="edge";>{}
technique Depth<string MMDPass="zplot";>{}`);
    return `
texture ${id}:OFFSCREENRENDERTARGET<string DefaultEffect="*=${id}.fx;";float4 ClearColor={0,1,0,1};>;
sampler samp${id}=sampler_state{Texture=<${id}>;MinFilter=POINT;MagFilter=POINT;};`;
}
const scoped = shader("scope",screen(`
shared texture carry:OFFSCREENRENDERTARGET<string DefaultEffect="*=hide;";float4 ClearColor={0,1,0,1};>;
${material("reader","shared texture",">0.99")}
${material("localMap","texture","<0.01")}
${material("otherType","shared texture2D","<0.01")}
`, "min(tex2D(sampreader,uv),min(tex2D(samplocalMap,uv),tex2D(sampotherType,uv)))"));
assert.equal(check("scope",scoped).rgbaSha256,solid(green));
console.log(JSON.stringify({dims,results}));
