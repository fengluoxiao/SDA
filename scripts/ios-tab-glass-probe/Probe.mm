#import <UIKit/UIKit.h>

@interface SDAProbeAccessoryContent : UIView @end
@implementation SDAProbeAccessoryContent
- (CGSize)sizeThatFits:(CGSize)size { return size; }
@end

// Production preparation/visibility methods are inserted by the runner.
@interface RNSTabsHostComponentView : NSObject <UITabBarControllerDelegate> {
  UITabBarController *_controller;
  UIView *_bottomAccessoryWrapperView;
  UITabAccessory *_sdaReusableBottomAccessory;
  BOOL _bottomAccessoryHidden;
  BOOL _tabBarHidden;
  BOOL _nativePrepared;
  BOOL _nativeOnly;
  NSInteger _bridgeAcknowledgements;
  NSInteger _generation;
  NSInteger _settledIndex;
  NSInteger _lateWrites;
  NSInteger _earlyWrites;
  NSString *_phase;
  UILabel *_status;
  NSMutableArray *_events;
  NSMutableArray *_ticks;
  CADisplayLink *_displayLink;
  CFTimeInterval _lastTick;
  CFTimeInterval _selectionStart;
}
- (instancetype)initWithController:(UITabBarController *)controller;
- (void)applyBottomAccessoryVisibility;
- (void)sdaPrepareBottomAccessoryForUserSelection:(NSString *)key API_AVAILABLE(ios(26.0));
@end
@implementation RNSTabsHostComponentView
- (instancetype)initWithController:(UITabBarController *)controller {
  if (self = [super init]) {
    _controller = controller;_controller.delegate = self;
    _nativeOnly = [NSProcessInfo.processInfo.arguments containsObject:@"--native-only"];
    _nativePrepared = _nativeOnly || [NSProcessInfo.processInfo.arguments containsObject:@"--native-prepared"];
    _events = [NSMutableArray new];_ticks = [NSMutableArray new];
    _bottomAccessoryHidden = YES;_settledIndex = 0;_phase = @"launch";
    _bottomAccessoryWrapperView = [SDAProbeAccessoryContent new];
    UILabel *song = [UILabel new];song.text = @"Ref:rain · Aimer";
    song.frame = CGRectMake(16,4,260,44);[_bottomAccessoryWrapperView addSubview:song];
    _status = [UILabel new];_status.numberOfLines = 0;_status.font = [UIFont systemFontOfSize:13];
    _status.accessibilityIdentifier = @"probe-status";_status.frame = CGRectMake(20,150,360,200);
    [_controller.view.window addSubview:_status];
    _displayLink = [CADisplayLink displayLinkWithTarget:self selector:@selector(tick:)];
    [_displayLink addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];
    [self applyBottomAccessoryVisibility];[self report:@"launch"];
  }
  return self;
}
- (void)tick:(CADisplayLink *)link {
  if (_lastTick != 0 && _selectionStart != 0 && CACurrentMediaTime()-_selectionStart < 0.9) {
    [_ticks addObject:@{@"generation":@(_generation),@"elapsedMs":@((CACurrentMediaTime()-_selectionStart)*1000),@"mainTickMs":@((link.timestamp-_lastTick)*1000)}];
  }
  _lastTick = link.timestamp;
}
- (void)report:(NSString *)event {
  [_events addObject:@{@"generation":@(_generation),@"event":event,@"phase":_phase,@"time":@(CACurrentMediaTime()),@"selected":@(_controller.selectedIndex),@"accessory":@(_controller.bottomAccessory!=nil)}];
  _status.text = [NSString stringWithFormat:@"selected=%lu;accessory=%d;settled=%ld;lateWrites=%ld;earlyWrites=%ld;bridgeAcks=%ld",(unsigned long)_controller.selectedIndex,_controller.bottomAccessory!=nil,(long)_settledIndex,(long)_lateWrites,(long)_earlyWrites,(long)_bridgeAcknowledgements];
  [_controller.view.window bringSubviewToFront:_status];
  NSDictionary *report = @{@"nativePrepared":@(_nativePrepared),@"nativeOnly":@(_nativeOnly),@"bridgeAcknowledgements":@(_bridgeAcknowledgements),@"lateWrites":@(_lateWrites),@"earlyWrites":@(_earlyWrites),@"events":_events,@"mainRunLoopTicks":_ticks};
  NSData *data = [NSJSONSerialization dataWithJSONObject:report options:NSJSONWritingPrettyPrinted error:nil];
  NSURL *directory = [[NSFileManager defaultManager] URLsForDirectory:NSDocumentDirectory inDomains:NSUserDomainMask].firstObject;
  NSString *filename = _nativeOnly ? @"probe-playback-exit-native-only.json" : _nativePrepared ? @"probe-playback-exit-native.json" : @"probe-playback-exit-late.json";
  [data writeToURL:[directory URLByAppendingPathComponent:filename] atomically:YES];
}
/* PREPARATION_METHOD */
/* VISIBILITY_METHOD */
- (BOOL)tabBarController:(UITabBarController *)controller shouldSelectTab:(UITab *)tab API_AVAILABLE(ios(18.0)) {
  ++_generation;_settledIndex = -1;_selectionStart = CACurrentMediaTime();_phase = @"before-native-selection";
  [self report:@"native-will-select"];
  if (_nativePrepared) {
    NSString *key = [NSString stringWithFormat:@"%lu",(unsigned long)[controller.tabs indexOfObject:tab]];
    [self sdaPrepareBottomAccessoryForUserSelection:key];
  }
  return YES;
}
- (void)tabBarController:(UITabBarController *)controller didSelectTab:(UITab *)tab previousTab:(UITab *)previousTab API_AVAILABLE(ios(18.0)) {
  _phase = @"after-native-selection";[self report:@"native-did-select"];
  NSInteger target = controller.selectedIndex;NSInteger generation = _generation;
  // Model the React onTabSelected -> page render -> bottomAccessoryHidden prop
  // round trip. Both modes receive the same acknowledgement; the prepared mode
  // must already have applied the accessory inside UIKit's selection transaction.
  // Independent experiment: native-only does not schedule, execute or await
  // the simulated JS acknowledgement. Selection/accessory work is unchanged.
  if (!_nativeOnly) dispatch_after(dispatch_time(DISPATCH_TIME_NOW,(int64_t)(0.12*NSEC_PER_SEC)),dispatch_get_main_queue(),^{
    if (generation!=self->_generation) return;
    ++self->_bridgeAcknowledgements;
    self->_phase = @"bridge-acknowledgement";self->_bottomAccessoryHidden = target==0;
    [self applyBottomAccessoryVisibility];[self report:@"bridge-acknowledged"];
  });
  dispatch_after(dispatch_time(DISPATCH_TIME_NOW,(int64_t)(0.9*NSEC_PER_SEC)),dispatch_get_main_queue(),^{
    if (generation!=self->_generation) return;
    self->_settledIndex = target;self->_phase = @"settled";[self report:@"settled"];
  });
}
@end

