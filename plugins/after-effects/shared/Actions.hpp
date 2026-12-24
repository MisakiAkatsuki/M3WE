#pragma once
#include "AEHost.hpp"

namespace link3 {
// The effect is unloadable. Transfer only a snapshot to the persistent AEGP,
// never a host handle, an executable callback, or a buffer owned by the effect.
inline constexpr const char* actionName=isMmd?"SUNRISE MOON MMD File Actions":"SUNRISE MOON M3WE Actions";
inline constexpr int actionVersion=1;
struct Action {
    A_long comp, layer, source;
    const wchar_t* path;
    const char* query; // Null requests a footage refresh.
    double begin, interval, stop;
};
struct Actions {
    SPAPI A_Err (*submit)(const Action*);
};
inline void queueAction(SPBasicSuite* basic,AEGP_SuiteHandler& s,AEGP_CompH comp,
                        AEGP_LayerH layer,AEGP_ItemH source,const wstring& path,
                        const char* query=nullptr,double begin=0,double interval=0,double stop=0) {
    Action a{0,0,0,path.c_str(),query,begin,interval,stop};
    AEGP_ItemH item=nullptr;
    host(s.CompSuite12()->AEGP_GetItemFromComp(comp,&item));
    host(s.ItemSuite9()->AEGP_GetItemID(item,&a.comp));
    host(s.ItemSuite9()->AEGP_GetItemID(source,&a.source));
    host(s.LayerSuite9()->AEGP_GetLayerID(layer,&a.layer));
    const void* api=nullptr;
    check(!basic->AcquireSuite(actionName,actionVersion,&api) && api,
          isMmd?"MMD Importer & Exporter と MMD Link の両方が必要です":"M3WE Importer と M3WE Link の両方が必要です");
    const auto err=static_cast<const Actions*>(api)->submit(&a);
    basic->ReleaseSuite(actionName,actionVersion);
    check(!err,"処理が混み合っています。少し待ってからもう一度お試しください");
    s.UtilitySuite6()->AEGP_CauseIdleRoutinesToBeCalled();
}
}
