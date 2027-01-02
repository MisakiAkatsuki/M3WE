// Numeric API checks. Supply a private empty working directory. Only these
// generated shaders are trusted. This command does not save or play media.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { constants, copyFileSync, existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";

const [binary, input, folder] = process.argv.slice(2);
if (!folder) throw Error("node check-mme-candidates.mjs M3WE PROJECT NEW_WORK_DIR");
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

// Both the script parser and the shader compiler may reject candidates.
// The last valid technique must still run, preserving the compile argument.
const paint = screen("", "chosen?float4(0,1,0,1):float4(1,0,0,1)")
    .replace("float4 PS(float2 uv:TEXCOORD0)", "float4 PS(float2 uv:TEXCOORD0,uniform bool chosen)")
    .replace("ps_3_0 PS()", "ps_3_0 PS(true)");
const show = paint.slice(paint.indexOf("technique Show"));
const list = paint.slice(0,paint.indexOf("technique Show"))
    .replace('string ScriptClass=', 'string Script="Technique=Technique?BadPlan:BadCode:Show:Ignore;";string ScriptClass=')
    + show.replace("Show","BadPlan").replace("Pass=P;","Pass=Absent;")
    + show.replace("Show","BadCode").replace("PS(true)","MissingEntry()")
    + show + show.replace("Show","Ignore").replace("PS(true)","PS(false)");
const order = check("order",shader("order",list));
assert.equal(order.rgbaSha256,solid([0,255,0]));
assert.deepEqual(order.programs[0].skippedTechniques.map(t=>t.name).sort(),["BadCode","BadPlan"]);
assert.deepEqual(order.warnings,order.programs[0].skippedTechniques);
for (const diagnostic of order.warnings) {
  assert.ok(diagnostic.file && diagnostic.reason.trim() && diagnostic.stage);
  assert.equal(diagnostic.layer,1);
}
const first=check("first",shader("first",paint.replace("PS(true)","PS(false)")+show.replace("Show","Next")));
assert.equal(first.rgbaSha256,solid([255,0,0]));

// An input, a member, a helper result and an ordinary local can all be
// wider than the assignment destination. Preserve scalar broadcasts.
const truncate = screen(
    "float2 leading(float4 stream) { return stream; }",
    "all(uv==float2(0.25,0.75))?float4(0,1,0,1):float4(1,0,0,1)"
).replace("float2 uv:TEXCOORD0){ Output", "float4 incoming:TEXCOORD0){ Output")
 .replace("o.uv=uv+0.5/size;", [
    "incoming=float4(0.25,0.75,0.5,1); o.uv=incoming;",
    "float head=o.uv; float2 pair=leading(incoming);",
    "float2 wide=0.0; { float4 wide=incoming; o.uv=wide; }",
    "o.uv+=wide; if(head!=pair.x) o.uv=0.0;"
 ].join(" "));
assert.equal(check("truncate",shader("truncate",truncate)).rgbaSha256,solid([0,255,0]));

// Screen passes use the same virtual accessory for WORLD and (self).
const world = screen(
    'float4x4 W:WORLD; float si:CONTROLOBJECT<string name="(self)"; string item="Si";>;',
    "si==25 && W[0][0]==si && W[1][1]==si && W[2][2]==si && W[3][3]==1"
    + " ? float4(0,1,0,1) : float4(1,0,0,1)"
);
assert.equal(check("world",shader("world",world),["--scale","2.5"]).rgbaSha256,solid([0,255,0]));

// Do not erase the compiler's original cause if selection runs out of
// alternatives. Check both an invalid script and a rejected GPU candidate.
const invalid = paint.slice(0,paint.indexOf("technique Show"))
    + show.replace("Show","BadPlan").replace("Pass=P;","Pass=Absent;")
    + show.replace("Show","BadCode").replace("PS(true)","MissingEntry()");
const bad = spawnSync(resolve(binary),["--mme-check",resolve(input),"--fx",shader("diagnostic",invalid),
    "--frame","30","--trust-fx"],{windowsHide:true,encoding:"utf8"});
