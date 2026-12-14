#import <AppKit/AppKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <WebKit/WebKit.h>
#import <WebKit/WKFindConfiguration.h>
#import <WebKit/WKFindResult.h>
#import <WebKit/WKContentWorld.h>
#include "report_paths.h"
#include <stdint.h>

// Rune owns one work surface. AppKit and WebKit calls stay on its UI thread.
typedef NS_ENUM(int, HTMLStatus) {
    HTMLEmpty, HTMLLoading, HTMLReady, HTMLFailed, HTMLMissing
};

typedef NS_ENUM(int, BrowserShortcut) {
    BrowserNoShortcut, BrowserClose, BrowserBack, BrowserPalette, BrowserReload, BrowserFind,
    BrowserReviewDiff, BrowserReviewComment, BrowserReviewFile, BrowserShortcuts, BrowserReportDrafts,
    BrowserReportOutline, BrowserNextComment, BrowserPreviousComment
};

typedef NS_ENUM(int, FindStatus) {
    FindIdle, FindSearching, FindFound, FindMissing, FindUnavailable
};

static __weak NSView *host;
static WKWebView *web;
static NSURL *document;
static NSURL *page;
static NSString *reportID;
static NSURL *localDocument;
static NSMutableArray<NSURL *> *backPages;
static WKNavigation *navigation;
static int pendingMarkedDraft = -1;
// The clicked comment's box in page points, or NaN when the page didn't give one.
static double pendingMarkedRect[4] = {NAN, NAN, NAN, NAN};
static NSUInteger paintedDraftCount;
static uint64_t draftPaintEpoch;
static NSString *draftPaintToken;
static uint64_t pageEpoch;
static NSData *pendingReviewLink;
static BrowserShortcut pendingShortcut;
static id keyMonitor;
static BOOL configured;
static BOOL picking;
static BOOL visible;
static BOOL covered;
static BOOL localView;
static BOOL browserView;
// A file page opened from a terminal link: it shows its title and address as a web page does.
static BOOL filePage;
static BOOL reviewKeys;
static BOOL reviewPrefix;
static BOOL proofReloaded;
static NSUInteger generation;
static NSUInteger outlineRequest;
static NSData *pendingOutline;
static BOOL outlineReady;
static HTMLStatus status;
static NSUInteger findRequest;
static FindStatus findStatus;
static NSUInteger selectionRequest;
static NSData *pendingSelection;
static BOOL selectionReady;
// The page's selection when it last lost focus: clicking a Collie control such as Comment
// takes focus from the page, and WebKit clears the selection as it goes.
static NSString *selectionSource;
static NSData *heldSelection;
static BOOL heldReady;
static NSUInteger heldDocument;
static NSURL *heldPage;
// The capture request a held selection still being read answers.
static NSUInteger heldRequest;
static NSString *reportRevision;
static void (*wakeCollie)(void);
static void loadDocument(void);

static NSEvent *handleBrowserKey(NSEvent *event) {
    if (event.window != host.window || !visible || covered || web.hidden) return event;
    NSResponder *responder = event.window.firstResponder;
    if (![responder isKindOfClass:NSView.class] ||
        (responder != web && ![(NSView *)responder isDescendantOf:web])) return event;
    NSEventModifierFlags mods = event.modifierFlags &
        (NSEventModifierFlagCommand | NSEventModifierFlagShift |
         NSEventModifierFlagControl | NSEventModifierFlagOption);
    NSString *key = event.charactersIgnoringModifiers;
    if (reviewPrefix && mods == NSEventModifierFlagControl && [key.lowercaseString isEqualToString:@"a"]) {
        // Rune owns the same prefix and hints in the native and web halves of Review.
        [event.window makeFirstResponder:host];
        return event;
    }
    BrowserShortcut shortcut = BrowserNoShortcut;
    if (mods == 0 && [key isEqualToString:@"\033"]) {
        shortcut = BrowserClose;
    } else if (mods == NSEventModifierFlagCommand && [key isEqualToString:@"["]) {
        if (reviewKeys) shortcut = BrowserReviewDiff;
        else if (backPages.count) shortcut = BrowserBack;
    } else if (mods == NSEventModifierFlagCommand && [key.lowercaseString isEqualToString:@"r"]) {
        shortcut = BrowserReload;
    } else if (mods == NSEventModifierFlagCommand && [key.lowercaseString isEqualToString:@"f"]) {
        shortcut = BrowserFind;
    } else if (mods == NSEventModifierFlagCommand && [key isEqualToString:@"/"]) {
        shortcut = BrowserShortcuts;
    } else if (mods == (NSEventModifierFlagCommand | NSEventModifierFlagShift) &&
               [key.lowercaseString isEqualToString:@"p"]) {
        shortcut = BrowserPalette;
    } else if (reportID && mods == (NSEventModifierFlagCommand | NSEventModifierFlagShift) &&
               [key.lowercaseString isEqualToString:@"m"]) {
        shortcut = BrowserReviewComment;
    } else if (reportID && mods == (NSEventModifierFlagCommand | NSEventModifierFlagShift) &&
               [key.lowercaseString isEqualToString:@"d"]) {
        shortcut = BrowserReportDrafts;
    } else if (reportID && paintedDraftCount &&
               mods == (NSEventModifierFlagCommand | NSEventModifierFlagShift) && key.length == 1 &&
               ([key characterAtIndex:0] == NSDownArrowFunctionKey ||
                [key characterAtIndex:0] == NSUpArrowFunctionKey)) {
        shortcut = [key characterAtIndex:0] == NSDownArrowFunctionKey
            ? BrowserNextComment : BrowserPreviousComment;
    } else if (reviewKeys && reportID &&
               mods == (NSEventModifierFlagCommand | NSEventModifierFlagShift) &&
               [key.lowercaseString isEqualToString:@"o"]) {
        shortcut = BrowserReportOutline;
    } else if (reviewKeys && mods == NSEventModifierFlagCommand &&
               [key.lowercaseString isEqualToString:@"p"]) {
        shortcut = BrowserReviewFile;
    }
    if (shortcut == BrowserNoShortcut) return event;
    if (!event.isARepeat) {
        if (shortcut == BrowserFind || shortcut == BrowserPalette || shortcut == BrowserReportDrafts ||
            shortcut == BrowserReportOutline) {
            [event.window makeFirstResponder:host];
        }
        pendingShortcut = shortcut;
        if (wakeCollie) wakeCollie();
    }
    return nil;
}

