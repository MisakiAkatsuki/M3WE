#pragma once
#include "AEHost.hpp"

namespace link3 {
struct Context {
    AEGP_SuiteHandler suites;
    AEGP_LayerH layer=nullptr;
    AEGP_CompH comp=nullptr;
    AEGP_ItemH source=nullptr;
    A_Time time{};
    A_long w=0,h=0;
    wstring path;
    string motions;
    explicit Context(PF_InData *in):suites(in->pica_basicP) {
        auto l=suites.LayerSuite9();
        host(suites.PFInterfaceSuite1()->AEGP_GetEffectLayer(in->effect_ref,&layer));
        host(l->AEGP_GetLayerSourceItem(layer,&source));
        if(source){auto link=asset(suites,source);path=link.path;motions=link.fields;}
        check(extension(path),isMmd?"読み込んだ PMM のレイヤーに適用してください":"読み込んだ .m3we のレイヤーに適用してください");
        host(l->AEGP_GetLayerParentComp(layer,&comp));
        AEGP_ItemH item=nullptr;
        host(suites.CompSuite12()->AEGP_GetItemFromComp(comp,&item));
        host(suites.ItemSuite9()->AEGP_GetItemDimensions(item,&w,&h));
    }
    AEGP_StreamVal2 sample(AEGP_LayerH target, AEGP_LayerStream key) {
        AEGP_StreamVal2 value{};
        host(suites.StreamSuite6()->AEGP_GetLayerStreamValue(target,key,AEGP_LTimeMode_CompTime,&time,FALSE,&value,nullptr));
        return value;
    }
    string position(const A_Matrix4& a) const {
        return number((a.mat[3][0]-w*.5)/100.)+","+number((h*.5-a.mat[3][1])/100.)+","+number(a.mat[3][2]/100.);
    }
    static string forward(const A_Matrix4& a) {
        return number(a.mat[2][0])+","+number(-a.mat[2][1])+","+number(a.mat[2][2]);
    }
    string fromCamera(PF_ProgPtr ref) {
        AEGP_LayerH camera=nullptr;
        host(suites.PFInterfaceSuite1()->AEGP_GetEffectCamera(ref,&time,&camera));
        if(!camera)return {}; // Retain the authored shot until a camera becomes active.
        A_Matrix4 m{};
        host(suites.LayerSuite9()->AEGP_GetLayerToWorldXform(camera,&time,&m));
        double zoom=sample(camera,AEGP_LayerStream_ZOOM).one_d;
        check(zoom>0,"AEカメラのズームを正の値にしてください");
        double fov=std::atan2(h*.5,zoom)*360./3.141592653589793;
        return ",\"view\":["+position(m)+","+forward(m)+","+number(-m.mat[1][0])+","+
            number(m.mat[1][1])+","+number(-m.mat[1][2])+","+number(fov)+"]";
    }
    string fromLights(int lighting) {
        if(!lighting)return {};
        auto l=suites.LayerSuite9();
        A_long n=0;host(l->AEGP_GetCompNumLayers(comp,&n));
        string array;
        int used=0;
        for(A_long i=0;i<n && used<8;i++){
            AEGP_LayerH light=nullptr;
            AEGP_ObjectType type{};
            host(l->AEGP_GetCompLayerByIndex(comp,i,&light));
            host(l->AEGP_GetLayerObjectType(light,&type));
            if(type!=AEGP_ObjectType_LIGHT)continue;
            A_Boolean on=FALSE,active=FALSE;
            host(l->AEGP_IsLayerVideoReallyOn(light,&on));
            host(l->AEGP_IsVideoActive(light,AEGP_LTimeMode_CompTime,&time,&active));
            if(!on||!active)continue;
            AEGP_LightType kind{};
            host(suites.LightSuite3()->AEGP_GetLightType(light,&kind));
            if(kind==AEGP_LightType_ENVIRONMENT || kind==AEGP_LightType_NONE) continue;
            A_Matrix4 m{};
            if(kind!=AEGP_LightType_AMBIENT)host(l->AEGP_GetLayerToWorldXform(light,&time,&m));
            auto color=sample(light,AEGP_LayerStream_COLOR).color;
            double scale=sample(light,AEGP_LayerStream_INTENSITY).one_d*.01;
            if(used++)array+=",";
            if(kind==AEGP_LightType_PARALLEL)array+="[1,"+forward(m);
            else if(kind==AEGP_LightType_AMBIENT)array+="[3,0,0,0";
            else array+="[2,"+position(m);
            array+=","+number(color.redF*scale)+","+number(color.greenF*scale)+","+number(color.blueF*scale)+"]";
        }
        return ",\"lighting\":"+number(lighting)+",\"lights\":["+array+"]";
    }
};
}
