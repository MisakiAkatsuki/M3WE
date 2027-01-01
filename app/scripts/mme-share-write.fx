// Share a floating point mask without altering the visible scene.
float settings : STANDARDSGLOBAL <
    string ScriptClass = "scene";
    string ScriptOrder = "postprocess";
> = 0.8;

texture frameColor : RENDERCOLORTARGET;
shared texture LightMask : RENDERCOLORTARGET < string Format="A16B16G16R16F"; >;
sampler sceneSampler = sampler_state { Texture = <frameColor>; MinFilter = Point; MagFilter = Point; };
float2 resolution : VIEWPORTPIXELSIZE;
float4 clearBackground = float4(0.125,0.25,0.75,1);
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
float4 mask(float2 uv : TEXCOORD0) : COLOR0 {
    return uv.x < 0.5 ? float4(2,0,0,1) : float4(0,2,0,1);
}
float4 scene(float2 uv : TEXCOORD0) : COLOR0 {
    return tex2D(sceneSampler,uv);
}
technique Share <
    string Script =
        "RenderColorTarget0=frameColor;ClearSetColor=clearBackground;Clear=Color;ScriptExternal=Color;"
        "RenderColorTarget0=LightMask;Pass=Publish;"
        "RenderColorTarget0=;Pass=Original;";
> {
    pass Publish <string Script = "Draw=Buffer;";> {
        VertexShader = compile vs_3_0 vertex();
        PixelShader = compile ps_3_0 mask();
    }
    pass Original <string Script = "Draw=Buffer;";> {
        VertexShader = compile vs_3_0 vertex();
        PixelShader = compile ps_3_0 scene();
    }
}