// A still of the page that Collie shows while a dialog covers it, since the web view draws
// above Collie and must hide. The page stays up until the still is taken.
static BOOL coverPending;
static NSUInteger coverRequest;
static NSData *coverPixels;
static uint32_t coverWidth;
static uint32_t coverHeight;

static void updateVisibility(void) {
    web.hidden = !visible || (covered && !coverPending) || status != HTMLReady;
}

static NSData *rgbaPixels(NSImage *image, uint32_t width, uint32_t height) {
    NSMutableData *pixels = [NSMutableData dataWithLength:(NSUInteger)width * height * 4];
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef context = CGBitmapContextCreate(pixels.mutableBytes, width, height, 8, width * 4,
        space, (CGBitmapInfo)kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
    CGColorSpaceRelease(space);
    if (!context) return nil;
    CGImageRef frame = [image CGImageForProposedRect:NULL context:nil hints:nil];
    if (frame) CGContextDrawImage(context, CGRectMake(0, 0, width, height), frame);
    CGContextRelease(context);
    return frame ? pixels : nil;
}

static void takeCover(BOOL again) {
    NSUInteger request = ++coverRequest;
    coverPixels = nil;
    coverPending = NO;
    // Again: the page changed under a dialog. It shows, see-through and out of reach of the
    // pointer, just long enough to draw the new still; Collie keeps the old one until then.
    if (!covered || !visible || (web.hidden && !again) || status != HTMLReady) return;
    if (again) web.alphaValue = 0;
    CGFloat scale = host.window.backingScaleFactor ?: 1;
    uint32_t width = (uint32_t)MIN(8192.0, ceil(NSWidth(web.bounds) * scale));
    uint32_t height = (uint32_t)MIN(8192.0, ceil(NSHeight(web.bounds) * scale));
    if (!width || !height) return;
    coverPending = YES;
    updateVisibility();
    [web takeSnapshotWithConfiguration:[WKSnapshotConfiguration new]
                     completionHandler:^(NSImage *image, NSError *error) {
        if (request != coverRequest) return;
        coverPending = NO;
        web.alphaValue = 1;
        if (image && covered) {
            coverPixels = rgbaPixels(image, width, height);
            coverWidth = width;
            coverHeight = height;
        }
        updateVisibility();
        if (wakeCollie) wakeCollie();
    }];
    // A page that never answers still gives way to the dialog.
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 300 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
        if (request != coverRequest || !coverPending) return;
        coverPending = NO;
        updateVisibility();
        web.alphaValue = 1;
    });
}

int collie_html_cover_ready(uint32_t *width, uint32_t *height) {
    if (!coverPixels || !covered) return 0;
    *width = coverWidth;
    *height = coverHeight;
    return 1;
}

size_t collie_html_take_cover(uint8_t *buffer, size_t capacity) {
    NSData *pixels = coverPixels;
    coverPixels = nil;
    if (!pixels || pixels.length > capacity) return 0;
    [pixels getBytes:buffer length:pixels.length];
    return pixels.length;
}

void collie_html_cancel_find(void) {
    findRequest++;
    findStatus = FindIdle;
}

int collie_html_find(const char *text, int backwards) {
    collie_html_cancel_find();
    if (status != HTMLReady) return findStatus;
    NSString *query = text ? [NSString stringWithUTF8String:text] : nil;
    if (!query.length) {
        findStatus = FindUnavailable;
        return findStatus;
    }
    findStatus = FindSearching;
    NSUInteger requested = findRequest;
    WKFindConfiguration *config = [WKFindConfiguration new];
    config.backwards = backwards != 0;
    [web findString:query withConfiguration:config completionHandler:^(WKFindResult *result) {
        if (findRequest != requested) return;
        findStatus = result.matchFound ? FindFound : FindMissing;
        if (wakeCollie) wakeCollie();
    }];
    return findStatus;
}

int collie_html_find_status(void) {
    return findStatus;
}

static void present(HTMLStatus next) {
    if (next != HTMLReady) {
        collie_html_cancel_find();
        pendingMarkedDraft = -1;
        paintedDraftCount = 0;
        draftPaintToken = nil;
        outlineRequest++;
        outlineReady = NO;
        pendingOutline = nil;
    }
    BOOL changed = status != next;
    status = next;
    updateVisibility();
    if (changed && wakeCollie) wakeCollie();
}

static void dropHeldSelection(void) {
    heldSelection = nil;
    heldReady = NO;
    heldPage = nil;
    heldRequest = 0;
}

static void clearDocument(void) {
    generation++;
    dropHeldSelection();
    navigation = nil;
    pendingReviewLink = nil;
    pendingShortcut = BrowserNoShortcut;
    reportRevision = nil;
    document = nil;
    page = nil;
    reportID = nil;
    browserView = NO;
    filePage = NO;
    backPages = nil;
    configured = NO;
    [web stopLoading];
    present(HTMLEmpty);
}

static BOOL samePage(NSURL *a, NSURL *b) {
    if (!a || !b) return NO;
    NSString *aPath = a.path.length ? a.path : @"/";
    NSString *bPath = b.path.length ? b.path : @"/";
    return [aPath isEqualToString:bPath] &&
        (!browserView || ((!a.query && !b.query) || [a.query isEqualToString:b.query]));
}

static BOOL isWebURL(NSURL *url) {
    return ([url.scheme isEqualToString:@"http"] || [url.scheme isEqualToString:@"https"]) &&
        url.host.length && !url.user && !url.password &&
        (!url.port || (url.port.integerValue > 0 && url.port.integerValue <= 65535));
}

static NSInteger webPort(NSURL *url) {
    return url.port ? url.port.integerValue : ([url.scheme isEqualToString:@"https"] ? 443 : 80);
}

