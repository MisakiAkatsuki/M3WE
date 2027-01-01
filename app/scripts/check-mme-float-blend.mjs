// Numeric API checks. Supply a private empty working directory. Only these
// generated shaders are trusted. This command does not save or play media.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";

const [binary, input, folder] = process.argv.slice(2);
if (!folder) throw Error("node check-mme-float-blend.mjs M3WE PROJECT NEW_WORK_DIR");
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

// A child pass can request blending even when its parent never enables it.
// Equal depths prevent a second material from blending over the first.
const roles=["object","object_ss"].map((role,i)=>
    'technique T'+i+'<string MMDPass="'+role+'";>{'+
    'pass P<string Script="Draw=Buffer;";>{'+
    'CullMode=None;ZEnable=true;ZWriteEnable=true;ZFunc=Less;'+
    'AlphaBlendEnable=true;SrcBlend=SrcAlpha;DestBlend=InvSrcAlpha;'+
    'VertexShader=compile vs_3_0 WriteVS();PixelShader=compile ps_3_0 WritePS();}}'
).join("\n");
shader("compose",[
    'float Script:STANDARDSGLOBAL<string ScriptClass="sceneorobject";string ScriptOrder="standard";> = 0.8;',
    'float4 WriteVS(float4 p:POSITION):POSITION{return float4(p.xy,0.5,1);}',
    'float4 WritePS():COLOR0{return float4(.75,1.00048828125,0,.5);}',
    roles,
    'technique Ed<string MMDPass="edge";>{}',
    'technique Sh<string MMDPass="shadow";>{}',
    'technique Z<string MMDPass="zplot";>{}'
].join("\n"));
const src = screen([
    'texture TestRT:OFFSCREENRENDERTARGET<int2 Dimensions={16,16};string Format="G32R32F";',
    'float4 ClearColor={.5,1,0,1}; float ClearDepth=1;string DefaultEffect="*=compose.fx";>;',
    'sampler2D readBack=sampler_state{Texture=<TestRT>;MinFilter=Point;MagFilter=Point;MipFilter=None;};',
    'float4 readValue(){float4 c=tex2Dlod(readBack,float4(.5,.5,0,0));',
    'if(c.r!=.625 || c.b!=1 || c.a!=1)return float4(1,0,0,1);',
    'if(c.g==1.000244140625)return float4(0,1,0,1);',
    'if(c.g==1.0)return float4(0,0,1,1);return float4(1,0,0,1);}'
].join("\n"),'readValue()');
const out=check("compose32",shader("compose32",src));
const p=out.programs[0];
assert.deepEqual(p.skippedTechniques,[]);
const rt=p.renderTargets.find(t=>t.name==="TestRT");
assert.equal(rt.format,"G32R32F");
assert.ok(["Rg32Float","Rg16Float"].includes(rt.actual));
assert.equal(out.rgbaSha256,solid(rt.actual==="Rg32Float"?[0,255,0]:[0,0,255]));
console.log(JSON.stringify({dims,storage:rt.actual,results}));
