// Numeric API checks. Supply a private empty working directory. Only these
// generated shaders are trusted. This command does not save or play media.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";

const [binary, input, folder] = process.argv.slice(2);
if (!folder) throw Error("node check-mme-material.mjs M3WE PROJECT NEW_WORK_DIR");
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

// Compare every visible surface against the same constant output. The
// test shader selects a distinct branch for each pair of texture flags.
function material(validate, translucent) {
    const techniques = [];
    for (const role of ["object","object_ss"]) {
        for (const map of [true,false]) {
            for (const sphere of [true,false]) {
                techniques.push(`
technique T${techniques.length}<string MMDPass="${role}";bool UseTexture=${map};bool UseSphereMap=${sphere};>{
    pass P { CullMode=None; AlphaBlendEnable=false;
       VertexShader=compile vs_3_0 VS();PixelShader=compile ps_3_0 PS(${map},${sphere}); }
}`);
            }
        }
    }
    return `
#ifndef MME_MIPMAP
#error MME_MIPMAP is missing
#endif
float4x4 Wvp:WORLDVIEWPROJECTION;
float4 D:DIFFUSE<string Object="Geometry";>;
float3 A:AMBIENT<string Object="Geometry";>;
float4 E:EMISSIVE<string Object="Geometry";>;
float4 S:SPECULAR<string Object="Geometry";>;
float Pwr:SPECULARPOWER<string Object="Geometry";>;
float4 T:TOONCOLOR;
float3 Edge:EDGECOLOR;
float4 FloorColor:GROUNDSHADOWCOLOR;
float3 Ld:DIFFUSE<string Object="Light";>;
float4 La:AMBIENT<string Object="Light";>;
float4 Ls:SPECULAR<string Object="Light";>;
float4 txA:ADDINGTEXTURE;float4 txM:MULTIPLYINGTEXTURE;
float4 spA:ADDINGSPHERETEXTURE;float4 spM:MULTIPLYINGSPHERETEXTURE;
texture toon:MATERIALTOONTEXTURE;
sampler ramp=sampler_state{ Texture=<toon>; AddressU=CLAMP;AddressV=CLAMP;MagFilter=POINT;MinFilter=POINT;MipFilter=NONE; };
static float4 dc=D*float4(Ld,1.);
static float3 ac=A*La.xyz+E.xyz;
static float3 sc=S.xyz*Ls.xyz;
bool parthf;bool transp;bool spadd;bool opadd;
bool use_texture;bool use_toon;bool use_spheremap;bool use_subtexture;
int VertexCount;int SubsetCount;int SubsetIndex;
float4 VS(float4 p:POSITION):POSITION {return mul(p,Wvp);}
float4 PS(uniform bool expected,uniform bool hasSphere):COLOR0 {
    // MMD 9.32 + MME 0.37 separate the light's ambient and diffuse
    // components differently in the model and X drawing groups.
    bool lighting = use_toon
        ? all(Ld==0) && all(La.xyz==Ls.xyz) && S.a==0 && E.a==0
        : all(Ld==1) && all(abs(La.xyz+0.3-Ls.xyz)<0.0001) &&
          ((S.a==1 && E.a==1 && Pwr==0) ||
           (S.a==0 && E.a==0 && D.a==0 && Pwr==0.1 &&
            all(D.rgb==0.5) && all(S.rgb==0.05)));
    bool valid = use_texture==expected && use_spheremap==hasSphere &&
        (!spadd || use_spheremap) && (!use_subtexture || use_spheremap) &&
        VertexCount>=3 && SubsetCount>SubsetIndex && SubsetIndex>=0 &&
        transp==${translucent} && !parthf && Pwr>=0 &&
        lighting && all(abs(D.rgb-A)<0.0001) &&
        all(abs(dc.xyz-D.rgb*Ld)<0.0001) && all(abs(ac-(D.rgb*La.xyz+E.xyz))<0.0001) &&
        all(abs(sc-S.xyz*Ls.xyz)<0.0001) && La.w==1 && Ls.w==1 && FloorColor.a>=0 &&
        all(abs(Edge)<100) && (use_toon || (all(txA==0) && all(txM==1) && all(spA==0) && all(spM==1))) &&
        (!use_toon || all(abs(tex2D(ramp,float2(0,1)).rgb-T.rgb)<0.005));
    return ${validate?"valid":"true"} ? float4(0,1,0,1):float4(1,0,0,1);
}
${techniques.join("\n")}
technique Shadow<string MMDPass="shadow";>{}
technique EdgePass<string MMDPass="edge";>{}
technique Depth<string MMDPass="zplot";>{}
`;
}
for (const [name, validate, translucent] of [["baseline",false,false],["material",true,false],["toggle",true,true]]) {
    const r=check(name,shader(name,material(validate,translucent)),translucent?["--set","transp=1"]:[]);
    assert.deepEqual(r.programs[0].skippedTechniques,[]);
    assert.notEqual(r.rgbaSha256,solid([255,255,255]));
    assert.equal(r.rgbaSha256,results.baseline);
}
// The reference PMM has a multi-material model. Only a nonzero subset can
// produce green. Reusing just the first full-screen call loses this result.
const subsets=check("subsets",shader("subsets",`
float Script:STANDARDSGLOBAL<string ScriptClass="object";> = 0.8;
int SubsetIndex;
float4 VS(float4 p:POSITION):POSITION{return p;}
float4 PS():COLOR0{clip(SubsetIndex-0.5);return float4(0,1,0,1);}
technique Paint<string MMDPass="object";>{
    pass P<string Script="Draw=Buffer;";>{
        ZEnable=false;ZWriteEnable=false;AlphaBlendEnable=false;CullMode=None;
        VertexShader=compile vs_3_0 VS();
        PixelShader=compile ps_3_0 PS();
    }
}
technique Edge<string MMDPass="edge";>{}
technique Ground<string MMDPass="shadow";>{}
technique Plot<string MMDPass="zplot";>{}
`));
assert.deepEqual(subsets.programs[0].skippedTechniques,[]);
assert.equal(subsets.rgbaSha256,solid([0,255,0]));
const imports = `
shared texture Referenced:RENDERCOLORTARGET;
shared texture Unused:RENDERCOLORTARGET;
sampler sr=sampler_state{Texture=<Referenced>;};
sampler su=sampler_state{Texture=<Unused>;};`;
const diagnostic=check("imports",shader("imports",screen(imports,"tex2D(sr,uv)")));
assert.deepEqual(diagnostic.programs[0].unboundSharedInputs,["Referenced"]);
console.log(JSON.stringify({dims,results}));