static BOOL isAllowedPage(NSURL *url) {
    if (!document || !url) return NO;
    if (document.isFileURL) return url.isFileURL && samePage(url, document);
    if (browserView) {
        return isWebURL(url) && [url.scheme isEqualToString:document.scheme] &&
            [url.host caseInsensitiveCompare:document.host] == NSOrderedSame &&
            webPort(url) == webPort(document);
    }
    if (!reportID || ![url.scheme isEqualToString:@"http"] ||
        ![url.host isEqualToString:@"127.0.0.1"] || ![url.port isEqual:document.port] ||
        url.user || url.password || url.query) return NO;
    NSURLComponents *components = [NSURLComponents componentsWithURL:url resolvingAgainstBaseURL:NO];
    return report_html_path(components.percentEncodedPath.UTF8String, reportID.UTF8String);
}

static BOOL isInteractiveReportFrame(NSURL *url) {
    return reportID && !browserView && [url.path hasSuffix:@".interactive.html"] && isAllowedPage(url);
}

static NSString *const reportDocumentPolicy =
    @"default-src 'none'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; "
    @"font-src 'self'; base-uri 'none'; form-action 'none'";

static void rememberBackPage(NSURL *url) {
    if (!backPages || !isAllowedPage(url) || [url isEqual:backPages.lastObject]) return;
    if (backPages.count == 64) [backPages removeObjectAtIndex:0];
    [backPages addObject:url];
}

static NSURL *reportAddress(NSURL *origin, NSURL *old) {
    if (!isAllowedPage(old)) return nil;
    NSURLComponents *previous = [NSURLComponents componentsWithURL:old resolvingAgainstBaseURL:NO];
    NSURLComponents *fresh = [NSURLComponents componentsWithURL:origin resolvingAgainstBaseURL:NO];
    fresh.percentEncodedPath = previous.percentEncodedPath;
    fresh.percentEncodedFragment = previous.percentEncodedFragment;
    return fresh.URL;
}

@interface LocalHTML : NSObject <WKNavigationDelegate, WKScriptMessageHandler>
@end


// Hovering a saved comment shows the pointing hand. Collie asks the page what lies under the
// pointer as it moves, one question at a time, so a comment answers even when WebKit is slow
// to restyle it.
static id moveMonitor;
static BOOL hoverBusy;
static BOOL hoverWaiting;
static BOOL overComment;
static NSPoint hoverPoint;

static BOOL commentsShown(void) {
    return selectionSource && web && visible && !covered && !web.hidden && status == HTMLReady &&
        reportID && paintedDraftCount && isAllowedPage(web.URL);
}

static void leaveComment(void) {
    if (overComment && NSCursor.currentCursor == NSCursor.pointingHandCursor) [NSCursor.arrowCursor set];
    overComment = NO;
}

static void askHover(void) {
    if (hoverBusy || !hoverWaiting) return;
    hoverWaiting = NO;
    if (!commentsShown()) {
        leaveComment();
        return;
    }
    hoverBusy = YES;
    WKWebView *view = web;
    [web callAsyncJavaScript:selectionSource
                  arguments:@{@"action": @"hover", @"address": web.URL.absoluteString,
                              @"x": @(hoverPoint.x), @"y": @(hoverPoint.y)}
                    inFrame:nil
             inContentWorld:WKContentWorld.defaultClientWorld
          completionHandler:^(id result, NSError *error) {
        hoverBusy = NO;
        if (view != web) return;
        if (!error && [result isKindOfClass:NSNumber.class] && [result boolValue] && commentsShown()) {
            overComment = YES;
            [NSCursor.pointingHandCursor set];
        } else {
            leaveComment();
        }
        askHover();
    }];
}

static NSEvent *trackHover(NSEvent *event) {
    if (event.window != host.window || !web) return event;
    NSPoint point = [web convertPoint:event.locationInWindow fromView:nil];
    if (commentsShown() && NSPointInRect(point, web.bounds)) {
        hoverPoint = point;
        hoverWaiting = YES;
        askHover();
    } else {
        hoverWaiting = NO;
        leaveComment();
    }
    return event;
}

@interface CollieWebView : WKWebView
@end

@implementation CollieWebView
- (NSView *)hitTest:(NSPoint)point {
    // While a dialog covers the page, a see-through retake of its still takes no clicks.
    return covered ? nil : [super hitTest:point];
}

- (BOOL)becomeFirstResponder {
    BOOL became = [super becomeFirstResponder];
    if (became) dropHeldSelection();
    return became;
}

- (BOOL)resignFirstResponder {
    if (self == web && selectionSource && reportID && status == HTMLReady && isAllowedPage(self.URL)) {
        // This read reaches the page ahead of the focus change, so it sees the selection.
        dropHeldSelection();
        NSUInteger expectedDocument = generation;
        NSURL *expectedPage = self.URL;
        heldDocument = expectedDocument;
        heldPage = expectedPage;
        [self callAsyncJavaScript:selectionSource
                        arguments:@{@"action": @"capture"}
                          inFrame:nil
                   inContentWorld:WKContentWorld.defaultClientWorld
                completionHandler:^(id result, NSError *error) {
            if (generation != expectedDocument || heldPage != expectedPage) return;
            heldSelection = !error && [result isKindOfClass:NSString.class]
                ? [result dataUsingEncoding:NSUTF8StringEncoding] : nil;
            heldReady = YES;
            if (heldRequest && heldRequest == selectionRequest) {
                pendingSelection = heldSelection;
                selectionReady = YES;
                heldRequest = 0;
                if (wakeCollie) wakeCollie();
            }
        }];
    }
    return [super resignFirstResponder];
}
@end

