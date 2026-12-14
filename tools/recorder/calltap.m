// calltap records the sound call apps play (Zoom, browsers, Slack, Teams,
// FaceTime, Webex) through a Core Audio process tap. It reads each app's audio
// before any output device, so the Mac's output, its volume and mute make no
// difference, and other apps (music, notification sounds) are left out.
// macOS 14.2 or later; rec builds it on first use.
//
//   calltap access           prints granted, denied or unknown (exit 0, 1 or 2)
//   calltap request          asks macOS for System Audio Recording (exit 0 when granted)
//   calltap record OUT.wav [--align FILE]
//                            records 16-bit stereo until SIGINT or SIGTERM
//   calltap self-test        checks the timing, matching and WAV writing
//
// With --align, sample 0 of OUT.wav is the moment written in FILE (Unix seconds,
// the mic's first sample), so the two tracks line up however the recorders
// started. Time when no call app plays is written as silence, which keeps the
// tracks lined up for the whole recording.
//
// REC_CALL_APPS replaces the call apps: comma-separated bundle IDs, each also
// matching its helpers (com.google.Chrome matches com.google.Chrome.helper).

#import <CoreAudio/AudioHardwareTapping.h>
#import <CoreAudio/CATapDescription.h>
#import <CoreAudio/CoreAudio.h>
#import <Foundation/Foundation.h>
#include <dlfcn.h>
#include <mach/mach_time.h>
#include <math.h>
#include <signal.h>
#include <stdatomic.h>
#include <time.h>

static NSString *const DEFAULT_APPS =
    @"us.zoom,com.google.Chrome,com.microsoft.edgemac,com.brave.Browser,company.thebrowser.Browser,"
    @"org.mozilla.firefox,app.zen-browser.zen,com.apple.Safari,com.apple.WebKit.GPU,"
    @"com.microsoft.teams2,com.microsoft.teams,com.tinyspeck.slackmacgap,com.apple.FaceTime,"
    @"com.apple.avconferenced,Cisco-Systems.Spark,com.webex.meetingmanager";

static const Float64 RATE = 48000;
// A block more than this far from where its time puts it is a gap (no call app
// playing), filled with silence. Smaller differences are clock drift, left alone.
static const double TOLERANCE_SECONDS = 0.1;
// How long to wait for the mic's start before using calltap's own.
static const double ALIGN_WAIT_SECONDS = 10;

// MARK: Permission. macOS has no public call for System Audio Recording, so this
// uses TCC's, as screen-recording tools do. It answers for the app that started rec.

typedef int (*PreflightFn)(CFStringRef, CFDictionaryRef);
typedef void (*RequestFn)(CFStringRef, CFDictionaryRef, void (^)(Boolean));
static CFStringRef const AUDIO_CAPTURE = CFSTR("kTCCServiceAudioCapture");

static void *tcc(const char *symbol) {
    static void *framework;
    if (!framework) framework = dlopen("/System/Library/PrivateFrameworks/TCC.framework/TCC", RTLD_NOW);
    return framework ? dlsym(framework, symbol) : NULL;
}

// 0 granted, 1 denied, 2 not asked yet or unknown.
static int access_state(void) {
    PreflightFn preflight = tcc("TCCAccessPreflight");
    if (!preflight) return 2;
    int state = preflight(AUDIO_CAPTURE, NULL);
    return state == 0 ? 0 : state == 1 ? 1 : 2;
}

static int request_access(void) {
    RequestFn request = tcc("TCCAccessRequest");
    if (!request) return access_state() == 1 ? 1 : 0;  // can't ask: record and let macOS ask
    __block Boolean granted = false;
    dispatch_semaphore_t answered = dispatch_semaphore_create(0);
    request(AUDIO_CAPTURE, NULL, ^(Boolean result) {
        granted = result;
        dispatch_semaphore_signal(answered);
    });
    dispatch_semaphore_wait(answered, dispatch_time(DISPATCH_TIME_NOW, 120 * NSEC_PER_SEC));
    return granted ? 0 : 1;
}

// MARK: Timing

static double host_ticks_per_second;
static double realtime_minus_host;  // seconds

