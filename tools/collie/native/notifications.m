#import <AppKit/AppKit.h>
#import <UserNotifications/UserNotifications.h>

typedef void (*CollieNotificationEvent)(const char *identifier, int authorization);
static CollieNotificationEvent collieNotificationEvent;

@interface CollieNotificationDelegate : NSObject <UNUserNotificationCenterDelegate>
@end

@implementation CollieNotificationDelegate
- (void)userNotificationCenter:(UNUserNotificationCenter *)center
       willPresentNotification:(UNNotification *)notification
          withCompletionHandler:(void (^)(UNNotificationPresentationOptions))completion {
    completion(0);
}

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
 didReceiveNotificationResponse:(UNNotificationResponse *)response
          withCompletionHandler:(void (^)(void))completion {
    if ([response.actionIdentifier isEqualToString:UNNotificationDefaultActionIdentifier]) {
        NSString *identifier = response.notification.request.content.userInfo[@"collieEvent"];
        if ([identifier isKindOfClass:NSString.class] && collieNotificationEvent) {
            collieNotificationEvent(identifier.UTF8String, 0);
        }
    }
    completion();
}
@end

static CollieNotificationDelegate *collieDelegate;

static void collie_report_permission(void) {
    [[UNUserNotificationCenter currentNotificationCenter]
        getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *settings) {
            int status = 1;
            if (settings.authorizationStatus == UNAuthorizationStatusDenied) {
                status = 2;
            } else if (settings.authorizationStatus == UNAuthorizationStatusAuthorized) {
                status = 3;
            }
            if (collieNotificationEvent) collieNotificationEvent(NULL, status);
        }];
}

void collie_notification_install(CollieNotificationEvent handler) {
    if (NSBundle.mainBundle.bundleIdentifier.length == 0) return;
    collieNotificationEvent = handler;
    collieDelegate = [CollieNotificationDelegate new];
    UNUserNotificationCenter.currentNotificationCenter.delegate = collieDelegate;
    collie_report_permission();
    [NSNotificationCenter.defaultCenter addObserverForName:NSApplicationDidBecomeActiveNotification
        object:nil queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *notification) {
            collie_report_permission();
        }];
}

void collie_notification_request(void) {
    if (!collieDelegate) return;
    [[UNUserNotificationCenter currentNotificationCenter]
        requestAuthorizationWithOptions:UNAuthorizationOptionAlert
        completionHandler:^(BOOL granted, NSError *error) {
            collie_report_permission();
        }];
}

void collie_notification_post(const char *event, const char *headline) {
    if (!collieDelegate || NSApplication.sharedApplication.isActive) return;
    NSString *identifier = [NSString stringWithUTF8String:event];
    NSString *title = [NSString stringWithUTF8String:headline];
    if (!identifier || !title) return;
    UNMutableNotificationContent *content = [UNMutableNotificationContent new];
    content.title = title;
    content.body = @"Open Collie to see the request.";
    content.userInfo = @{ @"collieEvent": identifier };
    UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:identifier
                                                                         content:content trigger:nil];
    [[UNUserNotificationCenter currentNotificationCenter] addNotificationRequest:request
                                                             withCompletionHandler:nil];
}

void collie_notification_remove(const char *event) {
    if (!collieDelegate) return;
    NSString *identifier = [NSString stringWithUTF8String:event];
    if (!identifier) return;
    UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
    [center removePendingNotificationRequestsWithIdentifiers:@[identifier]];
    [center removeDeliveredNotificationsWithIdentifiers:@[identifier]];
}
