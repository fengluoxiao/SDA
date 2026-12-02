const fs = require('node:fs');
const path = require('node:path');
const POLICY = 'SDA_NATIVE_TAB_ACCESSORY_SELECTION_V1';
const files = {
  host: 'ios/tabs/host/RNSTabsHostComponentView.mm',
  header: 'ios/tabs/host/RNSTabsHostComponentView.h',
  controller: 'ios/tabs/host/RNSTabBarController.mm',
};
function once(text, from, to) {
  if (text.split(from).length !== 2) throw Error('Unsupported native tab selection source');
  return text.replace(from, to);
}
const prepare = `// ${POLICY}: playback tab 0 owns the full player, other tabs show its accessory.
- (void)sdaPrepareBottomAccessoryForUserSelection:(NSString *)screenKey API_AVAILABLE(ios(26.0))
{
  if (_controller == nil || _bottomAccessoryWrapperView == nil || _tabBarHidden) return;
  const BOOL hidden = [screenKey isEqualToString:@"0"];
  if (_bottomAccessoryHidden == hidden && ((_controller.bottomAccessory != nil) == !hidden)) return;
  _bottomAccessoryHidden = hidden;
  [self applyBottomAccessoryVisibility];
  // Resolve the bar's model geometry before UIKit starts moving its glass lens.
  // A later React acknowledgement reuses the installed accessory and is a no-op.
  [_controller.tabBar.superview layoutIfNeeded];
}

`;
function patchSource(source, kind) {
  if (source.includes(POLICY)) return source;
  let text = source.replace(/\r\n/g, '\n');
  if (kind === 'header') {
    text = once(text, '@property (nonatomic, nonnull, strong, readonly) RNSTabBarController *controller;', `@property (nonatomic, nonnull, strong, readonly) RNSTabBarController *controller;
#if RNS_TABS_BOTTOM_ACCESSORY_AVAILABLE
// ${POLICY}
- (void)sdaPrepareBottomAccessoryForUserSelection:(NSString *)screenKey API_AVAILABLE(ios(26.0));
#endif`);
  } else if (kind === 'host') {
    if (!text.includes('_sdaReusableBottomAccessory')) throw Error('Apply the base accessory identity patch first');
    text = once(text, '- (void)applyBottomAccessoryVisibility API_AVAILABLE(ios(26.0))', prepare + '- (void)applyBottomAccessoryVisibility API_AVAILABLE(ios(26.0))');
  } else if (kind === 'controller') {
    text = once(text, '  _isHandlingExplicitSelectionUpdate = YES;\n  return YES;\n}', `#if RNS_TABS_BOTTOM_ACCESSORY_AVAILABLE
  // ${POLICY}: this is the accepted-user-selection path, before UIKit selects the new tab.
  if (@available(iOS 26.0, *)) {
    if ([viewController isKindOfClass:RNSTabsScreenViewController.class]) {
      [self.tabsHostComponentView sdaPrepareBottomAccessoryForUserSelection:[self screenKeyForViewController:viewController]];
    }
  }
#endif
  _isHandlingExplicitSelectionUpdate = YES;
  return YES;
}`);
  } else throw Error('Unknown native tab selection patch kind');
  return text;
}
function patchIOSTabAccessorySelection(projectRoot) {
  const root = path.dirname(require.resolve('react-native-screens/package.json', { paths: [projectRoot] }));
  for (const [kind, relative] of Object.entries(files)) {
    const file = path.join(root, relative);
    const before = fs.readFileSync(file, 'utf8');
    const after = patchSource(before, kind);
    if (after !== before) fs.writeFileSync(file, after);
  }
}
module.exports = {patchIOSTabAccessorySelection, patchSource, files, prepare, POLICY};
