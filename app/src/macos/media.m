// Each reader/writer belongs to the corresponding Rust worker. No Objective-C
// objects cross through the webview or depend on a main-thread run loop.
#import <AVFoundation/AVFoundation.h>
#import <AudioToolbox/AudioToolbox.h>
#include <stdbool.h>
#include <stdatomic.h>

static NSURL *localURL(const char *path) {
    return [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
}

static AudioStreamBasicDescription pcm16(uint32_t hz, uint32_t channels) {
    return (AudioStreamBasicDescription) {
        .mSampleRate = hz, .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
        .mBytesPerPacket = channels * 2, .mFramesPerPacket = 1,
        .mBytesPerFrame = channels * 2, .mChannelsPerFrame = channels, .mBitsPerChannel = 16
    };
}

typedef struct {
    AudioQueueRef queue;
    AudioQueueBufferRef buffers[4];
    atomic_uint available;
    bool playing;
} M3WEAudio;

static void bufferDone(void *context, AudioQueueRef queue, AudioQueueBufferRef buffer) {
    (void)queue;
    M3WEAudio *state = context;
    for (unsigned i = 0; i < 4; ++i) {
        if (buffer == state->buffers[i]) {
            atomic_fetch_or_explicit(&state->available, 1u << i, memory_order_release);
            return;
        }
    }
}

M3WEAudio *m3we_audio_open(void) {
    @autoreleasepool {
        M3WEAudio *s = calloc(1, sizeof(*s));
        if (!s) return NULL;
        AudioStreamBasicDescription format = pcm16(48000, 2);
        if (AudioQueueNewOutput(&format, bufferDone, s, NULL, NULL, 0, &s->queue)) {
            free(s);
            return NULL;
        }
        atomic_init(&s->available, 15);
        for (unsigned i = 0; i < 4; ++i) {
            if (AudioQueueAllocateBuffer(s->queue, 4096 * 4, &s->buffers[i])) {
                AudioQueueDispose(s->queue, true);
                free(s);
                return NULL;
            }
        }
        return s;
    }
}

int m3we_audio_send(M3WEAudio *s, const int16_t *data, size_t count) {
    if (!count || count > 8192 || count % 2) return -1;
    unsigned available = atomic_load_explicit(&s->available, memory_order_acquire);
    if (!available) return 0;
    unsigned idx = __builtin_ctz(available);
    atomic_fetch_and_explicit(&s->available, ~(1u << idx), memory_order_acquire);
    AudioQueueBufferRef b = s->buffers[idx];
    b->mAudioDataByteSize = (UInt32)(count * 2);
    memcpy(b->mAudioData, data, count * 2);
    if (AudioQueueEnqueueBuffer(s->queue, b, 0, NULL)) return -1;
    if (!s->playing && AudioQueueStart(s->queue, NULL)) return -1;
    s->playing = true;
    return 1;
}

void m3we_audio_reset(M3WEAudio *s) {
    if (s->playing && !AudioQueueStop(s->queue, true)) {
        s->playing = false;
        atomic_store(&s->available, 15);
    }
}

void m3we_audio_close(M3WEAudio *s) {
    // Disposing synchronously releases the 4 buffers and stops callbacks.
    if (!AudioQueueDispose(s->queue, true)) free(s);
}

void *m3we_decode_open(const char *path, uint32_t *rate, uint32_t *channels) {
    @autoreleasepool {
        ExtAudioFileRef f = NULL;
        if (ExtAudioFileOpenURL((__bridge CFURLRef)localURL(path), &f)) return NULL;
        AudioStreamBasicDescription source = {0};
        UInt32 size = sizeof(source);
        if (ExtAudioFileGetProperty(f, kExtAudioFileProperty_FileDataFormat, &size, &source) ||
            !isfinite(source.mSampleRate) || source.mSampleRate < 4000 || source.mSampleRate > 384000 ||
            (source.mChannelsPerFrame != 1 && source.mChannelsPerFrame != 2)) {
            ExtAudioFileDispose(f);
            return NULL;
        }
        *rate = (uint32_t)llround(source.mSampleRate);
        *channels = source.mChannelsPerFrame;
        AudioStreamBasicDescription output = pcm16(*rate, *channels);
        if (ExtAudioFileSetProperty(f, kExtAudioFileProperty_ClientDataFormat, sizeof(output), &output)) {
            ExtAudioFileDispose(f);
            return NULL;
        }
        return f;
    }
}

int m3we_decode_read(void *f, void *out, uint32_t bytes, uint32_t channels) {
    @autoreleasepool {
        AudioBufferList list = {1, {{channels, bytes, out}}};
        UInt32 frames = bytes / (channels * 2);
        if (ExtAudioFileRead(f, &frames, &list) != noErr) return -1;
        return (int)(frames * channels * 2);
    }
}

void m3we_decode_close(void *f) { ExtAudioFileDispose(f); }

@interface M3WEWriter : NSObject
@property(nonatomic, strong) AVAssetWriter *file;
@property(nonatomic, strong) AVAssetWriterInput *video;
@property(nonatomic, strong) AVAssetWriterInput *sound;
@property(nonatomic, strong) AVAssetWriterInputPixelBufferAdaptor *buffers;
@property(nonatomic) CMAudioFormatDescriptionRef audioDescription;
@property(nonatomic) uint32_t width, height, fps, hz, channels, nextFrame;
@property(nonatomic) int64_t samples;
@property(nonatomic) BOOL straightAlpha;
@end
@implementation M3WEWriter
- (void)dealloc {
    if (_file.status == AVAssetWriterStatusWriting) [_file cancelWriting];
    if (_audioDescription) CFRelease(_audioDescription);
}
@end

void *m3we_writer_open(const char *path, uint32_t width, uint32_t height, uint32_t fps,
                       uint32_t mbps, uint32_t hz, uint32_t channels, uint32_t profile) {
    @autoreleasepool {
        if (!fps || !width || !height || width % 2 || height % 2 || width > 16384 || height > 16384) return NULL;
        M3WEWriter *w = [M3WEWriter new];
        w.width = width; w.height = height; w.fps = fps; w.hz = hz; w.channels = channels;
        if (profile > 2) return NULL;
        w.straightAlpha = profile == 1;
        w.file = [AVAssetWriter assetWriterWithURL:localURL(path)
            fileType:profile ? AVFileTypeQuickTimeMovie : AVFileTypeMPEG4 error:NULL];
        NSDictionary *output = profile ? @{
            AVVideoCodecKey:profile == 1 ? AVVideoCodecTypeAppleProRes4444 : AVVideoCodecTypeAppleProRes422HQ,
            AVVideoWidthKey:@(width), AVVideoHeightKey:@(height),
            AVVideoColorPropertiesKey:@{
                AVVideoColorPrimariesKey:AVVideoColorPrimaries_ITU_R_709_2,
                AVVideoTransferFunctionKey:AVVideoTransferFunction_ITU_R_709_2,
                AVVideoYCbCrMatrixKey:AVVideoYCbCrMatrix_ITU_R_709_2}
        } : @{
            AVVideoCodecKey:AVVideoCodecTypeH264, AVVideoWidthKey:@(width), AVVideoHeightKey:@(height),
            AVVideoColorPropertiesKey:@{
                AVVideoColorPrimariesKey:AVVideoColorPrimaries_ITU_R_709_2,
                AVVideoTransferFunctionKey:AVVideoTransferFunction_ITU_R_709_2,
                AVVideoYCbCrMatrixKey:AVVideoYCbCrMatrix_ITU_R_709_2},
            AVVideoCompressionPropertiesKey:@{AVVideoAverageBitRateKey:@(mbps * 1000000u),
                AVVideoExpectedSourceFrameRateKey:@(fps), AVVideoAllowFrameReorderingKey:@NO}
        };
        if (![w.file canApplyOutputSettings:output forMediaType:AVMediaTypeVideo]) return NULL;
        w.video = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeVideo outputSettings:output];
        w.video.mediaTimeScale = (CMTimeScale)(fps * 1000);
        w.buffers = [AVAssetWriterInputPixelBufferAdaptor assetWriterInputPixelBufferAdaptorWithAssetWriterInput:w.video
            sourcePixelBufferAttributes:@{(id)kCVPixelBufferPixelFormatTypeKey:@(kCVPixelFormatType_32BGRA),
                (id)kCVPixelBufferWidthKey:@(width), (id)kCVPixelBufferHeightKey:@(height),
                (id)kCVPixelBufferIOSurfacePropertiesKey:@{}}];
        if (![w.file canAddInput:w.video]) return NULL;
        [w.file addInput:w.video];
        if (channels) {
            if (channels > 2 || (hz != 44100 && hz != 48000)) return NULL;
            AudioStreamBasicDescription format = pcm16(hz, channels);
            CMAudioFormatDescriptionRef desc = NULL;
            if (CMAudioFormatDescriptionCreate(NULL, &format, 0, NULL, 0, NULL, NULL, &desc)) return NULL;
            w.audioDescription = desc;
            NSDictionary *audio = profile ? @{
                AVFormatIDKey:@(kAudioFormatLinearPCM), AVNumberOfChannelsKey:@(channels),
                AVSampleRateKey:@(hz), AVLinearPCMBitDepthKey:@16, AVLinearPCMIsFloatKey:@NO,
                AVLinearPCMIsBigEndianKey:@NO, AVLinearPCMIsNonInterleaved:@NO
            } : @{ AVFormatIDKey:@(kAudioFormatMPEG4AAC), AVNumberOfChannelsKey:@(channels),
                AVSampleRateKey:@(hz), AVEncoderBitRateKey:@(channels == 1 ? 96000 : 192000) };
            if (![w.file canApplyOutputSettings:audio forMediaType:AVMediaTypeAudio]) return NULL;
            w.sound = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeAudio
                outputSettings:audio sourceFormatHint:desc];
            if (![w.file canAddInput:w.sound]) return NULL;
            [w.file addInput:w.sound];
        }
        if (![w.file startWriting]) return NULL;
        [w.file startSessionAtSourceTime:kCMTimeZero];
        return (__bridge_retained void *)w;
    }
}

