// Four D3D9 targets with per-target write masks and a shared sampling helper.
// The left eighth is discarded before writing the four color targets.
float settings : STANDARDSGLOBAL < string ScriptClass = "scene"; string ScriptOrder = "postprocess"; > = 0.8;
texture inputScene : RENDERCOLORTARGET;
texture firstRT : RENDERCOLORTARGET;
texture secondRT : RENDERCOLORTARGET;
texture thirdRT : RENDERCOLORTARGET;
texture fourthRT : RENDERCOLORTARGET;
sampler image = sampler_state {Texture = <inputScene>;};
sampler sa = sampler_state {Texture = <firstRT>;};
sampler sb = sampler_state {Texture = <secondRT>;};
sampler sc = sampler_state {Texture = <thirdRT>;};
sampler sd = sampler_state {Texture = <fourthRT>;};
float2 size : VIEWPORTPIXELSIZE;
float4 black = {0,0,0,0};
int Mode = 0;
bool Flip = false;

struct Vert {float4 clip : POSITION; float2 uv : TEXCOORD0;};
Vert screenVS(float4 p : POSITION, float2 uv : TEXCOORD0) {
    Vert v; v.clip=p; v.uv=uv+0.5/size; return v;
}
float4 readAt(float2 uv, sampler2D source) { return tex2D(source, uv); }
float4 choosePair(sampler2D leftTex, sampler2D rightTex, float2 uv, bool leftSide) {
    return leftSide ? readAt(uv,leftTex) : readAt(uv,rightTex);
}
struct Strips {float4 a : COLOR0; float4 b : COLOR1; float4 c : COLOR2; float4 d : COLOR3;};
Strips splitPS(float2 uv : TEXCOORD0) {
    float3 rgb=readAt(uv,image).rgb;
    if (Mode==1) rgb=float3(1,1,1);
    Strips o;
    o.a=float4(rgb.r,0,0,uv.x<0.125?0.25:1);
    o.b=float4(0,rgb.g,0,1);
    o.c=float4(0,0,rgb.b,1);
    o.d=float4(rgb,1);
    return o;
}
float4 mixPS(float2 uv : TEXCOORD0) : COLOR0 {
    float u=Flip ? 1.0-uv.x : uv.x;
    float4 color=u<0.5 ? choosePair(sa,sb,uv,u<0.25) : choosePair(sc,sd,uv,u<0.75);
    return float4(color.rgb,1);
}
technique Quad <
    string Script =
        "RenderColorTarget0=inputScene;ScriptExternal=Color;"
        "RenderColorTarget0=firstRT;RenderColorTarget1=secondRT;"
        "RenderColorTarget2=thirdRT;RenderColorTarget3=fourthRT;"
        "ClearSetColor=black;Clear=Color;Pass=Separate;"
        "RenderColorTarget3=;RenderColorTarget2=;RenderColorTarget1=;RenderColorTarget0=;Pass=Show;";
> {
    pass Separate < string Script = "Draw=Buffer;"; > {
        VertexShader=compile vs_3_0 screenVS();
        PixelShader=compile ps_3_0 splitPS();
        AlphaBlendEnable=FALSE;
        ColorWriteEnable3=RED|BLUE;
        AlphaTestEnable=TRUE;
        AlphaFunc=GREATER;
        AlphaRef=127;
    }
    pass Show < string Script = "Draw=Buffer;"; > {
        VertexShader=compile vs_3_0 screenVS();
        PixelShader=compile ps_3_0 mixPS();
        AlphaBlendEnable=TRUE;
        SrcBlend=ONE;
        DestBlend=ZERO;
        SeparateAlphaBlendEnable=TRUE;
        SrcBlendAlpha=ONE;
        DestBlendAlpha=ZERO;
    }
}