@implementation LocalHTML
- (void)userContentController:(WKUserContentController *)controller
      didReceiveScriptMessage:(WKScriptMessage *)message {
    if (message.webView != web || !message.frameInfo.isMainFrame || !visible || covered ||
        status != HTMLReady || !reportID || !paintedDraftCount || !isAllowedPage(web.URL) ||
        !samePage(web.URL, page) || ![message.body isKindOfClass:NSDictionary.class]) return;
    NSDictionary *body = message.body;
    id token = body[@"paint"];
    if (![token isKindOfClass:NSString.class] || ![token isEqualToString:draftPaintToken]) return;
    id index = body[@"index"];
    if (index == NSNull.null) {
        pendingMarkedDraft = -2;
    } else if ([index isKindOfClass:NSNumber.class] && [index integerValue] >= 0 &&
               [index unsignedIntegerValue] < paintedDraftCount) {
        pendingMarkedDraft = (int)[index unsignedIntegerValue];
    } else {
        return;
    }
    id rect = body[@"rect"];
    BOOL boxed = [rect isKindOfClass:NSArray.class] && [(NSArray *)rect count] == 4;
    for (NSUInteger side = 0; side < 4; side++) {
        id value = boxed ? ((NSArray *)rect)[side] : nil;
        pendingMarkedRect[side] = [value isKindOfClass:NSNumber.class] && isfinite([value doubleValue])
            ? [value doubleValue] : NAN;
    }
    if (wakeCollie) wakeCollie();
}

- (void)webView:(WKWebView *)view decidePolicyForNavigationAction:(WKNavigationAction *)action
decisionHandler:(void (^)(WKNavigationActionPolicy))decide {
    NSURL *url = action.request.URL;
    if (view == web && action.targetFrame && !action.targetFrame.isMainFrame &&
        isInteractiveReportFrame(url) && [action.request.HTTPMethod isEqualToString:@"GET"]) {
        decide(WKNavigationActionPolicyAllow);
        return;
    }
    // The frame request can still be about:blank after the report has finished.
    // Verify the displayed document and require the action to come from the main frame.
    BOOL clicked = view == web && !localView && visible && !covered && status == HTMLReady &&
        action.navigationType == WKNavigationTypeLinkActivated &&
        action.sourceFrame.isMainFrame && isAllowedPage(view.URL) && samePage(view.URL, page);
    BOOL newWindow = clicked && !action.targetFrame;
    if (view != web || (!action.targetFrame.isMainFrame && !newWindow) ||
        !isAllowedPage(url) || isInteractiveReportFrame(url)) {
        if (view == web && browserView && status == HTMLLoading && action.targetFrame.isMainFrame) {
            navigation = nil;
            present(HTMLFailed);
        }
        decide(WKNavigationActionPolicyCancel);
        return;
    }
    if (browserView && ![action.request.HTTPMethod isEqualToString:@"GET"]) {
        decide(WKNavigationActionPolicyCancel);
        return;
    }
    if (clicked && reportID) {
        NSURLComponents *components = [NSURLComponents componentsWithURL:url resolvingAgainstBaseURL:NO];
        NSString *fragment = components.percentEncodedFragment;
        if ([fragment hasPrefix:@"collie-review?"] || [fragment hasPrefix:@"rune-review?"]) {
            NSData *link = [fragment dataUsingEncoding:NSUTF8StringEncoding];
            pendingReviewLink = link.length <= 4096 ? link : nil;
            decide(WKNavigationActionPolicyCancel);
            if (wakeCollie) wakeCollie();
            return;
        }
    }
    if (newWindow || (!samePage(url, page) &&
        !(browserView && status == HTMLLoading && action.navigationType == WKNavigationTypeOther))) {
        // Issue the request ourselves so reload, failure and parking follow the selected page.
        decide(WKNavigationActionPolicyCancel);
        if (clicked) {
            NSUInteger requested = generation;
            NSURL *previous = view.URL;
            dispatch_async(dispatch_get_main_queue(), ^{
                if (view != web || generation != requested || !visible || covered || !configured ||
                    status != HTMLReady || ![view.URL isEqual:previous]) return;
                if (!samePage(url, previous)) rememberBackPage(previous);
                page = url;
                loadDocument();
            });
        }
        return;
    }
    decide(WKNavigationActionPolicyAllow);
}

- (void)webView:(WKWebView *)view decidePolicyForNavigationAction:(WKNavigationAction *)action
preferences:(WKWebpagePreferences *)preferences
decisionHandler:(void (^)(WKNavigationActionPolicy, WKWebpagePreferences *))decide {
    if (action.targetFrame.isMainFrame) {
        // The HQ response policy only permits authored JavaScript in sandboxed report frames.
        preferences.allowsContentJavaScript = reportID != nil && !localView && !browserView;
    }
    [self webView:view decidePolicyForNavigationAction:action decisionHandler:^(WKNavigationActionPolicy policy) {
        decide(policy, preferences);
    }];
}

- (void)webView:(WKWebView *)view decidePolicyForNavigationResponse:(WKNavigationResponse *)response
decisionHandler:(void (^)(WKNavigationResponsePolicy))decide {
    NSHTTPURLResponse *http = [response.response isKindOfClass:NSHTTPURLResponse.class]
        ? (NSHTTPURLResponse *)response.response : nil;
    NSString *policy = reportID ? [http valueForHTTPHeaderField:@"Content-Security-Policy"] : nil;
    if (!response.isForMainFrame) {
        BOOL interactive = view == web && isInteractiveReportFrame(response.response.URL) &&
            [response.response.MIMEType.lowercaseString isEqualToString:@"text/html"] &&
            [policy isEqualToString:[reportDocumentPolicy stringByAppendingString:
                @"; sandbox allow-scripts; script-src 'unsafe-inline'; frame-src 'none'"]];
        decide(interactive ? WKNavigationResponsePolicyAllow : WKNavigationResponsePolicyCancel);
        return;
    }
    if (view != web || !isAllowedPage(response.response.URL) ||
        isInteractiveReportFrame(response.response.URL) ||
        (!browserView && !samePage(response.response.URL, page))) {
        if (view == web && browserView && status == HTMLLoading) {
            navigation = nil;
            present(HTMLFailed);
        }
        decide(WKNavigationResponsePolicyCancel);
        return;
    }
    if (browserView) page = response.response.URL;
    NSInteger code = http ? http.statusCode : 200;
    BOOL html = !reportID || [response.response.MIMEType.lowercaseString isEqualToString:@"text/html"];
    BOOL reportPolicy = !reportID || [policy isEqualToString:reportDocumentPolicy] ||
        [policy isEqualToString:[reportDocumentPolicy stringByAppendingString:@"; frame-src 'self'"]];
    if (code >= 400 || !response.canShowMIMEType || !html || !reportPolicy) {
        navigation = nil;
        present(code == 404 || code == 410 ? HTMLMissing : HTMLFailed);
        decide(WKNavigationResponsePolicyCancel);
        return;
    }
    reportRevision = reportID ? [http valueForHTTPHeaderField:@"ETag"] : nil;
    decide(WKNavigationResponsePolicyAllow);
}

