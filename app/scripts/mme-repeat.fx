// The TIME semantic is cast to the repeat count each frame.
// At 30 fps the screen is black on frames 0-29, red on 30-59, yellow on 60-89.
float Standard : STANDARDSGLOBAL <
 string ScriptClass="scene";
 string ScriptOrder="postprocess";
> = 0.8;
float seconds : TIME <bool SyncInEditMode=true;>;
int iteration=0;
float4 black={0,0,0,1};
texture Source : RENDERCOLORTARGET;
float4 FullVS(float4 p:POSITION):POSITION { return p; }
float4 ColorPS():COLOR0 {
    if (iteration==0) return float4(1,0,0,0);
    if (iteration==1) return float4(0,1,0,0);
    return float4(0,0,1,0);
}
technique Dynamic <
 string Script="RenderColorTarget=Source;ScriptExternal=Color;"
               "RenderColorTarget=;ClearSetColor=black;Clear=Color;"
               "LoopByCount=seconds;LoopGetIndex=iteration;Pass=Add;LoopEnd=;";
>{
 pass Add <string Script="Draw=Buffer;";>{
   AlphaBlendEnable=true; SrcBlend=ONE; DestBlend=ONE; ZEnable=false;
   VertexShader=compile vs_3_0 FullVS();
   PixelShader=compile ps_3_0 ColorPS();
 }
}