@interface ProbeScene : UIResponder <UIWindowSceneDelegate>
@property(nonatomic,strong) UIWindow *window;
@property(nonatomic,strong) RNSTabsHostComponentView *host;
@end
@implementation ProbeScene
- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session options:(UISceneConnectionOptions *)options {
  UITabBarController *tabs = [UITabBarController new];tabs.mode = UITabBarControllerModeTabBar;
  tabs.tabBarMinimizeBehavior = UITabBarMinimizeBehaviorNever;tabs.overrideUserInterfaceStyle = UIUserInterfaceStyleLight;
  tabs.tabBar.tintColor = [UIColor colorWithRed:.48 green:.61 blue:.78 alpha:1];
  NSArray *names = @[@"播放",@"资料库",@"空间"], *symbols = @[@"play.circle.fill",@"music.note.list",@"cube.transparent"];
  NSMutableArray *items = [NSMutableArray new];
  for (NSInteger i=0;i<3;++i) {
    UITab *tab = [[UITab alloc] initWithTitle:names[i] image:[UIImage systemImageNamed:symbols[i]] identifier:[NSString stringWithFormat:@"%ld",(long)i] viewControllerProvider:^UIViewController *(UITab *tab) {
      UIViewController *page = [UIViewController new];page.view.backgroundColor = UIColor.systemGroupedBackgroundColor;return page;
    }];
    UITabBarAppearance *appearance = [UITabBarAppearance new];appearance.backgroundColor = UIColor.clearColor;appearance.shadowColor = UIColor.clearColor;
    tab.viewController.tabBarItem.standardAppearance = appearance;tab.viewController.tabBarItem.scrollEdgeAppearance = appearance;
    [items addObject:tab];
  }
  tabs.tabs = items;self.window = [[UIWindow alloc] initWithWindowScene:(UIWindowScene *)scene];
  self.window.rootViewController = tabs;[self.window makeKeyAndVisible];self.host = [[RNSTabsHostComponentView alloc] initWithController:tabs];
}
@end
@interface ProbeApp : UIResponder <UIApplicationDelegate> @end
@implementation ProbeApp @end
int main(int argc,char **argv) { @autoreleasepool {return UIApplicationMain(argc,argv,nil,NSStringFromClass(ProbeApp.class));}}
