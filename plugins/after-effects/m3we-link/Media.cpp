// MediaCore supports full .m3we extension registration in Adobe's file picker.
#include "Link.hpp"
#include "PrSDKStructs.h"
#include "PrSDKImport.h"
#include "PrSDKMALErrors.h"
#include "PrSDKPPixCreatorSuite.h"
#include "PrSDKPPixSuite.h"
#include "PrSDKTimeSuite.h"
#include "PrSDKAlphaTypes.h"
#include "SPBasic.h"

namespace {
using namespace link3;
constexpr csSDK_int32 kind=0x4d335745;
struct FileState {
    Header header;
    PrTime frequency;
    int64_t next;
    wchar_t path[32768];
};
using Slot=FileState**;

template<class Suite> class Acquire {
    SPBasicSuite *sp;
    const char *name;
    int version;
    const void *object=nullptr;
public:
    Acquire(SPBasicSuite *s,const char *n,int v):sp(s),name(n),version(v) {
        check(sp && !sp->AcquireSuite(name,version,&object) && object,"Adobe SDK suite unavailable");
    }
    ~Acquire(){sp->ReleaseSuite(name,version);}
    const Suite *operator->() const{return static_cast<const Suite*>(object);}
};
Slot allocate(imStdParms *p,void*& slot) {
    if(!slot){
        auto m=p->piSuites->memFuncs;
        slot=m->newHandle(sizeof(FileState));
        check(slot && *static_cast<Slot>(slot),"メモリを確保できません");
        m->lockHandle(static_cast<char**>(slot));
        memset(*static_cast<Slot>(slot),0,sizeof(FileState));
    }
    return static_cast<Slot>(slot);
}
csSDK_int32 open(imStdParms *p,imFileRef *ref,imFileOpenRec8 *request) {
    *ref=imInvalidHandleValue;
    wstring path(reinterpret_cast<const wchar_t*>(request->fileinfo.filepath));
    if(!signature(path) || path.size()>=32768) return imBadFile;
    auto slot=allocate(p,request->privatedata);
    *ref=CreateFileW(path.c_str(),GENERIC_READ,FILE_SHARE_READ|FILE_SHARE_WRITE|FILE_SHARE_DELETE,
                     nullptr,OPEN_EXISTING,FILE_ATTRIBUTE_NORMAL,nullptr);
    if(*ref==imInvalidHandleValue) return imBadFile;
    request->fileinfo.fileref=*ref;
    request->fileinfo.filetype=kind;
    wcscpy_s((*slot)->path,path.c_str());
    return imNoErr;
}
csSDK_int32 describe(imStdParms *p,imFileAccessRec8 *access,imFileInfoRec8 *file){
    if(file->streamIdx>0)return imBadStreamIndex;
    auto slot=allocate(p,file->privatedata);
    auto& s=**slot;
    if(access->filepath){
        auto name=reinterpret_cast<const wchar_t*>(access->filepath);
        if(wcslen(name)>=std::size(s.path))return imBadFile;
        wcscpy_s(s.path,name);
    }
    s.header=ask(s.path).head;
    const auto& h=s.header;
    Acquire<PrSDKTimeSuite> times(p->piSuites->utilFuncs->getSPBasicSuite(),kPrSDKTimeSuite,kPrSDKTimeSuiteVersion);
    times->GetTicksPerSecond(&s.frequency);
    if(s.frequency<=0)return imBadRate;
    file->accessModes=kRandomAccessImport;
    file->hasVideo=1;
    auto& video=file->vidInfo;
    video.imageWidth=h.w;
    video.imageHeight=h.h;
    video.subType=kind;
    video.depth=32;
    video.fieldType=prFieldsNone;
    video.alphaType=alphaStraight;
    video.pixelAspectNum=video.pixelAspectDen=1;
    video.supportsGetSourceVideo=1;
    video.supportsAsyncIO=0;
    video.frameRate=s.frequency/h.fps;
    video.bitDepth=8;
    file->vidScale=h.fps;
    file->vidSampleSize=1;
    file->vidDuration=h.frames;
    file->hasAudio=h.rate!=0;
    if(h.rate){
        file->audInfo.numChannels=2;
        file->audInfo.sampleRate=float(h.rate);
        file->audInfo.sampleType=kPrAudioSampleType_32BitFloat;
        file->audDuration=(int64_t(h.frames)*h.rate+h.fps-1)/h.fps;
    }
    return imNoErr;
}
csSDK_int32 video(imStdParms *p,imSourceVideoRec *request){
    if(!request->inPrivateData || !request->outFrame)return imBadFile;
    const auto& s=**static_cast<Slot>(request->inPrivateData);
    if(!s.frequency)return imBadRate;
    int w=s.header.w,h=s.header.h;
    if(request->inFrameFormats && request->inNumFrameFormats){
        const auto& f=request->inFrameFormats[0];
        if(f.inFrameWidth>0) w=f.inFrameWidth;
        if(f.inFrameHeight>0) h=f.inFrameHeight;
    }
    auto rendered=ask(s.path,1,frame(w,h,double(request->inFrameTime)/s.frequency));
    rendered.image(w,h);
    SPBasicSuite *basic=p->piSuites->utilFuncs->getSPBasicSuite();
    Acquire<PrSDKPPixCreatorSuite> create(basic,kPrSDKPPixCreatorSuite,kPrSDKPPixCreatorSuiteVersion);
    Acquire<PrSDKPPixSuite> ppix(basic,kPrSDKPPixSuite,kPrSDKPPixSuiteVersion);
    prRect bounds{};prSetRect(&bounds,0,0,w,h);
    auto result=request->outFrame;
    if(create->CreatePPix(result,PrPPixBufferAccess_ReadWrite,PrPixelFormat_BGRA_4444_8u,&bounds))return imMemErr;
    char *base=nullptr;
    csSDK_int32 stride=0;
    if(ppix->GetPixels(*result,PrPPixBufferAccess_ReadWrite,&base) || !base ||
       ppix->GetRowBytes(*result,&stride) || stride<4*w) {
        ppix->Dispose(*result);*result=nullptr;return imOtherErr;
    }
    // BGRA PPix is bottom up and its alpha is unassociated.
    for(int y=0;y<h;y++){
        auto dst=reinterpret_cast<BYTE*>(base)+intptr_t(h-1-y)*stride;
        auto src=rendered.data.data()+size_t(y)*w*4;
        for(int x=0;x<w;x++,src+=4,dst+=4){
            int a=src[3];dst[3]=BYTE(a);
            for(int c=0;c<3;c++)dst[c]=BYTE(a?std::min(255,(src[c]*255+a/2)/a):0);
        }
    }
    return imNoErr;
}
csSDK_int32 audio(imImportAudioRec7 *in) {
    if(!in->privateData || !in->buffer || !in->buffer[0] || !in->buffer[1])return imBadFile;
    auto& s=**static_cast<Slot>(in->privateData);
    int64_t base=in->position<0?s.next:in->position;
    for(size_t i=0;i<in->size;){
        size_t count=std::min<size_t>(in->size-i,65536);
        auto pcm=ask(s.path,2,",\"start\":"+number(base+i)+",\"count\":"+number(count));
        check(pcm.data.size()==8*count,"PCM size mismatch");
        for(size_t j=0;j<count;j++)for(int channel=0;channel<2;channel++)
            memcpy(&in->buffer[channel][i+j],&pcm.data[8*j+4*channel],4);
        i+=count;
    }
    s.next=base+in->size;
    return imNoErr;
}
}
extern "C" __declspec(dllexport) PREMPLUGENTRY xImportEntry(csSDK_int32 selector,imStdParms *p,void *a,void *b) {
    try {
        switch(selector){
        case imInit: {
            auto info=static_cast<imImportInfoRec*>(a);
            info->importerType=kind;
            info->canResize=1;
            info->canDoContinuousTime=1;
            info->avoidAudioConform=1;
            return imIsCacheable;
        }
        case imShutdown: return imNoErr;
        case imGetSupports8: return malSupports8;
        case imGetIndFormat: {
            if(a)return imBadFormatIndex;
            auto f=static_cast<imIndFormatRec*>(b);
            f->filetype=kind;f->flags=xfCanOpen|xfCanImport|xfCanReplace|xfIsMovie;
            strcpy_s(f->FormatName,"M3WE Project");
            strcpy_s(f->FormatShortName,"M3WE");
            memset(f->PlatformExtension,0,sizeof f->PlatformExtension);
            strcpy_s(f->PlatformExtension,"m3we");return imNoErr;
        }
        case imGetIndPixelFormat:
            if(a)return imBadFormatIndex;
            static_cast<imIndPixelFormatRec*>(b)->outPixelFormat=PrPixelFormat_BGRA_4444_8u;
            return imNoErr;
        case imOpenFile8:return open(p,static_cast<imFileRef*>(a),static_cast<imFileOpenRec8*>(b));
        case imQuietFile:case imCloseFile:{
            auto file=static_cast<imFileRef*>(a);
            if(file && *file && *file!=imInvalidHandleValue){ CloseHandle(*file); *file=imInvalidHandleValue; }
            if(selector==imCloseFile && b)p->piSuites->memFuncs->disposeHandle(static_cast<char**>(b));
            return imNoErr;
        }
        case imGetInfo8:return describe(p,static_cast<imFileAccessRec8*>(a),static_cast<imFileInfoRec8*>(b));
        case imGetSourceVideo:return video(p,static_cast<imSourceVideoRec*>(b));
        case imImportAudio7:return audio(static_cast<imImportAudioRec7*>(b));
        default:return imUnsupported;
        }
    }catch(...){return imBadFile;}
}
