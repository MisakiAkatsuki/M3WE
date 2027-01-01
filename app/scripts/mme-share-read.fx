// Recover full red and green only when the shared input exceeds 1.
float settings : STANDARDSGLOBAL <
    string ScriptClass = "scene";
    string ScriptOrder = "postprocess";
> = 0.8;

texture frameColor : RENDERCOLORTARGET;
shared texture LightMask : RENDERCOLORTARGET < string Format="A16B16G16R16F"; >;
sampler sceneSampler = sampler_state { Texture = <frameColor>; MinFilter = Point; MagFilter = Point; };
sampler maskSampler = sampler_state { Texture = <LightMask>; MinFilter = Point; MagFilter = Point; };
bool present : CONTROLOBJECT < string name = "mme-share-write.x"; >;
float2 resolution : VIEWPORTPIXELSIZE;
struct Screen {
    float4 clip : POSITION;
    float2 uv : TEXCOORD0;
};
Screen vertex(float4 position : POSITION, float2 uv : TEXCOORD0) {
    Screen o;
    o.clip = position;
    o.uv = uv + 0.5 / resolution;
    return o;
}
float4 show(float2 uv : TEXCOORD0) : COLOR0 {
    return float4(present ? saturate(tex2D(maskSampler,uv).rg - 1) : float2(0,0),tex2D(sceneSampler,uv).b,1);
}
technique Show <
    string Script = "RenderColorTarget0=frameColor;ScriptExternal=Color;RenderColorTarget0=;Pass=Mask;";
> {
    pass Mask <string Script = "Draw=Buffer;";> {
        VertexShader = compile vs_3_0 vertex();
        PixelShader = compile ps_3_0 show();
    }
}