- (void)webView:(WKWebView *)view didFailProvisionalNavigation:(WKNavigation *)failed withError:(NSError *)error {
    [self webView:view didFailNavigation:failed withError:error];
}

- (void)webView:(WKWebView *)view didFailNavigation:(WKNavigation *)failed withError:(NSError *)error {
    if (view == web && navigation && failed == navigation) {
        navigation = nil;
        BOOL missing = ([error.domain isEqualToString:NSCocoaErrorDomain] && error.code == NSFileNoSuchFileError) ||
            ([error.domain isEqualToString:NSURLErrorDomain] && error.code == NSURLErrorFileDoesNotExist);
        present(missing ? HTMLMissing : HTMLFailed);
    }
}

- (void)webViewWebContentProcessDidTerminate:(WKWebView *)view {
    if (view == web && document) {
        navigation = nil;
        present(HTMLFailed);
    }
}

- (void)webView:(WKWebView *)view didFinishNavigation:(WKNavigation *)finished {
    if (view != web || !document || navigation != finished) return;
    present(HTMLReady);
    NSUInteger completed = generation;
    const char *proof = getenv(proofReloaded ? "COLLIE_WEBVIEW_RELOAD_PROOF" : "COLLIE_WEBVIEW_PROOF");
    if (!proof || !view.URL) return;
    NSString *path = [NSString stringWithUTF8String:proof];
    [view takeSnapshotWithConfiguration:nil completionHandler:^(NSImage *image, NSError *error) {
        if (view != web || completed != generation || navigation != finished) return;
        NSBitmapImageRep *bitmap = image ? [NSBitmapImageRep imageRepWithData:image.TIFFRepresentation] : nil;
        NSData *png = [bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
        if ([png writeToFile:path atomically:YES]) {
            NSLog(@"WebKit rendered HTML: %@", view.title);
            const char *reloadProof = getenv("COLLIE_WEBVIEW_RELOAD_PROOF");
            if (reloadProof && !proofReloaded) {
                NSString *trigger = [[NSString stringWithUTF8String:reloadProof] stringByAppendingString:@".request"];
                NSURL *loaded = document;
                [NSTimer scheduledTimerWithTimeInterval:0.25 repeats:YES block:^(NSTimer *timer) {
                    if (view != web || loaded != document || completed != generation || proofReloaded) {
                        [timer invalidate];
                    } else if ([NSFileManager.defaultManager fileExistsAtPath:trigger]) {
                        [timer invalidate];
                        proofReloaded = YES;
                        loadDocument();
                    }
                }];
            }
        } else {
            NSLog(@"WebKit snapshot failed: %@", error);
        }
    }];
}
@end

static LocalHTML *delegate;

static void loadDocument(void) {
    if (!configured || !page) return;
    ++pageEpoch;
    navigation = nil;
    pendingReviewLink = nil;
    reportRevision = nil;
    [web stopLoading];
    present(HTMLLoading);
    if (document.isFileURL) {
        navigation = [web loadFileURL:document allowingReadAccessToURL:document.URLByDeletingLastPathComponent];
    } else {
        navigation = [web loadRequest:[NSURLRequest requestWithURL:page
            cachePolicy:NSURLRequestReloadIgnoringLocalCacheData timeoutInterval:10]];
    }
    if (!navigation) present(HTMLFailed);
}

static void configureDocument(NSURL *url, NSString *report, BOOL browser, NSURL *start) {
    clearDocument();
    document = url;
    page = start ?: url;
    reportID = report;
    browserView = browser;
    if (browser || report) backPages = [NSMutableArray array];
    WKWebView *view = web;
    NSUInteger requested = generation;
    present(HTMLLoading);
    NSMutableArray *rules = [NSMutableArray arrayWithObject:@{
        @"trigger": @{@"url-filter": @"^https?://"}, @"action": @{@"type": @"block"}
    }];
    if (report) {
        NSString *scope = [NSString stringWithFormat:@"^http://127\\.0\\.0\\.1:%@/reports/%@/", url.port, report];
        [rules addObject:@{@"trigger": @{@"url-filter": scope},
                           @"action": @{@"type": @"ignore-previous-rules"}}];
    } else if (browser) {
        NSURLComponents *origin = [NSURLComponents new];
        origin.scheme = url.scheme;
        origin.host = url.host;
        NSInteger port = webPort(url);
        BOOL defaultPort = ([url.scheme isEqualToString:@"https"] ? 443 : 80) == port;
        if (!defaultPort) origin.port = @(port);
        NSString *authority = origin.string;
        if (!authority.length) {
            present(HTMLFailed);
            return;
        }
        NSString *pattern = [NSRegularExpression escapedPatternForString:authority];
        NSString *scope = [NSString stringWithFormat:@"^%@%@/", pattern,
            defaultPort ? [NSString stringWithFormat:@"(:%ld)?", (long)port] : @""];
        [rules addObject:@{@"trigger": @{@"url-filter": scope},
                           @"action": @{@"type": @"ignore-previous-rules"}}];
    }
    NSData *data = [NSJSONSerialization dataWithJSONObject:rules options:0 error:NULL];
    NSString *encoded = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
    [[WKContentRuleListStore defaultStore] compileContentRuleListForIdentifier:@"collie-html"
        encodedContentRuleList:encoded completionHandler:^(WKContentRuleList *list, NSError *error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (web != view || generation != requested) return;
            if (error || !list) {
                present(HTMLFailed);
                return;
            }
            WKUserContentController *controller = view.configuration.userContentController;
            [controller removeAllContentRuleLists];
            [controller addContentRuleList:list];
            configured = YES;
            loadDocument();
        });
    }];
}

