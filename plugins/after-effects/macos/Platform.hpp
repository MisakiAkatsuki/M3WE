#pragma once
#import <AppKit/AppKit.h>
#import <Metal/Metal.h>
#include <crt_externs.h>
#include <dlfcn.h>
#include <fcntl.h>
#include <poll.h>
#include <spawn.h>
#include <sys/mman.h>
#include <sys/mount.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#include <chrono>
#include <cwchar>
#include "metal.h"

namespace link3 {
using BYTE=uint8_t;

inline NSString* nativeString(std::wstring_view text) {
    static_assert(sizeof(wchar_t)==4);
    auto result=[[NSString alloc] initWithBytes:text.data() length:text.size()*sizeof(wchar_t)
                                       encoding:NSUTF32LittleEndianStringEncoding];
    if(!result)throw std::runtime_error("ファイル名を変換できません");
    return result;
}
inline std::wstring wide(NSString *text) {
    NSData *data=[text dataUsingEncoding:NSUTF32LittleEndianStringEncoding];
    if(!data)throw std::runtime_error("文字を変換できません");
    std::wstring value(data.length/sizeof(wchar_t),0);
    if(data.length)memcpy(value.data(),data.bytes,data.length);
    return value;
}
inline std::wstring unicode(std::string_view text) {
    if(text.empty())return {};
    @autoreleasepool {
        return wide([[NSString alloc] initWithBytes:text.data() length:text.size() encoding:NSUTF8StringEncoding]);
    }
}
inline std::string encode(std::wstring_view text) {
    if(text.empty())return {};
    @autoreleasepool {
        NSData *data=[nativeString(text) dataUsingEncoding:NSUTF8StringEncoding];
        if(!data)throw std::runtime_error("UTF-8 に変換できません");
        return std::string(static_cast<const char*>(data.bytes),data.length);
    }
}
inline bool absolutePath(std::wstring_view path) {
    return path.size()>1 && path[0]==L'/' && path[1]!=L'/' &&
           path.find_first_of(L"\r\n\0",0,3)==std::wstring_view::npos &&
           path.find(L"/../")==std::wstring_view::npos;
}
inline uint64_t ticks(){
    using namespace std::chrono;
    return duration_cast<milliseconds>(steady_clock::now().time_since_epoch()).count();
}

struct FileDescriptor {
    int fd=-1;
    explicit FileDescriptor(int value=-1):fd(value){}
    FileDescriptor(const FileDescriptor&)=delete;
    FileDescriptor& operator=(const FileDescriptor&)=delete;
    void reset(int value=-1) noexcept {
        if(fd>=0)::close(fd);
        fd=value;
    }
    ~FileDescriptor(){reset();}
};

inline NSString* editorPath() {
    // No PATH, working directory or document-relative executable lookup.
    for(NSString *folder in @[[NSHomeDirectory() stringByAppendingPathComponent:@"Applications"], @"/Applications"]){
        NSString *path=[folder stringByAppendingPathComponent:@"M3WE.app"].stringByResolvingSymlinksInPath;
        NSBundle *app=[NSBundle bundleWithPath:path];
        NSString *binary=[path stringByAppendingPathComponent:@"Contents/MacOS/M3WE"];
        if([app.bundleIdentifier isEqualToString:@"studio.m3we.editor"] &&
           [app.executablePath isEqualToString:binary] && access(binary.fileSystemRepresentation,X_OK)==0)
            return path;
    }
    throw std::runtime_error("アプリケーションフォルダに M3WE.app をインストールしてください");
}
inline std::string workerExecutable() {
    @autoreleasepool {
#ifdef SM_MMD_IO
        // Both parts of the MMD plug-in carry their own local helper.
        Dl_info info{};
        if(!dladdr(reinterpret_cast<const void*>(&workerExecutable),&info) || !info.dli_fname)
            throw std::runtime_error("MMD プラグインの場所を取得できません");
        NSString *file=[[NSFileManager defaultManager] stringWithFileSystemRepresentation:info.dli_fname
                                                                                  length:strlen(info.dli_fname)];
        NSString *contents=file.stringByDeletingLastPathComponent.stringByDeletingLastPathComponent;
        NSString *helper=[contents stringByAppendingPathComponent:@"Helpers/MMDFileHost"];
        if(!helper.isAbsolutePath || access(helper.fileSystemRepresentation,X_OK)!=0)
            throw std::runtime_error("MMD プラグイン内の MMDFileHost が見つかりません");
#else
        NSString *helper=[editorPath() stringByAppendingPathComponent:@"Contents/MacOS/M3WE"];
#endif
        return helper.fileSystemRepresentation;
    }
}
} // namespace link3
