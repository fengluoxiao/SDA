const fs = require('node:fs');
const path = require('node:path');
// Investigation only. Real UIKit traces did not reproduce accessory writes
// during a tab touch, so production prebuild does not install this observer.
const POLICY = 'SDA_TAB_INTERACTION_ACCESSORY_GATE_V1';
const relative = 'ios/tabs/host/RNSTabsHostComponentView.mm';
function once(text, from, to) {
  if (text.split(from).length !== 2) throw Error('Unsupported tab interaction host source');
  return text.replace(from, to);
}
const observer = `// ${POLICY}: observe touches without competing with UIKit's glass recognizers.
@interface SDATabBarTouchObserver : UIGestureRecognizer <UIGestureRecognizerDelegate>
@property(nonatomic, copy) void (^onInteractionEnd)(void);
@property(nonatomic, readonly) BOOL active;
@end
@implementation SDATabBarTouchObserver {
  NSMutableSet<UITouch *> *_trackedTouches;
}
- (instancetype)init {
  if (self = [super initWithTarget:nil action:nil]) {
    _trackedTouches = [NSMutableSet new];
    self.delegate = self;
    self.cancelsTouchesInView = NO;
    self.delaysTouchesBegan = NO;
    self.delaysTouchesEnded = NO;
  }
  return self;
}
- (BOOL)active { return _trackedTouches.count != 0; }
- (void)finishTouches:(NSSet<UITouch *> *)touches {
  const BOOL wasActive = self.active;
  [_trackedTouches minusSet:touches];
  if (wasActive && !self.active && self.onInteractionEnd) self.onInteractionEnd();
}
- (void)touchesBegan:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
  [super touchesBegan:touches withEvent:event];
  [_trackedTouches unionSet:touches];
}
- (void)touchesEnded:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
  [super touchesEnded:touches withEvent:event];
  [self finishTouches:touches];
  if (!self.active) self.state = UIGestureRecognizerStateFailed;
}
- (void)touchesCancelled:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
  [super touchesCancelled:touches withEvent:event];
  [self finishTouches:touches];
  if (!self.active) self.state = UIGestureRecognizerStateFailed;
}
- (void)reset {
  [super reset];
  [self finishTouches:[_trackedTouches copy]];
}
- (BOOL)canPreventGestureRecognizer:(UIGestureRecognizer *)other { return NO; }
- (BOOL)canBePreventedByGestureRecognizer:(UIGestureRecognizer *)other { return NO; }
- (BOOL)gestureRecognizer:(UIGestureRecognizer *)recognizer
    shouldRecognizeSimultaneouslyWithGestureRecognizer:(UIGestureRecognizer *)other { return YES; }
@end

`;
const gate = `  if (_controller == nil) return;
  if (_sdaTabBarTouchObserver == nil && _bottomAccessoryWrapperView != nil) {
    _sdaTabBarTouchObserver = [SDATabBarTouchObserver new];
    __weak RNSTabsHostComponentView *weakSelf = self;
    _sdaTabBarTouchObserver.onInteractionEnd = ^{
      // UIKit must finish dispatching the final touch before bar geometry changes.
      dispatch_async(dispatch_get_main_queue(), ^{
        RNSTabsHostComponentView *strongSelf = weakSelf;
        if (strongSelf != nil && strongSelf->_sdaAccessoryVisibilityDeferred) {
          [strongSelf applyBottomAccessoryVisibility];
        }
      });
    };
    [_controller.tabBar addGestureRecognizer:_sdaTabBarTouchObserver];
  }
  if (_sdaTabBarTouchObserver.active) {
    _sdaAccessoryVisibilityDeferred = YES;
    return;
  }
  _sdaAccessoryVisibilityDeferred = NO;
`;
function patchSource(source) {
  if (source.includes(POLICY)) return source;
  let text = source.replace(/\r\n/g, '\n');
  if (!text.includes('_sdaReusableBottomAccessory')) throw Error('Apply the accessory identity patch before the interaction patch');
  text = once(text, '#import "RNSTabsHostComponentView.h"', '#import "RNSTabsHostComponentView.h"\n#import <UIKit/UIGestureRecognizerSubclass.h>');
  text = once(text, '@implementation RNSTabsHostComponentView {', observer + '@implementation RNSTabsHostComponentView {');
  text = once(text, '  UIView *_Nullable _bottomAccessoryWrapperView;', `  UIView *_Nullable _bottomAccessoryWrapperView;
  SDATabBarTouchObserver *_sdaTabBarTouchObserver;
  BOOL _sdaAccessoryVisibilityDeferred;`);
  text = once(text, '- (void)applyBottomAccessoryVisibility API_AVAILABLE(ios(26.0))\n{\n', '- (void)applyBottomAccessoryVisibility API_AVAILABLE(ios(26.0))\n{\n' + gate);
  text = once(text, '      [strongSelf->_controller tearDown];', `#if RNS_TABS_BOTTOM_ACCESSORY_AVAILABLE
      strongSelf->_sdaAccessoryVisibilityDeferred = NO;
      strongSelf->_sdaTabBarTouchObserver.onInteractionEnd = nil;
      [strongSelf->_sdaTabBarTouchObserver.view removeGestureRecognizer:strongSelf->_sdaTabBarTouchObserver];
      strongSelf->_sdaTabBarTouchObserver = nil;
#endif
      [strongSelf->_controller tearDown];`);
  return text;
}
function patchIOSTabInteraction(projectRoot) {
  const root = path.dirname(require.resolve('react-native-screens/package.json', { paths: [projectRoot] }));
  const file = path.join(root, relative);
  const before = fs.readFileSync(file, 'utf8');
  const after = patchSource(before);
  if (after !== before) fs.writeFileSync(file, after);
}
function unpatchSource(source) {
  if (!source.includes(POLICY)) return source;
  let text = source.replace(/\r\n/g, '\n');
  text = once(text, '#import <UIKit/UIGestureRecognizerSubclass.h>\n', '');
  text = once(text, observer, '');
  text = once(text, '\n  SDATabBarTouchObserver *_sdaTabBarTouchObserver;\n  BOOL _sdaAccessoryVisibilityDeferred;', '');
  text = once(text, gate, '');
  text = once(text, `#if RNS_TABS_BOTTOM_ACCESSORY_AVAILABLE
      strongSelf->_sdaAccessoryVisibilityDeferred = NO;
      strongSelf->_sdaTabBarTouchObserver.onInteractionEnd = nil;
      [strongSelf->_sdaTabBarTouchObserver.view removeGestureRecognizer:strongSelf->_sdaTabBarTouchObserver];
      strongSelf->_sdaTabBarTouchObserver = nil;
#endif
`, '');
  return text;
}
module.exports = { patchIOSTabInteraction, patchSource, unpatchSource, observer, gate, relative, POLICY };