// An input can remain blocked until the other track advances, even with
// matching timestamps. Feed the earlier track when both inputs are ready.
uint32_t m3we_writer_ready(void *ptr, bool video, bool audio, bool audioFirst) {
    @autoreleasepool {
        M3WEWriter *w = (__bridge M3WEWriter *)ptr;
        NSTimeInterval stop = NSProcessInfo.processInfo.systemUptime + 30;
        while (w.file.status == AVAssetWriterStatusWriting) {
            bool sound = audio && w.sound.readyForMoreMediaData;
            if (sound && audioFirst) return 2;
            if (video && w.video.readyForMoreMediaData) return 1;
            if (sound) return 2;
            if (NSProcessInfo.processInfo.systemUptime >= stop) break;
            [NSThread sleepForTimeInterval:0.002];
        }
        return 0;
    }
}

bool m3we_writer_audio(void *ptr, const void *pcm, size_t length, bool last) {
    @autoreleasepool {
        M3WEWriter *w = (__bridge M3WEWriter *)ptr;
        if (!w.sound || !length || length % (w.channels * 2)) return false;
        CMBlockBufferRef block = NULL;
        if (CMBlockBufferCreateWithMemoryBlock(NULL, NULL, length, NULL, NULL, 0, length, 0, &block)) return false;
        size_t count = length / (w.channels * 2);
        CMSampleBufferRef sound = NULL;
        OSStatus status = CMBlockBufferReplaceDataBytes(pcm, block, 0, length);
        if (!status) status = CMAudioSampleBufferCreateReadyWithPacketDescriptions(
            NULL, block, w.audioDescription, count, CMTimeMake(w.samples, w.hz), NULL, &sound);
        CFRelease(block);
        if (status || !sound) return false;
        bool ok = [w.sound appendSampleBuffer:sound];
        CFRelease(sound);
        if (!ok) return false;
        w.samples += count;
        if (last) [w.sound markAsFinished];
        return true;
    }
}

