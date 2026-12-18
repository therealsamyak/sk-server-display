#import <QuartzCore/CADisplayLink.h>
#import <UIKit/UIKit.h>
#import "StatusDisplay.h"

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
        if (!status_display_launch()) {
            NSLog(@"Could not locate the Server Status Display documents directory");
            return;
        }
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
