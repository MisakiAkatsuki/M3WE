// Numeric API checks. Supply a private empty working directory. Only these
// generated shaders are trusted. This command does not save or play media.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";

const [binary, input, folder] = process.argv.slice(2);
if (!folder) throw Error("node check-mme-api.mjs M3WE PROJECT NEW_WORK_DIR");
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
const roles = ["object","object_ss","shadow","edge","zplot"];
const all = content => roles.map(r => 'technique T'+r+' <string MMDPass="'+r+'";> {'+content+'}').join("\n");
const absent = check("empty",shader("omit",all("")));
assert.equal(absent.rgbaSha256,solid([255,255,255]));
assert.deepEqual(absent.programs[0].emptyTechniques,roles);
const standard = check("standard",shader("standard",all("pass DrawIt {}")));
assert.notEqual(standard.rgbaSha256,absent.rgbaSha256);
const missing = check("missing",shader("missing",'technique NoneHere <string MMDPass="edge";string Subset="99999-";>{ }'));
assert.equal(standard.rgbaSha256,missing.rgbaSha256);
const number = check("index",shader("index",`
float4x4 Wvp:WORLDVIEWPROJECTION;
int VertexCount;
struct V{float4 p:POSITION;float id:TEXCOORD0;};
V Vertex(float4 p:POSITION,int index:_INDEX){V v; v.p=mul(p,Wvp);v.id=(float)index/max(1,VertexCount);return v;}
float4 Color(V v):COLOR0 {return float4(v.id,1,0,1);}
technique T0 {pass P{VertexShader=compile vs_3_0 Vertex(); PixelShader=compile ps_3_0 Color();}}
technique T1 <string MMDPass="object_ss";>{pass P{VertexShader=compile vs_3_0 Vertex(); PixelShader=compile ps_3_0 Color();}}
`));
assert.ok(![absent.rgbaSha256,standard.rgbaSha256].includes(number.rgbaSha256));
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
const buffer = (name, rules) => check(name,shader(name,screen(`
texture viewBuffer:OFFSCREENRENDERTARGET<string Description="Layer"; string DefaultEffect="${rules}"; float4 ClearColor={1,1,1,1};>;
sampler ext=sampler_state{Texture=<viewBuffer>;};`, "tex2D(ext,uv)")));
const none = buffer("native","*=none;");
assert.notEqual(none.rgbaSha256,absent.rgbaSha256);
assert.equal(none.programs[0].offscreenTargets[0].description,"Layer");
const hide = buffer("hide","?*=hide;*=none;");
assert.equal(hide.rgbaSha256,absent.rgbaSha256);
const writer = shader("setter",screen("shared float Amount=1;shared float4 Mix={1,0,1,1};bool Private=true;","float4(1,1,1,1)"));
const reader = shader("getter",screen("shared float Amount; shared float4 Mix;shared bool Private=false;", "float4(Amount,Mix.x,Private?1:0,Mix.a)"));
const shared = check("shared",writer,["--fx",reader]);
assert.equal(shared.rgbaSha256,solid([255,255,0]));
assert.deepEqual(shared.programs[1].sharedParameterInputs,["Amount","Mix"]);
// Identities include implicit Camera, explicit Camera and Light. The
// threshold accounts for cancellation at large light projection ranges.
const bases = ["World","View","Projection","WorldView","ViewProjection","WorldViewProjection"];
const inversions = ["", "Inverse","Transpose","InverseTranspose"];
let declarations = "", tests = [];
for (const [i,ref] of ["Camera","Light"].entries()) {
    const prefix = "test"+i;
    for(const m of bases) {
        for(const suffix of inversions) {
            const sym = m+suffix;
            declarations += "float4x4 " + prefix + sym + ":" + sym + '<string oBJeCt="' + ref + '";>;\n';
        }
        const a = prefix+m;
        tests.push("matches(mul("+a+","+a+"Inverse),eyeMatrix)", "matches(transpose("+a+"),"+a+"Transpose)", "matches(transpose("+a+"Inverse),"+a+"InverseTranspose)");
    }
    for (const [a,b] of [["World","View"],["View","Projection"],["World","ViewProjection"]]) {
        tests.push(`matches(mul(${prefix+a},${prefix+b}),${prefix+a+b})`);
    }
}
declarations += `
float4x4 implicitCamera:WORLDVIEWPROJECTION;
float4 lightPos:POSITION<string Object="Light";>;
float3 lightDir:DIRECTION<string Object="Light";>;
float3 cameraEye:POSITION<string Object="Camera";>;
float3 cameraLook:DIRECTION<string Object="Camera";>;
static const float4x4 eyeMatrix=float4x4(1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1);
bool matches(float4x4 a,float4x4 b){
    return all(abs(a[0]-b[0])<0.02)&&all(abs(a[1]-b[1])<0.02)&&all(abs(a[2]-b[2])<0.02)&&all(abs(a[3]-b[3])<0.02);
}
`;
tests.push("matches(implicitCamera,test0WorldViewProjection)",
 "length(lightPos.xyz + lightDir)<0.0001", "lightPos.w==0.0",
 "length(mul(float4(cameraEye,1),test0View).xyz)<0.01",
 "mul(float4(cameraLook,0),test0View).z>0.99");
const matrices = check("transforms",shader("transforms",screen(declarations,"float4(0,("+tests.join(" && ")+")?1:0,0,1)")));
assert.equal(matrices.rgbaSha256,solid([0,255,0]));
const controls=check("defaults",shader("controls",screen(`
bool xa:CONTROLOBJECT<string name="NonexistentAccessory_57FB.x";>;
float xs:CONTROLOBJECT<string name="NonexistentAccessory_57FB.x";>;
float xt:CONTROLOBJECT<string name="NonexistentAccessory_57FB.x";string item="Tr";>;
float3 xp:CONTROLOBJECT<string name="NonexistentAccessory_57FB.x";string item="XYZ";>;
float4x4 xm:CONTROLOBJECT<string name="NonexistentAccessory_57FB.x";>;
float4 mp:CONTROLOBJECT<string name="NonexistentModel_57FB.pmd";string item="Bone";>;
float4x4 mm:CONTROLOBJECT<string name="NonexistentModel_57FB.pmd";string item="Bone";>;
float ms:CONTROLOBJECT<string name="NonexistentModel_57FB.pmd";>;
float mv:CONTROLOBJECT<string name="NonexistentModel_57FB.pmd";string item="Expression";>;
float ownerSize:CONTROLOBJECT<string name="(self)";string item="Si";>;
`,"!xa && xs==10 && xt==0 && all(xp==0) && xm[2][2]==10 && xm[3][3]==1 && all(mp.xyz==0) && mp.w==1 && mm[0][0]==1 && mm[2][2]==1 && ms==1 && mv==0 && ownerSize==20 ? float4(0,1,0,1) : float4(1,0,0,1)")),["--scale","2"]);
assert.equal(controls.rgbaSha256,solid([0,255,0]));
const events = check("inputs", fileURLToPath(new URL("./mme-inputs.fx",import.meta.url)));
assert.equal(dims[0]%4,0);
const stripes = Buffer.concat([[188,188,188],[128,128,128],[255,0,0],[0,255,0]].map(rgb=>Buffer.alloc(dims[0],Buffer.from([...rgb,255]))));
assert.equal(events.rgbaSha256,createHash("sha256").update(Buffer.alloc(dims[0]*dims[1]*4,stripes)).digest("hex"));
console.log(JSON.stringify({dims,results}));