bool m3we_writer_video(void *ptr, uint32_t frame, const uint8_t *pixels, bool last) {
    @autoreleasepool {
        M3WEWriter *w = (__bridge M3WEWriter *)ptr;
        if (frame != w.nextFrame) return false;
        CVPixelBufferPoolRef pool = w.buffers.pixelBufferPool;
        CVPixelBufferRef image = NULL;
        if (!pool || CVPixelBufferPoolCreatePixelBuffer(NULL, pool, &image)) return false;
        if (w.straightAlpha) {
            CVBufferSetAttachment(image, kCVImageBufferAlphaChannelModeKey,
                kCVImageBufferAlphaChannelMode_StraightAlpha, kCVAttachmentMode_ShouldPropagate);
        }
        if (CVPixelBufferLockBaseAddress(image, 0)) { CVPixelBufferRelease(image); return false; }
        uint8_t *dst = CVPixelBufferGetBaseAddress(image);
        size_t stride = CVPixelBufferGetBytesPerRow(image), bytes = 4 * w.width;
        if (dst && stride >= bytes) {
            for (size_t y = 0; y < w.height; ++y) memcpy(dst + y*stride, pixels + y*bytes, bytes);
        }
        CVPixelBufferUnlockBaseAddress(image, 0);
        bool ok = dst && stride >= bytes && [w.buffers appendPixelBuffer:image withPresentationTime:CMTimeMake(frame, w.fps)];
        CVPixelBufferRelease(image);
        if (!ok) return false;
        ++w.nextFrame;
        if (last) [w.video markAsFinished];
        return true;
    }
}

