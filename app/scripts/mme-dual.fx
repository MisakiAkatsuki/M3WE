// MRT smoke test. Left half comes from target 0, right from target 1.
float settings : STANDARDSGLOBAL <
    string ScriptClass = "scene";
    string ScriptOrder = "postprocess";
> = 0.8;

texture frameColor : RENDERCOLORTARGET;
texture redLayer : RENDERCOLORTARGET;
texture cyanLayer : RENDERCOLORTARGET;
sampler imageSampler = sampler_state { Texture = <frameColor>; };
sampler redSampler = sampler_state { Texture = <redLayer>; };
sampler cyanSampler = sampler_state { Texture = <cyanLayer>; };
float2 resolution : VIEWPORTPIXELSIZE;
float Split = 0.5;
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
struct Layers {
    float4 first : COLOR0;
    float4 second : COLOR1;
};
Layers separate(float2 uv : TEXCOORD0) {
    float3 source = tex2D(imageSampler, uv).rgb;
    Layers result;
    result.first = float4(source.r,0,0,1);
    result.second = float4(0,source.g,source.b,1);
    return result;
}
float4 combine(float2 uv : TEXCOORD0) : COLOR0 {
    return uv.x < Split ? tex2D(redSampler,uv) : tex2D(cyanSampler,uv);
}
technique Preview <
    string Script =
        "RenderColorTarget0=frameColor;ScriptExternal=Color;"
        "RenderColorTarget0=redLayer;RenderColorTarget1=cyanLayer;Pass=Separate;"
        "RenderColorTarget1=;RenderColorTarget0=;Pass=Combine;";
> {
    pass Separate <string Script = "Draw=Buffer;";> {
        VertexShader = compile vs_3_0 vertex();
        PixelShader = compile ps_3_0 separate();
    }
    pass Combine <string Script = "Draw=Buffer;";> {
        VertexShader = compile vs_3_0 vertex();
        PixelShader = compile ps_3_0 combine();
    }
}