static double host_seconds(UInt64 host) { return host / host_ticks_per_second; }

static double now_epoch(void) {
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

static void start_clock(void) {
    mach_timebase_info_data_t base;
    mach_timebase_info(&base);
    host_ticks_per_second = 1e9 * base.denom / base.numer;
    realtime_minus_host = now_epoch() - host_seconds(mach_absolute_time());
}

// Where a block of `frames` whose first sample belongs at `pos` goes in a file
// already `written` frames long: zeros to write first, and frames to drop from
// its start. The first block is placed exactly; later ones only past `tolerance`.
static void place(SInt64 written, SInt64 pos, UInt32 frames, SInt64 tolerance, SInt64 *pad, UInt32 *skip) {
    SInt64 gap = pos - written;
    if (written == 0) tolerance = 0;
    *pad = gap > tolerance ? gap : 0;
    *skip = gap < -tolerance ? (UInt32)MIN(-gap, (SInt64)frames) : 0;
}

// MARK: Call apps

static BOOL matches(NSString *bundle, NSArray<NSString *> *apps) {
    for (NSString *app in apps) {
        if (app.length && ([bundle isEqualToString:app] || [bundle hasPrefix:[app stringByAppendingString:@"."]]))
            return YES;
    }
    return NO;
}

static NSArray<NSString *> *call_apps(void) {
    const char *custom = getenv("REC_CALL_APPS");
    NSString *list = custom ? @(custom) : DEFAULT_APPS;
    NSMutableArray *apps = [NSMutableArray array];
    for (NSString *part in [list componentsSeparatedByString:@","]) {
        NSString *app = [part stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet];
        if (app.length) [apps addObject:app];
    }
    return apps;
}

static AudioObjectPropertyAddress global(AudioObjectPropertySelector selector) {
    return (AudioObjectPropertyAddress){selector, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain};
}

// The audio process objects of running call apps, in a stable order.
static NSArray<NSNumber *> *call_processes(NSArray<NSString *> *apps) {
    AudioObjectPropertyAddress list = global(kAudioHardwarePropertyProcessObjectList);
    UInt32 size = 0;
    if (AudioObjectGetPropertyDataSize(kAudioObjectSystemObject, &list, 0, NULL, &size) || !size) return @[];
    NSMutableData *ids = [NSMutableData dataWithLength:size];
    if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &list, 0, NULL, &size, ids.mutableBytes)) return @[];
    NSMutableArray *found = [NSMutableArray array];
    const AudioObjectID *process = ids.bytes;
    for (UInt32 i = 0; i < size / sizeof(AudioObjectID); i++) {
        AudioObjectPropertyAddress bundle = global(kAudioProcessPropertyBundleID);
        CFStringRef name = NULL;
        UInt32 length = sizeof(name);
        if (AudioObjectGetPropertyData(process[i], &bundle, 0, NULL, &length, &name) || !name) continue;
        if (matches((__bridge_transfer NSString *)name, apps)) [found addObject:@(process[i])];
    }
    return [found sortedArrayUsingSelector:@selector(compare:)];
}

// MARK: Audio thread to writer. The IO callback copies each buffer into a slot
// and the main thread writes slots out, so the disk never holds up the audio.

enum { SLOT_FRAMES = 1024, SLOTS = 2048 };  // about 40 s at 48 kHz
typedef struct {
    UInt64 host;  // host time of the first frame
    UInt32 frames;
    float data[SLOT_FRAMES * 2];
} Slot;

static Slot *slots;
static _Atomic UInt64 head, tail, overruns;