bool m3we_writer_finish(void *ptr) {
    @autoreleasepool {
        M3WEWriter *w = (__bridge M3WEWriter *)ptr;
        if (!w.nextFrame || w.file.status != AVAssetWriterStatusWriting) return false;
        [w.file endSessionAtSourceTime:CMTimeMake(w.nextFrame, w.fps)];
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        [w.file finishWritingWithCompletionHandler:^{dispatch_semaphore_signal(done);}];
        if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 120 * NSEC_PER_SEC))) return false;
        return w.file.status == AVAssetWriterStatusCompleted;
    }
}

void m3we_writer_close(void *ptr) {
    @autoreleasepool { (void)CFBridgingRelease(ptr); }
}

static const int32_t ticksPerSecond = 10000000;
static int64_t ticks(CMTime t) {
    return CMTIME_IS_NUMERIC(t) ? CMTimeConvertScale(t, ticksPerSecond, kCMTimeRoundingMethod_Default).value : 0;
}

@interface M3WEMovie : NSObject
@property(nonatomic, strong) AVURLAsset *asset;
@property(nonatomic, strong) AVAssetTrack *track;
@property(nonatomic, strong) AVAssetReader *reader;
@property(nonatomic, strong) AVAssetReaderTrackOutput *output;
@property(nonatomic) CMSampleBufferRef current, next;
@property(nonatomic) uint32_t w, h;
@property(nonatomic) int64_t end, interval;
@property(nonatomic) int rotation;
@end

@implementation M3WEMovie
- (void)clearSamples {
    if (_current) { CFRelease(_current); _current = NULL; }
    if (_next) { CFRelease(_next); _next = NULL; }
}
- (void)dealloc {
    [self clearSamples];
    [_reader cancelReading];
}
- (bool)restart:(int64_t)wanted {
    [self clearSamples];
    [_reader cancelReading];
    _reader = [AVAssetReader assetReaderWithAsset:_asset error:NULL];
    if (!_reader) return false;
    _output = [AVAssetReaderTrackOutput assetReaderTrackOutputWithTrack:_track
        outputSettings:@{(id)kCVPixelBufferPixelFormatTypeKey:@(kCVPixelFormatType_32BGRA)}];
    _output.alwaysCopiesSampleData = NO;
    if (![_reader canAddOutput:_output]) return false;
    [_reader addOutput:_output];
    // Start just before the desired frame to keep VFR intervals intact.
    if (wanted > ticksPerSecond)
        _reader.timeRange = CMTimeRangeMake(CMTimeMake(wanted - ticksPerSecond,ticksPerSecond),kCMTimePositiveInfinity);
    if (![_reader startReading]) return false;
    _next = [_output copyNextSampleBuffer];
    return _next != NULL;
}
@end