if (bad.error) throw bad.error;
assert.equal(bad.status,1);
const failed = JSON.parse(bad.stdout);
assert.equal(failed.ok,false);
for (const part of ["diagnostic.fx", "BadPlan", "BadCode", "Pass P", "Slang", "MissingEntry"]) {
    assert.ok(failed.error.message.includes(part), failed.error.message);
}

const roles=["object","object_ss","edge","shadow","zplot"];
const rejected = check("rejected",shader("rejected",roles.map(r=>
    'technique Reject'+r+' <string MMDPass="'+r+'";>{pass P{VertexShader=compile vs_3_0 BadEntry();}}\n'
    +'technique Empty'+r+' <string MMDPass="'+r+'";>{}').join("\n")));
assert.equal(rejected.rgbaSha256,solid([255,255,255]));
assert.equal(rejected.execution.status,"no-draws");
assert.equal(rejected.execution.effectDraws,0);
assert.ok(rejected.programs[0].skippedTechniques.length>0);
const standard = check("fallback",shader("fallback",roles.map(r=>
    'technique Only'+r+' <string MMDPass="'+r+'";>{pass P{VertexShader=compile vs_3_0 BadEntry();}}').join("\n")));
assert.notEqual(standard.rgbaSha256,rejected.rgbaSha256);
assert.equal(standard.execution.status,"standard-only");
assert.equal(standard.execution.effectDraws,0);
assert.ok(standard.execution.standardDraws>0);
assert.ok(standard.programs[0].skippedTechniques.length>0);
assert.ok(standard.warnings.every(d=>d.reason && d.name));
assert.ok(standard.programs[0].standardRoles.includes("object"));

// The reader has a different owner and its own control registered first.
// Share a CP932 filename, an animated image's clock, a control, an array,
// and the depth buffer. A fresh depth texture would fail the second test.
const frames=join(dir,"frames");
const inputFile=new URL("./mme-time.mjs",import.meta.url);
const made=spawnSync(process.execPath,[fileURLToPath(inputFile),frames],{windowsHide:true,encoding:"utf8"});
if (made.status!==0) throw Error(made.stderr);
copyFileSync(join(frames,"clock.png"),join(dir,"赤.png"),constants.COPYFILE_EXCL);
const writer=screen(`
shared float seek : CONTROLOBJECT<string name="(self)";string item="Si";>;
shared float weights[2]={0.25,0.75};
shared texture frames:ANIMATEDTEXTURE<string ResourceName="JP.png";string SeekVariable="seek";>;
shared texture depthTX:RENDERDEPTHSTENCILTARGET<int3 Dimensions={${dims[0]},${dims[1]},1};string Format="D16";>;
float z0=0.75;
`,"float4(1,0,0,1)")
    .replace("Pass=P;","RenderDepthStencilTarget=depthTX;ClearSetDepth=z0;Clear=Depth;RenderDepthStencilTarget=;Pass=P;");
const [head,tail]=writer.split("JP.png");
const w=shader("writer",Buffer.concat([Buffer.from(head),Buffer.from([0x90,0xd4]),Buffer.from(".png"+tail)]));
const r=shader("reader",screen(`
float other:CONTROLOBJECT<string name="(self)";string item="Si";>;
shared float seek:CONTROLOBJECT;
shared float weights[2];
shared texture frames:ANIMATEDTEXTURE;
sampler p = sampler_state{Texture=<frames>; MagFilter=POINT; MinFilter=POINT;};
shared texture depthTX:RENDERDEPTHSTENCILTARGET;
`, "(abs(other-10)<0.001 && abs(seek-10.125)<0.001 && weights[1]-weights[0]==0.5)?tex2D(p,uv):float4(0,0,1,1)")
    .replace("o.pos=p;","o.pos=p;o.pos.z=0.5;")
    .replace("Pass=P;","RenderDepthStencilTarget=depthTX;Pass=P;")
    .replace("CullMode=None;", "CullMode=None;ZEnable=true;ZFunc=Less;"));