static OSStatus on_audio(AudioObjectID device, const AudioTimeStamp *now, const AudioBufferList *input,
                         const AudioTimeStamp *input_time, AudioBufferList *output,
                         const AudioTimeStamp *output_time, void *context) {
    if (!input || input->mNumberBuffers == 0) return noErr;
    UInt64 host = (input_time->mFlags & kAudioTimeStampHostTimeValid) ? input_time->mHostTime : now->mHostTime;
    BOOL planar = input->mNumberBuffers > 1;
    UInt32 channels = planar ? 1 : MAX(input->mBuffers[0].mNumberChannels, 1);
    UInt32 total = input->mBuffers[0].mDataByteSize / (sizeof(float) * channels);
    for (UInt32 done = 0; done < total;) {
        UInt32 frames = MIN(total - done, (UInt32)SLOT_FRAMES);
        UInt64 at = atomic_load_explicit(&head, memory_order_relaxed);
        if (at - atomic_load_explicit(&tail, memory_order_acquire) >= SLOTS) {
            atomic_fetch_add_explicit(&overruns, 1, memory_order_relaxed);
            return noErr;
        }
        Slot *slot = &slots[at % SLOTS];
        slot->host = host + (UInt64)(done / RATE * host_ticks_per_second);
        slot->frames = frames;
        for (UInt32 i = 0; i < frames; i++) {
            UInt32 frame = done + i;
            if (planar) {
                slot->data[2 * i] = ((const float *)input->mBuffers[0].mData)[frame];
                slot->data[2 * i + 1] = ((const float *)input->mBuffers[1].mData)[frame];
            } else {
                const float *x = (const float *)input->mBuffers[0].mData + frame * channels;
                slot->data[2 * i] = x[0];
                slot->data[2 * i + 1] = channels > 1 ? x[1] : x[0];
            }
        }
        atomic_store_explicit(&head, at + 1, memory_order_release);
        done += frames;
    }
    return noErr;
}

// MARK: WAV. The header is brought up to date every second, so a recorder that is
// killed leaves a file readable up to then.

typedef struct {
    FILE *file;
    UInt32 rate;
    SInt64 frames;
    int error;
} Wav;

static void put32(UInt8 *p, UInt32 v) { for (int i = 0; i < 4; i++) p[i] = (v >> (8 * i)) & 0xff; }
static void put16(UInt8 *p, UInt16 v) { p[0] = v & 0xff; p[1] = v >> 8; }

static void wav_header(Wav *wav) {
    UInt8 h[44];
    UInt32 bytes = (UInt32)MIN(wav->frames * 4, (SInt64)UINT32_MAX - 36);
    memcpy(h, "RIFF", 4); put32(h + 4, 36 + bytes); memcpy(h + 8, "WAVEfmt ", 8);
    put32(h + 16, 16); put16(h + 20, 1); put16(h + 22, 2); put32(h + 24, wav->rate);
    put32(h + 28, wav->rate * 4); put16(h + 32, 4); put16(h + 34, 16);
    memcpy(h + 36, "data", 4); put32(h + 40, bytes);
    if (fseek(wav->file, 0, SEEK_SET) || fwrite(h, sizeof(h), 1, wav->file) != 1 ||
        fseek(wav->file, 0, SEEK_END) || fflush(wav->file))
        wav->error = wav->error ?: (errno ?: EIO);
}

static BOOL wav_open(Wav *wav, const char *path, UInt32 rate) {
    *wav = (Wav){fopen(path, "wb"), rate, 0, 0};
    if (!wav->file) return NO;
    wav_header(wav);
    return wav->error == 0;
}

// Writes stereo frames, or silence when `samples` is NULL.
static void wav_write(Wav *wav, const float *samples, SInt64 frames) {
    SInt16 buffer[4096 * 2];
    while (frames > 0 && !wav->error) {
        SInt64 n = MIN(frames, (SInt64)4096);
        for (SInt64 i = 0; i < n * 2; i++) {
            float v = samples ? samples[i] : 0;
            buffer[i] = (SInt16)lrintf(fmaxf(-1, fminf(1, v)) * 32767);
        }
        if (fwrite(buffer, 4, (size_t)n, wav->file) != (size_t)n) wav->error = errno ?: EIO;
        wav->frames += n;
        frames -= n;
        if (samples) samples += n * 2;
    }
}

// MARK: Recording

static volatile sig_atomic_t stopping;
static void on_signal(int sig) { stopping = 1; }

typedef struct {
    CATapDescription *description;
    AudioObjectID tap, device;
    AudioDeviceIOProcID proc;
    NSArray<NSString *> *apps;
    NSArray<NSNumber *> *tapped;
    dispatch_queue_t queue;
    AudioObjectPropertyListenerBlock listener;
} Capture;