void collie_html_attach(void *nativeView) {
    NSView *next = (__bridge NSView *)nativeView;
    if (!next.window) return;
    [web removeFromSuperview];
    host = next;
    WKWebViewConfiguration *config = [WKWebViewConfiguration new];
    config.websiteDataStore = WKWebsiteDataStore.nonPersistentDataStore;
    config.defaultWebpagePreferences.allowsContentJavaScript = NO;
    delegate = [LocalHTML new];
    [config.userContentController addScriptMessageHandler:delegate
                                              contentWorld:WKContentWorld.defaultClientWorld
                                                       name:@"collieDraft"];
    WKWebView *view = [[CollieWebView alloc] initWithFrame:NSZeroRect configuration:config];
    web = view;
    visible = NO;
    localView = NO;
    localDocument = nil;
    clearDocument();
    web.navigationDelegate = delegate;
    [host addSubview:web positioned:NSWindowAbove relativeTo:nil];
    if (moveMonitor) [NSEvent removeMonitor:moveMonitor];
    moveMonitor = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskMouseMoved
        handler:^NSEvent *(NSEvent *event) { return trackHover(event); }];
    if (keyMonitor) [NSEvent removeMonitor:keyMonitor];
    keyMonitor = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown
        handler:^NSEvent *(NSEvent *event) { return handleBrowserKey(event); }];
}

void collie_html_layout(double x, double y, double width, double height) {
    if (!host || !web) return;
    if (width <= 0 || height <= 0) {
        visible = NO;
        updateVisibility();
        return;
    }
    double top = host.isFlipped ? y : NSHeight(host.bounds) - y - height;
    web.frame = NSMakeRect(x, top, width, height);
    visible = YES;
    updateVisibility();
}

void collie_html_set_covered(int value) {
    BOOL next = value != 0;
    if (covered == next) return;
    covered = next;
    takeCover(NO);
    updateVisibility();
    if (covered) {
        pendingReviewLink = nil;
        pendingMarkedDraft = -1;
        pendingShortcut = BrowserNoShortcut;
        if (visible) [host.window makeFirstResponder:host];
    }
}

void collie_html_park(void) {
    collie_html_cancel_find();
    selectionRequest++;
    pendingSelection = nil;
    selectionReady = NO;
    visible = NO;
    pendingReviewLink = nil;
    pendingMarkedDraft = -1;
    pendingShortcut = BrowserNoShortcut;
    web.hidden = YES;
    [host.window makeFirstResponder:host];
}

void collie_html_hide(void) {
    collie_html_park();
    if (!localView) clearDocument();
}

void collie_html_clear(void) {
    localView = NO;
    clearDocument();
}

int collie_html_status(void) {
    return status;
}

size_t collie_html_take_review_link(uint8_t *buffer, size_t capacity) {
    NSData *link = pendingReviewLink;
    pendingReviewLink = nil;
    if (!link.length || link.length > capacity) return 0;
    [link getBytes:buffer length:link.length];
    return link.length;
}

int collie_html_focus_page(void) {
    if (!visible || covered || web.hidden || status != HTMLReady) return 0;
    return [host.window makeFirstResponder:web];
}

int collie_html_take_shortcut(void) {
    BrowserShortcut key = pendingShortcut;
    pendingShortcut = BrowserNoShortcut;
    return key;
}

void collie_html_review_keys(int flags) {
    BOOL active = (flags & 1) != 0;
    if (active != reviewKeys) pendingShortcut = BrowserNoShortcut;
    reviewKeys = active;
    reviewPrefix = (flags & 2) != 0;
}

int collie_html_capture_selection(const char *source) {
    NSUInteger request = ++selectionRequest;
    pendingSelection = nil;
    selectionReady = NO;
    if (!source || !visible || covered || status != HTMLReady || !reportID ||
        !isAllowedPage(web.URL)) return 0;
    NSString *script = [NSString stringWithUTF8String:source];
    if (!script) return 0;
    selectionSource = script;
    NSUInteger expectedDocument = generation;
    NSURL *expectedPage = web.URL;
    NSResponder *responder = web.window.firstResponder;
    BOOL pageFocused = [responder isKindOfClass:NSView.class] &&
        (responder == web || [(NSView *)responder isDescendantOf:web]);
    if (!pageFocused && heldPage && heldDocument == generation && samePage(heldPage, web.URL)) {
        // Focus left the page, and the selection with it, before this request.
        if (heldReady) {
            pendingSelection = heldSelection;
            selectionReady = YES;
            if (wakeCollie) wakeCollie();
        } else {
            heldRequest = request;
        }
        return 1;
    }
    [web callAsyncJavaScript:script
                  arguments:@{@"action": @"capture"}
                    inFrame:nil
             inContentWorld:WKContentWorld.defaultClientWorld
          completionHandler:^(id result, NSError *error) {
        if (request != selectionRequest || generation != expectedDocument ||
            !samePage(web.URL, expectedPage)) return;
        if (!error && [result isKindOfClass:NSString.class]) {
            pendingSelection = [result dataUsingEncoding:NSUTF8StringEncoding];
        }
        selectionReady = YES;
        if (wakeCollie) wakeCollie();
    }];
    return 1;
}

int collie_html_selection_ready(void) {
    return selectionReady;
}

int collie_html_take_selection(uint8_t *buffer, size_t capacity) {
    if (!selectionReady) return -1;
    selectionReady = NO;
    size_t count = pendingSelection.length <= capacity ? pendingSelection.length : 0;
    if (count) [pendingSelection getBytes:buffer length:count];
    pendingSelection = nil;
    return (int)count;
}

static id selectionJSON(const char *value) {
    NSData *encoded = [NSData dataWithBytes:value length:strlen(value)];
    return [NSJSONSerialization JSONObjectWithData:encoded options:0 error:NULL];
}

