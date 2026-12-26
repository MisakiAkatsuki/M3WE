// AppKit objects that belong to a window are only accessed on the main thread.
#import <AppKit/AppKit.h>
#import <QuartzCore/CAMetalLayer.h>
#import <CoreText/CoreText.h>
#include <stdbool.h>
#include <stdatomic.h>

// Dispatch notifies us even when the editor is paused. Keep AppKit and GPU
// objects on their owning threads and publish only the most recent level.
uint32_t m3we_memory_pressure(void) {
    static dispatch_once_t once;
    static dispatch_source_t source;
    static atomic_uint level;
    dispatch_once(&once, ^{
        unsigned long mask = DISPATCH_MEMORYPRESSURE_NORMAL |
            DISPATCH_MEMORYPRESSURE_WARN | DISPATCH_MEMORYPRESSURE_CRITICAL;
        source = dispatch_source_create(DISPATCH_SOURCE_TYPE_MEMORYPRESSURE, 0, mask,
            dispatch_get_global_queue(QOS_CLASS_UTILITY, 0));
        if (!source) return;
        dispatch_source_set_event_handler(source, ^{
            unsigned long data = dispatch_source_get_data(source);
            unsigned int next = (data & DISPATCH_MEMORYPRESSURE_CRITICAL) ? 2 :
                (data & DISPATCH_MEMORYPRESSURE_WARN) ? 1 : 0;
            atomic_store_explicit(&level, next, memory_order_relaxed);
        });
        dispatch_activate(source);
    });
    return atomic_load_explicit(&level, memory_order_relaxed);
}


bool m3we_prefers_japanese(void) {
    @autoreleasepool {
        NSString *lang = NSLocale.preferredLanguages.firstObject;
        return [lang isEqualToString:@"ja"] || [lang hasPrefix:@"ja-"];
    }
}

// Keep the swap chain below WebKit. A Metal layer added directly to the
// window's existing layer can cover both the controls and the timeline.
@interface M3WEStageView : NSView
@end
@implementation M3WEStageView
- (CALayer *)makeBackingLayer {
    // The stage shader emits display-referred sRGB bytes (also used by PNG).
    // Make the source explicit so ColorSync can match wide-gamut displays.
    CAMetalLayer *layer = [CAMetalLayer layer];
    CGColorSpaceRef rgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    layer.colorspace = rgb;
    CGColorSpaceRelease(rgb);
    return layer;
}
- (NSView *)hitTest:(NSPoint)point { return nil; }
- (void)viewDidChangeBackingProperties {
    [super viewDidChangeBackingProperties];
    self.layer.contentsScale = self.window.backingScaleFactor;
}
@end

void *m3we_stage_layer(void *ptr) {
    if (![NSThread isMainThread] || !ptr) return NULL;
    NSWindow *window = (__bridge NSWindow *)ptr;
    NSView *root = window.contentView;
    if (!root) return NULL;
    for (NSView *v in root.subviews) {
        if ([v isKindOfClass:M3WEStageView.class]) return (__bridge void *)v.layer;
    }
    // WebKit lays out the page below the title bar even when its enclosing
    // NSView extends beneath it. Keep the Metal pass and HTML hit targets in
    // the same coordinate space when moving or maximizing the window.
    M3WEStageView *stage = [[M3WEStageView alloc] initWithFrame:window.contentLayoutRect];
    stage.translatesAutoresizingMaskIntoConstraints = NO;
    stage.wantsLayer = YES;
    [root addSubview:stage positioned:NSWindowBelow relativeTo:nil];
    NSLayoutGuide *layout = window.contentLayoutGuide;
    [NSLayoutConstraint activateConstraints:@[
        [stage.leadingAnchor constraintEqualToAnchor:layout.leadingAnchor],
        [stage.trailingAnchor constraintEqualToAnchor:layout.trailingAnchor],
        [stage.topAnchor constraintEqualToAnchor:layout.topAnchor],
        [stage.bottomAnchor constraintEqualToAnchor:layout.bottomAnchor],
    ]];
    stage.layer.contentsScale = window.backingScaleFactor;
    return (__bridge void *)stage.layer;
}

static CFStringRef m3we_display_name(uint32_t profile) {
    switch (profile) {
        case 0: return kCGColorSpaceSRGB;
        case 1: return kCGColorSpaceDisplayP3;
        case 2: return kCGColorSpaceITUR_709;
        default: return NULL;
    }
}

