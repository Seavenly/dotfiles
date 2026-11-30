#import <AppKit/AppKit.h>
#import <UserNotifications/UserNotifications.h>

typedef void (*RuneNotificationEvent)(const char *identifier, int authorization);
static RuneNotificationEvent runeNotificationEvent;

@interface RuneNotificationDelegate : NSObject <UNUserNotificationCenterDelegate>
@end

@implementation RuneNotificationDelegate
- (void)userNotificationCenter:(UNUserNotificationCenter *)center
       willPresentNotification:(UNNotification *)notification
          withCompletionHandler:(void (^)(UNNotificationPresentationOptions))completion {
    completion(0);
}

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
 didReceiveNotificationResponse:(UNNotificationResponse *)response
          withCompletionHandler:(void (^)(void))completion {
    if ([response.actionIdentifier isEqualToString:UNNotificationDefaultActionIdentifier]) {
        NSString *identifier = response.notification.request.content.userInfo[@"runeEvent"];
        if ([identifier isKindOfClass:NSString.class] && runeNotificationEvent) {
            runeNotificationEvent(identifier.UTF8String, 0);
        }
    }
    completion();
}
@end

static RuneNotificationDelegate *runeDelegate;

static void rune_report_permission(void) {
    [[UNUserNotificationCenter currentNotificationCenter]
        getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *settings) {
            int status = 1;
            if (settings.authorizationStatus == UNAuthorizationStatusDenied) {
                status = 2;
            } else if (settings.authorizationStatus == UNAuthorizationStatusAuthorized) {
                status = 3;
            }
            if (runeNotificationEvent) runeNotificationEvent(NULL, status);
        }];
}

void rune_rex_notification_install(RuneNotificationEvent handler) {
    if (NSBundle.mainBundle.bundleIdentifier.length == 0) return;
    runeNotificationEvent = handler;
    runeDelegate = [RuneNotificationDelegate new];
    UNUserNotificationCenter.currentNotificationCenter.delegate = runeDelegate;
    rune_report_permission();
    [NSNotificationCenter.defaultCenter addObserverForName:NSApplicationDidBecomeActiveNotification
        object:nil queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *notification) {
            rune_report_permission();
        }];
}

void rune_rex_notification_request(void) {
    if (!runeDelegate) return;
    [[UNUserNotificationCenter currentNotificationCenter]
        requestAuthorizationWithOptions:UNAuthorizationOptionAlert
        completionHandler:^(BOOL granted, NSError *error) {
            rune_report_permission();
        }];
}

void rune_rex_notification_post(const char *event, const char *headline) {
    if (!runeDelegate || NSApplication.sharedApplication.isActive) return;
    NSString *identifier = [NSString stringWithUTF8String:event];
    NSString *title = [NSString stringWithUTF8String:headline];
    if (!identifier || !title) return;
    UNMutableNotificationContent *content = [UNMutableNotificationContent new];
    content.title = title;
    content.body = @"Open Rune to see the request.";
    content.userInfo = @{ @"runeEvent": identifier };
    UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:identifier
                                                                         content:content trigger:nil];
    [[UNUserNotificationCenter currentNotificationCenter] addNotificationRequest:request
                                                             withCompletionHandler:nil];
}

void rune_rex_notification_remove(const char *event) {
    if (!runeDelegate) return;
    NSString *identifier = [NSString stringWithUTF8String:event];
    if (!identifier) return;
    UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
    [center removePendingNotificationRequestsWithIdentifiers:@[identifier]];
    [center removeDeliveredNotificationsWithIdentifiers:@[identifier]];
}