// Taps the call apps running now. Runs on the capture's queue.
static void follow_apps(Capture *capture) {
    NSArray<NSNumber *> *now = call_processes(capture->apps);
    if ([now isEqualToArray:capture->tapped]) return;
    capture->description.processes = now;
    AudioObjectPropertyAddress description = global(kAudioTapPropertyDescription);
    CFTypeRef value = (__bridge CFTypeRef)capture->description;
    OSStatus status = AudioObjectSetPropertyData(capture->tap, &description, 0, NULL, sizeof(value), &value);
    if (status) {
        fprintf(stderr, "couldn't follow the call apps (Core Audio error %d)\n", (int)status);
        return;
    }
    capture->tapped = now;
}

static NSString *start_capture(Capture *capture) {
    capture->apps = call_apps();
    capture->queue = dispatch_queue_create("calltap.apps", DISPATCH_QUEUE_SERIAL);
    capture->tapped = call_processes(capture->apps);
    capture->description = [[CATapDescription alloc] initStereoMixdownOfProcesses:capture->tapped];
    capture->description.name = @"rec call audio";
    capture->description.privateTap = YES;
    capture->description.muteBehavior = CATapUnmuted;
    OSStatus status = AudioHardwareCreateProcessTap(capture->description, &capture->tap);
    if (status) return [NSString stringWithFormat:@"couldn't tap the call apps (Core Audio error %d)", (int)status];

    // A device of the tap alone: it follows no output, so changing the output
    // during a meeting changes nothing here.
    NSDictionary *aggregate = @{
        @kAudioAggregateDeviceNameKey: @"rec call audio",
        @kAudioAggregateDeviceUIDKey: NSUUID.UUID.UUIDString,
        @kAudioAggregateDeviceIsPrivateKey: @YES,
        @kAudioAggregateDeviceTapAutoStartKey: @YES,
        @kAudioAggregateDeviceTapListKey: @[@{@kAudioSubTapDriftCompensationKey: @YES,
                                              @kAudioSubTapUIDKey: capture->description.UUID.UUIDString}],
    };
    status = AudioHardwareCreateAggregateDevice((__bridge CFDictionaryRef)aggregate, &capture->device);
    if (status) return [NSString stringWithFormat:@"couldn't make a device for the tap (Core Audio error %d)", (int)status];
    Float64 rate = RATE;
    AudioObjectPropertyAddress nominal = global(kAudioDevicePropertyNominalSampleRate);
    UInt32 size = sizeof(rate);
    AudioObjectSetPropertyData(capture->device, &nominal, 0, NULL, sizeof(rate), &rate);
    if (AudioObjectGetPropertyData(capture->device, &nominal, 0, NULL, &size, &rate) || rate != RATE)
        return [NSString stringWithFormat:@"the tap runs at %.0f Hz, not %.0f", rate, RATE];

    status = AudioDeviceCreateIOProcID(capture->device, on_audio, NULL, &capture->proc);
    if (!status) status = AudioDeviceStart(capture->device, capture->proc);
    if (status) return [NSString stringWithFormat:@"couldn't start the tap (Core Audio error %d)", (int)status];

    // Apps that start or quit during the meeting join or leave the tap.
    AudioObjectPropertyAddress list = global(kAudioHardwarePropertyProcessObjectList);
    capture->listener = ^(UInt32 count, const AudioObjectPropertyAddress *addresses) { follow_apps(capture); };
    AudioObjectAddPropertyListenerBlock(kAudioObjectSystemObject, &list, capture->queue, capture->listener);
    dispatch_sync(capture->queue, ^{ follow_apps(capture); });
    return nil;
}

