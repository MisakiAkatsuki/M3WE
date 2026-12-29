#include "View.hpp"
#include "Transfer.hpp"
#include "Param_Utils.h"
#include "Actions.hpp"
#include <sstream>

namespace {
using namespace link3;
AEGP_PluginID plugin{};
template<size_t N> void copyLabel(char (&out)[N],std::string_view text) {
    size_t n=std::min(N-1,text.size());
#ifdef __APPLE__
    while(n && n<text.size() && (static_cast<unsigned char>(text[n])&0xc0)==0x80)--n;
#endif
    if(n)memcpy(out,text.data(),n);
    out[n]=0;
}
// Linked solids have no changing source pixels. The renderer still evaluates
// the project's animation at every requested source time.
constexpr auto apiFlags=PF_OutFlag_DEEP_COLOR_AWARE|PF_OutFlag_NON_PARAM_VARY|PF_OutFlag_SEND_UPDATE_PARAMS_UI;
constexpr auto apiFlags2=PF_OutFlag2_I_USE_3D_CAMERA|PF_OutFlag2_I_USE_3D_LIGHTS|PF_OutFlag2_PARAM_GROUP_START_COLLAPSED_FLAG|
    PF_OutFlag2_SUPPORTS_SMART_RENDER|PF_OutFlag2_FLOAT_COLOR_AWARE|
    PF_OutFlag2_SUPPORTS_GPU_RENDER_F32|PF_OutFlag2_SUPPORTS_THREADED_RENDERING;
static_assert(apiFlags==0x06000004 && apiFlags2==0x0a00140e && PF_VERSION(1,0,0,PF_Stage_RELEASE,5)==525829);

// Array indices follow the Effect Controls panel, including both group markers.
enum Param {
    Source,
    SceneGroup, SceneButton, View, TrackButton, Lighting, EndScene,
    RenderGroup, Pass, Quality, Alpha, Post, EndRender,
    ModelGroup, ActorButton, Show, EndModel,
    DepthGroup, NearPlane, FarPlane, EndDepth,
    LinkGroup, Data, BoneButton, Make, EndLink,
    IndicesGroup, Scene, Track, Actor, Bone, EndIndices,
    FileGroup, Open, Reload, EndFile,
    Revision, Cut, Adjustment,
#ifndef SM_MMD_IO
    SourceOffset,
#endif
    Count
};

// Positions in this list are permanent AEP stream IDs and JSX match-name suffixes.
// ID 31 is reserved for M3WE even when building the MMD plug-in.
constexpr Param savedStreams[] = {
    Source, View, Lighting, Pass, Quality, Alpha, Post,
    ModelGroup, Scene, SceneButton, Track, TrackButton, Show, Actor, ActorButton, EndModel,
    DepthGroup, NearPlane, FarPlane, EndDepth,
    LinkGroup, Data, Bone, BoneButton, Make, EndLink,
    Open, Reload, Revision, Cut, Adjustment,
#ifdef SM_MMD_IO
    Count,
#else
    SourceOffset,
#endif
    SceneGroup, EndScene, RenderGroup, EndRender, IndicesGroup, EndIndices, FileGroup, EndFile
};
constexpr auto streamIDs=[] {
    std::array<A_long,Count> ids{};
    for(A_long i=1;i<A_long(std::size(savedStreams));++i) {
        auto param=savedStreams[i];
        if(param!=Count)ids[param]=i;
    }
    return ids;
}();
static_assert([] {
    for(int k=1;k<Count;++k)if(!streamIDs[k])return false;
    return true;
}());
static_assert(streamIDs[View]==1 && streamIDs[Scene]==8 && streamIDs[Revision]==28 &&
              streamIDs[Cut]==29 && streamIDs[Adjustment]==30);

constexpr PF_ParamFlags fixed=PF_ParamFlag_CANNOT_TIME_VARY;
constexpr PF_ParamFlags command=fixed|PF_ParamFlag_SUPERVISE;
constexpr PF_ParamFlags hold=PF_ParamFlag_CANNOT_INTERP;
constexpr char passes[]=
    "Beauty|Beauty (No Shadows)|Model Matte (Full)|Model Matte (Visible)|"
    "Ground Shadows|Ground Shadow by Model|Shadows on All Models|Shadows on Model|"
    "Stage Self-Shadow|Depth|Normals (View)|Normals (World)|Model ID|Material ID|Albedo|UV|World Position";
constexpr char layerTypes[]="Camera (Still)|Camera (Animated)|Lights|Model Nulls|Bone Null";
constexpr int options(std::string_view names) {
    return int(std::count(names.begin(),names.end(),'|'))+1;
}
static_assert(options(passes)==17 && options(layerTypes)==5);

PF_Err setup(PF_InData *in_data,PF_OutData *out_data) {
    PF_ParamDef def{};
    #define INTEGER(name,low,high,limit,defval,tag) do{AEFX_CLR_STRUCT(def);def.flags=command;PF_ADD_SLIDER(name,low,high,low,limit,defval,streamIDs[tag]);}while(0)
    #define HIDDEN(name,tag) do{AEFX_CLR_STRUCT(def);def.flags=fixed;def.ui_flags=PF_PUI_INVISIBLE;PF_ADD_SLIDER(name,0,2147483647,0,100,0,streamIDs[tag]);}while(0)
    #define END_GROUP(tag) do{AEFX_CLR_STRUCT(def);PF_END_TOPIC(streamIDs[tag]);}while(0)

    PF_ADD_TOPICX("Scene Settings",PF_ParamFlag_NONE,streamIDs[SceneGroup]);
    if(isMmd){HIDDEN("Scene Picker",SceneButton);}
    else {PF_ADD_BUTTON("Scene (Auto)","Choose...",PF_PUI_NONE,command,streamIDs[SceneButton]);}
    PF_ADD_POPUPX("Camera",2,1,(isMmd?"MMD Camera|Comp Camera":"M3WE Camera|Comp Camera"),hold|PF_ParamFlag_SUPERVISE,streamIDs[View]);
    if(isMmd){HIDDEN("Camera Picker",TrackButton);}
    else {PF_ADD_BUTTON("Output Camera","Choose...",PF_PUI_NONE,command,streamIDs[TrackButton]);}
    PF_ADD_POPUPX("Lights",3,1,(isMmd?"MMD Lights|Comp Lights|MMD + Comp":"M3WE Lights|Comp Lights|M3WE + Comp"),hold,streamIDs[Lighting]);
    END_GROUP(EndScene);

    PF_ADD_TOPICX("Render Settings",PF_ParamFlag_NONE,streamIDs[RenderGroup]);
    PF_ADD_POPUPX("Render Pass",options(passes),1,passes,hold|PF_ParamFlag_SUPERVISE,streamIDs[Pass]);
    PF_ADD_POPUPX("Quality",3,1,"Project Settings|Draft|High",fixed,streamIDs[Quality]);
    PF_ADD_CHECKBOXX("Transparent Background",FALSE,PF_ParamFlag_NONE,streamIDs[Alpha]);
    PF_ADD_CHECKBOXX("Compositing",TRUE,PF_ParamFlag_NONE,streamIDs[Post]);
    END_GROUP(EndRender);

    PF_ADD_TOPICX("Models",PF_ParamFlag_NONE,streamIDs[ModelGroup]);
    PF_ADD_BUTTON("Model 1","Choose...",PF_PUI_NONE,command,streamIDs[ActorButton]);
    PF_ADD_POPUPX("Visibility",3,1,"All Models|Selected Only|Hide Selected",hold,streamIDs[Show]);
    END_GROUP(EndModel);

    PF_ADD_TOPICX("Depth Range",PF_ParamFlag_START_COLLAPSED,streamIDs[DepthGroup]);
    PF_ADD_FLOAT_SLIDERX("Near",0,1000000,0,1000,0,PF_Precision_TENTHS,0,0,streamIDs[NearPlane]);
    PF_ADD_FLOAT_SLIDERX("Far (0 = Auto)",0,1000000,0,1000,0,PF_Precision_TENTHS,0,0,streamIDs[FarPlane]);
    END_GROUP(EndDepth);

    PF_ADD_TOPICX("Extract to AE",PF_ParamFlag_START_COLLAPSED,streamIDs[LinkGroup]);
    PF_ADD_POPUPX("Layer Type",options(layerTypes),1,layerTypes,command,streamIDs[Data]);
    PF_ADD_BUTTON("Bone 1","Choose...",PF_PUI_NONE,command,streamIDs[BoneButton]);
    PF_ADD_BUTTON("Scene Data","Create Layers",PF_PUI_NONE,command,streamIDs[Make]);
    END_GROUP(EndLink);

    PF_ADD_TOPICX("Source Indices",PF_ParamFlag_START_COLLAPSED,streamIDs[IndicesGroup]);
    if(isMmd){
        HIDDEN("Scene Index",Scene);HIDDEN("Camera Index",Track);
    }else{
        INTEGER("Scene (0 = Auto)",0,1000000,32,0,Scene);
        INTEGER("Camera (0 = Output)",0,128,8,0,Track);
    }
    INTEGER("Model Index",1,1000000,64,1,Actor);
    INTEGER("Bone Index",1,1000000,128,1,Bone);
    END_GROUP(EndIndices);

    PF_ADD_TOPICX("Linked File",PF_ParamFlag_NONE,streamIDs[FileGroup]);
    PF_ADD_BUTTON("Project",(isMmd?"Open Folder":"Open in M3WE"),PF_PUI_NONE,command,streamIDs[Open]);
    PF_ADD_BUTTON("Source","Reload",PF_PUI_NONE,command,streamIDs[Reload]);
    END_GROUP(EndFile);

    AEFX_CLR_STRUCT(def);def.flags=fixed;def.ui_flags=PF_PUI_INVISIBLE;
    PF_ADD_SLIDER("Revision",0,100000000,0,100000000,0,streamIDs[Revision]);
    HIDDEN("Cut ID",Cut);HIDDEN("Adjustment ID",Adjustment);
#ifndef SM_MMD_IO
    HIDDEN("Source Offset (F)",SourceOffset);
#endif
    #undef END_GROUP
    #undef INTEGER
    #undef HIDDEN
    out_data->num_params=Count;
    return PF_Err_NONE;
}

// Keep the current selection visible without querying the renderer during a
// scrub. Dynamic labels belong only to the non-animatable picker buttons.
void updateUI(PF_InData *in,PF_ParamDef *p[]) {
    AEGP_SuiteHandler suites(in->pica_basicP);
    auto ui=suites.ParamUtilsSuite3();
    auto update=[&](Param index,bool enabled,const string& label=string{}) {
        auto def=*p[index];
        if(enabled)def.ui_flags&=~PF_PUI_DISABLED;
        else def.ui_flags|=PF_PUI_DISABLED;
        if(!label.empty())copyLabel(def.PF_DEF_NAME,label);
        if(def.ui_flags!=p[index]->ui_flags || std::strcmp(def.PF_DEF_NAME,p[index]->PF_DEF_NAME))
            host(ui->PF_UpdateParamUI(in->effect_ref,index,&def));
    };
    const bool scene=isMmd || p[Adjustment]->u.sd.value==0;
    const bool sourceCamera=scene && p[View]->u.pd.value==1;
    const bool depth=scene && p[Pass]->u.pd.value==10;
    const bool bone=scene && p[Data]->u.pd.value==5;
    if(!isMmd) {
        auto selected=p[Scene]->u.sd.value;
        auto track=p[Track]->u.sd.value;
        update(SceneButton,scene,selected?"Scene "+number(selected):"Scene (Auto)");
        update(TrackButton,sourceCamera,track?"Camera "+number(track):"Output Camera");
        update(Scene,scene);
        update(Track,sourceCamera);
    }
    for(auto key:{View,Lighting,Pass,Quality,Alpha,Show,Actor,Data,Make})update(key,scene);
    update(Post,!scene || p[Pass]->u.pd.value<=2);
    update(ActorButton,scene,"Model "+number(p[Actor]->u.sd.value));
    update(NearPlane,depth);
    update(FarPlane,depth);
    update(BoneButton,bone,"Bone "+number(p[Bone]->u.sd.value));
    update(Bone,bone);
}

string target(PF_ParamDef *p[]){
    return ",\"scene\":"+number(p[Scene]->u.sd.value)+",\"actor\":"+number(p[Actor]->u.sd.value)+
        ",\"camera\":"+number(p[Track]->u.sd.value);
}
// Only source sampling includes the trim. AE cameras and lights use comp time.
double sourceTime(double layerTime,PF_ParamDef *p[]) {
#ifndef SM_MMD_IO
    return layerTime + double(p[SourceOffset]->u.sd.value)/30.;
#else
    return layerTime;
#endif
}
RenderRequest request(PF_InData *in,PF_ParamDef *p[],int width,int height) {
    check(width>0 && height>0 && uint64_t(width)*height<=32u*1024*1024,
          "描画できる画像サイズを超えています");
    Context ctx(in);
    auto mode=[&](Param i){return p[i]->u.pd.value-1;};
    double t=sourceTime(in->time_scale?double(in->current_time)/in->time_scale:0,p);
    string fields=frame(width,height,t)+target(p)+ctx.motions+",\"pass\":"+number(mode(Pass))+
        ",\"quality\":"+number(mode(Quality))+",\"visibility\":"+number(mode(Show))+
        ",\"near\":"+number(p[NearPlane]->u.fs_d.value)+",\"far\":"+number(p[FarPlane]->u.fs_d.value);
    if(p[Alpha]->u.bd.value)fields+=",\"alpha\":true";
    if(!p[Post]->u.bd.value)fields+=",\"bypass\":true";
    if(!isMmd && p[Adjustment]->u.sd.value){
        fields+=",\"adjustment\":"+number(p[Adjustment]->u.sd.value);
        return {std::move(ctx.path),std::move(fields),t,width,height,6};
    }
    if(!isMmd && p[Cut]->u.sd.value)fields+=",\"cut\":"+number(p[Cut]->u.sd.value);
    if(mode(View)||mode(Lighting)){
        host(ctx.suites.PFInterfaceSuite1()->AEGP_ConvertEffectToCompTime(in->effect_ref,in->current_time,in->time_scale,&ctx.time));
        if(mode(View))fields+=ctx.fromCamera(in->effect_ref);
        fields+=ctx.fromLights(mode(Lighting));
    }
    return {std::move(ctx.path),std::move(fields),t,width,height,1};
}

void render(PF_InData *in,PF_ParamDef *p[],PF_EffectWorld *out) {
    auto frame=request(in,p,out->width,out->height);
    pixels(frame.draw(frame.operation==6?inputPixels(&p[Source]->u.ld):string{}),out);
    trace("legacy",-1,frame.time);
}

struct CheckedParams {
    PF_InData *in;
    PF_ParamDef values[Count]{};
    PF_ParamDef *params[Count]{};
    explicit CheckedParams(PF_InData *data):in(data){}
    PF_Err checkout() {
        for (auto k:{View,Lighting,Pass,Quality,Alpha,Post,Show,NearPlane,FarPlane,
                     Scene,Track,Actor,Cut,Adjustment,Revision
#ifndef SM_MMD_IO
                     ,SourceOffset
#endif
                    }) {
            auto err=PF_CHECKOUT_PARAM(in,k,in->current_time,in->time_step,in->time_scale,&values[k]);
            if(err)return err;
            params[k]=&values[k];
        }
        return PF_Err_NONE;
    }
    ~CheckedParams(){for(auto param:params)if(param)PF_CHECKIN_PARAM(in,param);}
};
static A_long scaledSize(A_long n,PF_RationalScale scale) {
    if(scale.num<=0 || scale.den<=0)return n;
    return A_long((int64_t(n)*scale.num+scale.den-1)/scale.den);
}
PF_Err preRender(PF_InData *in,PF_PreRenderExtra *extra) {
    CheckedParams state(in);
    if(auto e=state.checkout())return e;
    auto w=scaledSize(in->width,in->downsample_x),h=scaledSize(in->height,in->downsample_y);
    auto frame=std::make_unique<SmartFrame>(request(in,state.params,w,h));
    auto out=extra->output;
    // The solid is only a link. Do not upload or render a throwaway plate.
    // Adjustment layers are different: their full input is a dependency
    // even for a region of interest (blur and other non-local operations).
    PF_LRect bounds{0,0,w,h};
    if(frame->job.operation==6){
        auto req=extra->input->output_request;
        req.rect=bounds;
        req.channel_mask=PF_ChannelMask_ARGB;
        req.preserve_rgb_of_zero_alpha=TRUE;
        PF_CheckoutResult result{};
        if(auto e=extra->cb->checkout_layer(in->effect_ref,Source,Source,&req,
                in->current_time,in->time_step,in->time_scale,&result))return e;
    }
    out->max_result_rect=bounds;
    out->result_rect=bounds;
    out->flags|=PF_RenderOutputFlag_RETURNS_EXTRA_PIXELS|PF_RenderOutputFlag_GPU_RENDER_POSSIBLE;
    frame->registerGPU(*extra->input);
    out->pre_render_data=frame.release();
    out->delete_pre_render_data_func=SmartFrame::dispose;
    return PF_Err_NONE;
}

PF_Err smartRender(PF_InData *in,PF_SmartRenderExtra *extra,bool gpu) {
    auto args=extra->input;
    auto *frame=static_cast<SmartFrame*>(args->pre_render_data);
    if(!frame)return PF_Err_BAD_CALLBACK_PARAM;
    const auto *job=&frame->job;
    const auto *device=gpu?static_cast<const TransferDevice*>(args->gpu_data):nullptr;
    if(gpu && (!device || args->what_gpu!=renderFramework))return PF_Err_BAD_CALLBACK_PARAM;
    const auto ref=in->effect_ref;
    const auto cb=extra->cb;
    const int depth=args->bitdepth;
    const auto bytes=size_t(job->width)*job->height*4;
    if(auto e=PF_ABORT(in))return e;
    // Keep the input checked out until the shared transfer has completed:
    // it is also the source of a possible staged retry. Never capture this
    // checkout or an AE suite on a background worker.
    struct Input {
        PF_SmartRenderExtra *extra;
        PF_ProgPtr ref;
        bool active=false;
        PF_Err finish() {
            if(!active)return PF_Err_NONE;
            active=false;
            return extra->cb->checkin_layer_pixels(ref,Source);
        }
        ~Input(){finish();}
    } inputLayer{extra,ref};
    PF_EffectWorld *src=nullptr;
    if(job->operation==6) {
        if(auto e=cb->checkout_layer_pixels(ref,Source,&src))return e;
        inputLayer.active=true;
    }
    PF_EffectWorld *dest=nullptr;
    if(auto e=cb->checkout_output(ref,&dest))return e;
    if(!dest || !dest->width || !dest->height)return PF_Err_NONE;
    const auto x=dest->origin_x,y=dest->origin_y;
    const bool hasInput=src && src->width && src->height;
    const auto adapter=device?device->adapter():0;
    const auto target=job->operation==6?PixelTransfer::Adjustment:PixelTransfer::Image;
    if(adapter && (job->operation!=6 || hasInput)){
        try {
            auto reply=frame->draw(true,{},adapter,[&](const SharedFrame& shared){
                device->transfer(in,args->device_index,src,job->width,src->origin_x,src->origin_y,
                                 nullptr,bytes,PixelTransfer::Input,depth,&shared);
            });
            if(auto e=PF_ABORT(in))return e;
            check(bool(reply.shared),"共有画像がありません");
            device->transfer(in,args->device_index,dest,job->width,x,y,nullptr,bytes,target,depth,reply.shared.get());
            trace(gpuLabel,-1,job->time,depth);
            return inputLayer.finish();
        }catch(const std::runtime_error&){
            // An older helper, a different adapter or an unsupported handle
            // must not make a project unrenderable. The normal path below
            // also returns the original project error if the file is invalid.
            trace("shared-fallback",-1,job->time,depth);
        }
    }
    string input;
    if(job->operation==6) {
        if(!hasInput)input.resize(bytes);
        else if(device) {
            input.resize(bytes);
            device->transfer(in,args->device_index,src,job->width,src->origin_x,src->origin_y,input.data(),bytes,PixelTransfer::Input,depth);
        } else {
            input=inputPixels(src,depth,job->width,job->height);
        }
        if(auto e=inputLayer.finish())return e;
    }
    auto reply=frame->draw(gpu,input);
    if(auto e=PF_ABORT(in))return e;
    if(device){
        device->transfer(in,args->device_index,dest,job->width,x,y,reply.data.data(),reply.data.size(),target,depth);
        trace("staged",-1,job->time,depth);
    } else {
        pixels(reply,dest,depth,x,y);
    }
    trace(gpu?gpuLabel:"cpu",-1,job->time,depth);
    return PF_Err_NONE;
}

#ifndef __APPLE__
struct Menu {
    HMENU value=CreatePopupMenu();
    ~Menu(){if(value) DestroyMenu(value);}
};
#endif
int choose(Context &ctx,const string& data,int current,Param param) {
    std::istringstream lines(data);
    std::vector<std::pair<int,wstring>> entries;
    for(string line;std::getline(lines,line);) {
        auto sep=line.find('\t');
        if(sep==string::npos)continue;
        int id=std::stoi(line.substr(0,sep));
        auto name=line.substr(sep+1);
        // Camera entries are generated by the worker. Keep authored names intact.
        if(param==Track)name=id?"Camera "+number(id):"Output Camera";
        if(param==Scene && !id && name=="プロジェクトの設定")name="Project Settings";
        entries.emplace_back(id,unicode(line.substr(0,sep)+"   "+name));
    }
    check(!entries.empty(),"選択できる項目がありません");
#ifdef __APPLE__
    check(NSThread.isMainThread,"メニューはメインスレッドで開いてください");
    NSMenu *menu=[[NSMenu alloc] initWithTitle:@""];
    NSMenu *page=menu;
    // Store the chosen sender for the duration of this synchronous menu.
    // No Objective-C class or callback survives an effect unload.
    NSMenuItem *choice=[NSMenuItem new];
    for(size_t i=0;i<entries.size();i++){
        if(entries.size()>32 && i%30==0){
            auto from=entries[i].first,to=entries[std::min(i+29,entries.size()-1)].first;
            NSString *title=[NSString stringWithFormat:@"%d – %d",from,to];
            NSMenuItem *group=[menu addItemWithTitle:title action:nil keyEquivalent:@""];
            group.submenu=page=[[NSMenu alloc] initWithTitle:title];
        }
        auto& [idNumber,name]=entries[i];
        NSMenuItem *item=[page addItemWithTitle:nativeString(name)
            action:@selector(setRepresentedObject:) keyEquivalent:@""];
        item.target=choice;
        item.tag=idNumber;
        item.state=idNumber==current?NSControlStateValueOn:NSControlStateValueOff;
    }
    [menu popUpMenuPositioningItem:nil atLocation:NSEvent.mouseLocation inView:nil];
    NSMenuItem *selected=choice.representedObject;
    return selected?int(selected.tag):-1;
#else
    Menu menu;
    HMENU page=menu.value;
    for(size_t i=0;i<entries.size();i++){
        if(entries.size()>32 && i%30==0) {
            auto from=entries[i].first,to=entries[std::min(i+29,entries.size()-1)].first;
            wstring title=std::to_wstring(from)+L" – "+std::to_wstring(to);
            page=CreatePopupMenu();
            AppendMenuW(menu.value,MF_POPUP|MF_STRING,reinterpret_cast<UINT_PTR>(page),title.c_str());
        }
        auto& [id,name]=entries[i];
        AppendMenuW(page,MF_STRING|(current==id?MF_CHECKED:MF_UNCHECKED),UINT_PTR(i+1),name.c_str());
    }
    POINT pt{}; GetCursorPos(&pt);
    HWND window=nullptr; host(ctx.suites.UtilitySuite6()->AEGP_GetMainHWND(&window));
    auto result=TrackPopupMenuEx(menu.value,TPM_RETURNCMD|TPM_NONOTIFY|TPM_RIGHTBUTTON,pt.x,pt.y,window,nullptr);
    return result>0?entries.at(result-1).first:-1;
#endif
}

void extract(SPBasicSuite* basic,Context &ctx,PF_ParamDef *p[]) {
    auto l=ctx.suites.LayerSuite9();
    A_Time start{},length{},frameTime{},src{},current{};
    A_Ratio stretch{};
    host(l->AEGP_GetLayerInPoint(ctx.layer,AEGP_LTimeMode_CompTime,&start));
    host(l->AEGP_GetLayerDuration(ctx.layer,AEGP_LTimeMode_CompTime,&length));
    host(l->AEGP_GetLayerCurrentTime(ctx.layer,AEGP_LTimeMode_CompTime,&current));
    host(ctx.suites.CompSuite12()->AEGP_GetCompFrameDuration(ctx.comp,&frameTime));
    host(l->AEGP_GetLayerStretch(ctx.layer,&stretch));
    auto type=p[Data]->u.pd.value-1;
    auto at=type==0?current:start;
    host(l->AEGP_ConvertCompToLayerTime(ctx.layer,&at,&src));
    double dt=seconds(frameTime);
    check(dt>0 && stretch.num!=0 && seconds(length)>0,"レイヤーの時間範囲を確認してください");
    auto count=std::ceil(seconds(length)/dt-0.000001);
    string query=target(p)+ctx.motions+frame(ctx.w,ctx.h,sourceTime(seconds(src),p))+",\"extract\":"+number(type)+
        ",\"bone\":"+number(p[Bone]->u.sd.value)+",\"step\":"+number(dt*stretch.den/stretch.num)+
        ",\"count\":"+number(type==0?1u:static_cast<uint32_t>(count));
    queueAction(basic,ctx.suites,ctx.comp,ctx.layer,ctx.source,ctx.path,query.c_str(),
                seconds(start),dt,seconds(start)+seconds(length));
}

void change(PF_InData *in,PF_OutData *out,PF_ParamDef *p[],int id) {
    // Popups and numeric controls trigger UI updates too. Only a command
    // button may start a file operation, picker or layer extraction.
    if(id!=Open && id!=Reload && id!=Make && id!=SceneButton && id!=TrackButton &&
       id!=ActorButton && id!=BoneButton)return;
    Context ctx(in);
    if(id==Open){edit(ctx.path);return;}
    if(id==Make){extract(in->pica_basicP,ctx,p);return;}
    auto set=[&](Param k,int value){
        p[k]->u.sd.value=value;
        p[k]->uu.change_flags=PF_ChangeFlag_CHANGED_VALUE;
        out->out_flags|=PF_OutFlag_REFRESH_UI|PF_OutFlag_FORCE_RERENDER;
    };
    if(id==Reload) {
        queueAction(in->pica_basicP,ctx.suites,ctx.comp,ctx.layer,ctx.source,ctx.path);
        return;
    }
    const Param param=id==SceneButton?Scene:id==TrackButton?Track:id==ActorButton?Actor:Bone;
    int list=param==Scene?1:param==Track?2:param==Actor?3:4;
    string opts=param==Scene?",\"scene\":0":target(p);
    opts+=",\"extract\":"+number(list)+",\"time\":"+number(in->time_scale?double(in->current_time)/in->time_scale:0.);
    auto result=choose(ctx,ask(ctx.path,4,opts+ctx.motions).text(),p[param]->u.sd.value,param);
    if(result<0 || result==p[param]->u.sd.value)return;
    set(param,result);
    if(param==Scene){set(Track,0);set(Actor,1);}
    if(param==Scene||param==Actor)set(Bone,1);
}
}
extern "C" DllExport PF_Err PluginDataEntryFunction2(PF_PluginDataPtr inPtr,
    PF_PluginDataCB2 inPluginDataCallBackPtr,SPBasicSuite*,const char*,const char*) {
    PF_Err result=PF_Err_INVALID_CALLBACK;
    PF_REGISTER_EFFECT_EXT2(inPtr,inPluginDataCallBackPtr,link3::effectName,link3::matchName,"SUNRISE MOON",
        AE_RESERVED_INFO,"EffectMain","https://sunrisemoon.net/");
    return result;
}
extern "C" DllExport PF_Err EffectMain(PF_Cmd cmd,PF_InData *in,PF_OutData *out,
     PF_ParamDef *params[],PF_LayerDef *dest,void *extra){
    try {
        switch(cmd){
        case PF_Cmd_GLOBAL_SETUP:{
            out->my_version=PF_VERSION(1,0,0,PF_Stage_RELEASE,5);
            out->out_flags=apiFlags;
            out->out_flags2=apiFlags2;
            AEGP_SuiteHandler s(in->pica_basicP);
            host(s.UtilitySuite6()->AEGP_RegisterWithAEGP(nullptr,link3::effectName,&plugin));
            break;
        }
        case PF_Cmd_PARAMS_SETUP:return setup(in,out);
        case PF_Cmd_UPDATE_PARAMS_UI:updateUI(in,params);break;
        case PF_Cmd_GPU_DEVICE_SETUP:
            TransferDevice::setup(in,out,static_cast<PF_GPUDeviceSetupExtra*>(extra));break;
        case PF_Cmd_GPU_DEVICE_SETDOWN:
            TransferDevice::setdown(static_cast<PF_GPUDeviceSetdownExtra*>(extra));break;
        case PF_Cmd_SMART_PRE_RENDER:return preRender(in,static_cast<PF_PreRenderExtra*>(extra));
        case PF_Cmd_SMART_RENDER:case PF_Cmd_SMART_RENDER_GPU:
            return smartRender(in,static_cast<PF_SmartRenderExtra*>(extra),cmd==PF_Cmd_SMART_RENDER_GPU);
        case PF_Cmd_RENDER:render(in,params,dest);break;
        case PF_Cmd_USER_CHANGED_PARAM:change(in,out,params,static_cast<PF_UserChangedParamExtra*>(extra)->param_index);break;
        default: break;
        }
        return PF_Err_NONE;
    } catch(const std::bad_alloc&){return PF_Err_OUT_OF_MEMORY;}
    catch(const std::exception& e){
        try{copyLabel(out->return_msg,local(e.what()));}
        catch(...){copyLabel(out->return_msg,"Unable to render the linked project.");}
        out->out_flags|=PF_OutFlag_DISPLAY_ERROR_MESSAGE;
        return PF_Err_INTERNAL_STRUCT_DAMAGED;
    }catch(...){return PF_Err_INTERNAL_STRUCT_DAMAGED;}
}