const imports=check("imports",w,["--scale","1.0125","--fx",r]);
assert.deepEqual(imports.programs[1].unboundSharedInputs,[]);
assert.ok(imports.programs[1].sharedInputs.includes("frames"));
assert.equal(imports.rgbaSha256,solid([0,255,0]));
assert.equal(imports.execution.status,"drawn");
assert.deepEqual(imports.execution.missingControllers,[]);

// MMD with MME 0.37 resolves nested includes relative to the main effect
// before searching the current include directory. Exercise the ambiguity.
const sub=join(dir,"sub");
mkdirSync(sub);
writeFileSync(join(dir,"tone.fxsub"),"float bias(){return 0.25;}\n",{flag:"wx"});
writeFileSync(join(sub,"tone.fxsub"),"float bias(){return 0.75;}\n",{flag:"wx"});
writeFileSync(join(sub,"wrap.fxsub"),'#include "tone.fxsub"\n',{flag:"wx"});
const numeric = screen(
    '#include "sub/wrap.fxsub"\nfloat value:USER_PARAMETER=0.25;\n'
    + "float3 bend(){return refract(float4(1,0,0,0),float3(0,1,0),1);}",
    "value==bias() && (FLOAT)bend().x==1 ? float4(0,1,0,1) : float4(1,0,0,1)"
);
assert.equal(check("numeric",shader("numeric",numeric)).rgbaSha256,solid([0,255,0]));

// Nonintegral samples from D3DX9 tx_1_0 and the two stages in MME. The
// three-channel result in the 8-bit MMD viewport was (175,122,105).
const noise=screen("float3 probe(float t){return float3(noise(float2(1.45,.528)*t),"
    +"noise(float2(.33,.17)*t),noise(float2(.286,42)*t));}",
    "float4(.5 + .49*probe(size.x/size.x), 1)");
assert.equal(check("noise",shader("noise",noise)).rgbaSha256,solid([175,122,105]));

const feedback = screen(
    "float4 green=float4(0,1,0,1); texture image:RENDERCOLORTARGET;\n"
    +"sampler S=sampler_state{Texture=(image); MinFilter=Point; MagFilter=Point; MipFilter=ANISOTROPIC;};",
    "float4(tex2D(S,uv).g,1-tex2D(S,uv).g,0.5,1)"
).replace("technique Show","float4 Copy(float2 uv:TEXCOORD0):COLOR0 {return tex2D(S,uv);}\ntechnique Show")
 .replace("Pass=P;", "RenderColorTarget0=image;ClearSetColor=green;Clear=Color;Pass=P;RenderColorTarget0=;Pass=Blit;")
 .replace(/}\s*$/, 'pass Blit<string Script="Draw=Buffer;";>{AlphaBlendEnable=false;CullMode=None;'
    +'VertexShader=compile vs_3_0 VS();PixelShader=compile ps_3_0 Copy();}}');
const reuse=check("feedback",shader("feedback",feedback));
assert.equal(reuse.execution.effectDraws,2);
// The 0.5 blue channel read back as 0x7f in the MMD + MME viewport.
assert.equal(reuse.rgbaSha256,solid([255,0,127]));

// Check DIFFUSE on a screen effect paired with an unmodified X mesh.
// This triangle lies outside the camera; only its material participates.
const owner=join(dir,"material.x");
writeFileSync(owner,[
    "xof 0303txt 0032",
    "Mesh T {3;0.0;-100.0;0.0;,0.1;-100.0;0.0;,0.0;-100.1;0.0;;1;3;0,1,2;;",
    "MeshMaterialList {1;1;0;;Material A {0.2;0.4;0.8;0.6;;1.0;0.0;0.0;0.0;;0.0;0.0;0.0;;} } }"
].join("\n"),{flag:"wx"});
shader("material",screen('float4 d:DIFFUSE<string Object="Geometry";>;',
    "all(abs(d-float4(.2,.4,.8,.6))<.0001) ? float4(0,1,0,1) : float4(1,0,0,1)"));
assert.equal(check("material",owner).rgbaSha256,solid([0,255,0]));
console.log(JSON.stringify({dims,results}));
