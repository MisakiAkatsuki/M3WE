// File previews are self-contained. Never hand the editor, model paths or
// unbounded data from the project to Quick Look.
#import <Foundation/Foundation.h>
#import <ImageIO/ImageIO.h>
#include <libkern/OSByteOrder.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>
#include <zlib.h>

static NSData *previewPNG(NSURL *url, CGSize *size) {
    const size_t limit = 512 * 1024;
    const uint32_t maxProject = 256u << 20;
    const char prefix[] = "{\"settings\":{\"thumbnail\":\"";
    if (!url.isFileURL || !url.fileSystemRepresentation) return nil;
    int fd = open(url.fileSystemRepresentation, O_RDONLY|O_CLOEXEC|O_NOFOLLOW|O_NONBLOCK);
    if (fd < 0) return nil;
    struct stat info;
    uint8_t header[16];
    BOOL valid = !fstat(fd, &info) && S_ISREG(info.st_mode) &&
        info.st_size > sizeof(header) && info.st_size <= maxProject &&
        read(fd, header, sizeof(header)) == sizeof(header) &&
        !memcmp(header, "M3WE\r\n\x1a\n\x02\0\0\0", 12);
    uint32_t length = valid ? OSReadLittleInt32(header, 12) : 0;
    if (!length || length > maxProject) { close(fd); return nil; }
    NSMutableData *input = [NSMutableData dataWithLength:limit], *json = [NSMutableData dataWithLength:limit];
    ssize_t count = read(fd, input.mutableBytes, limit);
    close(fd);
    if (count <= 0) return nil;
    z_stream stream = {0};
    stream.next_in = input.mutableBytes;
    stream.avail_in = (uInt)count;
    stream.next_out = json.mutableBytes;
    stream.avail_out = (uInt)MIN(length, limit);
    if (inflateInit(&stream) != Z_OK) return nil;
    int status = inflate(&stream, Z_NO_FLUSH);
    inflateEnd(&stream);
    if ((status != Z_STREAM_END && status != Z_OK) ||
        (status == Z_STREAM_END && stream.total_out != length) ||
        (status == Z_OK && stream.total_out != limit) ||
        stream.total_out <= sizeof(prefix) || memcmp(json.bytes, prefix, sizeof(prefix)-1)) return nil;
    const uint8_t *p = (const uint8_t *)json.bytes + sizeof(prefix)-1;
    const uint8_t *end = memchr(p, '"', stream.total_out-(sizeof(prefix)-1));
    if (!end || end == p) return nil;
    NSData *base64 = [NSData dataWithBytes:p length:end-p];
    NSData *png = [[NSData alloc] initWithBase64EncodedData:base64 options:0];
    if (png.length < 45 || png.length > 320*1024 ||
        memcmp(png.bytes, "\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR", 16) ||
        memcmp((const uint8_t *)png.bytes+24, "\x08\x06\x00\x00\x00",5)) return nil;
    uint32_t w = OSReadBigInt32(png.bytes,16), h = OSReadBigInt32(png.bytes,20);
    if (!w || !h || w > 640 || h > 640) return nil;
    // Only the plain, single-frame RGBA PNG written by the editor is needed.
    size_t at = 33;
    while (at + 12 <= png.length && !memcmp((const uint8_t *)png.bytes+at+4, "IDAT", 4)) {
        at += (size_t)OSReadBigInt32(png.bytes,at) + 12;
    }
    if (at == 33 || at + 12 != png.length ||
        memcmp((const uint8_t *)png.bytes+at,"\0\0\0\0IEND",8)) return nil;
    *size = CGSizeMake(w,h);
    return png;
}

static NSError *missingPreview(void) {
    return [NSError errorWithDomain:NSCocoaErrorDomain code:NSFileReadCorruptFileError userInfo:nil];
}

#if defined(M3WE_THUMBNAIL)
#import <QuickLookThumbnailing/QuickLookThumbnailing.h>

@interface M3WEThumbnail : QLThumbnailProvider
@end
@implementation M3WEThumbnail
- (void)provideThumbnailForFileRequest:(QLFileThumbnailRequest *)request
                     completionHandler:(void (^)(QLThumbnailReply *, NSError *))handler {
    CGSize size;
    NSData *png = previewPNG(request.fileURL,&size);
    CGImageSourceRef src = png ? CGImageSourceCreateWithData((__bridge CFDataRef)png, NULL) : NULL;
    CGImageRef image = src ? CGImageSourceCreateImageAtIndex(src, 0, NULL) : NULL;
    if (src) CFRelease(src);
    if (!image) { handler(nil,missingPreview()); return; }
    id keep = CFBridgingRelease(image);
    CGFloat k = MIN(request.maximumSize.width/size.width,request.maximumSize.height/size.height);
    CGSize target = CGSizeMake(MAX(1,round(size.width*k)), MAX(1,round(size.height*k)));
    QLThumbnailReply *reply = [QLThumbnailReply replyWithContextSize:target drawingBlock:^BOOL(CGContextRef context) {
        CGContextSetInterpolationQuality(context,kCGInterpolationHigh);
        CGContextDrawImage(context,(CGRect){CGPointZero,target},(__bridge CGImageRef)keep);
        return YES;
    }];
    handler(reply,nil);
}
@end

#elif defined(M3WE_PREVIEW)
#import <Quartz/Quartz.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

@interface M3WEPreview : QLPreviewProvider <QLPreviewingController>
@end
@implementation M3WEPreview
- (void)providePreviewForFileRequest:(QLFilePreviewRequest *)request
                  completionHandler:(void (^)(QLPreviewReply *, NSError *))handler {
    CGSize size;
    NSData *png = previewPNG(request.fileURL,&size);
    if (!png) { handler(nil,missingPreview()); return; }
    QLPreviewReply *preview = [[QLPreviewReply alloc] initWithDataOfContentType:UTTypePNG
        contentSize:size dataCreationBlock:^NSData *(QLPreviewReply *reply, NSError **error) {
            return png;
        }];
    handler(preview,nil);
}
@end
#endif