// Safe to call more than once.
static void stop_capture(Capture *capture) {
    if (capture->listener) {
        AudioObjectPropertyAddress list = global(kAudioHardwarePropertyProcessObjectList);
        AudioObjectRemovePropertyListenerBlock(kAudioObjectSystemObject, &list, capture->queue, capture->listener);
        dispatch_sync(capture->queue, ^{});  // let a change already under way finish
        capture->listener = nil;
    }
    if (capture->proc) {
        AudioDeviceStop(capture->device, capture->proc);
        AudioDeviceDestroyIOProcID(capture->device, capture->proc);
        capture->proc = NULL;
    }
    if (capture->device) AudioHardwareDestroyAggregateDevice(capture->device);
    if (capture->tap) AudioHardwareDestroyProcessTap(capture->tap);
    capture->device = capture->tap = 0;
}

// The mic's start, when its file has come. A time far from calltap's own start
// can't be the mic's, and would fill the track with silence: it is refused.
static BOOL read_anchor(const char *path, double started, double *anchor, BOOL *refused) {
    NSString *text = [NSString stringWithContentsOfFile:@(path) encoding:NSUTF8StringEncoding error:nil];
    if (!text) return NO;
    double value = text.doubleValue;
    *refused = !(fabs(value - started) <= ALIGN_WAIT_SECONDS);
    if (!*refused) *anchor = value;
    return !*refused;
}

static int record(const char *path, const char *align) {
    if (access_state() == 1) {
        fprintf(stderr, "No permission to record system audio.\n");
        return 4;
    }
    start_clock();
    double started = now_epoch();
    slots = calloc(SLOTS, sizeof(Slot));
    Wav wav;
    if (!slots || !wav_open(&wav, path, (UInt32)RATE)) {
        fprintf(stderr, "couldn't create %s: %s\n", path, strerror(errno));
        return 1;
    }
    signal(SIGINT, on_signal);
    signal(SIGTERM, on_signal);
    Capture capture = {0};
    NSString *problem = start_capture(&capture);
    if (problem) {
        fprintf(stderr, "%s\n", problem.UTF8String);
        stop_capture(&capture);
        return 1;
    }

    double anchor = NAN, last_header = started;
    SInt64 tolerance = (SInt64)(TOLERANCE_SECONDS * RATE);
    if (!align) anchor = started;
    for (BOOL last = NO; !last;) {
        last = stopping;
        if (last) stop_capture(&capture);
        else usleep(50000);
        BOOL refused = NO;
        if (isnan(anchor) && !read_anchor(align, started, &anchor, &refused) &&
            (refused || last || now_epoch() - started > ALIGN_WAIT_SECONDS)) {
            fprintf(stderr, refused ? "The mic's start time is off by too much; the call track starts with calltap.\n"
                                    : "The mic's start time never came; the call track starts with calltap.\n");
            anchor = started;
        }
        if (isnan(anchor)) continue;
        while (!wav.error && atomic_load_explicit(&tail, memory_order_relaxed) <
                                 atomic_load_explicit(&head, memory_order_acquire)) {
            UInt64 at = atomic_load_explicit(&tail, memory_order_relaxed);
            const Slot *slot = &slots[at % SLOTS];
            double epoch = host_seconds(slot->host) + realtime_minus_host;
            SInt64 pad;
            UInt32 skip;
            place(wav.frames, llround((epoch - anchor) * RATE), slot->frames, tolerance, &pad, &skip);
            wav_write(&wav, NULL, pad);
            wav_write(&wav, slot->data + 2 * skip, slot->frames - skip);
            atomic_store_explicit(&tail, at + 1, memory_order_release);
        }
        if (last) {
            // Silence to the end, so the track is as long as the mic's.
            SInt64 pad;
            UInt32 skip;
            place(wav.frames, llround((now_epoch() - anchor) * RATE), 0, tolerance, &pad, &skip);
            wav_write(&wav, NULL, pad);
        }
        if (last || now_epoch() - last_header >= 1) {
            wav_header(&wav);
            last_header = now_epoch();
        }
        if (wav.error) {
            stop_capture(&capture);
            fprintf(stderr, "Recording stopped early: couldn't write the recording (%s)\n", strerror(wav.error));
            fclose(wav.file);
            return 3;
        }
    }
    fclose(wav.file);
    UInt64 lost = atomic_load(&overruns);
    if (lost) fprintf(stderr, "audio problem: the writer fell behind and %llu blocks were lost\n", lost);
    return 0;
}

