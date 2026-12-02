#import <UIKit/UIKit.h>
#import <UIKit/UIGestureRecognizerSubclass.h>

// The runner inserts the production observer, gate, visibility method and native
// stale-state predicate into this UIKit-only control app. No React renderer runs.
/* OBSERVER */
@interface RNSTabsNavigationStateUpdateRequest : NSObject
@property(nonatomic) NSInteger baseProvenance;
@end
@implementation RNSTabsNavigationStateUpdateRequest @end
@interface SDANavigationState : NSObject
@property(nonatomic) NSInteger provenance;
@end
@implementation SDANavigationState @end

// Match RNSTabsBottomAccessoryWrapperView's full available width policy.
@interface SDAProbeAccessoryContent : UIView @end
@implementation SDAProbeAccessoryContent
- (CGSize)sizeThatFits:(CGSize)size { return size; }
@end

@interface RNSTabsHostComponentView : NSObject <UITabBarControllerDelegate> {
  UITabBarController *_controller;
  UIView *_bottomAccessoryWrapperView;
  UITabAccessory *_sdaReusableBottomAccessory;
  SDATabBarTouchObserver *_sdaTabBarTouchObserver;
  BOOL _sdaAccessoryVisibilityDeferred;
  BOOL _bottomAccessoryHidden;
  BOOL _gateEnabled;
  BOOL _rejectEnabled;
  BOOL _pureUIKit;
  BOOL _applyingJS;
  void (^_heldJSRequest)(void);
  NSInteger _writesDuringTouch;
  NSInteger _selectionRollbacks;
  NSInteger _rejected;
  NSInteger _gestures;
  SDANavigationState *_navigationState;
  SDANavigationState *_lastUINavigationState;
  UILabel *_status;
  NSMutableArray *_events;
  CADisplayLink *_displayLink;
  CFTimeInterval _lastTick;
  double _maxTick;
}
- (instancetype)initWithController:(UITabBarController *)controller;
- (void)applyBottomAccessoryVisibility;
@end
@implementation RNSTabsHostComponentView
- (instancetype)initWithController:(UITabBarController *)controller {
  if (self = [super init]) {
    _controller = controller;
    _controller.delegate = self;
    _gateEnabled = [NSProcessInfo.processInfo.arguments containsObject:@"--gate"];
    _rejectEnabled = [NSProcessInfo.processInfo.arguments containsObject:@"--reject"];
    _pureUIKit = [NSProcessInfo.processInfo.arguments containsObject:@"--pure"];
    _events = [NSMutableArray new];
    _navigationState = [SDANavigationState new];
    _lastUINavigationState = [SDANavigationState new];
    _bottomAccessoryHidden = YES;
    _bottomAccessoryWrapperView = [SDAProbeAccessoryContent new];
    UILabel *song = [UILabel new];song.text = @"Ref:rain · Aimer";
    song.frame = CGRectMake(16, 4, 260, 44);
    [_bottomAccessoryWrapperView addSubview:song];
    _status = [UILabel new];_status.numberOfLines = 0;_status.font = [UIFont systemFontOfSize:13];
    _status.accessibilityIdentifier = @"probe-status";
    _status.frame = CGRectMake(20, 150, 350, 200);
    [_controller.view.window addSubview:_status];
    _displayLink = [CADisplayLink displayLinkWithTarget:self selector:@selector(tick:)];
    [_displayLink addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];
    [self applyBottomAccessoryVisibility];[self report:@"launch"];
  }
  return self;
}
- (void)tick:(CADisplayLink *)link {
  if (_lastTick != 0) _maxTick = MAX(_maxTick, (link.timestamp - _lastTick) * 1000);
  _lastTick = link.timestamp;
}
- (void)report:(NSString *)event {
  [_events addObject:@{@"event":event,@"time":@(CACurrentMediaTime()),@"selected":@(_controller.selectedIndex),@"active":@(_sdaTabBarTouchObserver.active),@"width":@(_controller.tabBar.bounds.size.width),@"accessory":@(_controller.bottomAccessory != nil)}];
  _status.text = [NSString stringWithFormat:@"selected=%lu;rollbacks=%ld;rejected=%ld;touchWrites=%ld;gestures=%ld", (unsigned long)_controller.selectedIndex, (long)_selectionRollbacks, (long)_rejected, (long)_writesDuringTouch,(long)_gestures];
  [_controller.view.window bringSubviewToFront:_status];
  NSDictionary *report = @{@"gate":@(_gateEnabled),@"reject":@(_rejectEnabled),@"rollbacks":@(_selectionRollbacks),@"rejected":@(_rejected),@"writesDuringTouch":@(_writesDuringTouch),@"maxMainTickMs":@(_maxTick),@"events":_events};
  NSData *data = [NSJSONSerialization dataWithJSONObject:report options:NSJSONWritingPrettyPrinted error:nil];
  NSURL *directory = [[NSFileManager defaultManager] URLsForDirectory:NSDocumentDirectory inDomains:NSUserDomainMask].firstObject;
  NSString *name = _pureUIKit ? @"probe-pure.json" : _rejectEnabled ? @"probe-protected.json" : @"probe-baseline.json";
  [data writeToURL:[directory URLByAppendingPathComponent:name] atomically:YES];
}
/* STALE_PREDICATE */
/* VISIBILITY_METHOD */
- (void)tabBarController:(UITabBarController *)controller didSelectTab:(UITab *)tab previousTab:(UITab *)previousTab API_AVAILABLE(ios(18.0)) {
  if (_applyingJS) return;
  ++_gestures;
  ++_navigationState.provenance;
  _lastUINavigationState.provenance = _navigationState.provenance;
  NSInteger selected = controller.selectedIndex;
  NSInteger base = _navigationState.provenance;
  [self report:@"native-user"];
  _bottomAccessoryHidden = selected == 0;
  [self applyBottomAccessoryVisibility];
  [self report:@"accessory-update"];
  if (_pureUIKit) return;
  // Hold an earlier JS response until the next native input. This establishes
  // the race deterministically without depending on XCTest's idle-wait duration.
  void (^applyJS)(void) = ^{
    RNSTabsNavigationStateUpdateRequest *request = [RNSTabsNavigationStateUpdateRequest new];
    request.baseProvenance = base;
    if (self->_rejectEnabled && [self isNavigationStateUpdateStale:request]) {
      ++self->_rejected;[self report:@"rejected-stale-js"];return;
    }
    if (selected != self->_controller.selectedIndex) {
      ++self->_selectionRollbacks;
      self->_applyingJS = YES;
      self->_controller.selectedTab = self->_controller.tabs[selected];
      self->_applyingJS = NO;
      ++self->_navigationState.provenance;
      [self report:@"accepted-stale-js"];
    }
  };
  if (selected == 1) {
    _heldJSRequest = applyJS;
  } else if (_heldJSRequest != nil) {
    void (^olderRequest)(void) = _heldJSRequest;
    _heldJSRequest = nil;
    dispatch_async(dispatch_get_main_queue(), olderRequest);
  }
}
@end

