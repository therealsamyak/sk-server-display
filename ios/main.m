#import <QuartzCore/CADisplayLink.h>
#import <UIKit/UIKit.h>
#import <mach/mach.h>
#import <math.h>
#import <unistd.h>
#import "StatusDisplay.h"

static NSURL *documentsDirectory(void) {
    return [NSFileManager.defaultManager URLsForDirectory:NSDocumentDirectory
                                                inDomains:NSUserDomainMask].firstObject;
}

void status_display_read_metrics(StatusReading *reading) {
    UIDevice *device = UIDevice.currentDevice;
    NSProcessInfo *process = NSProcessInfo.processInfo;
    reading->battery = device.batteryLevel < 0 ? -1 : (int32_t)lroundf(device.batteryLevel * 100);
    reading->charging = device.batteryState == UIDeviceBatteryStateCharging
        || device.batteryState == UIDeviceBatteryStateFull;
    reading->uptime = (uint64_t)process.systemUptime;
    reading->offset = (int32_t)NSTimeZone.localTimeZone.secondsFromGMT;

    mach_port_t host = mach_host_self();
    vm_statistics64_data_t vm;
    mach_msg_type_number_t count = HOST_VM_INFO64_COUNT;
    kern_return_t result = host_statistics64(host, HOST_VM_INFO64, (host_info64_t)&vm, &count);
    mach_port_deallocate(mach_task_self(), host);
    if (result == KERN_SUCCESS) {
        reading->memory_available = ((int64_t)vm.free_count + vm.inactive_count) * getpagesize();
        reading->memory_total = (int64_t)process.physicalMemory;
    }

    NSURL *documents = documentsDirectory();
    NSDictionary *capacity = [documents resourceValuesForKeys:@[
        NSURLVolumeAvailableCapacityKey, NSURLVolumeTotalCapacityKey
    ] error:NULL];
    NSNumber *available = capacity[NSURLVolumeAvailableCapacityKey];
    NSNumber *total = capacity[NSURLVolumeTotalCapacityKey];
    if (available && total) {
        reading->disk_available = available.longLongValue;
        reading->disk_total = total.longLongValue;
    }
}

@interface StatusDisplayScene : UIResponder <UIWindowSceneDelegate>
@property(nonatomic, strong) UIWindow *window;
@property(nonatomic, strong) CADisplayLink *displayLink;
@property(nonatomic, assign) void *gpuiWindow;
@property(nonatomic, assign) BOOL active;
@end

static void wakeFrame(void *context) {
    StatusDisplayScene *delegate = (__bridge StatusDisplayScene *)context;
    if (delegate.active) {
        delegate.displayLink.paused = NO;
    }
}

@implementation StatusDisplayScene

- (void)scene:(UIScene *)scene
    willConnectToSession:(UISceneSession *)session
    options:(UISceneConnectionOptions *)options {
    if (![scene isKindOfClass:UIWindowScene.class]) {
        return;
    }

    self.gpuiWindow = gpui_ios_get_window();
    if (!self.gpuiWindow) {
        NSURL *documents = documentsDirectory();
        if (!documents.fileSystemRepresentation) {
            NSLog(@"Could not locate the Server Status Display documents directory");
            return;
        }
        NSError *error = nil;
        NSURL *portraits = [documents URLByAppendingPathComponent:@"portraits" isDirectory:YES];
        if (![NSFileManager.defaultManager createDirectoryAtURL:portraits
                                    withIntermediateDirectories:YES attributes:nil error:&error]) {
            NSLog(@"Could not create the portraits directory: %@", error.localizedDescription);
        }

        UIDevice.currentDevice.batteryMonitoringEnabled = YES;
        status_display_launch(documents.fileSystemRepresentation);
        self.gpuiWindow = gpui_ios_get_window();
    }

    UIViewController *controller = (__bridge UIViewController *)gpui_ios_view_controller(self.gpuiWindow);
    if (!controller) {
        NSLog(@"Could not open the Server Status Display GPUI window");
        return;
    }

    self.window = [[UIWindow alloc] initWithWindowScene:(UIWindowScene *)scene];
    self.window.rootViewController = controller;
    [self.window makeKeyAndVisible];
    self.displayLink = [CADisplayLink displayLinkWithTarget:self selector:@selector(renderFrame)];
    self.displayLink.paused = YES;
    [self.displayLink addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];
    gpui_ios_set_frame_waker(self.gpuiWindow, wakeFrame, (__bridge void *)self);
}

- (void)renderFrame {
    self.displayLink.paused = !gpui_ios_request_frame(self.gpuiWindow);
}

- (void)sceneWillEnterForeground:(UIScene *)scene {
    gpui_ios_will_enter_foreground(NULL);
}

- (void)sceneDidBecomeActive:(UIScene *)scene {
    self.active = YES;
    gpui_ios_did_become_active(NULL);
    self.displayLink.paused = NO;
}

- (void)sceneWillResignActive:(UIScene *)scene {
    self.active = NO;
    self.displayLink.paused = YES;
    gpui_ios_will_resign_active(NULL);
}

- (void)sceneDidEnterBackground:(UIScene *)scene {
    gpui_ios_did_enter_background(NULL);
}

- (void)sceneDidDisconnect:(UIScene *)scene {
    gpui_ios_set_frame_waker(self.gpuiWindow, NULL, NULL);
    [self.displayLink invalidate];
    self.displayLink = nil;
    self.window.rootViewController = nil;
    self.window = nil;
}

@end

@interface StatusDisplayDelegate : UIResponder <UIApplicationDelegate>
@end

@implementation StatusDisplayDelegate

- (void)applicationWillTerminate:(UIApplication *)application {
    gpui_ios_will_terminate(NULL);
}

@end

int main(int argc, char *argv[]) {
    @autoreleasepool {
        return UIApplicationMain(argc, argv, nil, NSStringFromClass(StatusDisplayDelegate.class));
    }
}
