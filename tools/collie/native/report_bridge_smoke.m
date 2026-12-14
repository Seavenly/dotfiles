#include "local_html.m"

@interface ReportFixtureHost : NSView
@end

@implementation ReportFixtureHost
- (BOOL)acceptsFirstResponder { return YES; }
@end

static NSWindow *testWindow;
static NSString *resultPath;
static NSUInteger attempts;
typedef NS_ENUM(NSUInteger, Stage) {
    FindingAnchor, FirstReviewLink, RestoredReviewLink, OpenAppendix, RepublishedAppendix,
    BlockForeignReport, ReboundReport, BackToFinding, OpenReportSection, OpenBrowserDetails, FindMatch,
    FindNoMatch, ReloadBrowserDetails, BackToBrowserIndex, BlockForeignSite, OpenFilePage,
    BlockSiblingFile
};
static Stage stage;
static NSString *selectionScript;
// Commenting on the appendix: 0 before its text is selected, 1 while Collie reads it.
static int appendixComment;
static NSRect quoteBox;
static NSString *paintedMarks;
static NSUInteger markClickedAt;
static NSUInteger blockedAt;
static NSString *const expected = @"collie-review?pr=sample%2Falpha%2342&file=src%2Fpatch%20sample.rs&line=7&side=old";

static void finish(NSString *message, BOOL passed) {
    [message writeToFile:resultPath atomically:YES encoding:NSUTF8StringEncoding error:NULL];
    exit(passed ? 0 : 1);
}

static void clickLink(double y) {
    NSPoint local = NSMakePoint(70, web.isFlipped ? y : NSHeight(web.bounds) - y);
    NSPoint point = [web convertPoint:local toView:nil];
    NSTimeInterval when = NSProcessInfo.processInfo.systemUptime;
    NSEvent *down = [NSEvent mouseEventWithType:NSEventTypeLeftMouseDown location:point
        modifierFlags:0 timestamp:when windowNumber:testWindow.windowNumber context:nil
        eventNumber:1 clickCount:1 pressure:1];
    NSEvent *up = [NSEvent mouseEventWithType:NSEventTypeLeftMouseUp location:point
        modifierFlags:0 timestamp:when + 0.03 windowNumber:testWindow.windowNumber context:nil
        eventNumber:2 clickCount:1 pressure:0];
    if (attempts < 24) {
        [testWindow sendEvent:down];
        [testWindow sendEvent:up];
    } else {
        [web mouseDown:down];
        [web mouseUp:up];
    }
}