// MARK: Self-test

static int failures;
static void expect(BOOL ok, const char *what) {
    if (!ok) {
        fprintf(stderr, "not ok - %s\n", what);
        failures++;
    }
}

static int self_test(void) {
    SInt64 pad;
    UInt32 skip;
    place(0, 480, 512, 4800, &pad, &skip);
    expect(pad == 480 && skip == 0, "a first block after the mic's start is preceded by silence");
    place(0, -100, 512, 4800, &pad, &skip);
    expect(pad == 0 && skip == 100, "a first block before the mic's start loses what came first");
    place(0, -1000, 512, 4800, &pad, &skip);
    expect(pad == 0 && skip == 512, "a block wholly before the mic's start is dropped");
    place(48000, 48000 + 300, 512, 4800, &pad, &skip);
    expect(pad == 0 && skip == 0, "clock drift within the tolerance is left alone");
    place(48000, 48000 + 96000, 512, 4800, &pad, &skip);
    expect(pad == 96000 && skip == 0, "a gap while no call app plays is filled with silence");
    place(48000, 40000, 512, 4800, &pad, &skip);
    expect(pad == 0 && skip == 512, "a block the file has already passed is dropped");

    NSArray *apps = @[@"com.google.Chrome", @"us.zoom"];
    expect(matches(@"com.google.Chrome", apps), "an app's own bundle ID matches");
    expect(matches(@"com.google.Chrome.helper", apps), "an app's helper matches");
    expect(matches(@"us.zoom.xos", apps), "a prefix matches the apps under it");
    expect(!matches(@"com.google.ChromeCast", apps), "a longer name isn't a helper");
    expect(!matches(@"com.spotify.client", apps), "other apps don't match");
    setenv("REC_CALL_APPS", " us.zoom , ,org.example.call", 1);
    expect([call_apps() isEqualToArray:(@[@"us.zoom", @"org.example.call"])], "REC_CALL_APPS replaces the list");
    unsetenv("REC_CALL_APPS");

    char path[] = "/tmp/calltap-test-XXXXXX";
    int fd = mkstemp(path);
    close(fd);
    Wav wav;
    float samples[6] = {0.5f, -0.5f, 1.5f, -1.5f, 0, 0};
    expect(wav_open(&wav, path, 48000), "a WAV file opens");
    wav_write(&wav, samples, 3);
    wav_write(&wav, NULL, 2);
    wav_header(&wav);
    fclose(wav.file);
    NSData *data = [NSData dataWithContentsOfFile:@(path)];
    unlink(path);
    const UInt8 *b = data.bytes;
    UInt32 riff = b[4] | b[5] << 8 | b[6] << 16 | (UInt32)b[7] << 24;
    UInt32 bytes = b[40] | b[41] << 8 | b[42] << 16 | (UInt32)b[43] << 24;
    const SInt16 *pcm = (const SInt16 *)(b + 44);
    expect(data.length == 44 + 5 * 4 && bytes == 20 && riff == 56, "the header counts what was written");
    expect(pcm[0] == 16384 && pcm[1] == -16384 && pcm[2] == 32767 && pcm[3] == -32767 && pcm[8] == 0,
           "samples become 16-bit, clipped, with silence after");
    if (failures) return 1;
    printf("ok - calltap places blocks in time, matches call apps and writes WAV\n");
    return 0;
}

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        NSString *command = argc > 1 ? @(argv[1]) : @"";
        if ([command isEqualToString:@"access"]) {
            int state = access_state();
            printf("%s\n", state == 0 ? "granted" : state == 1 ? "denied" : "unknown");
            return state;
        }
        if ([command isEqualToString:@"request"]) return request_access();
        if ([command isEqualToString:@"self-test"]) return self_test();
        if ([command isEqualToString:@"record"] && (argc == 3 || (argc == 5 && !strcmp(argv[3], "--align"))))
            return record(argv[2], argc == 5 ? argv[4] : NULL);
        fprintf(stderr, "usage: calltap access | request | record OUT.wav [--align FILE] | self-test\n");
        return 2;
    }
}