int collie_html_request_outline(const char *source) {
    if (!source || status != HTMLReady || !reportID || !reviewKeys || !isAllowedPage(web.URL)) {
        return 0;
    }
    NSString *script = [NSString stringWithUTF8String:source];
    if (!script) return 0;
    NSUInteger request = ++outlineRequest;
    pendingOutline = nil;
    outlineReady = NO;
    WKWebView *requestedView = web;
    NSURL *expectedPage = web.URL;
    [requestedView callAsyncJavaScript:script
                            arguments:@{@"action": @"outline", @"address": expectedPage.absoluteString}
                              inFrame:nil
                       inContentWorld:WKContentWorld.defaultClientWorld
                    completionHandler:^(id result, NSError *error) {
        if (request != outlineRequest || web != requestedView || status != HTMLReady ||
            !reportID || !reviewKeys || !samePage(web.URL, expectedPage)) return;
        if (!error && [result isKindOfClass:NSString.class]) {
            pendingOutline = [result dataUsingEncoding:NSUTF8StringEncoding];
        }
        outlineReady = YES;
        if (wakeCollie) wakeCollie();
    }];
    return 1;
}

int collie_html_outline_ready(void) {
    return outlineReady;
}

size_t collie_html_take_outline(uint8_t *buffer, size_t capacity) {
    if (!outlineReady) return 0;
    outlineReady = NO;
    size_t count = pendingOutline.length <= capacity ? pendingOutline.length : 0;
    if (count) [pendingOutline getBytes:buffer length:count];
    pendingOutline = nil;
    return count;
}

void collie_html_show_section(const char *source, const char *headingJSON) {
    if (!source || !headingJSON || status != HTMLReady || !reportID || !reviewKeys ||
        !visible || covered || !isAllowedPage(web.URL)) return;
    NSString *script = [NSString stringWithUTF8String:source];
    id heading = selectionJSON(headingJSON);
    if (!script || ![heading isKindOfClass:NSDictionary.class]) return;
    [web callAsyncJavaScript:script
                  arguments:@{@"action": @"section", @"heading": heading,
                              @"address": web.URL.absoluteString}
                    inFrame:nil
             inContentWorld:WKContentWorld.defaultClientWorld
          completionHandler:nil];
}

void collie_html_reveal_selection(const char *source, const char *spanJSON, const char *quoted) {
    if (!source || !spanJSON || !quoted || status != HTMLReady || !reportID ||
        !isAllowedPage(web.URL)) return;
    NSString *script = [NSString stringWithUTF8String:source];
    NSString *quote = [NSString stringWithUTF8String:quoted];
    if (!script || !quote.length) return;
    id span = selectionJSON(spanJSON);
    if (![span isKindOfClass:NSDictionary.class]) return;
    [web callAsyncJavaScript:script
                  arguments:@{@"action": @"reveal", @"address": web.URL.absoluteString,
                              @"span": span, @"quote": quote}
                    inFrame:nil
             inContentWorld:WKContentWorld.defaultClientWorld
          completionHandler:nil];
}

void collie_html_mark_drafts(const char *source, const char *marksJSON) {
    if (!source || !marksJSON || status != HTMLReady || !reportID ||
        !isAllowedPage(web.URL)) return;
    NSString *script = [NSString stringWithUTF8String:source];
    if (!script) return;
    id marks = selectionJSON(marksJSON);
    if (![marks isKindOfClass:NSArray.class]) return;
    paintedDraftCount = MIN([(NSArray *)marks count], 128);
    pendingMarkedDraft = -1;
    draftPaintToken = [NSString stringWithFormat:@"%llu", (unsigned long long)++draftPaintEpoch];
    WKWebView *view = web;
    [web callAsyncJavaScript:script
                  arguments:@{@"action": @"mark", @"address": web.URL.absoluteString,
                              @"marks": marks, @"paint": draftPaintToken}
                    inFrame:nil
             inContentWorld:WKContentWorld.defaultClientWorld
          completionHandler:^(id result, NSError *error) {
        // The still under a dialog shows the marks as they are now, after a comment is
        // written, edited or deleted.
        if (view == web && covered) takeCover(YES);
    }];
}

int collie_html_step_comments(int direction) {
    if (!commentsShown() || (direction != 1 && direction != -1)) return 0;
    [web callAsyncJavaScript:selectionSource
                  arguments:@{@"action": @"step", @"address": web.URL.absoluteString,
                              @"direction": @(direction)}
                    inFrame:nil
             inContentWorld:WKContentWorld.defaultClientWorld
          completionHandler:nil];
    return 1;
}

int collie_html_take_marked_draft(double *rect) {
    int index = pendingMarkedDraft;
    pendingMarkedDraft = -1;
    for (int side = 0; side < 4; side++) {
        if (rect) rect[side] = pendingMarkedRect[side];
        pendingMarkedRect[side] = NAN;
    }
    return index;
}

static size_t copyPageText(NSString *text, uint8_t *buffer, size_t capacity) {
    NSData *encoded = [text dataUsingEncoding:NSUTF8StringEncoding];
    if (!encoded.length || encoded.length > capacity) return 0;
    [encoded getBytes:buffer length:encoded.length];
    return encoded.length;
}

uint64_t collie_html_page_epoch(void) {
    return pageEpoch;
}

size_t collie_html_page_revision(uint8_t *buffer, size_t capacity) {
    return status == HTMLReady && reportID ? copyPageText(reportRevision, buffer, capacity) : 0;
}

size_t collie_html_page_url(uint8_t *buffer, size_t capacity) {
    NSURL *url = web.URL;
    // A report's page names what a comment quotes and which of its pages a draft marks.
    if (!(browserView || filePage || reportID) || status != HTMLReady || !isAllowedPage(url)) return 0;
    return copyPageText(url.absoluteString, buffer, capacity);
}