int main(void) {
    @autoreleasepool {
        NSURL *fixture = NSBundle.mainBundle.bundleURL.URLByDeletingLastPathComponent;
        resultPath = [fixture URLByAppendingPathComponent:@"result.txt"].path;
        NSString *url = [NSString stringWithContentsOfURL:[fixture URLByAppendingPathComponent:@"url.txt"]
            encoding:NSUTF8StringEncoding error:NULL];
        NSString *rebound = [NSString stringWithContentsOfURL:[fixture URLByAppendingPathComponent:@"rebound.txt"]
            encoding:NSUTF8StringEncoding error:NULL];
        NSString *filePage = [NSString stringWithContentsOfURL:[fixture URLByAppendingPathComponent:@"file.txt"]
            encoding:NSUTF8StringEncoding error:NULL];
        selectionScript = [NSString stringWithContentsOfURL:[fixture URLByAppendingPathComponent:@"selection.js"]
            encoding:NSUTF8StringEncoding error:NULL];
        if (!url.length || !rebound.length || !filePage.length || !selectionScript.length) return 2;
        collie_html_set_selection_script(selectionScript.UTF8String);
        NSNumber *newPort = [NSURL URLWithString:rebound].port;
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
        testWindow = [[NSWindow alloc] initWithContentRect:NSMakeRect(150, 150, 440, 250)
            styleMask:NSWindowStyleMaskTitled backing:NSBackingStoreBuffered defer:NO];
        testWindow.contentView = [[ReportFixtureHost alloc] initWithFrame:NSMakeRect(0, 0, 440, 250)];
        testWindow.title = @"Collie report bridge smoke check";
        testWindow.alphaValue = 0.01;
        testWindow.releasedWhenClosed = NO;
        [testWindow orderFrontRegardless];
        collie_html_attach((__bridge void *)testWindow.contentView);
        collie_html_layout(0, 0, 440, 250);
        collie_html_open_url(url.UTF8String);
        [NSTimer scheduledTimerWithTimeInterval:0.15 repeats:YES block:^(NSTimer *timer) {
            attempts++;
            if (attempts >= 175 || status == HTMLFailed || status == HTMLMissing) {
                finish([NSString stringWithFormat:@"Failed during step %lu (HTML status %d)",
                    (unsigned long)stage, status], NO);
            }
            if (status != HTMLReady) return;
            if (stage == FindingAnchor && [web.URL.fragment isEqualToString:@"finding"]) {
                stage = FirstReviewLink;
            }
            if (stage == OpenAppendix && [web.URL.path hasSuffix:@"/details/build notes.html"]) {
                if (!collie_html_showing_subpage()) finish(@"The appendix lost its report scope", NO);
                NSURL *appendix = web.URL;
                // Comments, draft marks and report links all read the page a report shows.
                uint8_t reportBytes[4096];
                size_t reportCount = collie_html_page_url(reportBytes, sizeof(reportBytes));
                NSString *reportAddress = [[NSString alloc] initWithBytes:reportBytes length:reportCount
                                                                 encoding:NSUTF8StringEncoding];
                if (![reportAddress isEqualToString:appendix.absoluteString]) {
                    finish(@"A report page did not give its address", NO);
                }
                if (appendixComment == 0) {
                    appendixComment = -1;
                    [NSApp activateIgnoringOtherApps:YES];
                    [testWindow makeKeyAndOrderFront:nil];
                    [testWindow makeFirstResponder:web];
                    [web evaluateJavaScript:@"const range = document.createRange();"
                        "range.selectNodeContents(document.querySelector('a'));"
                        "getSelection().removeAllRanges(); getSelection().addRange(range); true"
                                    inFrame:nil inContentWorld:WKContentWorld.defaultClientWorld
                          completionHandler:^(id result, NSError *error) {
                        if (error) finish(@"The fixture could not select appendix text", NO);
                        // Clicking the Comment button, outside the page, takes focus from it in
                        // the active window before Collie reads the selection.
                        collie_html_layout(0, 40, 440, 210);
                        NSPoint button = [testWindow.contentView convertPoint:NSMakePoint(400, 20) toView:nil];
                        if (!testWindow.contentView.isFlipped) {
                            button = [testWindow.contentView convertPoint:NSMakePoint(400, 230) toView:nil];
                        }
                        NSTimeInterval when = NSProcessInfo.processInfo.systemUptime;
                        [testWindow sendEvent:[NSEvent mouseEventWithType:NSEventTypeLeftMouseDown location:button
                            modifierFlags:0 timestamp:when windowNumber:testWindow.windowNumber context:nil
                            eventNumber:3 clickCount:1 pressure:1]];
                        [testWindow sendEvent:[NSEvent mouseEventWithType:NSEventTypeLeftMouseUp location:button
                            modifierFlags:0 timestamp:when + 0.05 windowNumber:testWindow.windowNumber context:nil
                            eventNumber:4 clickCount:1 pressure:0]];
                        // A window that isn't active yet keeps its focus through a click.
                        if (testWindow.firstResponder == web) [testWindow makeFirstResponder:testWindow.contentView];
                        if (testWindow.firstResponder == web) {
                            finish(@"The fixture could not take focus from the page", NO);
                        }
                        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 300 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
                            collie_html_layout(0, 0, 440, 250);
                            if (!collie_html_capture_selection(selectionScript.UTF8String)) {
                                finish(@"Commenting on a report page did not read its selection", NO);
                            }
                            appendixComment = 1;
                        });
                    }];
                    return;
                }
                if (appendixComment == 1) {
                    if (!collie_html_selection_ready()) return;
                    uint8_t selected[4096];
                    int length = collie_html_take_selection(selected, sizeof(selected));
                    NSData *json = length > 0 ? [NSData dataWithBytes:selected length:length] : nil;
                    NSDictionary *quote = json ? [NSJSONSerialization JSONObjectWithData:json options:0 error:NULL] : nil;
                    NSArray *box = quote[@"rect"];
                    if (![quote[@"text"] isEqualToString:@"View removed line"] ||
                        ![quote[@"span"] isKindOfClass:NSDictionary.class] ||
                        ![box isKindOfClass:NSArray.class] || box.count != 4 || [box[2] doubleValue] <= 0) {
                        finish(@"Commenting on a report page lost the selected text", NO);
                    }
                    quoteBox = NSMakeRect([box[0] doubleValue], [box[1] doubleValue],
                                          [box[2] doubleValue], [box[3] doubleValue]);
                    appendixComment = -1;
                    [web evaluateJavaScript:@"Array.prototype.indexOf.call(document.body.childNodes, document.querySelector('p'))"
                                    inFrame:nil inContentWorld:WKContentWorld.defaultClientWorld
                          completionHandler:^(NSNumber *sentence, NSError *error) {
                        if (error || sentence.integerValue < 0) finish(@"The fixture lost its saved sentence", NO);
                        // The comment being written shows over its quote, beside a saved comment.
                        NSDictionary *saved = @{@"quote": @"A saved comment marks this sentence.",
                            @"span": @{@"start": @{@"path": @[sentence, @0], @"offset": @0},
                                       @"end": @{@"path": @[sentence, @0], @"offset": @36}}};
                        NSDictionary *active = @{@"quote": quote[@"text"], @"span": quote[@"span"],
                                                 @"active": @YES};
                        NSData *marks = [NSJSONSerialization dataWithJSONObject:@[saved, active] options:0 error:NULL];
                        paintedMarks = [[NSString alloc] initWithData:marks encoding:NSUTF8StringEncoding];
                        collie_html_mark_drafts(selectionScript.UTF8String, paintedMarks.UTF8String);
                        appendixComment = 4;
                    }];
                    return;
                }
                if (appendixComment == 4) {
                    appendixComment = -1;
                    [web evaluateJavaScript:@"const box = document.querySelector('p').getBoundingClientRect();"
                        "[CSS.highlights.has('collie-review-drafts'), CSS.highlights.has('collie-review-active'),"
                        " box.left + 20, box.top + box.height / 2]"
                                    inFrame:nil inContentWorld:WKContentWorld.defaultClientWorld
                          completionHandler:^(NSArray *result, NSError *error) {
                        if (error || result.count != 4 || ![result[0] boolValue] || ![result[1] boolValue]) {
                            finish(@"A report page did not mark its saved and open comments", NO);
                        }
                        NSPoint inPage = NSMakePoint([result[2] doubleValue], [result[3] doubleValue]);
                        NSPoint spot = [web convertPoint:inPage toView:nil];
                        // Hovering a saved comment shows the pointing hand. The move goes through
                        // the app's event queue, where Collie watches the pointer.
                        [NSApp postEvent:[NSEvent mouseEventWithType:NSEventTypeMouseMoved location:spot
                            modifierFlags:0 timestamp:NSProcessInfo.processInfo.systemUptime
                            windowNumber:testWindow.windowNumber context:nil eventNumber:0 clickCount:0
                            pressure:0] atStart:NO];
                        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 400 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
                        [web evaluateJavaScript:@"document.documentElement.classList.contains('collie-draft-hover')"
                                        inFrame:nil inContentWorld:WKContentWorld.defaultClientWorld
                              completionHandler:^(id hovered, NSError *hoverError) {
                        if (![hovered boolValue] || NSCursor.currentCursor != NSCursor.pointingHandCursor) {
                            finish(@"Hovering a saved comment did not show it can be clicked", NO);
                        }
                        // A plain click on a saved comment opens it.
                        NSTimeInterval when = NSProcessInfo.processInfo.systemUptime;
                        [testWindow makeFirstResponder:web];
                        [testWindow sendEvent:[NSEvent mouseEventWithType:NSEventTypeLeftMouseDown location:spot
                            modifierFlags:0 timestamp:when windowNumber:testWindow.windowNumber context:nil
                            eventNumber:5 clickCount:1 pressure:1]];
                        [testWindow sendEvent:[NSEvent mouseEventWithType:NSEventTypeLeftMouseUp location:spot
                            modifierFlags:0 timestamp:when + 0.05 windowNumber:testWindow.windowNumber context:nil
                            eventNumber:6 clickCount:1 pressure:0]];
                        markClickedAt = attempts;
                        appendixComment = 5;
                        }];
                        });
                    }];
                    return;
                }
                if (appendixComment == 5) {
                    double clicked[4];
                    int index = collie_html_take_marked_draft(clicked);
                    if (index == -1) {
                        if (attempts > markClickedAt + 20) finish(@"A click on a saved comment did not open it", NO);
                        return;
                    }
                    if (index != 0 || !(clicked[2] > 0) || !(clicked[3] > 0)) {
                        finish(@"A click on a saved comment opened the wrong one or lost where it is", NO);
                    }
                    // Deleting the comments clears their marks from the page.
                    collie_html_mark_drafts(selectionScript.UTF8String, "[]");
                    appendixComment = -1;
                    [web evaluateJavaScript:@"[CSS.highlights.has('collie-review-drafts'), CSS.highlights.has('collie-review-active')]"
                                    inFrame:nil inContentWorld:WKContentWorld.defaultClientWorld
                          completionHandler:^(NSArray *left, NSError *error) {
                        if (error || left.count != 2 || [left[0] boolValue] || [left[1] boolValue]) {
                            finish(@"Deleting comments left their marks on the page", NO);
                        }
                        collie_html_mark_drafts(selectionScript.UTF8String, paintedMarks.UTF8String);
                        // The next comment comes into view, selected.
                        if (!collie_html_step_comments(1)) finish(@"The page could not step to its next comment", NO);
                        [web evaluateJavaScript:@"String(getSelection())"
                                        inFrame:nil inContentWorld:WKContentWorld.defaultClientWorld
                              completionHandler:^(NSString *stepped, NSError *stepError) {
                            if (![stepped isEqualToString:@"A saved comment marks this sentence."]) {
                                finish(@"Stepping to the next comment did not show it", NO);
                            }
                            [web evaluateJavaScript:@"scrollTo(0, 0); getSelection().removeAllRanges(); true"
                                            inFrame:nil inContentWorld:WKContentWorld.defaultClientWorld
                                  completionHandler:nil];
                            appendixComment = 2;
                        }];
                    }];
                    return;
                }
                if (appendixComment < 2) return;
                static NSUInteger coveredDocument;
                if (appendixComment == 2) {
                    appendixComment = 3;
                    coveredDocument = generation;
                    collie_html_set_covered(1);
                    collie_html_layout(0, 0, 375, 220);
                    return;
                }
                NSUInteger before = coveredDocument;
                uint32_t stillWidth = 0, stillHeight = 0;
                static BOOL retaken;
                static NSUInteger retakenAt;
                if (!collie_html_cover_ready(&stillWidth, &stillHeight)) {
                    if (retaken && attempts > retakenAt + 20) {
                        finish(@"The still under a dialog kept a deleted comment's mark", NO);
                    }
                    return;
                }
                NSMutableData *still = [NSMutableData dataWithLength:(NSUInteger)stillWidth * stillHeight * 4];
                if (collie_html_take_cover(still.mutableBytes, still.length) != still.length) {
                    finish(@"The page's still behind a dialog came back incomplete", NO);
                }
                const uint8_t *bytes = still.bytes;
                BOOL varied = NO;
                for (NSUInteger index = 4; index < still.length && !varied; index += 4) {
                    varied = memcmp(bytes, bytes + index, 3) != 0;
                }
                if (!varied || stillWidth < NSWidth(web.bounds)) {
                    finish(@"The page's still behind a dialog did not show the page", NO);
                }
                // The still keeps the quote being commented on highlighted: its fill covers much of
                // the quote's box, where an underline alone covers a sliver.
                double scale = stillWidth / NSWidth(web.bounds);
                NSUInteger tinted = 0, area = 0;
                for (NSUInteger y = (NSUInteger)(NSMinY(quoteBox) * scale);
                     y < (NSUInteger)(NSMaxY(quoteBox) * scale) && y < stillHeight; y++) {
                    for (NSUInteger x = (NSUInteger)(NSMinX(quoteBox) * scale);
                         x < (NSUInteger)(NSMaxX(quoteBox) * scale) && x < stillWidth; x++) {
                        const uint8_t *pixel = bytes + (y * stillWidth + x) * 4;
                        area++;
                        tinted += abs(pixel[0] - 172) < 14 && abs(pixel[1] - 197) < 14 && abs(pixel[2] - 255) < 14;
                    }
                }
                BOOL highlighted = area && tinted * 10 >= area * 3;
                if (!retaken) {
                    if (!highlighted) finish(@"The page's still lost the quote being commented on", NO);
                    // Deleting the comment under the dialog brings a still without its mark.
                    retaken = YES;
                    retakenAt = attempts;
                    collie_html_mark_drafts(selectionScript.UTF8String, "[]");
                    return;
                }
                if (highlighted) finish(@"The still under a dialog kept a deleted comment's mark", NO);
                if ([web hitTest:NSMakePoint(NSMidX(web.frame), NSMidY(web.frame))] || web.alphaValue != 1) {
                    finish(@"Refreshing the still left the covered page clickable or see-through", NO);
                }
                if (!web.hidden || !visible || status != HTMLReady || generation != before) {
                    finish(@"Opening the notification center showed or discarded the report", NO);
                }
                collie_html_set_covered(0);
                collie_html_layout(0, 0, 440, 250);
                if (web.hidden || ![web.URL isEqual:appendix] || generation != before) {
                    finish(@"Closing the notification center lost the appendix or reloaded it", NO);
                }
                stage = RepublishedAppendix;
                collie_html_open_url(url.UTF8String);
                return;
            }
            if (stage == BlockForeignReport && attempts >= blockedAt + 5) {
                if (![web.URL.path hasSuffix:@"/details/build notes.html"]) {
                    finish(@"The report navigated outside its own pages", NO);
                }
                stage = ReboundReport;
                collie_html_open_url(rebound.UTF8String);
                return;
            }
            if (stage == ReboundReport) {
                if (![web.URL.port isEqual:newPort] || !collie_html_showing_subpage() || !collie_html_can_go_back()) {
                    finish(@"Rebinding the report lost its appendix or Back entry", NO);
                }
                stage = BackToFinding;
                collie_html_go_back();
                return;
            }
            if (stage == BackToFinding && samePage(web.URL, document) && !collie_html_showing_subpage()) {
                if (![web.URL.port isEqual:newPort] || ![web.URL.fragment isEqualToString:@"finding"] ||
                    collie_html_can_go_back()) {
                    finish(@"Back lost the previous report page, anchor, or updated port", NO);
                }
                stage = OpenReportSection;
                if (collie_html_visit_report_page("index.html#collie-review?line=1") ||
                    !collie_html_visit_report_page("index.html#top")) {
                    finish(@"A report section must resolve without turning into a Review action", NO);
                }
                return;
            }
            if (stage == OpenReportSection && [web.URL.fragment isEqualToString:@"top"]) {
                if (!samePage(web.URL, document) || collie_html_can_go_back()) {
                    finish(@"Opening a section changed the document or lost its fragment", NO);
                }
                NSURL *browser = [NSURL URLWithString:@"/browser/index.html?from=terminal" relativeToURL:web.URL].absoluteURL;
                collie_html_hide();
                if (!web.hidden || document || status != HTMLEmpty) {
                    finish(@"Leaving the report did not release its document", NO);
                }
                stage = OpenBrowserDetails;
                collie_html_open_web(browser.absoluteString.UTF8String);
                collie_html_layout(0, 0, 440, 250);
                return;
            }
            if (stage == OpenBrowserDetails && [web.URL.path isEqualToString:@"/browser/detail.html"]) {
                if (![web.URL.query isEqualToString:@"via=redirect"] || !collie_html_can_go_back()) {
                    finish(@"Same-origin navigation lost the selected page or its Back entry", NO);
                }
                uint8_t bytes[4096];
                size_t count = collie_html_page_url(bytes, sizeof(bytes));
                NSString *address = [[NSString alloc] initWithBytes:bytes length:count encoding:NSUTF8StringEncoding];
                if (![address isEqualToString:web.URL.absoluteString]) {
                    finish(@"Copying the Browser address lost the current page", NO);
                }
                count = collie_html_page_title(bytes, sizeof(bytes));
                NSString *title = [[NSString alloc] initWithBytes:bytes length:count encoding:NSUTF8StringEncoding];
                if (![title isEqualToString:@"Build details"]) {
                    finish(@"The Browser title did not follow the selected page", NO);
                }
                if (!collie_html_focus_page()) finish(@"The Browser could not focus the page", NO);
                NSEvent *findKey = [NSEvent keyEventWithType:NSEventTypeKeyDown
                    location:NSZeroPoint modifierFlags:NSEventModifierFlagCommand
                    timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:testWindow.windowNumber
                    context:nil characters:@"f" charactersIgnoringModifiers:@"f" isARepeat:NO keyCode:3];
                if (handleBrowserKey(findKey) || collie_html_take_shortcut() != BrowserFind ||
                    testWindow.firstResponder != testWindow.contentView) {
                    finish(@"Find did not hand keyboard focus from the page to Collie", NO);
                }
                stage = FindMatch;
                collie_html_find("Build identifier", 0);
                return;
            }
            if (stage == FindMatch && collie_html_find_status() != FindSearching) {
                if (collie_html_find_status() != FindFound) finish(@"Browser find missed visible text", NO);
                stage = FindNoMatch;
                collie_html_find("not present anywhere in this fixture", 1);
                return;
            }
            if (stage == FindNoMatch && collie_html_find_status() != FindSearching) {
                if (collie_html_find_status() != FindMissing) finish(@"Browser find reported a false match", NO);
                collie_html_find("Build identifier", 0);
                collie_html_cancel_find();
                stage = ReloadBrowserDetails;
                collie_html_reload();
                return;
            }
            if (stage == ReloadBrowserDetails && [web.URL.path isEqualToString:@"/browser/detail.html"]) {
                if (collie_html_find_status() != FindIdle) finish(@"A stale find result survived reload", NO);
                stage = BackToBrowserIndex;
                collie_html_go_back();
                return;
            }
            if (stage == BackToBrowserIndex && [web.URL.path isEqualToString:@"/browser/index.html"]) {
                if (![web.URL.query isEqualToString:@"from=terminal"] || collie_html_can_go_back()) {
                    finish(@"Back did not restore the original terminal URL", NO);
                }
                stage = BlockForeignSite;
                blockedAt = attempts;
                clickLink(77);
                return;
            }
            if (stage == BlockForeignSite && attempts >= blockedAt + 6) {
                if (![web.URL.path isEqualToString:@"/browser/index.html"]) {
                    finish(@"The Browser preview navigated outside its origin", NO);
                }
                // A file link from the terminal opens the same way as a web link does.
                stage = OpenFilePage;
                collie_html_open_web(filePage.UTF8String);
                return;
            }
            if (stage == OpenFilePage && web.URL.isFileURL) {
                uint8_t bytes[384];
                size_t count = collie_html_page_title(bytes, sizeof(bytes));
                NSString *title = [[NSString alloc] initWithBytes:bytes length:count encoding:NSUTF8StringEncoding];
                if (![title isEqualToString:@"File fixture"] ||
                    ![web.URL.lastPathComponent isEqualToString:@"flow fixture.html"]) {
                    finish([NSString stringWithFormat:@"The file page did not load with its title: %@ at %@", title, web.URL], NO);
                }
                stage = BlockSiblingFile;
                blockedAt = attempts;
                clickLink(28);
                return;
            }
            if (stage == BlockSiblingFile && attempts >= blockedAt + 6) {
                if (![web.URL.lastPathComponent isEqualToString:@"flow fixture.html"]) {
                    finish(@"The file page navigated to another file", NO);
                }
                finish(@"PASS WebKit preserved report links, appendix and anchor across rebinding, kept a report selection past a click on Comment, showed a hand over a saved comment, opened it with a plain click, cleared deleted marks, stepped to the next comment, showed a still of the page under a dialog with the open comment's quote highlighted and refreshed it after a delete, restored the Browser URL after redirect and Find, and kept a file page to itself", YES);
            }
            uint8_t content[4096];
            size_t size = collie_html_take_review_link(content, sizeof(content));
            if (size) {
                NSString *fragment = [[NSString alloc] initWithBytes:content length:size encoding:NSUTF8StringEncoding];
                if (stage < FirstReviewLink || ![fragment isEqualToString:expected]) {
                    finish(@"Unexpected fragment from the report", NO);
                }
                if (stage == FirstReviewLink) {
                    NSUInteger before = generation;
                    collie_html_park();
                    if (!web.hidden || visible || status != HTMLReady || before != generation) {
                        finish(@"Parking discarded the report or did not hide it", NO);
                    }
                    if (collie_html_focus_page()) finish(@"A parked report took keyboard focus", NO);
                    collie_html_layout(0, 0, 440, 250);
                    if (!collie_html_focus_page()) {
                        finish(@"The restored report could not take keyboard focus after layout", NO);
                    }
                    stage = RestoredReviewLink;
                } else if (stage == RestoredReviewLink) {
                    stage = OpenAppendix;
                    return;
                } else if (stage == RepublishedAppendix && [web.URL.path hasSuffix:@"/details/build notes.html"]) {
                    stage = BlockForeignReport;
                    blockedAt = attempts;
                    clickLink(80);
                    return;
                }
            }
            if (attempts % 6 == 0 && stage < BlockForeignReport) clickLink(stage == OpenAppendix ? 80 : 28);
            if (attempts % 6 == 0 && stage == OpenBrowserDetails) clickLink(28);
        }];
        [NSApp run];
    }
    return 0;
}