@interface ProbeScene : UIResponder <UIWindowSceneDelegate>
@property(nonatomic,strong) UIWindow *window;
@property(nonatomic,strong) RNSTabsHostComponentView *host;
@end
@implementation ProbeScene
- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session options:(UISceneConnectionOptions *)options {
  UITabBarController *tabs = [UITabBarController new];tabs.mode = UITabBarControllerModeTabBar;
  tabs.tabBarMinimizeBehavior = UITabBarMinimizeBehaviorNever;
  tabs.overrideUserInterfaceStyle = UIUserInterfaceStyleLight;
  tabs.tabBar.tintColor = [UIColor colorWithRed:.48 green:.61 blue:.78 alpha:1];
  NSArray *names = @[@"播放",@"资料库",@"空间"];
  NSArray *symbols = @[@"play.circle.fill",@"music.note.list",@"cube.transparent"];
  NSMutableArray *items = [NSMutableArray new];
  for (NSInteger i=0;i<3;++i) {
    UITab *tab = [[UITab alloc] initWithTitle:names[i] image:[UIImage systemImageNamed:symbols[i]] identifier:[NSString stringWithFormat:@"%ld",(long)i] viewControllerProvider:^UIViewController *(UITab *tab) {
      UIViewController *page = [UIViewController new];page.view.backgroundColor = UIColor.systemGroupedBackgroundColor;
      return page;
    }];
    [items addObject:tab];
    UITabBarAppearance *appearance = [UITabBarAppearance new];
    appearance.backgroundColor = UIColor.clearColor;
    appearance.shadowColor = UIColor.clearColor;
    tab.viewController.tabBarItem.standardAppearance = appearance;
    tab.viewController.tabBarItem.scrollEdgeAppearance = appearance;
  }
  tabs.tabs = items;
  self.window = [[UIWindow alloc] initWithWindowScene:(UIWindowScene *)scene];
  self.window.rootViewController = tabs;[self.window makeKeyAndVisible];
  self.host = [[RNSTabsHostComponentView alloc] initWithController:tabs];
}
@end
@interface ProbeApp : UIResponder <UIApplicationDelegate> @end
@implementation ProbeApp @end
int main(int argc,char **argv) { @autoreleasepool {return UIApplicationMain(argc,argv,nil,NSStringFromClass(ProbeApp.class));}}
