#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>
#include <stdint.h>

typedef void (*pdftools_open_file_cb)(const char *utf8_path);

static pdftools_open_file_cb g_open_cb = NULL;

@interface InkMarkOpenEventHandler : NSObject
- (void)handleOpenDocumentsEvent:(NSAppleEventDescriptor *)event
                  withReplyEvent:(NSAppleEventDescriptor *)replyEvent;
@end

@implementation InkMarkOpenEventHandler
- (void)handleOpenDocumentsEvent:(NSAppleEventDescriptor *)event
                  withReplyEvent:(NSAppleEventDescriptor *)replyEvent {
    (void)replyEvent;
    if (!g_open_cb) {
        return;
    }
    NSAppleEventDescriptor *direct = [event paramDescriptorForKeyword:keyDirectObject];
    if (!direct) {
        return;
    }
    NSInteger count = [direct numberOfItems];
    if (count > 0) {
        for (NSInteger i = 1; i <= count; i++) {
            NSAppleEventDescriptor *item = [direct descriptorAtIndex:i];
            NSString *urlStr = [item stringValue];
            if (!urlStr) {
                continue;
            }
            NSURL *url = [NSURL URLWithString:urlStr];
            NSString *path = (url && url.isFileURL) ? url.path : urlStr;
            if (path.length > 0) {
                const char *utf8 = [path UTF8String];
                if (utf8) {
                    g_open_cb(utf8);
                }
            }
        }
    } else {
        NSString *urlStr = [direct stringValue];
        if (urlStr.length > 0) {
            NSURL *url = [NSURL URLWithString:urlStr];
            NSString *path = (url && url.isFileURL) ? url.path : urlStr;
            if (path.length > 0) {
                const char *utf8 = [path UTF8String];
                if (utf8) {
                    g_open_cb(utf8);
                }
            }
        }
    }
}
@end

static InkMarkOpenEventHandler *g_handler = nil;

void pdftools_macos_install_open_handler(pdftools_open_file_cb cb) {
    @autoreleasepool {
        g_open_cb = cb;
        if (!g_handler) {
            g_handler = [[InkMarkOpenEventHandler alloc] init];
        }
        [[NSAppleEventManager sharedAppleEventManager]
            setEventHandler:g_handler
                andSelector:@selector(handleOpenDocumentsEvent:withReplyEvent:)
              forEventClass:kCoreEventClass
                 andEventID:kAEOpenDocuments];
    }
}