size_t collie_html_page_title(uint8_t *buffer, size_t capacity) {
    if (!(browserView || filePage) || status != HTMLReady || !isAllowedPage(web.URL)) return 0;
    NSString *title = [web.title stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    return copyPageText(title, buffer, capacity);
}

void collie_html_set_wake(void (*callback)(void)) {
    wakeCollie = callback;
}

void collie_html_set_selection_script(const char *source) {
    selectionSource = source ? [NSString stringWithUTF8String:source] : nil;
}

void collie_html_show_local(void) {
    localView = YES;
    if (document == localDocument && (document || status == HTMLEmpty)) return;
    if (localDocument) {
        configureDocument(localDocument, nil, NO, nil);
    } else {
        clearDocument();
    }
}

void collie_html_open(const char *path) {
    if (!host || !path) return;
    localDocument = [[NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil]
        URLByResolvingSymlinksInPath];
    localView = YES;
    configureDocument(localDocument, nil, NO, nil);
}

void collie_html_open_url(const char *value) {
    if (!host || !value) return;
    localView = NO;
    NSURL *url = [NSURL URLWithString:[NSString stringWithUTF8String:value]];
    if (![url.scheme isEqualToString:@"http"] || ![url.host isEqualToString:@"127.0.0.1"] ||
        url.port.integerValue < 1 || url.port.integerValue > 65535 || url.user || url.password || url.query) {
        clearDocument();
        present(HTMLFailed);
        return;
    }
    NSArray<NSString *> *parts = url.path.pathComponents;
    if (parts.count != 4 || ![parts[1] isEqualToString:@"reports"] ||
        ![parts[3] isEqualToString:@"index.html"] ||
        [parts[2] rangeOfString:@"^[0-9a-f]{48}$" options:NSRegularExpressionSearch].location == NSNotFound) {
        clearDocument();
        present(HTMLFailed);
        return;
    }
    NSURL *start = nil;
    NSMutableArray<NSURL *> *history = nil;
    if ([reportID isEqualToString:parts[2]]) {
        start = reportAddress(url, status == HTMLReady ? web.URL : page);
        history = [NSMutableArray arrayWithCapacity:backPages.count];
        for (NSURL *previous in backPages) {
            NSURL *updated = reportAddress(url, previous);
            if (updated) [history addObject:updated];
        }
    }
    configureDocument(url, parts[2], NO, start);
    if (history) backPages = history;
}

void collie_html_open_web(const char *value) {
    if (!host || !value) return;
    localView = NO;
    NSURL *url = [NSURL URLWithString:[NSString stringWithUTF8String:value]];
    if (url.isFileURL && (!url.host.length || [url.host isEqualToString:@"localhost"]) &&
        url.path.length > 1 && !url.hasDirectoryPath) {
        // A page on this Mac, such as an overview an agent wrote, loads as a local preview
        // does: with read access to its folder, and no navigation to other files.
        configureDocument([NSURL fileURLWithPath:url.path].URLByResolvingSymlinksInPath, nil, NO, nil);
        filePage = YES;
        return;
    }
    if (!isWebURL(url)) {
        clearDocument();
        present(HTMLFailed);
        return;
    }
    configureDocument(url, nil, YES, nil);
}

void collie_html_choose(void) {
    NSWindow *window = host.window;
    if (!window || picking || !localView) return;
    picking = YES;
    NSOpenPanel *panel = [NSOpenPanel openPanel];
    panel.allowedContentTypes = @[UTTypeHTML];
    panel.allowsMultipleSelection = NO;
    panel.canChooseDirectories = NO;
    [panel beginSheetModalForWindow:window completionHandler:^(NSModalResponse response) {
        picking = NO;
        if (response == NSModalResponseOK && localView && visible) {
            collie_html_open(panel.URL.fileSystemRepresentation);
        }
    }];
}

void collie_html_reload(void) {
    if (configured) {
        if (!localView && status == HTMLReady && isAllowedPage(web.URL)) page = web.URL;
        loadDocument();
    } else if (document.isFileURL) {
        BOOL file = filePage;
        configureDocument(document, nil, NO, nil);
        filePage = file;
    } else if (document) {
        configureDocument(document, reportID, browserView, page);
    }
}

int collie_html_showing_subpage(void) {
    return reportID && page && !samePage(page, document);
}

int collie_html_visit_report_page(const char *value) {
    if (!reportID || !document || !value) return 0;
    NSString *location = [NSString stringWithUTF8String:value];
    if (!location.length) return 0;
    NSRange anchor = [location rangeOfString:@"#"];
    NSString *path = anchor.location == NSNotFound ? location : [location substringToIndex:anchor.location];
    NSString *fragment = anchor.location == NSNotFound ? nil : [location substringFromIndex:anchor.location + 1];
    if ([path containsString:@"?"]) return 0;
    if (fragment) {
        NSString *decoded = fragment.stringByRemovingPercentEncoding;
        if (!decoded.length || [fragment containsString:@"#"] ||
            [decoded rangeOfCharacterFromSet:NSCharacterSet.controlCharacterSet].location != NSNotFound ||
            [decoded hasPrefix:@"collie-review?"] || [decoded hasPrefix:@"rune-review?"]) return 0;
    }
    NSString *encodedPath = [NSString stringWithFormat:@"/reports/%@/%@", reportID, path];
    if (!report_html_path(encodedPath.UTF8String, reportID.UTF8String)) return 0;
    NSString *address = [NSString stringWithFormat:@"http://127.0.0.1:%@%@", document.port, encodedPath];
    if (fragment) address = [address stringByAppendingFormat:@"#%@", fragment];
    NSURL *destination = [NSURL URLWithString:address];
    if (!isAllowedPage(destination)) return 0;
    NSURL *current = status == HTMLReady ? web.URL : page;
    if (fragment ? [current isEqual:destination] : samePage(page, destination)) return 1;
    if (fragment && status == HTMLReady && isAllowedPage(current) && samePage(current, destination)) {
        page = destination;
        [web callAsyncJavaScript:@"location.hash = fragment" arguments:@{@"fragment": fragment}
            inFrame:nil inContentWorld:WKContentWorld.defaultClientWorld completionHandler:nil];
        return 1;
    }
    if (status == HTMLReady && !samePage(web.URL, destination)) rememberBackPage(web.URL);
    page = destination;
    if (configured) loadDocument();
    return 1;
}

void collie_html_show_overview(void) {
    if (!configured || !collie_html_showing_subpage()) return;
    if (status == HTMLReady) rememberBackPage(web.URL);
    page = document;
    loadDocument();
}

int collie_html_can_go_back(void) {
    return backPages.count != 0;
}

void collie_html_go_back(void) {
    if (!collie_html_can_go_back()) return;
    page = backPages.lastObject;
    [backPages removeLastObject];
    loadDocument();
}