// Tag only in-memory comparison images, using the same ColorSync profile
// as the Metal layer. Exporters and the file host never call this path.
size_t m3we_display_profile(uint32_t profile, uint8_t *dst, size_t capacity) {
    CFStringRef name = m3we_display_name(profile);
    if (!name || !dst) return 0;
    CGColorSpaceRef space = CGColorSpaceCreateWithName(name);
    if (!space) return 0;
    CFDataRef data = CGColorSpaceCopyICCData(space);
    CGColorSpaceRelease(space);
    if (!data) return 0;
    size_t size = (size_t)CFDataGetLength(data);
    if (size <= capacity) memcpy(dst, CFDataGetBytePtr(data), size);
    CFRelease(data);
    return size <= capacity ? size : 0;
}

bool m3we_stage_color(void *ptr, uint32_t profile) {
    if (!ptr || ![NSThread isMainThread]) return false;
    NSWindow *window = (__bridge NSWindow *)ptr;
    CFStringRef name = m3we_display_name(profile);
    if (!name) return false;
    for (NSView *view in window.contentView.subviews) {
        if (![view isKindOfClass:M3WEStageView.class]) continue;
        CAMetalLayer *layer = (CAMetalLayer *)view.layer;
        CGColorSpaceRef space = CGColorSpaceCreateWithName(name);
        if (!space) return false;
        layer.colorspace = space;
        bool matches = layer.colorspace && CFEqual(space, layer.colorspace);
        CGColorSpaceRelease(space);
        return matches;
    }
    return false;
}

int64_t m3we_window_number(void *ptr) {
    if (![NSThread isMainThread] || !ptr) return -1;
    NSWindow *window = (__bridge NSWindow *)ptr;
    if (!window.isVisible || window.isMiniaturized || ![NSApp.windows containsObject:window]) return -1;
    return window.windowNumber;
}

uint32_t m3we_clipboard_sequence(void) {
    @autoreleasepool {
        // 0 is reserved by the editor for "unavailable".
        return (uint32_t)NSPasteboard.generalPasteboard.changeCount + 1;
    }
}

bool m3we_clipboard_png(const void *bytes, size_t len, uint32_t expected) {
    @autoreleasepool {
        NSData *png = [NSData dataWithBytes:bytes length:len];
        NSPasteboardItem *item = [NSPasteboardItem new];
        if (![item setData:png forType:NSPasteboardTypePNG]) return false;
        NSPasteboard *pb = NSPasteboard.generalPasteboard;
        if (m3we_clipboard_sequence() != expected) return false;
        [pb clearContents];
        return [pb writeObjects:@[item]];
    }
}

char *m3we_font_families(void) {
    @autoreleasepool {
        NSArray *families = CFBridgingRelease(CTFontManagerCopyAvailableFontFamilyNames());
        NSString *names = [[families sortedArrayUsingSelector:@selector(localizedStandardCompare:)]
                           componentsJoinedByString:@"\n"];
        return names ? strdup(names.UTF8String) : NULL;
    }
}

