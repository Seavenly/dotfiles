// Collie's microphone access, which the meeting recorder it starts records under: macOS
// counts a recording `rec` makes for Collie, and gives an app without access silence
// rather than an error. Collie asks before it starts `rec`, so the prompt names Collie.
#import <AVFoundation/AVFoundation.h>
#import <AppKit/AppKit.h>
#include <stdbool.h>

// 0: can't ask, since the app has no microphone usage description (a run outside the
// app bundle, where asking would end the process); 1: not asked yet; 2: denied or
// restricted; 3: allowed.
int collie_microphone_status(void) {
    if ([[NSBundle mainBundle] objectForInfoDictionaryKey:@"NSMicrophoneUsageDescription"] == nil) {
        return 0;
    }
    switch ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio]) {
    case AVAuthorizationStatusNotDetermined:
        return 1;
    case AVAuthorizationStatusAuthorized:
        return 3;
    default:
        return 2;
    }
}

// Shows macOS's prompt and waits for the answer, so call it off the main thread.
bool collie_microphone_request(void) {
    if (collie_microphone_status() == 0) {
        return false;
    }
    dispatch_semaphore_t answered = dispatch_semaphore_create(0);
    __block BOOL allowed = NO;
    [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio
                             completionHandler:^(BOOL granted) {
                               allowed = granted;
                               dispatch_semaphore_signal(answered);
                             }];
    dispatch_semaphore_wait(answered, DISPATCH_TIME_FOREVER);
    return allowed;
}

// Opens System Settings at Privacy & Security > Microphone.
void collie_microphone_settings(void) {
    NSURL *url = [NSURL
        URLWithString:@"x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"];
    [[NSWorkspace sharedWorkspace] openURL:url];
}