void *m3we_movie_open(const char *path, uint32_t *width, uint32_t *height) {
    @autoreleasepool {
        M3WEMovie *m = [M3WEMovie new];
        m.asset = [AVURLAsset URLAssetWithURL:localURL(path) options:@{
            AVURLAssetPreferPreciseDurationAndTimingKey:@YES,
            AVURLAssetReferenceRestrictionsKey:@(AVAssetReferenceRestrictionForbidAll)
        }];
        // Metadata is read only on this dedicated decoder thread; no UI waits.
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        __block AVAssetTrack *track = nil;
        [m.asset loadTracksWithMediaType:AVMediaTypeVideo completionHandler:^(NSArray<AVAssetTrack *> *tracks, NSError *e) {
            if (!e) track = tracks.firstObject;
            dispatch_semaphore_signal(done);
        }];
        if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 15 * NSEC_PER_SEC)) || !track) return NULL;
        m.track = track;
        CGSize size = track.naturalSize;
        if (!isfinite(size.width) || !isfinite(size.height) ||
            size.width < 1 || size.height < 1 || size.width > 16384 || size.height > 16384 ||
            size.width * size.height > 67108864) return NULL;
        m.w = (uint32_t)llround(size.width);
        m.h = (uint32_t)llround(size.height);
        CGAffineTransform tf = track.preferredTransform;
        if (fabs(tf.b) > 0.9) m.rotation = tf.b > 0 ? 1 : 3;
        else if (tf.a < -0.9) m.rotation = 2;
        *width = (m.rotation & 1) ? m.h : m.w;
        *height = (m.rotation & 1) ? m.w : m.h;
        m.end = ticks(CMTimeRangeGetEnd(track.timeRange));
        m.interval = ticks(track.minFrameDuration);
        if (m.interval <= 0) m.interval = ticksPerSecond / 30;
        return (__bridge_retained void *)m;
    }
}

static bool copyFrame(M3WEMovie *m, uint8_t *dst, size_t length) {
    CVPixelBufferRef frame = CMSampleBufferGetImageBuffer(m.current);
    size_t width = m.w, height = m.h;
    if (!frame || length != width * height * 4 || CVPixelBufferGetWidth(frame) < width ||
        CVPixelBufferGetHeight(frame) < height || CVPixelBufferGetPixelFormatType(frame) != kCVPixelFormatType_32BGRA ||
        CVPixelBufferLockBaseAddress(frame, kCVPixelBufferLock_ReadOnly)) return false;
    size_t pitch = CVPixelBufferGetBytesPerRow(frame);
    const uint8_t *src = CVPixelBufferGetBaseAddress(frame);
    bool valid = src && pitch >= width*4;
    int angle = m.rotation;
    if (valid) {
        for (size_t y = 0; y < height; ++y) {
            if (!angle) { memcpy(dst + y * width * 4, src + y * pitch, width * 4); continue; }
            for (size_t x = 0; x < width; ++x) {
                size_t index = angle == 1 ? x*height + (height-1-y) :
                              angle == 2 ? (height-1-y)*width + (width-1-x) : (width-1-x)*height + y;
                memcpy(dst+index*4,src+pitch*y+x*4,4);
            }
        }
        for (size_t k = 3; k < length; k += 4) dst[k] = 255;
    }
    CVPixelBufferUnlockBaseAddress(frame, kCVPixelBufferLock_ReadOnly);
    return valid;
}

int m3we_movie_at(void *ptr, int64_t wanted, uint8_t *dst, size_t length, int64_t *stamp, int64_t *until) {
    @autoreleasepool {
        M3WEMovie *m = (__bridge M3WEMovie *)ptr;
        if (m.end > 0 && wanted >= m.end) { *until = m.end; return 0; }
        int64_t prev = m.current ? ticks(CMSampleBufferGetPresentationTimeStamp(m.current)) : -1;
        if (!m.reader || wanted < prev || wanted - prev > 2 * ticksPerSecond) {
            if (![m restart:wanted]) return -1;
        }
        while (m.next && ticks(CMSampleBufferGetPresentationTimeStamp(m.next)) <= wanted) {
            if (m.current) CFRelease(m.current);
            m.current = m.next;
            m.next = [m.output copyNextSampleBuffer];
        }
        if (m.reader.status == AVAssetReaderStatusFailed) return -1;
        if (!m.current) { *until = 0; return 0; }
        *stamp = ticks(CMSampleBufferGetPresentationTimeStamp(m.current));
        int64_t step = ticks(CMSampleBufferGetDuration(m.current));
        *until = m.next ? ticks(CMSampleBufferGetPresentationTimeStamp(m.next))
                         : (m.end > 0 ? m.end : *stamp + (step > 0 ? step : m.interval));
        if (wanted >= *until) return 0;
        if (!copyFrame(m, dst, length)) return -1;
        return m.next ? 2 : 1;
    }
}

void m3we_movie_close(void *ptr) {
    @autoreleasepool { (void)CFBridgingRelease(ptr); }
}