// Render grayscale coverage only. Stroke, shadow and fill are shared with
// the Windows renderer. Core Text does shaping and Japanese font fallback.
uint8_t *m3we_text_mask(const char *text, const char *family, bool bold, float size, float spacing,
                        float leading, float stroke, int align, float *scale,
                        uint32_t *width, uint32_t *height, float *anchor) {
    @autoreleasepool {
        NSString *body = [NSString stringWithUTF8String:text];
        NSString *name = [NSString stringWithUTF8String:family];
        if (!body || !name || !isfinite(size) || size < 1) return NULL;
        CGFloat zoom = *scale;
        for (int attempt = 0; attempt < 6; ++attempt) {
            CGFloat em = MAX(1, size * zoom);
            NSFont *font = [NSFont fontWithName:name size:em];
            if (!font) {
                font = [NSFont fontWithName:@"HiraginoSans-W3" size:em] ?: [NSFont systemFontOfSize:em];
            }
            if (bold) {
                NSFontDescriptor *desc = [font.fontDescriptor fontDescriptorWithSymbolicTraits:NSFontDescriptorTraitBold];
                font = [NSFont fontWithDescriptor:desc size:em] ?: [NSFont boldSystemFontOfSize:em];
            }
            NSDictionary *attrs = @{NSFontAttributeName:font, NSKernAttributeName:@(MAX(-em / 3, spacing * zoom)),
                                    (id)kCTForegroundColorFromContextAttributeName:@YES};
            CGFloat widest = 1, above = font.ascender, below = -font.descender;
            NSMutableArray *lines = [NSMutableArray array];
            for (NSString *line in [body componentsSeparatedByString:@"\n"]) {
                NSAttributedString *str = [[NSAttributedString alloc] initWithString:line attributes:attrs];
                CTLineRef run = CTLineCreateWithAttributedString((__bridge CFAttributedStringRef)str);
                if (!run) return NULL;
                CGFloat a = 0, d = 0;
                widest = MAX(widest, CTLineGetTypographicBounds(run, &a, &d, NULL));
                above = MAX(above, a);
                below = MAX(below, d);
                [lines addObject:CFBridgingRelease(run)];
            }
            CGFloat lineH = ceil(above + below + MAX(0, font.leading));
            CGFloat advance = MAX(1, lineH + round(leading * zoom));
            CGFloat pad = ceil(em / 4 + stroke * zoom + 4);
            CGFloat w = ceil(widest) + 2 * pad, h = lineH + advance * (lines.count - 1) + 2 * pad;
            CGFloat shrink = MIN(4096 / MAX(w, h), sqrt(4194304.0 / (w * h)));
            if (shrink < 1) { zoom *= shrink * 0.95; continue; }
            size_t cols = (size_t)w, rows = (size_t)h;
            uint8_t *pixels = calloc(rows, cols);
            if (!pixels) return NULL;
            CGColorSpaceRef gray = CGColorSpaceCreateDeviceGray();
            CGContextRef ctx = CGBitmapContextCreate(pixels, cols, rows, 8, cols, gray, (CGBitmapInfo)kCGImageAlphaNone);
            CGColorSpaceRelease(gray);
            if (!ctx) { free(pixels); return NULL; }
            CGContextSetGrayFillColor(ctx, 1, 1);
            CGContextSetShouldSmoothFonts(ctx, false);
            CGFloat k = align == 0 ? 0 : (align == 1 ? 0.5 : 1);
            CGFloat y = h - pad - ceil(above);
            for (id obj in lines) {
                CTLineRef line = (__bridge CTLineRef)obj;
                CGFloat len = CTLineGetTypographicBounds(line, NULL, NULL, NULL);
                CGContextSetTextPosition(ctx, pad + k * (widest - len), y);
                CTLineDraw(line, ctx);
                y -= advance;
            }
            CGContextRelease(ctx);
            *width = (uint32_t)cols; *height = (uint32_t)rows;
            *scale = zoom; *anchor = pad + k * widest;
            return pixels;
        }
        return NULL;
    }
}

#import <ScreenCaptureKit/ScreenCaptureKit.h>

// Only this process's content is eligible. Never enumerate the whole screen
// or open the system recording permission dialog for an editor diagnostic.
uint8_t *m3we_snapshot(int64_t number, size_t *count) {
    if (@available(macOS 14.4, *)) {
        if (number <= 0 || NSThread.isMainThread) return NULL;
        @autoreleasepool {
            dispatch_semaphore_t done = dispatch_semaphore_create(0);
            __block NSData *png = nil;
            [SCShareableContent getCurrentProcessShareableContentWithCompletionHandler:
                ^(SCShareableContent *content, NSError *error) {
                for (SCWindow *w in content.windows) {
                    if (error || w.windowID != number || w.owningApplication.processID != getpid()) continue;
                    SCContentFilter *filter = [[SCContentFilter alloc] initWithDesktopIndependentWindow:w];
                    SCStreamConfiguration *config = [SCStreamConfiguration new];
                    config.width = (size_t)round(filter.contentRect.size.width * filter.pointPixelScale);
                    config.height = (size_t)round(filter.contentRect.size.height * filter.pointPixelScale);
                    config.ignoreShadowsSingleWindow = YES;
                    config.showsCursor = NO;
                    // ScreenCaptureKit otherwise returns native display values.
                    // The comparison sheet and cross-platform viewers expect sRGB.
                    config.colorSpaceName = kCGColorSpaceSRGB;
                    [SCScreenshotManager captureImageWithFilter:filter configuration:config
                        completionHandler:^(CGImageRef image, NSError *failure) {
                        if (image && !failure) {
                            NSBitmapImageRep *rep = [[NSBitmapImageRep alloc] initWithCGImage:image];
                            png = [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
                        }
                        dispatch_semaphore_signal(done);
                    }];
                    return;
                }
                dispatch_semaphore_signal(done);
            }];
            if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 10*NSEC_PER_SEC)) || !png.length)
                return NULL;
            uint8_t *result = malloc(png.length);
            if (result) { *count = png.length; memcpy(result, png.bytes, png.length); }
            return result;
        }
    }
    return NULL;
}
